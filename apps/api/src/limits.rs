// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Abuse limits kept in memory. They reset when the process restarts and are
//! never written anywhere, client addresses included. Each limiter keeps
//! its keys as hashes keyed with a random key it makes at the start, and
//! places the networks of its top rung by a permutation keyed the same way,
//! so the counts alone, without that key, cannot be matched against a list
//! of addresses.

use std::any::Any;
use std::collections::{HashMap, hash_map};
use std::hash::Hash;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, Once, PoisonError};
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use tokio::sync::OwnedMutexGuard;
use uuid::Uuid;

use crate::AppState;
use crate::auth::{device_of_replaced_token, holder_of_token};
use crate::config::Config;
use crate::connections::SignedIn;
use crate::constants::{
    ANONYMOUS_SHARE, AUTH_REQUESTS_PER_WINDOW_PER_CLIENT, CHALLENGES_PER_WINDOW_PER_SESSION,
    CLAIMS_PER_WINDOW_PER_CLIENT, FORWARDED_IPV6_PREFIX_BITS, IPV4_RUNG_PREFIX_BITS,
    IPV6_RUNG_PREFIX_BITS, LINK_REQUESTS_PER_WINDOW_PER_LINK,
    LOGIN_FAILURES_PER_DAY_PER_NAME_AND_CLIENT, LOGIN_FAILURES_PER_WINDOW_PER_NAME_AND_CLIENT,
    MAX_CONCURRENT_OLD_PASSWORD_CHECKS, MAX_REQUESTS_PER_ACCOUNT, MAX_REQUESTS_PER_DEVICE,
    OLD_PASSWORD_CHECK_WAIT_SECS, RATE_LIMIT_KEYS_PER_RUNG, RATE_LIMIT_OWN_KEYS, RATE_WINDOW_SECS,
    REFRESHES_PER_WINDOW_PER_SESSION, SECS_PER_HOUR, SIGN_IN_FAILURES_FORGOTTEN_SECS,
    TOP_RUNG_PREFIX_BITS, UPLOAD_LOCK_WAIT_SECS,
};
use crate::error::{AppError, AppResult, whole_units};
use crate::keys::keyed_hash;
use crate::requests::{Connected, Taking, Work};
use crate::routes::RENEWAL_PATHS;

pub struct Limits {
    /// Asks for the password settings, sign-ups, sign-ins and recoveries per
    /// client address, and checks of the current password per session, by
    /// its family of refresh tokens.
    pub auth_by_client: RateLimiter,
    /// Renewals of sessions per family of refresh tokens.
    pub refreshes_by_session: RateLimiter,
    /// Calls of phones joining by QR code per link, so a phone asking every
    /// few seconds holds up no sign-in of the PC beside it.
    pub links_by_link: RateLimiter,
    /// Requests with an id before a sign-in per client address, counted
    /// before the id's claim writes its row.
    pub claims_by_client: RateLimiter,
    /// Challenges for changes per session, by its family of refresh tokens.
    pub challenges_by_session: RateLimiter,
    /// Sign-in tries per account name from one client address, a quick
    /// stop before the wait per name that `failures.rs` keeps.
    sign_ins_by_name_and_client: RateLimiter,
    /// The same over a day.
    daily_sign_ins_by_name_and_client: RateLimiter,
    /// Tries of a recovery key per account name from one client address,
    /// apart from the passwords.
    recoveries_by_name_and_client: RateLimiter,
    pub uploads: AccountLocks,
    /// The requests each account has in flight, see `places`.
    pub requests_by_account: InFlightCap<Uuid>,
    /// The requests each device has in flight, see `places`.
    pub requests_by_device: InFlightCap<Uuid>,
    /// The requests without a checked credential in flight, all under one
    /// holder, see `places`.
    pub anonymous: InFlightCap<()>,
    /// Checks of passwords of 0.7 that may run at once, see
    /// `old_password_check`.
    old_password_checks: Arc<tokio::sync::Semaphore>,
}

impl Limits {
    pub fn new() -> Self {
        let window = Duration::from_secs(RATE_WINDOW_SECS);
        Self {
            auth_by_client: RateLimiter::new(window, AUTH_REQUESTS_PER_WINDOW_PER_CLIENT),
            refreshes_by_session: RateLimiter::new(window, REFRESHES_PER_WINDOW_PER_SESSION),
            links_by_link: RateLimiter::new(window, LINK_REQUESTS_PER_WINDOW_PER_LINK),
            claims_by_client: RateLimiter::new(window, CLAIMS_PER_WINDOW_PER_CLIENT),
            challenges_by_session: RateLimiter::new(window, CHALLENGES_PER_WINDOW_PER_SESSION),
            sign_ins_by_name_and_client: RateLimiter::new(
                window,
                LOGIN_FAILURES_PER_WINDOW_PER_NAME_AND_CLIENT,
            ),
            daily_sign_ins_by_name_and_client: RateLimiter::new(
                Duration::from_secs(SIGN_IN_FAILURES_FORGOTTEN_SECS.unsigned_abs()),
                LOGIN_FAILURES_PER_DAY_PER_NAME_AND_CLIENT,
            ),
            recoveries_by_name_and_client: RateLimiter::new(
                window,
                LOGIN_FAILURES_PER_WINDOW_PER_NAME_AND_CLIENT,
            ),
            uploads: AccountLocks::default(),
            requests_by_account: InFlightCap::new(MAX_REQUESTS_PER_ACCOUNT),
            requests_by_device: InFlightCap::new(MAX_REQUESTS_PER_DEVICE),
            anonymous: InFlightCap::new(ANONYMOUS_SHARE),
            old_password_checks: Arc::new(tokio::sync::Semaphore::new(
                MAX_CONCURRENT_OLD_PASSWORD_CHECKS,
            )),
        }
    }

