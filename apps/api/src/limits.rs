// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Abuse limits kept in memory. They reset when the process restarts and are
//! never written anywhere, client addresses included. Each limiter keeps
//! its keys as hashes keyed with a random key it makes at the start, so
//! the counts alone, without that key, cannot be matched against a list
//! of addresses.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex, Once, PoisonError};
use std::time::{Duration, Instant};

use axum::http::HeaderMap;
use tokio::sync::OwnedMutexGuard;
use uuid::Uuid;

use crate::config::Config;
use crate::constants::{
    AUTH_REQUESTS_PER_WINDOW_PER_CLIENT, CHALLENGES_PER_WINDOW_PER_SESSION,
    FORWARDED_IPV6_PREFIX_BITS, LINK_REQUESTS_PER_WINDOW_PER_CLIENT,
    LOGIN_FAILURES_PER_DAY_PER_NAME_AND_CLIENT, LOGIN_FAILURES_PER_WINDOW_PER_NAME_AND_CLIENT,
    MAX_CONCURRENT_OLD_PASSWORD_CHECKS, RATE_LIMIT_MAX_KEYS, RATE_WINDOW_SECS,
    REFRESHES_PER_WINDOW_PER_CLIENT, SIGN_IN_FAILURES_FORGOTTEN_SECS, UPLOAD_LOCK_WAIT_SECS,
};
use crate::error::{AppError, AppResult};
use crate::keys::keyed_hash;

pub struct Limits {
    /// Asks for the password settings, sign-ups, sign-ins, recoveries and
    /// checks of the current password per client address.
    pub auth_by_client: RateLimiter,
    /// Renewals of sessions per client address, apart from the sign-ins.
    pub refreshes_by_client: RateLimiter,
    /// Calls of phones joining by QR code per client address, apart from
    /// the sign-ins, so a phone asking every few seconds holds up no
    /// sign-in of the PC beside it.
    pub links_by_client: RateLimiter,
    /// Challenges for changes per session, by its family of refresh tokens.
    pub challenges_by_session: RateLimiter,
    /// Sign-in tries per account name from one client address, a quick
    /// stop before the wait per name that `failures.rs` keeps.
    sign_ins_by_name_and_client: RateLimiter,
    /// The same over a day.
    daily_sign_ins_by_name_and_client: RateLimiter,
    pub uploads: AccountLocks,
    /// Checks of passwords of 0.7 that may run at once.
    pub old_password_checks: tokio::sync::Semaphore,
}

impl Limits {
    pub fn new() -> Self {
        let window = Duration::from_secs(RATE_WINDOW_SECS);
        Self {
            auth_by_client: RateLimiter::new(window, AUTH_REQUESTS_PER_WINDOW_PER_CLIENT),
            refreshes_by_client: RateLimiter::new(window, REFRESHES_PER_WINDOW_PER_CLIENT),
            links_by_client: RateLimiter::new(window, LINK_REQUESTS_PER_WINDOW_PER_CLIENT),
            challenges_by_session: RateLimiter::new(window, CHALLENGES_PER_WINDOW_PER_SESSION),
            sign_ins_by_name_and_client: RateLimiter::new(
                window,
                LOGIN_FAILURES_PER_WINDOW_PER_NAME_AND_CLIENT,
            ),
            daily_sign_ins_by_name_and_client: RateLimiter::new(
                Duration::from_secs(SIGN_IN_FAILURES_FORGOTTEN_SECS.unsigned_abs()),
                LOGIN_FAILURES_PER_DAY_PER_NAME_AND_CLIENT,
            ),
            uploads: AccountLocks::default(),
            old_password_checks: tokio::sync::Semaphore::new(MAX_CONCURRENT_OLD_PASSWORD_CHECKS),
        }
    }

    /// Counts a sign-in try at `name` from `client` and says whether that
    /// address may still try the name. Counted before the password is
    /// checked, so tries sent at once cannot all slip through, and a right
    /// password or recovery key gives them back through `signed_in`.
    pub fn try_sign_in(&self, name: &str, client: &str) -> bool {
        self.try_sign_in_at(&format!("{name} {client}"), Instant::now())
    }

