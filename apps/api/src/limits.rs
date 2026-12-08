// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Abuse limits kept in memory. They reset when the process restarts and are
//! never written anywhere, client addresses included. Each limiter keeps
//! its keys as hashes keyed with a random key it makes at the start, so
//! the counts alone, without that key, cannot be matched against a list
//! of addresses.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::http::HeaderMap;
use tokio::sync::OwnedMutexGuard;
use uuid::Uuid;

use crate::config::Config;
use crate::constants::{
    AUTH_REQUESTS_PER_WINDOW_PER_CLIENT, CHALLENGES_PER_WINDOW_PER_SESSION,
    LINK_REQUESTS_PER_WINDOW_PER_CLIENT, LOGIN_FAILURES_PER_DAY_PER_NAME_AND_CLIENT,
    LOGIN_FAILURES_PER_WINDOW_PER_NAME_AND_CLIENT, MAX_CONCURRENT_OLD_PASSWORD_CHECKS,
    RATE_LIMIT_MAX_KEYS, RATE_WINDOW_SECS, SIGN_IN_FAILURES_FORGOTTEN_SECS, UPLOAD_LOCK_WAIT_SECS,
};
use crate::error::{AppError, AppResult};
use crate::keys::keyed_hash;

pub struct Limits {
    /// Asks for the password settings, sign-ups, sign-ins, refreshes and
    /// recoveries per client address.
    pub auth_by_client: RateLimiter,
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

/// The client address a request counts against. A reverse proxy on this
/// machine or in a private network puts the client's address last in
/// `X-Forwarded-For`. Anyone else could make that header up, so their own
/// address counts, and so does every address when the server answers over
/// https itself, as then no proxy sits in front. IPv6 clients count per /56,
/// the block a home connection usually gets.
pub fn client_key(config: &Config, peer: SocketAddr, headers: &HeaderMap) -> String {
    // A proxy that adds a line of its own instead of extending the one it got
    // leaves a made up line first, so the last line counts.
    let address = headers
        .get_all("x-forwarded-for")
        .iter()
        .next_back()
        .filter(|_| !config.own_certificate && is_local(peer.ip()))
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.rsplit(',').next())
        .and_then(|value| value.trim().parse::<IpAddr>().ok())
        .unwrap_or(peer.ip());
    match address.to_canonical() {
        IpAddr::V6(address) => {
            let [a, b, c, d, ..] = address.segments();
            // The low byte of the fourth group lies beyond the /56.
            format!("{a:x}:{b:x}:{c:x}:{:x}::/56", d & 0xff00)
        }
        address => address.to_string(),
    }
}

/// Loopback or a private network, where a proxy in front of the server sits.
fn is_local(address: IpAddr) -> bool {
    match address.to_canonical() {
        IpAddr::V4(address) => address.is_loopback() || address.is_private(),
        IpAddr::V6(address) => address.is_loopback() || address.is_unique_local(),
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

    #[test]
    fn trusts_the_forwarded_address_only_from_a_local_proxy() {
        let config = Config::for_tests();
        let key = |peer: SocketAddr, headers: &HeaderMap| client_key(&config, peer, headers);
        let public: SocketAddr = "198.51.100.7:4000".parse().unwrap();
        let proxy: SocketAddr = "172.18.0.5:4000".parse().unwrap();
        let mut headers = HeaderMap::new();
        assert_eq!(key(proxy, &headers), "172.18.0.5");
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("6.6.6.6, 203.0.113.9"),
        );
        assert_eq!(key(public, &headers), "198.51.100.7");
        assert_eq!(key(proxy, &headers), "203.0.113.9");
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("2001:db8:1:2ab:3:4:5:6"),
        );
        let mapped_loopback: SocketAddr = "[::ffff:127.0.0.1]:4000".parse().unwrap();
        assert_eq!(key(mapped_loopback, &headers), "2001:db8:1:200::/56");

        let mut lines = HeaderMap::new();
        lines.append("x-forwarded-for", HeaderValue::from_static("6.6.6.6"));
        lines.append("x-forwarded-for", HeaderValue::from_static("203.0.113.9"));
        assert_eq!(key(proxy, &lines), "203.0.113.9");
    }

    #[test]
    fn a_server_with_its_own_certificate_trusts_no_forwarded_address() {
        let config = Config {
            own_certificate: true,
            ..Config::for_tests()
        };
        let home: SocketAddr = "192.168.1.20:4000".parse().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", HeaderValue::from_static("203.0.113.9"));
        assert_eq!(client_key(&config, home, &headers), "192.168.1.20");
    }

    #[test]
    fn knows_the_addresses_a_proxy_sits_at() {
        let local = [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.2",
            "::1",
            "fd00::1",
            "::ffff:10.0.0.1",
        ];
        for address in local {
            assert!(is_local(address.parse().unwrap()), "{address}");
        }
        let public = [
            "172.32.0.1",
            "100.64.0.1",
            "2001:db8::1",
            "::ffff:203.0.113.9",
        ];
        for address in public {
            assert!(!is_local(address.parse().unwrap()), "{address}");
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