    /// Runs `check` of a password of 0.7 on the blocking pool once one of
    /// `MAX_CONCURRENT_OLD_PASSWORD_CHECKS` is free, after a wait of
    /// `OLD_PASSWORD_CHECK_WAIT_SECS` at most, as each takes the memory its
    /// hash asks for. The check holds its place until it ends, also once
    /// its request went, as when the connection closed, so no more ever run
    /// at once.
    pub async fn old_password_check<T: Send + 'static>(
        &self,
        check: impl FnOnce() -> AppResult<T> + Send + 'static,
    ) -> AppResult<T> {
        let place = tokio::time::timeout(
            Duration::from_secs(OLD_PASSWORD_CHECK_WAIT_SECS),
            Arc::clone(&self.old_password_checks).acquire_owned(),
        )
        .await
        .map_err(|_| AppError::too_many_requests())?
        .map_err(|error| AppError::internal(format!("password checks are closed: {error}")))?;
        tokio::task::spawn_blocking(move || {
            let _place = place;
            check()
        })
        .await
        .map_err(|error| AppError::internal(format!("the password check failed: {error}")))?
    }

    /// Counts a sign-in try at `name` from `client` and refuses it while
    /// that address may not try the name, saying for how long where its
    /// tries of the day are used up. Counted before the password is checked,
    /// so tries sent at once cannot all slip through, and a right password
    /// or recovery key gives them back through `signed_in`.
    pub fn try_sign_in(&self, name: &str, client: &LimitKey) -> AppResult<()> {
        self.try_sign_in_at(&client.at_name(name), Instant::now())
    }

    /// The same for a recovery key, counted apart, so wrong passwords never
    /// lock the recovery key out. Only the quick stop counts: the key is too
    /// long to guess, so a day's stop would only let someone at the same
    /// address keep the owner from it.
    pub fn try_recovery(&self, name: &str, client: &LimitKey) -> bool {
        self.recoveries_by_name_and_client
            .allow(&client.at_name(name))
    }

    fn try_sign_in_at(&self, key: &LimitKey, now: Instant) -> AppResult<()> {
        // Both count, so tries refused by the quick stop use up the day too.
        let quick = self.sign_ins_by_name_and_client.count(key, now)
            <= self.sign_ins_by_name_and_client.max;
        let day = &self.daily_sign_ins_by_name_and_client;
        let (daily, left) = day.counted(key, now);
        // The day's stop first, as the quick one ends long before it.
        if daily > day.max {
            let hours = whole_units(
                i64::try_from(left.as_secs()).unwrap_or(i64::MAX),
                SECS_PER_HOUR,
                "hour",
            );
            return Err(AppError::TooManyRequests(format!(
                "too many wrong passwords for this account from here today. Try again in {hours}."
            )));
        }
        if !quick {
            return Err(AppError::too_many_requests());
        }
        Ok(())
    }

    /// Forgets the tries at `name` from `client`, of the password and of the
    /// recovery key, after a right one of `proved`. A try that counted with
    /// others of its network goes back only in the limiters it counted in,
    /// as one network could else pair wrong tries at a name with right ones
    /// at its own.
    pub fn signed_in(&self, name: &str, client: &LimitKey, proved: Proved) {
        let key = client.at_name(name);
        let password = proved == Proved::Password;
        for (limiter, counted) in [
            (&self.sign_ins_by_name_and_client, password),
            (&self.daily_sign_ins_by_name_and_client, password),
            (&self.recoveries_by_name_and_client, !password),
        ] {
            limiter.forget(&key, counted);
        }
    }

    /// Takes a place of `account`, whose session the request of `work`
    /// renews, until its answer went out, see `places`.
    pub fn hold_renewal(&self, account: Uuid, work: &Work) -> AppResult<()> {
        let place = self
            .requests_by_account
            .hold(account)
            .ok_or_else(AppError::account_busy)?;
        work.renews(place);
        Ok(())
    }

    /// Forgets counts whose window has passed and upload locks nobody holds.
    pub fn prune(&self) {
        for limiter in [
            &self.auth_by_client,
            &self.refreshes_by_session,
            &self.links_by_link,
            &self.claims_by_client,
            &self.challenges_by_session,
            &self.sign_ins_by_name_and_client,
            &self.daily_sign_ins_by_name_and_client,
            &self.recoveries_by_name_and_client,
        ] {
            limiter.prune(Instant::now());
        }
        self.uploads.prune();
    }
}

/// What a right sign-in proved, which says where its try counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Proved {
    /// The password, counted by `try_sign_in`.
    Password,
    /// The recovery key, counted by `try_recovery`.
    RecoveryKey,
}

/// What a request counts under in a limiter: a key of its own while the
/// limiter has room for it, else the narrowest network of its client's
/// ladder that counts already or has room.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LimitKey {
    own: String,
    ladder: Ladder,
}

impl LimitKey {
    /// The key of a client on `ladder`, which counts by its own rung while
    /// the limiter has room.
    pub fn client(ladder: Ladder) -> Self {
        Self {
            own: ladder.own.to_string(),
            ladder,
        }
    }

    /// The key of what a request carries that checked out, a session by
    /// its family of refresh tokens or a link by its id, so no flood from
    /// its client's network counts with it. Only once the limiter has no
    /// room for it does it count under that network, as `client` does.
    pub fn of(id: &str, client: &Ladder) -> Self {
        Self {
            own: id.to_owned(),
            ladder: client.clone(),
        }
    }

    /// The key of this client's tries at `name`, which counts under the
    /// client's networks whatever the name once the limiter is full.
    fn at_name(&self, name: &str) -> Self {
        Self {
            own: format!("{name} {}", self.own),
            ladder: self.ladder.clone(),
        }
    }
}

/// The networks a client counts under, from a rung of its own to its first
/// `TOP_RUNG_PREFIX_BITS`, each a block that costs more to come by in
/// numbers than the one below: a home or a free tunnel brings a /48 or a
/// /56, a /32 is an internet provider's, and the top has a place for every
/// network there is. A full limiter counts a client under the narrowest of
/// them that counts already or has room, which keeps its memory bound.
/// Connections count by no address, which only picks the one a full
/// table closes (`connections::Connections`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ladder {
    /// The rung of the client alone, see `client`.
    own: AddressRange,
    /// The rungs between it and the top, narrowest first.
    between: Vec<AddressRange>,
}

impl Ladder {
    /// The ladder of a client of `address`, see `client`.
    pub fn of(address: IpAddr, own_certificate: bool) -> Self {
        let address = address.to_canonical();
        let own = client(address, own_certificate);
        let rungs = match address {
            IpAddr::V4(_) => IPV4_RUNG_PREFIX_BITS.as_slice(),
            IpAddr::V6(_) => IPV6_RUNG_PREFIX_BITS.as_slice(),
        };
        let between = rungs
            .iter()
            .filter(|bits| **bits < own.prefix)
            .map(|bits| AddressRange::first_bits(address, *bits))
            .collect();
        Self { own, between }
    }