    /// The same for a recovery key, counted apart, so wrong passwords never
    /// lock the recovery key out. Only the quick stop counts: the key is too
    /// long to guess, so a day's stop would only let someone at the same
    /// address keep the owner from it.
    pub fn try_recovery(&self, name: &str, client: &str) -> bool {
        let limiter = &self.sign_ins_by_name_and_client;
        limiter.count(&recovery_key(name, client), Instant::now()) <= limiter.max
    }

    fn try_sign_in_at(&self, key: &str, now: Instant) -> bool {
        // Both count, so tries refused by the quick stop use up the day too.
        let quick = self.sign_ins_by_name_and_client.count(key, now)
            <= self.sign_ins_by_name_and_client.max;
        let daily = self.daily_sign_ins_by_name_and_client.count(key, now)
            <= self.daily_sign_ins_by_name_and_client.max;
        quick && daily
    }

    /// Forgets the tries at `name` from `client`, of the password and of the
    /// recovery key, after a right password or recovery key.
    pub fn signed_in(&self, name: &str, client: &str) {
        for key in [format!("{name} {client}"), recovery_key(name, client)] {
            self.sign_ins_by_name_and_client.forget(&key);
            self.daily_sign_ins_by_name_and_client.forget(&key);
        }
    }

    /// Forgets counts whose window has passed and upload locks nobody holds.
    pub fn prune(&self) {
        for limiter in [
            &self.auth_by_client,
            &self.refreshes_by_client,
            &self.links_by_client,
            &self.challenges_by_session,
            &self.sign_ins_by_name_and_client,
            &self.daily_sign_ins_by_name_and_client,
        ] {
            limiter.prune(Instant::now());
        }
        self.uploads.prune();
    }
}

/// The key the tries of a recovery key count under. A client key holds no
/// space, so no name makes it the key of a password's tries.
fn recovery_key(name: &str, client: &str) -> String {
    format!("{name} {client} recovery")
}

/// Clears expired counts once per window, so the maps only hold keys that
/// are still counting.
pub fn spawn_pruning(limits: Arc<Limits>) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(RATE_WINDOW_SECS));
        loop {
            interval.tick().await;
            limits.prune();
        }
    });
}

/// Counts requests per key in fixed windows. Keys are kept as keyed
/// hashes, so a long key costs no more memory than a short one.
pub struct RateLimiter {
    window: Duration,
    max: u32,
    /// The key of the hashes, which never leaves the process.
    key: [u8; 32],
    entries: Mutex<HashMap<[u8; 32], (Instant, u32)>>,
}

impl RateLimiter {
    pub fn new(window: Duration, max: u32) -> Self {
        let mut key = [0_u8; 32];
        getrandom::fill(&mut key).expect("the system gives random bytes");
        Self {
            window,
            max,
            key,
            entries: Mutex::new(HashMap::new()),
        }
    }

    /// Counts a request for `key` and says whether it stays within the limit.
    pub fn allow(&self, key: &str) -> bool {
        self.count(key, Instant::now()) <= self.max
    }

    /// Forgets the count of `key`.
    fn forget(&self, key: &str) {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.digest(key));
    }

    /// Counts for `key` and returns the count in the current window.
    fn count(&self, key: &str, now: Instant) -> u32 {
        let key = self.digest(key);
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        // A full limiter lets new keys through uncounted. Refusing them would
        // let a flood of addresses lock out every owner, while the wait per
        // name in the database still holds guessing at a name back.
        if entries.len() >= RATE_LIMIT_MAX_KEYS && !entries.contains_key(&key) {
            return 0;
        }
        let entry = entries.entry(key).or_insert((now, 0));
        if now.duration_since(entry.0) >= self.window {
            *entry = (now, 0);
        }
        entry.1 = entry.1.saturating_add(1);
        entry.1
    }

    fn prune(&self, now: Instant) {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|_, (started, _)| now.duration_since(*started) < self.window);
    }

    fn digest(&self, key: &str) -> [u8; 32] {
        keyed_hash(&self.key, "vaultime rate limit v1", key.as_bytes())
    }
}