    /// The widest rung, which has a place of its own in every limiter.
    fn top(&self) -> AddressRange {
        AddressRange::first_bits(self.own.network, TOP_RUNG_PREFIX_BITS)
    }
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
/// hashes, so a long key costs no more memory than a short one. Keys of
/// their own take up to `RATE_LIMIT_OWN_KEYS` places, each rung between
/// up to `RATE_LIMIT_KEYS_PER_RUNG`, and the top rung has a place for each
/// of its networks, so the memory stays bounded and nothing counts under
/// one key for all.
pub struct RateLimiter {
    window: Duration,
    max: u32,
    /// The key of the hashes, which never leaves the process.
    key: [u8; 32],
    counts: Mutex<Counts>,
}

struct Counts {
    entries: HashMap<[u8; 32], Entry>,
    /// The entries kept of each tier, see `tier`.
    kept: [usize; TIERS],
    /// The top rung's places, made the first time a request counts there.
    top: Option<Top>,
    /// When the limiter began, from which the top's windows count.
    began: Instant,
}

/// A key's count in its window.
#[derive(Clone, Copy)]
struct Entry {
    since: Instant,
    count: u32,
    tier: u8,
}

/// The tier of keys of their own.
const OWN_TIER: usize = 0;
/// Keys of their own and each rung between of either family.
const TIERS: usize = 1 + IPV6_RUNG_PREFIX_BITS.len() + IPV4_RUNG_PREFIX_BITS.len();

/// The tier of a rung between, by its family and width.
fn tier(rung: AddressRange) -> usize {
    let (rungs, before) = match rung.network {
        IpAddr::V6(_) => (IPV6_RUNG_PREFIX_BITS.as_slice(), 1),
        IpAddr::V4(_) => (
            IPV4_RUNG_PREFIX_BITS.as_slice(),
            1 + IPV6_RUNG_PREFIX_BITS.len(),
        ),
    };
    let at = rungs
        .iter()
        .position(|bits| *bits == rung.prefix)
        .expect("a rung between is one of its family's");
    before + at
}

impl RateLimiter {
    pub fn new(window: Duration, max: u32) -> Self {
        let mut key = [0_u8; 32];
        getrandom::fill(&mut key).expect("the system gives random bytes");
        Self {
            window,
            max,
            key,
            counts: Mutex::new(Counts {
                entries: HashMap::new(),
                kept: [0; TIERS],
                top: None,
                began: Instant::now(),
            }),
        }
    }

    /// Counts a request for `key` and says whether it stays within the limit.
    pub fn allow(&self, key: &LimitKey) -> bool {
        self.count(key, Instant::now()) <= self.max
    }

    /// Forgets the count of `key`'s own key, or, where `key` counted with
    /// others of its network and the request at hand `counted` here, takes
    /// that one request back from their count: the narrowest rung of its
    /// ladder that counts, else its top's place.
    fn forget(&self, key: &LimitKey, counted: bool) {
        let mut counts = self.counts();
        if let Some(entry) = counts.entries.remove(&self.digest(OWN_KEY, &key.own)) {
            counts.kept[usize::from(entry.tier)] -= 1;
            return;
        }
        if !counted {
            return;
        }
        for rung in &key.ladder.between {
            let digest = self.digest(RUNG_KEY, &rung.to_string());
            if let Some(entry) = counts.entries.get_mut(&digest) {
                entry.count = entry.count.saturating_sub(1);
                return;
            }
        }
        if let Some(top) = counts.top.as_mut() {
            top.take_back(key.ladder.top());
        }
    }

    /// Counts for `key` and returns the count in the current window: under
    /// its own key while there is room, else under the narrowest rung of its
    /// ladder that counts already or has room, else at its top rung's place.
    fn count(&self, key: &LimitKey, now: Instant) -> u32 {
        self.counted(key, now).0
    }

    /// `count`, with what is left of the window that count runs in.
    fn counted(&self, key: &LimitKey, now: Instant) -> (u32, Duration) {
        let mut counts = self.counts();
        let own = self.digest(OWN_KEY, &key.own);
        if counts.takes(&own, OWN_TIER, RATE_LIMIT_OWN_KEYS) {
            return counts.bump(own, OWN_TIER, now, self.window);
        }
        let ladder = &key.ladder;
        for rung in &ladder.between {
            let (digest, tier) = (self.digest(RUNG_KEY, &rung.to_string()), tier(*rung));
            if counts.takes(&digest, tier, RATE_LIMIT_KEYS_PER_RUNG) {
                return counts.bump(digest, tier, now, self.window);
            }
        }
        let began = counts.began;
        let top = counts.top.get_or_insert_with(|| Top::new(&self.key));
        top.bump(
            ladder.top(),
            now.saturating_duration_since(began),
            self.window,
        )
    }

    fn prune(&self, now: Instant) {
        let mut counts = self.counts();
        let Counts { entries, kept, .. } = &mut *counts;
        entries.retain(|_, entry| {
            let counting = now.saturating_duration_since(entry.since) < self.window;
            if !counting {
                kept[usize::from(entry.tier)] -= 1;
            }
            counting
        });
    }

    /// The hash `key` is kept under, one of `kind`, so keys of their own and
    /// networks never meet.
    fn digest(&self, kind: &str, key: &str) -> [u8; 32] {
        keyed_hash(&self.key, kind, key.as_bytes())
    }

    fn counts(&self) -> MutexGuard<'_, Counts> {
        self.counts.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Counts {
    /// Whether `digest` counts already or its tier has room below `room`.
    fn takes(&self, digest: &[u8; 32], tier: usize, room: usize) -> bool {
        self.kept[tier] < room || self.entries.contains_key(digest)
    }

    /// Counts a request under `digest` of `tier` and returns its count, with
    /// what is left of its window.
    fn bump(
        &mut self,
        digest: [u8; 32],
        tier: usize,
        now: Instant,
        window: Duration,
    ) -> (u32, Duration) {
        let kept = &mut self.kept;
        let entry = self.entries.entry(digest).or_insert_with(|| {
            kept[tier] += 1;
            Entry {
                since: now,
                count: 0,
                tier: u8::try_from(tier).expect("few tiers"),
            }
        });
        if now.saturating_duration_since(entry.since) >= window {
            (entry.since, entry.count) = (now, 0);
        }
        entry.count = entry.count.saturating_add(1);
        let left = window.saturating_sub(now.saturating_duration_since(entry.since));
        (entry.count, left)
    }
}

/// A place for each network of the top rung of either family, 1 MiB, so
/// that no network shares its count with another. A keyed permutation
/// places them, so the table alone names no network.
struct Top {
    /// Each place's window, in seconds since the limiter began, and count.
    places: Box<[(u32, u32)]>,
    /// The rounds of the permutation, see `place`.
    rounds: [[u8; 256]; TOP_ROUNDS],
}

/// Networks of the top rung of one family.
const TOP_NETWORKS: usize = 1 << TOP_RUNG_PREFIX_BITS;
/// Rounds of the Feistel permutation of the top rung's places.
const TOP_ROUNDS: usize = 4;

impl Top {
    fn new(key: &[u8; 32]) -> Self {
        let mut rounds = [[0_u8; 256]; TOP_ROUNDS];
        for (round, table) in (0_u8..).zip(&mut rounds) {
            for (half, out) in (0_u8..=u8::MAX).zip(table.iter_mut()) {
                *out = keyed_hash(key, TOP_KEY, &[round, half])[0];
            }
        }
        Self {
            places: vec![(0, 0); 2 * TOP_NETWORKS].into_boxed_slice(),
            rounds,
        }
    }

    /// Counts a request of the network `top` at `elapsed` since the limiter
    /// began and returns its count in the current window, with what is left
    /// of that window.
    fn bump(&mut self, top: AddressRange, elapsed: Duration, window: Duration) -> (u32, Duration) {
        let at = self.place(top);
        let now = u32::try_from(elapsed.as_secs()).unwrap_or(u32::MAX);
        let window = u32::try_from(window.as_secs()).unwrap_or(u32::MAX);
        let (since, count) = &mut self.places[at];
        if *count == 0 || now.saturating_sub(*since) >= window {
            (*since, *count) = (now, 0);
        }
        *count = count.saturating_add(1);
        let left = window.saturating_sub(now.saturating_sub(*since));
        (*count, Duration::from_secs(u64::from(left)))
    }

    /// Takes one request of the network `top` back from its place's count.
    fn take_back(&mut self, top: AddressRange) {
        let at = self.place(top);
        let (_, count) = &mut self.places[at];
        *count = count.saturating_sub(1);
    }

    /// The place of `top`: its family's half, and in it its first bits
    /// through a Feistel permutation keyed with the limiter's key.
    fn place(&self, top: AddressRange) -> usize {
        let (family, bits) = match top.network {
            IpAddr::V4(address) => (0, address.to_bits() >> (32 - TOP_RUNG_PREFIX_BITS)),
            IpAddr::V6(address) => {
                let bits = address.to_bits() >> (128 - TOP_RUNG_PREFIX_BITS);
                (1, u32::try_from(bits).expect("the top bits fit"))
            }
        };
        let [_, _, mut left, mut right] = bits.to_be_bytes();
        for round in &self.rounds {
            (left, right) = (right, left ^ round[usize::from(right)]);
        }
        family * TOP_NETWORKS + usize::from(u16::from_be_bytes([left, right]))
    }
}

/// What the hash of a key of its own is made with.
const OWN_KEY: &str = "vaultime rate limit v1";
/// What the hash of a rung between is made with.
const RUNG_KEY: &str = "vaultime rate limit rung v1";
/// What the rounds of the top rung's permutation are made with.
const TOP_KEY: &str = "vaultime rate limit top v1";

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

/// The requests each holder has in flight, at most `max` of one: of an
/// account, of a device, or under one holder for all of them, of the
/// requests without a checked credential.
pub struct InFlightCap<K> {
    held: Arc<Mutex<HashMap<K, usize>>>,
    max: usize,
}

impl<K: Copy + Eq + Hash> InFlightCap<K> {
    pub fn new(max: usize) -> Self {
        Self {
            held: Arc::default(),
            max,
        }
    }

    /// A place for one more request of `holder`, held until it drops, or
    /// none while the holder has as many in flight as it may.
    pub fn hold(&self, holder: K) -> Option<Place<K>> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let count = held.entry(holder).or_default();
        if *count >= self.max {
            return None;
        }
        *count += 1;
        Some(Place {
            held: Arc::clone(&self.held),
            holder,
        })
    }
}

impl<K: Copy + Eq + Hash> InFlightCap<K> {
    /// The places `holder` holds, for the tests.
    #[cfg(test)]
    pub fn held(&self, holder: K) -> usize {
        let held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.get(&holder).copied().unwrap_or_default()
    }
}

/// A request in flight, counted until it drops.
pub struct Place<K: Copy + Eq + Hash> {
    held: Arc<Mutex<HashMap<K, usize>>>,
    holder: K,
}

impl<K: Copy + Eq + Hash> Drop for Place<K> {
    fn drop(&mut self) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        if let hash_map::Entry::Occupied(mut count) = held.entry(self.holder) {
            *count.get_mut() -= 1;
            if *count.get() == 0 {
                count.remove();
            }
        }
    }
}