/// One upload at a time per account, so a quota check sees every stored byte.
#[derive(Default)]
pub struct AccountLocks(Mutex<HashMap<Uuid, Arc<tokio::sync::Mutex<()>>>>);

impl AccountLocks {
    fn lock_for(&self, account_id: Uuid) -> Arc<tokio::sync::Mutex<()>> {
        Arc::clone(
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(account_id)
                .or_default(),
        )
    }

    /// Waits for the account's other upload to finish, or turns this one away.
    pub async fn lock(&self, account_id: Uuid) -> AppResult<OwnedMutexGuard<()>> {
        self.lock_within(account_id, Duration::from_secs(UPLOAD_LOCK_WAIT_SECS))
            .await
            .ok_or_else(|| AppError::conflict("another upload of this account is still running"))
    }

    /// Waits at most `wait` for the account's other upload to finish.
    async fn lock_within(&self, account_id: Uuid, wait: Duration) -> Option<OwnedMutexGuard<()>> {
        tokio::time::timeout(wait, self.lock_for(account_id).lock_owned())
            .await
            .ok()
    }

    /// The lock if no upload of the account runs right now.
    pub fn try_lock(&self, account_id: Uuid) -> Option<OwnedMutexGuard<()>> {
        self.lock_for(account_id).try_lock_owned().ok()
    }

    /// Drops the locks no upload holds or waits for. Those hold the only
    /// other references.
    fn prune(&self) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|_, lock| Arc::strong_count(lock) > 1);
    }
}

/// The client a request counts against, see `client`. A reverse proxy that
/// the operator listed in `VAULTIME_TRUSTED_PROXIES` puts the client's
/// address last in `X-Forwarded-For`. Anyone else could make that header
/// up, so their own address counts, and so does every address when the
/// server answers over https itself, as then no proxy sits in front.
pub fn client_key(config: &Config, peer: SocketAddr, headers: &HeaderMap) -> String {
    let from_proxy = !config.own_certificate
        && config
            .trusted_proxies
            .iter()
            .any(|proxy| proxy.contains(peer.ip()));
    if !from_proxy && !config.own_certificate && headers.contains_key("x-forwarded-for") {
        unlisted_proxy();
    }
    // A proxy that adds a line of its own instead of extending the one it got
    // leaves a made up line first, so the last line counts.
    let address = headers
        .get_all("x-forwarded-for")
        .iter()
        .next_back()
        .filter(|_| from_proxy)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.rsplit(',').next())
        .and_then(|value| value.trim().parse::<IpAddr>().ok())
        .unwrap_or(peer.ip());
    client(address, config.own_certificate).to_string()
}

/// What a client of `address` counts as in every limit of the server, on
/// requests as on connections. An IPv4 address that an IPv6 socket shows
/// counts as itself. Behind a proxy an IPv6 address counts by its first
/// `FORWARDED_IPV6_PREFIX_BITS`, the block of a home. A server with its own
/// certificate sees the devices of its network at home, which share one
/// such block, so there each address counts alone.
pub fn client(address: IpAddr, own_certificate: bool) -> AddressRange {
    match address.to_canonical() {
        IpAddr::V6(address) if !own_certificate => {
            let prefix = FORWARDED_IPV6_PREFIX_BITS;
            let network = Ipv6Addr::from_bits(masked(address.to_bits(), prefix, 128));
            AddressRange {
                network: IpAddr::V6(network),
                prefix,
            }
        }
        address => AddressRange {
            network: address,
            prefix: width(address),
        },
    }
}

/// Warns once of a request that names a forwarded address but came from no
/// listed proxy, most likely through a proxy the operator has not listed
/// yet, which puts every player on the proxy's one address.
fn unlisted_proxy() {
    static WARNED: Once = Once::new();
    WARNED.call_once(|| {
        tracing::warn!(
            "a request named a forwarded address but came from no proxy listed in \
             VAULTIME_TRUSTED_PROXIES, so every player behind that proxy counts as its one \
             address. List the proxy there"
        );
    });
}

/// One address or a range of them, like `172.16.231.2` or `10.0.0.0/8`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AddressRange {
    network: IpAddr,
    prefix: u8,
}

impl AddressRange {
    pub fn contains(&self, address: IpAddr) -> bool {
        match (self.network, address.to_canonical()) {
            (IpAddr::V4(network), IpAddr::V4(address)) => {
                masked(u128::from(address.to_bits()), self.prefix, 32)
                    == u128::from(network.to_bits())
            }
            (IpAddr::V6(network), IpAddr::V6(address)) => {
                masked(address.to_bits(), self.prefix, 128) == network.to_bits()
            }
            _ => false,
        }
    }
}

/// How many bits `address` has.
fn width(address: IpAddr) -> u8 {
    if address.is_ipv4() { 32 } else { 128 }
}

/// `bits` of an address `width` bits long with all but the first `prefix`
/// cleared.
fn masked(bits: u128, prefix: u8, width: u8) -> u128 {
    let cleared = u32::from(width - prefix);
    if cleared >= 128 {
        0
    } else {
        bits >> cleared << cleared
    }
}

impl std::str::FromStr for AddressRange {
    type Err = String;

    /// Refuses a range whose address has bits set past its prefix, as it is
    /// unclear whether the one address or the whole range was meant.
    fn from_str(text: &str) -> Result<Self, String> {
        let not_a_range = || format!("{text} is not an address or a range like 10.0.0.0/8");
        let (address, prefix) = match text.split_once('/') {
            Some((address, prefix)) => (address, Some(prefix)),
            None => (text, None),
        };
        let network = address
            .parse::<IpAddr>()
            .map_err(|_| not_a_range())?
            .to_canonical();
        let width = width(network);
        let prefix = match prefix {
            Some(prefix) => prefix
                .parse::<u8>()
                .ok()
                .filter(|prefix| *prefix <= width)
                .ok_or_else(not_a_range)?,
            None => width,
        };
        let range = Self { network, prefix };
        if !range.contains(network) {
            return Err(format!(
                "{text} has bits set past its prefix, name the range by its first address or the one address alone"
            ));
        }
        Ok(range)
    }
}