/// Holds the places a request takes among those in flight before any route
/// sees it, so they bound the claim of its id too (`replay`). A request
/// whose access token's signature and expiry check takes one of its
/// device's and one of its account's at once, or for a session of 0.7 one
/// of its account's. Any other has no checked credential and takes its
/// place once it begins its work, as its body arrived whole
/// (`requests::Work`), so one whose body is still on its way holds none. So
/// does a renewal, whatever token it sends along, as it rests on its
/// refresh token alone: one with the token of a device, also once that ran
/// out (`auth::device_of_replaced_token`), takes one of that device, any
/// other one, as of 0.7, one of the share of requests without a credential.
/// It takes its account's place only once its refresh token names a session
/// of the account that goes on (`auth::family_to_renew`), so the last token
/// of a device that is gone holds up no other device of its account. Each
/// holds its places until its answer went out whole. A device or an account
/// that holds as many as it may is told to wait with 429, a request that
/// finds the share taken with 503, each answer at the least rate from its
/// start (`requests::Work::refuse`). So goes the answer of a renewal that
/// took no place of an account too, as the tokens of one account's many
/// devices could else hold every connection with answers left unread. A
/// request with a token whose expiry checks also tells its connection who
/// sent it, so the cap of connections closes it last
/// (`connections::Connections`). The guessing limits keep counting by
/// address on their own.
pub async fn places(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let (parts, body) = request.into_parts();
    let work = parts.extensions.get::<Work>().cloned().unwrap_or_default();
    let refused = |refusal: AppError| {
        work.refuse();
        refusal.into_response()
    };
    let limits = &state.limits;
    let mut held: Vec<Box<dyn Any + Send>> = Vec::new();
    let holder = holder_of_token(&state.config, &parts);
    if let (Some((_, who)), Some(connected)) = (holder, parts.extensions.get::<Connected>()) {
        connected.signed_in(who);
    }
    let renewal = parts.method == Method::POST && RENEWAL_PATHS.contains(&parts.uri.path());
    if let Some((account, who)) = holder.filter(|_| !renewal) {
        if let SignedIn::Device(device) = who {
            let Some(place) = limits.requests_by_device.hold(device) else {
                return refused(AppError::device_busy());
            };
            held.push(Box::new(place));
        }
        let Some(place) = limits.requests_by_account.hold(account) else {
            return refused(AppError::account_busy());
        };
        held.push(Box::new(place));
    } else {
        let renewing = if renewal {
            // Until it takes a place of its account, see `Limits::hold_renewal`.
            work.refuse();
            device_of_replaced_token(&state.config, &parts)
        } else {
            None
        };
        let limits = Arc::clone(&state.limits);
        let taking: Taking = match renewing {
            Some(device) => Box::new(move || {
                let place = limits.requests_by_device.hold(device);
                place
                    .map(|place| Box::new(place) as Box<dyn Any + Send>)
                    .ok_or_else(|| AppError::device_busy().into_response())
            }),
            None => Box::new(move || {
                let place = limits.anonymous.hold(());
                place
                    .map(|place| Box::new(place) as Box<dyn Any + Send>)
                    .ok_or_else(|| AppError::anonymous_busy().into_response())
            }),
        };
        if work.tracked() {
            if let Err(refusal) = work.take_when_begun(taking) {
                work.refuse();
                return refusal;
            }
        } else {
            match taking() {
                Ok(place) => held.push(place),
                Err(refusal) => return refusal,
            }
        }
    }
    // Held until the answer went out, where the server tracks the request.
    if work.tracked() {
        for place in held.drain(..) {
            work.keep(place);
        }
    }
    let response = next.run(Request::from_parts(parts, body)).await;
    drop(held);
    response
}

/// The client a request counts against, see `client`. A reverse proxy that
/// the operator listed in `VAULTIME_TRUSTED_PROXIES` adds the address it
/// took the request from to `X-Forwarded-For`, see `forwarded_client`.
/// Anyone else could make that header up, so their own address counts, and
/// so does every address when the server answers over https itself, as then
/// no proxy sits in front.
pub fn client_key(config: &Config, peer: SocketAddr, headers: &HeaderMap) -> LimitKey {
    LimitKey::client(client_ladder(config, peer, headers))
}

/// The ladder of the client a request comes from, see `client_key`.
pub fn client_ladder(config: &Config, peer: SocketAddr, headers: &HeaderMap) -> Ladder {
    let listed = |address: IpAddr| {
        config
            .trusted_proxies
            .iter()
            .any(|proxy| proxy.contains(address))
    };
    let from_proxy = !config.own_certificate && listed(peer.ip());
    if !from_proxy && !config.own_certificate && headers.contains_key("x-forwarded-for") {
        unlisted_proxy();
    }
    let address = from_proxy
        .then(|| forwarded_client(headers, listed))
        .flatten()
        .unwrap_or(peer.ip());
    Ladder::of(address, config.own_certificate)
}

/// The client a chain of proxies passed a request on for. Each proxy adds
/// the address it took the request from to the end of `X-Forwarded-For`,
/// so the header is read from its end past the proxies `listed`, and the
/// first address that is none of them is the client's. Those before it
/// came from the client, which may make them up. Where every address is a
/// proxy's, or one before them reads as no address, the client is the last
/// proxy passed. None where the end names no address.
fn forwarded_client(headers: &HeaderMap, listed: impl Fn(IpAddr) -> bool) -> Option<IpAddr> {
    // From the last line, as a proxy may add a line of its own instead of
    // extending the one it got.
    let entries = headers
        .get_all("x-forwarded-for")
        .iter()
        .rev()
        .flat_map(|line| {
            let addresses: Vec<Option<IpAddr>> = match line.to_str() {
                Ok(text) => text
                    .rsplit(',')
                    .map(|entry| entry.trim().parse().ok())
                    .collect(),
                Err(_) => vec![None],
            };
            addresses
        });
    let mut proxy = None;
    for entry in entries {
        let Some(address) = entry else {
            break;
        };
        if !listed(address) {
            return Some(address);
        }
        proxy = Some(address);
    }
    proxy
}

/// The ladder of the client a request comes from, for a key of what the
/// request carries (`LimitKey::of`).
pub struct Client(pub Ladder);

impl FromRequestParts<AppState> for Client {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> AppResult<Self> {
        // Axum's own extractor, which also takes the address tests give.
        let ConnectInfo(peer) = ConnectInfo::<SocketAddr>::from_request_parts(parts, state)
            .await
            .map_err(|_| AppError::internal("a request came without its peer's address"))?;
        Ok(Self(client_ladder(&state.config, peer, &parts.headers)))
    }
}

/// What a client of `address` counts as in every limit of the server that
/// counts by address. An IPv4 address that an IPv6 socket shows
/// counts as itself. Behind a proxy an IPv6 address counts by its first
/// `FORWARDED_IPV6_PREFIX_BITS`, the block of a home. A server with its own
/// certificate sees the devices of its network at home, which share one
/// such block, so there each address counts alone.
pub fn client(address: IpAddr, own_certificate: bool) -> AddressRange {
    let address = address.to_canonical();
    let prefix = match address {
        IpAddr::V6(_) if !own_certificate => FORWARDED_IPV6_PREFIX_BITS,
        address => width(address),
    };
    AddressRange::first_bits(address, prefix)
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
             address, which also gets only so many connections. List the proxy there"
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
    /// The range of the first `prefix` bits of `address`.
    pub fn first_bits(address: IpAddr, prefix: u8) -> Self {
        let cleared = |width: u8| u32::from(width.saturating_sub(prefix));
        let network = match address {
            IpAddr::V4(address) => {
                let mask = u32::MAX.checked_shl(cleared(32)).unwrap_or(0);
                IpAddr::V4(Ipv4Addr::from_bits(address.to_bits() & mask))
            }
            IpAddr::V6(address) => {
                let mask = u128::MAX.checked_shl(cleared(128)).unwrap_or(0);
                IpAddr::V6(Ipv6Addr::from_bits(address.to_bits() & mask))
            }
        };
        Self { network, prefix }
    }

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

    /// The key of a client at `address` behind a proxy.
    fn from(address: &str) -> LimitKey {
        LimitKey::client(Ladder::of(address.parse().unwrap(), false))
    }

    #[tokio::test]
    async fn dropped_check_keeps_its_place() {
        // Its request went while the check runs, as when its connection closed.
        let limits = Limits::new();
        let (began, beginning) = std::sync::mpsc::channel();
        let (finish, finishing) = std::sync::mpsc::channel::<()>();
        let mut checking = Box::pin(limits.old_password_check(move || {
            began.send(()).unwrap();
            finishing.recv().ok();
            Ok(())
        }));
        let running = tokio::task::spawn_blocking(move || beginning.recv());
        tokio::select! {
            _ = &mut checking => panic!("the check ended before it was let go"),
            began = running => began.unwrap().unwrap(),
        }
        drop(checking);
        let free = || limits.old_password_checks.available_permits();
        assert_eq!(free(), MAX_CONCURRENT_OLD_PASSWORD_CHECKS - 1);
        finish.send(()).unwrap();
        for _ in 0..500 {
            if free() == MAX_CONCURRENT_OLD_PASSWORD_CHECKS {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the check never gave its place back");
    }

    /// Fills `tier` of `limiter` with `count` keys of no client.
    fn fill(limiter: &RateLimiter, tier: usize, count: usize, now: Instant) {
        let mut counts = limiter.counts();
        for n in 0..count {
            let mut key = [0_u8; 32];
            key[..8].copy_from_slice(&n.to_le_bytes());
            key[8] = u8::try_from(tier).unwrap();
            let entry = Entry {
                since: now,
                count: 1,
                tier: key[8],
            };
            counts.entries.insert(key, entry);
            counts.kept[tier] += 1;
        }
    }

    /// Fills every room of `limiter` but the top's.
    fn fill_all(limiter: &RateLimiter, now: Instant) {
        fill(limiter, OWN_TIER, RATE_LIMIT_OWN_KEYS, now);
        for tier in 1..TIERS {
            fill(limiter, tier, RATE_LIMIT_KEYS_PER_RUNG, now);
        }
    }

    /// The key of a client at `address` of a server with its own
    /// certificate.
    fn direct(address: &str) -> LimitKey {
        LimitKey::client(Ladder::of(address.parse().unwrap(), true))
    }

    #[test]
    fn limits_each_key_per_window() {
        let limiter = RateLimiter::new(Duration::from_secs(60), 2);
        let start = Instant::now();
        let client = Ladder::of("10.0.0.1".parse().unwrap(), false);
        let (a, b) = (LimitKey::of("a", &client), LimitKey::of("b", &client));
        assert_eq!(limiter.count(&a, start), 1);
        assert_eq!(limiter.count(&a, start), 2);
        assert_eq!(limiter.count(&a, start), 3);
        assert_eq!(limiter.count(&b, start), 1);
        assert_eq!(limiter.count(&a, start + Duration::from_secs(61)), 1);
    }

    #[test]
    fn address_name_tries_capped_daily() {
        // Other addresses and names still get theirs, and the count ends after a day.
        let limits = Limits::new();
        let start = Instant::now();
        let window = Duration::from_secs(RATE_WINDOW_SECS);
        let quick = LOGIN_FAILURES_PER_WINDOW_PER_NAME_AND_CLIENT;
        let windows = LOGIN_FAILURES_PER_DAY_PER_NAME_AND_CLIENT.div_ceil(quick) + 2;
        let anna = from("10.0.0.1").at_name("anna");
        let mut taken = 0;
        for round in 0..windows {
            for _ in 0..quick {
                if limits.try_sign_in_at(&anna, start + window * round).is_ok() {
                    taken += 1;
                }
            }
        }
        assert_eq!(taken, LOGIN_FAILURES_PER_DAY_PER_NAME_AND_CLIENT);
        assert!(
            limits
                .try_sign_in_at(&from("10.0.0.2").at_name("anna"), start)
                .is_ok()
        );
        assert!(
            limits
                .try_sign_in_at(&from("10.0.0.1").at_name("ben"), start)
                .is_ok()
        );
        let day = Duration::from_secs(SIGN_IN_FAILURES_FORGOTTEN_SECS.unsigned_abs());
        assert!(limits.try_sign_in_at(&anna, start + day).is_ok());
    }

    #[test]
    fn used_up_day_says_hours_left() {
        // The quick stop alone asks for a few minutes.
        let limits = Limits::new();
        let start = Instant::now();
        let anna = from("10.0.0.1").at_name("anna");
        let refusal = |at: Instant| match limits.try_sign_in_at(&anna, at) {
            Err(AppError::TooManyRequests(message)) => message,
            other => panic!("{other:?}"),
        };
        for _ in 0..LOGIN_FAILURES_PER_WINDOW_PER_NAME_AND_CLIENT {
            assert!(limits.try_sign_in_at(&anna, start).is_ok());
        }
        assert!(refusal(start).ends_with("in a few minutes."));
        for _ in LOGIN_FAILURES_PER_WINDOW_PER_NAME_AND_CLIENT
            ..LOGIN_FAILURES_PER_DAY_PER_NAME_AND_CLIENT
        {
            refusal(start);
        }
        // Three and a half hours before the day is over, rounded up.
        let later = start + Duration::from_secs(41 * SECS_PER_HOUR.unsigned_abs() / 2);
        assert!(refusal(later).ends_with("Try again in 4 hours."));
    }

    #[test]
    fn right_password_gives_tries_back() {
        let limits = Limits::new();
        let client = from("10.0.0.1");
        for _ in 0..LOGIN_FAILURES_PER_WINDOW_PER_NAME_AND_CLIENT {
            assert!(limits.try_sign_in("anna", &client).is_ok());
        }
        assert!(limits.try_sign_in("anna", &client).is_err());
        limits.signed_in("anna", &client, Proved::Password);
        assert!(limits.try_sign_in("anna", &client).is_ok());
    }

    #[test]
    fn recovery_key_tries_count_apart() {
        // A sign in that succeeds gives the tries of both back.
        let limits = Limits::new();
        let client = from("10.0.0.1");
        for _ in 0..LOGIN_FAILURES_PER_WINDOW_PER_NAME_AND_CLIENT {
            assert!(limits.try_sign_in("anna", &client).is_ok());
            assert!(limits.try_recovery("anna", &client));
        }
        assert!(limits.try_sign_in("anna", &client).is_err());
        assert!(!limits.try_recovery("anna", &client));
        limits.signed_in("anna", &client, Proved::RecoveryKey);
        assert!(limits.try_sign_in("anna", &client).is_ok());
        assert!(limits.try_recovery("anna", &client));
    }

    #[test]
    fn full_day_spares_recovery_key() {
        // A name whose daily tries ran out may still try its recovery key.
        let limits = Limits::new();
        let client = from("10.0.0.1");
        let day = &limits.daily_sign_ins_by_name_and_client;
        for _ in 0..=day.max {
            day.count(&client.at_name("anna"), Instant::now());
        }
        assert!(limits.try_sign_in("anna", &client).is_err());
        assert!(limits.try_recovery("anna", &client));
    }

    #[test]
    fn full_limiters_never_lock_out() {
        // Sign ins and recovery go on from another network than the flood.
        let limits = Limits::new();
        let now = Instant::now();
        for limiter in [
            &limits.sign_ins_by_name_and_client,
            &limits.daily_sign_ins_by_name_and_client,
            &limits.recoveries_by_name_and_client,
        ] {
            fill_all(limiter, now);
        }
        // A flood from another network uses up its own place.
        while limits.try_sign_in("anna", &from("10.9.0.1")).is_ok() {}
        assert!(limits.try_sign_in("anna", &from("10.0.0.1")).is_ok());
        assert!(limits.try_recovery("anna", &from("10.0.0.1")));
    }

    #[test]
    fn right_password_frees_shared_try() {
        // Two addresses of one /24 share a count, also with every rung full.
        let limiter = RateLimiter::new(Duration::from_secs(60), 2);
        let now = Instant::now();
        fill(&limiter, OWN_TIER, RATE_LIMIT_OWN_KEYS, now);
        let anna = from("203.0.113.7").at_name("anna");
        let bert = from("203.0.113.8").at_name("bert");
        assert_eq!(limiter.count(&anna, now), 1);
        assert_eq!(limiter.count(&bert, now), 2, "one /24 counts both");
        limiter.forget(&bert, true);
        assert_eq!(limiter.count(&anna, now), 2);
        // With no room on any rung, the top's place takes it back.
        fill(
            &limiter,
            tier(from("10.0.0.1").ladder.between[0]),
            RATE_LIMIT_KEYS_PER_RUNG,
            now,
        );
        let carl = from("198.51.100.7").at_name("carl");
        assert_eq!(limiter.count(&carl, now), 1);
        limiter.forget(&carl, true);
        assert_eq!(limiter.count(&carl, now), 1);
    }

    /// Limits whose limiters of names have no room for a key of its own.
    fn full_of_names() -> Limits {
        let limits = Limits::new();
        let now = Instant::now();
        for limiter in [
            &limits.sign_ins_by_name_and_client,
            &limits.daily_sign_ins_by_name_and_client,
            &limits.recoveries_by_name_and_client,
        ] {
            fill(limiter, OWN_TIER, RATE_LIMIT_OWN_KEYS, now);
        }
        limits
    }

    #[test]
    fn right_try_gives_own_back() {
        // One network's tries at anna count with the network.
        let client = from("203.0.113.7");
        let max = LOGIN_FAILURES_PER_WINDOW_PER_NAME_AND_CLIENT;
        let limits = full_of_names();
        for _ in 0..max {
            assert!(limits.try_sign_in("anna", &client).is_ok());
        }
        // A right recovery key of its own account gives none of them back.
        assert!(limits.try_recovery("mallory", &client));
        limits.signed_in("mallory", &client, Proved::RecoveryKey);
        assert!(limits.try_sign_in("anna", &client).is_err());

        // Nor does a right password give back tries of recovery keys.
        let limits = full_of_names();
        for _ in 0..max {
            assert!(limits.try_recovery("anna", &client));
        }
        assert!(limits.try_sign_in("mallory", &client).is_ok());
        limits.signed_in("mallory", &client, Proved::Password);
        assert!(!limits.try_recovery("anna", &client));
    }

    #[test]
    fn full_limiter_counts_rotating_addresses() {
        let limiter = RateLimiter::new(Duration::from_secs(60), 2);
        let now = Instant::now();
        // Counted alone while there was room.
        let known = direct("2001:db8:1:2ab::1");
        limiter.count(&known, now);
        fill(&limiter, OWN_TIER, RATE_LIMIT_OWN_KEYS - 1, now);
        // A device takes a new address of its network for each try.
        let taken = (2..12)
            .filter(|n| limiter.count(&direct(&format!("2001:db8:1:2ab::{n:x}")), now) <= 2)
            .count();
        assert_eq!(taken, 2);
        assert_eq!(limiter.count(&known, now), 2, "still alone");
        assert_eq!(limiter.count(&direct("2001:db8:9::1"), now), 1);
    }

    #[test]
    fn block_flood_spares_others() {
        let limiter = RateLimiter::new(Duration::from_secs(60), 2);
        let now = Instant::now();
        fill(&limiter, OWN_TIER, RATE_LIMIT_OWN_KEYS, now);
        fill(
            &limiter,
            tier(direct("::").ladder.between[0]),
            RATE_LIMIT_KEYS_PER_RUNG,
            now,
        );
        // A tunnel's /48 takes a new /64 for each try and counts under it.
        let flood: Vec<u32> = (0..100)
            .map(|n| limiter.count(&direct(&format!("2001:db8:1:{n:x}::1")), now))
            .collect();
        assert_eq!(flood.last(), Some(&100));
        assert_eq!(
            limiter.count(&direct("2001:db8:2::1"), now),
            1,
            "another /48"
        );
        assert_eq!(limiter.count(&direct("2001:db9::1"), now), 1, "another /32");
        assert_eq!(limiter.count(&from("10.0.0.1"), now), 1, "IPv4");
    }

    #[test]
    fn each_top_network_has_place() {
        let limiter = RateLimiter::new(Duration::from_secs(60), 2);
        let now = Instant::now();
        fill_all(&limiter, now);
        for _ in 0..5 {
            limiter.count(&direct("2001:db8::1"), now);
        }
        assert_eq!(limiter.count(&direct("2001:db8::2"), now), 6, "one /16");
        assert_eq!(limiter.count(&direct("2002::1"), now), 1);
        assert_eq!(limiter.count(&from("32.1.0.1"), now), 1, "IPv4 apart");
        // A new window starts the count again.
        let later = now + Duration::from_secs(60);
        assert_eq!(limiter.count(&direct("2001:db8::2"), later), 1);
        // Every place of either family is a network's own.
        let top = limiter.counts().top.take().unwrap();
        let mut places = std::collections::HashSet::new();
        for (family, width) in [(0_u32, 32), (1, 128)] {
            for first in 0..u32::try_from(TOP_NETWORKS).unwrap() {
                let network = if family == 0 {
                    IpAddr::V4(Ipv4Addr::from_bits(first << (width - 16)))
                } else {
                    IpAddr::V6(Ipv6Addr::from_bits(u128::from(first) << (width - 16)))
                };
                places.insert(top.place(AddressRange::first_bits(network, 16)));
            }
        }
        assert_eq!(places.len(), 2 * TOP_NETWORKS);
    }

    #[test]
    fn ladders_by_family_and_proxy() {
        let rungs = |address: &str, own_certificate| {
            let ladder = Ladder::of(address.parse().unwrap(), own_certificate);
            // Every rung, the top first and the client's own last.
            std::iter::once(ladder.top())
                .chain(ladder.between.iter().rev().copied())
                .chain(std::iter::once(ladder.own))
                .map(|network| network.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            rungs("2001:db8:1:2ab::5", true),
            [
                "2001::/16",
                "2001:db8::/32",
                "2001:db8:1::/48",
                "2001:db8:1:2ab::/64",
                "2001:db8:1:2ab::5"
            ]
        );
        assert_eq!(
            rungs("2001:db8:1:2ab::5", false),
            [
                "2001::/16",
                "2001:db8::/32",
                "2001:db8:1::/48",
                "2001:db8:1:200::/56"
            ]
        );
        for own_certificate in [true, false] {
            assert_eq!(
                rungs("::ffff:198.51.100.7", own_certificate),
                ["198.51.0.0/16", "198.51.100.0/24", "198.51.100.7"]
            );
        }
    }

    #[test]
    fn keys_kept_keyed() {
        let (one, other) = (RateLimiter::new(Duration::from_secs(60), 2), Limits::new());
        one.count(&from("10.0.0.1"), Instant::now());
        let kept = *one.counts().entries.keys().next().unwrap();
        let plain: [u8; 32] = sha2::Sha256::digest(b"10.0.0.1").into();
        assert_ne!(kept, plain);
        assert_ne!(kept, other.auth_by_client.digest(OWN_KEY, "10.0.0.1"));
        // Each limiter places the networks of the top its own way.
        let tops = [Top::new(&one.key), Top::new(&other.auth_by_client.key)];
        let placed = |top: &Top| {
            (0_u8..16)
                .map(|n| top.place(AddressRange::first_bits(IpAddr::from([n, 0, 0, 0]), 16)))
                .collect::<Vec<_>>()
        };
        assert_ne!(placed(&tops[0]), placed(&tops[1]));
        let plain: Vec<_> = (0..16).map(|n| n << 8).collect();
        assert_ne!(placed(&tops[0]), plain);
    }

    #[test]
    fn pruning_forgets_expired_counts() {
        let limiter = RateLimiter::new(Duration::from_secs(60), 2);
        let start = Instant::now();
        limiter.count(&from("10.0.0.2"), start);
        limiter.count(&from("10.0.0.1"), start + Duration::from_secs(30));
        limiter.prune(start + Duration::from_secs(61));
        let counts = limiter.counts();
        assert_eq!(counts.entries.len(), 1);
        assert_eq!(counts.kept[OWN_TIER], 1);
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
            .own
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
    fn chained_proxies_walked_past() {
        // A proxy elsewhere, such as a CDN, in front of Caddy.
        let config = Config {
            trusted_proxies: vec![range("172.18.0.5"), range("198.51.100.0/24")],
            ..Config::for_tests()
        };
        let key = |lines: &[&'static str]| {
            let mut headers = HeaderMap::new();
            for line in lines {
                headers.append("x-forwarded-for", HeaderValue::from_static(line));
            }
            let peer = SocketAddr::new("172.18.0.5".parse().unwrap(), 4000);
            client_key(&config, peer, &headers).own
        };
        assert_eq!(key(&["6.6.6.6, 203.0.113.9, 198.51.100.20"]), "203.0.113.9");
        assert_eq!(
            key(&["6.6.6.6, 203.0.113.9", "198.51.100.20"]),
            "203.0.113.9"
        );
        assert_eq!(key(&["198.51.100.30, 198.51.100.20"]), "198.51.100.30");
        assert_eq!(key(&["unknown, 198.51.100.20"]), "198.51.100.20");
        assert_eq!(key(&["203.0.113.9, unknown"]), "172.18.0.5");
    }

    #[test]
    fn own_certificate_ignores_forwarded_address() {
        // The request comes from a listed proxy.
        let config = Config {
            own_certificate: true,
            trusted_proxies: vec![range("192.168.1.0/24")],
            ..Config::for_tests()
        };
        let home: SocketAddr = "192.168.1.20:4000".parse().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", HeaderValue::from_static("203.0.113.9"));
        assert_eq!(client_key(&config, home, &headers).own, "192.168.1.20");
    }

    #[test]
    fn own_certificate_counts_each_address() {
        let config = Config {
            own_certificate: true,
            ..Config::for_tests()
        };
        let key = |peer: &str| {
            let peer = SocketAddr::new(peer.parse().unwrap(), 4000);
            client_key(&config, peer, &HeaderMap::new()).own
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

    #[test]
    fn accounts_hold_few_requests() {
        let requests = InFlightCap::new(MAX_REQUESTS_PER_ACCOUNT);
        let (anna, ben) = (Uuid::new_v4(), Uuid::new_v4());
        let held: Vec<_> = (0..MAX_REQUESTS_PER_ACCOUNT)
            .map(|_| requests.hold(anna).unwrap())
            .collect();
        assert!(requests.hold(anna).is_none());
        assert!(requests.hold(ben).is_some());
        drop(held);
        assert!(requests.hold(anna).is_some());
        assert!(
            requests.held.lock().unwrap().is_empty(),
            "nothing stays behind"
        );
    }

    #[tokio::test]
    async fn account_uploads_take_turns() {
        // Uploads of other accounts go on, and pruning keeps a held lock.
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