impl std::fmt::Display for AddressRange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.prefix == width(self.network) {
            write!(f, "{}", self.network)
        } else {
            write!(f, "{}/{}", self.network, self.prefix)
        }
    }
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;
    use sha2::Digest;

    use super::*;

    #[test]
    fn limits_each_key_within_its_window() {
        let limiter = RateLimiter::new(Duration::from_secs(60), 2);
        let start = Instant::now();
        assert_eq!(limiter.count("a", start), 1);
        assert_eq!(limiter.count("a", start), 2);
        assert_eq!(limiter.count("a", start), 3);
        assert_eq!(limiter.count("b", start), 1);
        assert_eq!(limiter.count("a", start + Duration::from_secs(61)), 1);
    }

    #[test]
    fn one_address_gets_a_few_tries_at_a_name_each_day() {
        let limits = Limits::new();
        let start = Instant::now();
        let window = Duration::from_secs(RATE_WINDOW_SECS);
        let quick = LOGIN_FAILURES_PER_WINDOW_PER_NAME_AND_CLIENT;
        let windows = LOGIN_FAILURES_PER_DAY_PER_NAME_AND_CLIENT.div_ceil(quick) + 2;
        let mut taken = 0;
        for round in 0..windows {
            for _ in 0..quick {
                if limits.try_sign_in_at("anna 10.0.0.1", start + window * round) {
                    taken += 1;
                }
            }
        }
        assert_eq!(taken, LOGIN_FAILURES_PER_DAY_PER_NAME_AND_CLIENT);
        assert!(limits.try_sign_in_at("anna 10.0.0.2", start));
        assert!(limits.try_sign_in_at("ben 10.0.0.1", start));
        let day = Duration::from_secs(SIGN_IN_FAILURES_FORGOTTEN_SECS.unsigned_abs());
        assert!(limits.try_sign_in_at("anna 10.0.0.1", start + day));
    }

    #[test]
    fn a_right_password_gives_the_tries_back() {
        let limits = Limits::new();
        for _ in 0..LOGIN_FAILURES_PER_WINDOW_PER_NAME_AND_CLIENT {
            assert!(limits.try_sign_in("anna", "10.0.0.1"));
        }
        assert!(!limits.try_sign_in("anna", "10.0.0.1"));
        limits.signed_in("anna", "10.0.0.1");
        assert!(limits.try_sign_in("anna", "10.0.0.1"));
    }

    #[test]
    fn the_recovery_key_counts_apart_and_a_right_one_gives_both_back() {
        let limits = Limits::new();
        for _ in 0..LOGIN_FAILURES_PER_WINDOW_PER_NAME_AND_CLIENT {
            assert!(limits.try_sign_in("anna", "10.0.0.1"));
            assert!(limits.try_recovery("anna", "10.0.0.1"));
        }
        assert!(!limits.try_sign_in("anna", "10.0.0.1"));
        assert!(!limits.try_recovery("anna", "10.0.0.1"));
        limits.signed_in("anna", "10.0.0.1");
        assert!(limits.try_sign_in("anna", "10.0.0.1"));
        assert!(limits.try_recovery("anna", "10.0.0.1"));
    }

    #[test]
    fn a_full_day_never_stops_the_recovery_key() {
        let limits = Limits::new();
        let key = recovery_key("anna", "10.0.0.1");
        let day = &limits.daily_sign_ins_by_name_and_client;
        for _ in 0..=day.max {
            day.count(&key, Instant::now());
        }
        assert!(limits.try_recovery("anna", "10.0.0.1"));
    }

    #[test]
    fn a_full_limiter_never_locks_out_sign_ins() {
        let limits = Limits::new();
        let now = Instant::now();
        for limiter in [
            &limits.sign_ins_by_name_and_client,
            &limits.daily_sign_ins_by_name_and_client,
        ] {
            let mut entries = limiter.entries.lock().unwrap();
            for n in 0..RATE_LIMIT_MAX_KEYS {
                let mut key = [0_u8; 32];
                key[..8].copy_from_slice(&n.to_le_bytes());
                entries.insert(key, (now, 1));
            }
        }
        assert!(limits.try_sign_in("anna", "10.0.0.1"));
        assert!(limits.try_recovery("anna", "10.0.0.1"));
    }

    #[test]
    fn keys_kept_keyed() {
        let (one, other) = (RateLimiter::new(Duration::from_secs(60), 2), Limits::new());
        one.count("10.0.0.1", Instant::now());
        let kept = *one.entries.lock().unwrap().keys().next().unwrap();
        let plain: [u8; 32] = sha2::Sha256::digest(b"10.0.0.1").into();
        assert_ne!(kept, plain);
        assert_ne!(kept, other.auth_by_client.digest("10.0.0.1"));
    }

    #[test]
    fn pruning_forgets_expired_counts() {
        let limiter = RateLimiter::new(Duration::from_secs(60), 2);
        let start = Instant::now();
        limiter.count("a", start);
        limiter.prune(start + Duration::from_secs(61));
        assert!(limiter.entries.lock().unwrap().is_empty());
    }

    fn range(text: &str) -> AddressRange {
        text.parse().unwrap()
    }

    #[test]
    fn forwarded_only_from_listed_proxy() {
        let config = Config {
            trusted_proxies: vec![range("172.18.0.5"), range("fd00:1::/32")],
            ..Config::for_tests()
        };
        let key = |peer: &str, headers: &HeaderMap| {
            client_key(
                &config,
                SocketAddr::new(peer.parse().unwrap(), 4000),
                headers,
            )
        };
        let mut headers = HeaderMap::new();
        assert_eq!(key("172.18.0.5", &headers), "172.18.0.5");
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("6.6.6.6, 203.0.113.9"),
        );
        assert_eq!(key("198.51.100.7", &headers), "198.51.100.7");
        // A private address is no proxy unless the operator listed it.
        assert_eq!(key("172.18.0.6", &headers), "172.18.0.6");
        assert_eq!(key("127.0.0.1", &headers), "127.0.0.1");
        assert_eq!(key("172.18.0.5", &headers), "203.0.113.9");
        assert_eq!(key("::ffff:172.18.0.5", &headers), "203.0.113.9");
        assert_eq!(key("fd00:1:2::7", &headers), "203.0.113.9");
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("2001:db8:1:2ab:3:4:5:6"),
        );
        assert_eq!(key("172.18.0.5", &headers), "2001:db8:1:200::/56");

        let mut lines = HeaderMap::new();
        lines.append("x-forwarded-for", HeaderValue::from_static("6.6.6.6"));
        lines.append("x-forwarded-for", HeaderValue::from_static("203.0.113.9"));
        assert_eq!(key("172.18.0.5", &lines), "203.0.113.9");
    }

    #[test]
    fn a_server_with_its_own_certificate_trusts_no_forwarded_address() {
        let config = Config {
            own_certificate: true,
            trusted_proxies: vec![range("192.168.1.0/24")],
            ..Config::for_tests()
        };
        let home: SocketAddr = "192.168.1.20:4000".parse().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", HeaderValue::from_static("203.0.113.9"));
        assert_eq!(client_key(&config, home, &headers), "192.168.1.20");
    }

    #[test]
    fn own_certificate_counts_each_address() {
        let config = Config {
            own_certificate: true,
            ..Config::for_tests()
        };
        let key = |peer: &str| {
            let peer = SocketAddr::new(peer.parse().unwrap(), 4000);
            client_key(&config, peer, &HeaderMap::new())
        };
        // Two devices of one network at home.
        assert_eq!(key("2001:db8:1:2ab::5"), "2001:db8:1:2ab::5");
        assert_eq!(key("2001:db8:1:2ab::6"), "2001:db8:1:2ab::6");
        assert_eq!(key("::ffff:192.168.1.20"), "192.168.1.20");
        // The caps on connections count the same.
        let device = "2001:db8:1:2ab::5".parse().unwrap();
        assert_eq!(client(device, true).to_string(), key("2001:db8:1:2ab::5"));
    }

    #[test]
    fn ranges_hold_their_addresses() {
        let private = range("10.0.0.0/8");
        assert!(private.contains("10.255.0.1".parse().unwrap()));
        assert!(private.contains("::ffff:10.0.0.1".parse().unwrap()));
        assert!(!private.contains("11.0.0.1".parse().unwrap()));
        assert!(!private.contains("::a00:1".parse().unwrap()));
        assert!(range("0.0.0.0/0").contains("203.0.113.9".parse().unwrap()));
        assert!(range("::/0").contains("2001:db8::1".parse().unwrap()));
        assert!(range("fd00::1").contains("fd00::1".parse().unwrap()));
        assert!(!range("fd00::1").contains("fd00::2".parse().unwrap()));
        assert_eq!(range("::ffff:10.0.0.1"), range("10.0.0.1"));
        assert_eq!(range("10.0.0.0/8").to_string(), "10.0.0.0/8");
        assert_eq!(range("172.16.231.2/32").to_string(), "172.16.231.2");
    }

    #[test]
    fn unclear_ranges_are_refused() {
        for refused in [
            "",
            "proxy",
            "10.0.0.0/33",
            "fd00::/129",
            "10.0.0.0/x",
            "10.0.0.1/8",
        ] {
            assert!(refused.parse::<AddressRange>().is_err(), "{refused:?}");
        }
    }

    #[tokio::test]
    async fn uploads_of_one_account_wait_for_each_other() {
        let locks = AccountLocks::default();
        let account = Uuid::new_v4();
        let wait = Duration::from_millis(50);
        let first = locks.lock_within(account, wait).await.unwrap();
        assert!(locks.try_lock(Uuid::new_v4()).is_some());
        assert!(locks.lock_within(account, wait).await.is_none());
        assert!(locks.try_lock(account).is_none());
        locks.prune();
        assert_eq!(locks.0.lock().unwrap().len(), 1);
        drop(first);
        assert!(locks.lock_within(account, wait).await.is_some());
        locks.prune();
        assert!(locks.0.lock().unwrap().is_empty());
    }
}
