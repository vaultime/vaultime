// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The sign-in of this device: its tokens and the account key, kept in the
//! system's credential store as one record, see `record`, never in the
//! page. A request whose token the server refuses renews the sign-in once
//! and goes again, and a renewal the server refuses signs this device out.
//! Work in the background renews only while the store can keep the new
//! tokens without asking.
//!
//! Sign-outs a server has not heard of wait in `SIGN_OUT_SLOTS` slots of
//! the credential store, each a whole entry with its server, path, refresh
//! token, end and trusted certificate or authority, kept as bytes, as
//! Windows keeps text as UTF-16 in twice the room. A new one takes the
//! first free slot, telling deletes only its own, and the places 0.8 filled
//! read as slots, also as the UTF-16 Windows kept them in.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use chrono::{DateTime, TimeDelta, Utc};
use reqwest::blocking::{RequestBuilder, Response};
use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::anchor::Anchor;
use super::client::{
    Answer, Change, Once, Refusal, RequestId, SERVER_OUTDATED, Server, answer_wait, json_body,
    read, read_answer, read_answer_within, replayed,
};
use super::keys::AccountKey;
use super::record::{self, Pending, Record, Trust, Writing};
use crate::backup::remote::checked_base_url;
use crate::constants::{
    SIGN_OUT_END_MAX_DAYS, SIGN_OUT_RETRY_DAYS, SIGN_OUT_SLOTS, TOKEN_RENEWAL_MARGIN_SECS,
};
use crate::error::{Result, VaultimeError};
use crate::secure_storage::{self, SecretText};

/// Shown when this device is not signed in.
pub const NOT_SIGNED_IN: &str = "sign in to use cloud backup.";

/// Shown for a step while one before is not finished.
pub const STEP_PENDING: &str =
    "a step before is not finished yet. Pick Finish on the Cloud page first.";

/// Shown for a new sign-in while every slot for sign-outs is taken.
const OUTBOX_FULL: &str = concat!(
    "Vaultime still has to tell servers of earlier sign-outs and keeps no more of them. ",
    "Let this ",
    device!(),
    " reach those servers first, then sign in."
);

/// Shown when a sign-out or another sign-in took the place of a step
/// before its answer was written.
pub const STEP_LEFT: &str =
    "the sign-in changed while this step ran, so it was left. Check the Cloud page.";

/// Renewals one at a time, so two requests never spend the same refresh
/// token, which the server takes for a stolen copy.
static RENEWAL: Mutex<()> = Mutex::new(());

/// Set once a renewal brought tokens that look run out by this device's
/// clock, which then runs ahead of the server's. Every token would look run
/// out at once, so from then on only the server's refusal renews one.
#[cfg(not(test))]
fn clock_ahead() -> &'static AtomicBool {
    static CLOCK_AHEAD: AtomicBool = AtomicBool::new(false);
    &CLOCK_AHEAD
}

/// The same for each test thread, as each keeps a credential store of its own.
#[cfg(test)]
fn clock_ahead() -> &'static AtomicBool {
    thread_local! {
        static CLOCK_AHEAD: &'static AtomicBool = Box::leak(Box::default());
    }
    CLOCK_AHEAD.with(|flag| *flag)
}

/// Whether the access token of `stored` runs out soon by this device's clock.
fn runs_out_soon(stored: &Stored) -> bool {
    stored.expires_at <= Utc::now() + TimeDelta::seconds(TOKEN_RENEWAL_MARGIN_SECS)
}

/// A sign-in as requests use it, as its record keeps it and as 0.8 kept it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stored {
    pub server: String,
    pub account_id: String,
    pub username: String,
    /// The server's row of this device, which every token is bound to.
    pub device_id: String,
    pub access_token: SecretText,
    pub refresh_token: SecretText,
    pub expires_at: DateTime<Utc>,
    pub refresh_expires_at: DateTime<Utc>,
}

impl Stored {
    /// Whether `other` is this sign-in, whatever a renewal swapped of its
    /// tokens: of the same account and device on the same server.
    fn same_sign_in(&self, other: &Self) -> bool {
        self.server == other.server
            && self.account_id == other.account_id
            && self.device_id == other.device_id
    }
}

/// Tokens of a session, as the server hands them out.
#[derive(Debug, Deserialize)]
pub struct Tokens {
    pub access_token: SecretText,
    pub refresh_token: SecretText,
    pub expires_at: DateTime<Utc>,
    pub refresh_expires_at: DateTime<Utc>,
}

#[derive(Deserialize)]
struct Challenge {
    challenge: String,
    /// The request ids the server replays, which a server of 0.8 leaves
    /// out.
    #[serde(default)]
    replay: u32,
}

/// Keeps a new sign-in with its key, trusting `trust` on its server, in
/// one write, unless this device keeps a sign-in that reads, as a claim or
/// another sign-in may have kept one meanwhile, which a new one never takes
/// the place of. One that no longer reads goes, as nothing could end it.
/// Says whether it wrote, as a claim beside this one may have kept the very
/// sign-in, which the server handed to both, and a renewal may have
/// swapped its tokens since.
pub fn keep(stored: &Stored, key: &AccountKey, trust: Trust) -> Result<bool> {
    let writing = record::writing();
    if record::reads(&writing)? {
        let same = record::read(&writing)
            .ok()
            .flatten()
            .is_some_and(|kept| kept.stored().is_some_and(|kept| kept.same_sign_in(stored)));
        if same {
            return Ok(false);
        }
        return Err(VaultimeError::Invalid(
            concat!(
                "This ",
                device!(),
                " is signed in already. Sign out first to sign in again."
            )
            .into(),
        ));
    }
    record::write(&writing, &Record::signed_in(stored, key, trust))?;
    crate::backup::folder::forget_shared();
    Ok(true)
}

/// Keeps `stored` in place of any sign-in kept before, as a test sets up a
/// sign-out and a new sign-in in one step.
#[cfg(test)]
pub fn keep_over(stored: &Stored, key: &AccountKey) -> Result<()> {
    record::clear(&record::writing())?;
    keep(stored, key, Trust::None).map(drop)
}

/// Puts `stored` in the record as another step would, leaving what this
/// run holds of the sign-in before alone, as a test of a sign-in that lands
/// meanwhile.
#[cfg(test)]
pub fn put(stored: &Stored, key: &AccountKey) -> Result<()> {
    record::write(
        &record::writing(),
        &Record::signed_in(stored, key, Trust::None),
    )
}

/// The sign-in as kept, None while signed out or while a step that opens
/// it is not finished.
pub fn kept() -> Result<Option<Stored>> {
    Ok(kept_record()?.and_then(|kept| kept.stored()))
}

/// The sign-in record as kept.
pub fn kept_record() -> Result<Option<Record>> {
    record::read(&record::writing())
}

/// Fails while this device keeps a sign-in or a step that reads, which a
/// new sign-in never takes the place of.
pub fn may_begin() -> Result<()> {
    may_begin_with(&record::writing())
}

fn may_begin_with(writing: &Writing) -> Result<()> {
    if !record::reads(writing)? {
        return outbox_has_room();
    }
    let pending = record::read(writing)
        .ok()
        .flatten()
        .is_some_and(|kept| kept.pending_step().is_some());
    Err(VaultimeError::Invalid(if pending {
        STEP_PENDING.into()
    } else {
        concat!(
            "This ",
            device!(),
            " is signed in already. Sign out first to sign in again."
        )
        .into()
    }))
}

/// Writes `record`, a step that opens a sign-in, before it goes, as
/// `may_begin` allows.
pub fn begin(record: &Record) -> Result<()> {
    let writing = record::writing();
    may_begin_with(&writing)?;
    record::write(&writing, record)
}

/// Names `change` in the record of the sign-in to `account_id` before it
/// goes, unless the record names one already, as one goes at a time.
pub fn begin_change(account_id: &str, change: &Pending) -> Result<()> {
    let writing = record::writing();
    let kept = record::read(&writing)?
        .filter(|kept| {
            kept.stored()
                .is_some_and(|kept| kept.account_id == account_id)
        })
        .ok_or_else(|| VaultimeError::SignedOut(NOT_SIGNED_IN.into()))?;
    if kept.change().is_some() {
        return Err(VaultimeError::Invalid(STEP_PENDING.into()));
    }
    record::write(&writing, &kept.with_change(Some(change.clone())))
}

/// Puts what `make` makes of the record in its place once the request of
/// `id` that it names was answered, or deletes it where `make` gives none.
/// Says whether the record still named it, as a sign-out or another step
/// may have taken its place.
pub fn complete(id: &RequestId, make: impl FnOnce(&Record) -> Option<Record>) -> Result<bool> {
    let writing = record::writing();
    let Some(kept) = record::read(&writing)? else {
        return Ok(false);
    };
    let names = kept
        .pending_step()
        .or(kept.change())
        .is_some_and(|pending| &pending.request_id == id);
    if !names {
        return Ok(false);
    }
    match make(&kept) {
        Some(next) => record::write(&writing, &next)?,
        None => record::clear(&writing)?,
    }
    Ok(true)
}

/// Trusts the certificate of `fingerprint` for the sign-in, when it is to
/// the server at `address`, a checked base address, as the player trusted
/// it there.
pub fn retrust(address: &str, fingerprint: &str) -> Result<()> {
    let writing = record::writing();
    let Some(mut kept) = record::read(&writing)? else {
        return Ok(());
    };
    if checked_base_url(&kept.server).ok().as_deref() != Some(address) {
        return Ok(());
    }
    kept.trust = Trust::Leaf(fingerprint.to_owned());
    record::write(&writing, &kept)
}

/// Reads the sign-in, the sign-outs kept for later and the certificates
/// trusted for their servers as the player asked, which may have the store
/// ask to unlock it, so work in the background finds them for the rest of
/// the run. Moves the sign-in of 0.8 into the record, which a Mac does only
/// here. Says whether this device is signed in.
pub fn unlock() -> Result<bool> {
    let mut read = Vec::new();
    let signed_in = {
        let writing = record::writing();
        let signed_in = record::read(&writing)?.is_some_and(|kept| kept.stored().is_some());
        // What 0.8 kept goes once it moved, also when a crash left it.
        if let Err(error) = record::forget_old() {
            log::warn!("could not forget the sign-in of 0.8: {error}");
        }
        signed_in
    };
    // Told in the background, which reads them only quietly, also after
    // this device signed out. A store that does not read them leaves them
    // to a later unlock and never keeps the sign-in locked.
    let pending = held_sign_outs().unwrap_or_else(|error| {
        log::warn!("could not read the sign-outs to tell the servers: {error}");
        Vec::new()
    });
    // Sign-outs whose certificate a code pinned, or whose authority a phone
    // kept, need no read of the address's.
    for pending in pending
        .into_iter()
        .filter(|pending| pending.pin.is_none() && pending.anchor.is_none())
    {
        let Ok(address) = checked_base_url(&pending.server) else {
            continue;
        };
        if read.contains(&address) {
            continue;
        }
        if let Err(error) = secure_storage::load_server_certificate(&address) {
            log::warn!("could not read the certificate of a server to tell of a sign-out: {error}");
        }
        read.push(address);
    }
    Ok(signed_in)
}

/// Forgets the sign-in and the account key on this device. Returns the
/// sign-in it forgot, for the server to end.
pub fn forget() -> Result<Option<Stored>> {
    let (kept, forgotten) = forget_kept(&record::writing());
    forgotten.map(|()| kept.map(|(kept, _)| kept))
}

/// Forgets the sign-in as `forget` does and tells its server that it ended,
/// also when a delete failed, as its token may be gone from this device.
/// The sign-out goes into a slot first, so the token is never lost, and
/// where the store takes no slot, the server is told at once before the
/// sign-in goes. A store that does not give the sign-in fails it, and the
/// sign-in stays for another try.
pub fn forget_and_end() -> Result<()> {
    let kept =
        record::to_end(&record::writing())?.and_then(|kept| Some((kept.stored()?, kept.trust)));
    let Some((ended, trust)) = kept else {
        return forget_kept(&record::writing()).1;
    };
    // Through the certificate or the authority the record trusted, which
    // this device may keep nowhere else, as what a phone's code named.
    let pending = PendingSignOut::new(
        &ended.server,
        "/v2/auth/logout",
        &ended.refresh_token,
        ended.refresh_expires_at,
        &trust,
    );
    let slot = {
        let _outbox = sign_outs();
        keep_in_slot(&pending)
    };
    let slot = match slot {
        Ok(slot) => Some(slot),
        Err(error) => {
            log::warn!("the sign-out found no slot, so the server hears of it now: {error}");
            if !told(&pending) {
                // Only this run holds it then.
                keep_for_later(pending.clone());
            }
            None
        }
    };
    let writing = record::writing();
    // A renewal meanwhile swapped only the tokens, which the sign-out ends
    // with the rest on the server. A sign-in of another account, device or
    // server kept meanwhile is not this one, and one the store does not
    // give now stays as well, while its server hears of the sign-out.
    let forgotten = record::read(&writing).and_then(|now| {
        let same = now
            .and_then(|kept| kept.stored())
            .is_some_and(|now| now.same_sign_in(&ended));
        if same {
            forget_kept(&writing).1
        } else {
            Ok(())
        }
    });
    drop(writing);
    if let Some(slot) = slot
        && told(&pending)
    {
        free_slot(slot, &pending);
    }
    forgotten
}

/// The same: the sign-in it read with the certificate it trusted, and
/// whether the deletes went through.
fn forget_kept(writing: &Writing) -> (Option<(Stored, Trust)>, Result<()>) {
    let kept = record::read(writing)
        .ok()
        .flatten()
        .and_then(|kept| Some((kept.stored()?, kept.trust)));
    let forgotten = record::clear(writing);
    if forgotten.is_ok() {
        crate::backup::folder::forget_shared();
    }
    (kept, forgotten)
}

/// This device's sign-in, ready for requests.
pub struct Online {
    pub server: Server,
    pub account_id: String,
    pub device_id: String,
    pub key: AccountKey,
    /// The tokens, which a renewal swaps.
    stored: Mutex<Stored>,
}

impl Online {
    /// The sign-in, renewed first when its token is about to run out. It
    /// fails while the record names a change of the account that is not
    /// finished, as what the server holds of the account may have changed
    /// with it, and Finish, which takes it up, uses `open_as_kept`. So no
    /// renewal meanwhile can end a sign-in that holds a recovery key to
    /// show, and no other request takes the change's answer's place.
    pub fn open() -> Result<Self> {
        end_pending_sign_outs();
        let kept = kept_record()?;
        if kept.as_ref().is_some_and(|kept| kept.change().is_some()) {
            return Err(VaultimeError::Invalid(STEP_PENDING.into()));
        }
        let online = Self::of(kept)?;
        if !clock_ahead().load(Ordering::Relaxed) && runs_out_soon(&online.tokens()) {
            online.renew()?;
        }
        Ok(online)
    }

    /// The sign-in with the tokens as kept, renewed only once the server
    /// refuses them.
    pub fn open_as_kept() -> Result<Self> {
        Self::of(kept_record()?)
    }

    /// The sign-in `kept` names, read once for every check of its opening.
    fn of(kept: Option<Record>) -> Result<Self> {
        let Some((kept, stored)) = kept.and_then(|kept| {
            let stored = kept.stored()?;
            Some((kept, stored))
        }) else {
            return Err(VaultimeError::SignedOut(NOT_SIGNED_IN.into()));
        };
        let key = kept.key()?;
        let online = Self {
            server: Server::trusting(&stored.server, &kept.trust)?,
            account_id: stored.account_id.clone(),
            device_id: stored.device_id.clone(),
            key,
            stored: Mutex::new(stored),
        };
        Ok(online)
    }

    /// Sends what `build` makes with the current token, renewing the
    /// sign-in once when the server refuses the token.
    pub fn send<T: DeserializeOwned>(
        &self,
        build: impl Fn(&Server, &str) -> RequestBuilder,
    ) -> Result<Answer<T>> {
        self.send_over(&self.server, build)
    }

    /// `send` through `server`, a client of the same address, like one on
    /// connections of its own.
    pub fn send_over<T: DeserializeOwned>(
        &self,
        server: &Server,
        build: impl Fn(&Server, &str) -> RequestBuilder,
    ) -> Result<Answer<T>> {
        read_answer(self.exchange_over(server, |server, token| Ok(build(server, token)))?)
    }

    /// The same for an answer read as it comes, like a download, or a
    /// request `build` may fail to make, like the upload of a file.
    pub fn exchange(
        &self,
        build: impl Fn(&Server, &str) -> Result<RequestBuilder>,
    ) -> Result<Answer<Response>> {
        self.exchange_over(&self.server, build)
    }

    /// A change `build` makes carries one id on every send, also the one
    /// after a renewal, and goes again as `Server::deliver` says.
    fn exchange_over(
        &self,
        server: &Server,
        build: impl Fn(&Server, &str) -> Result<RequestBuilder>,
    ) -> Result<Answer<Response>> {
        let id = RequestId::new()?;
        let send = || {
            server
                .deliver(&id, || build(server, &self.token()))?
                .into_answer()
        };
        match send()? {
            Err(refusal) if refusal.status == StatusCode::UNAUTHORIZED => {
                self.renew()?;
                send()
            }
            answer => Ok(answer),
        }
    }

    /// A JSON request, failing on a refusal.
    pub fn call<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<&impl Serialize>,
    ) -> Result<T> {
        self.send(|server, token| {
            let request = server.request(method.clone(), path, Some(token));
            match body {
                Some(body) => json_body(request, body),
                None => request,
            }
        })?
        .map_err(Refusal::into_error)
    }

    /// The list at `path`, whose answer holds at most `largest` bytes,
    /// waited for as long as that takes, failing on a refusal.
    pub fn list<T: DeserializeOwned>(&self, path: &str, largest: usize) -> Result<T> {
        let answer = self.exchange(|server, token| {
            Ok(server
                .request(Method::GET, path, Some(token))
                .timeout(answer_wait(0, largest)))
        })?;
        read_answer_within(answer, largest)?.map_err(Refusal::into_error)
    }

    /// A change to the account, signed by the account key over a challenge
    /// the server hands out for it.
    pub fn change<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<&impl Serialize>,
    ) -> Result<Answer<T>> {
        self.change_once(&Change::new(method, path, body)?)?
            .into_answer()
    }

    /// The same for a change made once for the step of the player that
    /// sends it, telling apart an answer that got lost. Every send of it,
    /// also after a renewal and when a step sends it again, carries its id
    /// and its body, signed over a challenge fetched for that send, see
    /// `Server::send_signed`.
    pub fn change_once<T: DeserializeOwned>(&self, change: &Change) -> Result<Once<T>> {
        self.signed_once(change, false)
    }

    /// `change_once` for a change of the account the record names, which
    /// goes only to a server that replays, as its answer must never get
    /// lost. A server rolled back since an earlier step of this run says so
    /// in the challenge, and the change waits until it is updated.
    pub fn account_change<T: DeserializeOwned>(&self, change: &Change) -> Result<Once<T>> {
        self.signed_once(change, true)
    }

    fn signed_once<T: DeserializeOwned>(
        &self,
        change: &Change,
        must_replay: bool,
    ) -> Result<Once<T>> {
        let signer = self.key.signing_key();
        let attempt = || {
            self.server
                .send_signed(change, Some(&self.token()), &signer, || {
                    let challenge: Challenge =
                        self.call(Method::GET, "/v2/account/challenge", None::<&()>)?;
                    // Each challenge says it again, so a server rolled back
                    // while Vaultime runs gets no resend.
                    let replays = self.server.note_replay(challenge.replay);
                    if must_replay && !replays {
                        return Err(VaultimeError::Cloud(SERVER_OUTDATED.into()));
                    }
                    Ok(challenge.challenge)
                })
        };
        match attempt()? {
            Once::Answered(Err(refusal)) if refusal.status == StatusCode::UNAUTHORIZED => {
                self.renew()?;
                attempt()
            }
            once => Ok(once),
        }
    }

    pub fn tokens(&self) -> Stored {
        self.stored
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn token(&self) -> SecretText {
        self.tokens().access_token
    }

    /// Renews the tokens. A server that answers the renewal from what it
    /// kept, with tokens that ran out since, as days after it, gets one
    /// more at once with the refresh token of that answer.
    fn renew(&self) -> Result<()> {
        let _turn = RENEWAL.lock().unwrap_or_else(PoisonError::into_inner);
        if self.renew_once()? && runs_out_soon(&self.tokens()) {
            self.renew_once()?;
        }
        Ok(())
    }

    /// One renewal, under the id the record names for it before it goes.
    /// A renewal named before goes again under its id until its answer was
    /// written, also after a restart, so two renewals of one token always
    /// carry one id: a server that replays answers it with the tokens it
    /// handed out then, and one before 0.9 renews a token while the one it
    /// handed out for it was never presented. Another request may have
    /// renewed the tokens already, and then the kept ones are newer than
    /// this one's. A sign-out or another sign-in while the answer was on its
    /// way stays, and the server ends the tokens it handed out. Says
    /// whether the server answered from what it kept.
    fn renew_once(&self) -> Result<bool> {
        let ours = self.tokens();
        let (presented, id) = {
            let writing = record::writing();
            let (kept, presented) = record::read(&writing)?
                .and_then(|kept| {
                    let presented = kept.stored()?;
                    Some((kept, presented))
                })
                .ok_or_else(|| VaultimeError::SignedOut(NOT_SIGNED_IN.into()))?;
            if presented.account_id != ours.account_id {
                return Err(VaultimeError::SignedOut(NOT_SIGNED_IN.into()));
            }
            if kept.renewal().is_none() && presented.refresh_token != ours.refresh_token {
                *self.stored.lock().unwrap_or_else(PoisonError::into_inner) = presented;
                return Ok(false);
            }
            // A renewal spends the refresh token, so work in the background
            // renews only while the store can keep the new one without
            // asking.
            if secure_storage::is_quiet() && !secure_storage::sign_in_open()? {
                return Err(secure_storage::locked());
            }
            if let Some(id) = kept.renewal() {
                (presented, id.clone())
            } else {
                // Before the server spends the refresh token, so a store
                // that takes no writes keeps the old one, which the server
                // still renews.
                let id = RequestId::new()?;
                record::write(&writing, &kept.renewing(id.clone()))?;
                (presented, id)
            }
        };
        // The server says when the sign-in ran out, as this device's clock
        // may be set ahead. A renewal whose answer still got lost leaves its
        // id for the next try. The access token it replaces, also one that
        // ran out, names this device, so the server counts the renewal among
        // the device's requests.
        let answer = self
            .server
            .deliver(&id, || {
                Ok(self
                    .server
                    .request(
                        Method::POST,
                        "/v2/auth/refresh",
                        Some(&presented.access_token),
                    )
                    .json(&json!({ "refresh_token": presented.refresh_token })))
            })?
            .into_answer()?;
        let (renewed, from_memory): (Answer<Tokens>, bool) = match answer {
            Ok(response) => {
                let from_memory = replayed(&response);
                (Ok(read(response)?), from_memory)
            }
            Err(refusal) => (Err(refusal), false),
        };
        let writing = record::writing();
        let now = record::read(&writing)?.filter(|now| {
            now.stored().is_some_and(|now| {
                now.account_id == presented.account_id
                    && now.refresh_token == presented.refresh_token
            })
        });
        let (tokens, now) = match (renewed, now) {
            (Ok(tokens), Some(now)) => (tokens, now),
            (Ok(tokens), None) => {
                drop(writing);
                end_through(
                    &self.server,
                    &tokens.refresh_token,
                    tokens.refresh_expires_at,
                );
                return Err(VaultimeError::SignedOut(NOT_SIGNED_IN.into()));
            }
            (Err(refusal), now) if refusal.status == StatusCode::UNAUTHORIZED => {
                if now.is_some() {
                    forget_kept(&writing).1?;
                }
                return Err(VaultimeError::SignedOut(refusal.message));
            }
            (Err(refusal), _) => return Err(refusal.into_error()),
        };
        let next = Stored {
            access_token: tokens.access_token,
            refresh_token: tokens.refresh_token,
            expires_at: tokens.expires_at,
            refresh_expires_at: tokens.refresh_expires_at,
            ..presented
        };
        if !from_memory && runs_out_soon(&next) && !clock_ahead().swap(true, Ordering::Relaxed) {
            log::warn!(
                "this device's clock runs ahead of the cloud server's, so the sign-in is renewed only when the server asks"
            );
        }
        // Renewed in what is kept now, so a certificate trusted meanwhile
        // stays.
        let renewed = now.renewed(&next);
        *self.stored.lock().unwrap_or_else(PoisonError::into_inner) = next;
        if let Err(error) = record::write(&writing, &renewed) {
            log::warn!(
                "the renewed sign-in was not kept, so its renewal goes again at the next use: {error}"
            );
        }
        Ok(from_memory)
    }
}

/// A sign-out the server did not hear of yet, kept whole in a slot until
/// the server can be reached or the refresh token runs out there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct PendingSignOut {
    server: String,
    path: String,
    refresh_token: String,
    until: DateTime<Utc>,
    /// The certificate the sign-in trusted for the server beyond the
    /// system's checks, as one a code named, which this device may keep
    /// nowhere else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pin: Option<String>,
    /// The authority the sign-in trusted for the server instead, as a
    /// phone keeps it, which this device keeps nowhere else either.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    anchor: Option<Anchor>,
}

impl PendingSignOut {
    /// The sign-out of `refresh_token` for the server at `address` and
    /// `path`, told through `trust`, whose end counts from the one the
    /// server named, at most `SIGN_OUT_END_MAX_DAYS` from now.
    fn new(
        address: &str,
        path: &str,
        refresh_token: &str,
        until: DateTime<Utc>,
        trust: &Trust,
    ) -> Self {
        Self {
            server: address.to_owned(),
            path: path.to_owned(),
            refresh_token: refresh_token.to_owned(),
            until: until.min(Utc::now() + TimeDelta::days(SIGN_OUT_END_MAX_DAYS)),
            pin: trust.leaf().map(str::to_owned),
            anchor: trust.anchor().cloned(),
        }
    }

    /// Whether the refresh token ran out on the server by `now`, the end the
    /// server named compared with this device's clock, which may run ahead.
    /// An end too late to add the days to, as a slot of 0.8 may hold, never
    /// comes.
    fn ran_out(&self, now: DateTime<Utc>) -> bool {
        self.until
            .checked_add_signed(TimeDelta::days(SIGN_OUT_RETRY_DAYS))
            .is_some_and(|end| end <= now)
    }
}

/// What this run knows of the sign-outs to tell beyond the credential store.
#[derive(Debug, Default)]
struct Unkept {
    /// Sign-outs the store did not take, told at each later call.
    untold: Vec<PendingSignOut>,
    /// Refresh tokens of sign-outs told whose removal the store did not
    /// take, which no later call tells again.
    told: Vec<String>,
}

/// Held over every change of the kept sign-outs, with what this run knows
/// of them beyond the store.
#[cfg(not(test))]
fn sign_outs() -> MutexGuard<'static, Unkept> {
    static PENDING: Mutex<Unkept> = Mutex::new(Unkept {
        untold: Vec::new(),
        told: Vec::new(),
    });
    PENDING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The same for each test thread, as each keeps a credential store of its own.
#[cfg(test)]
fn sign_outs() -> MutexGuard<'static, Unkept> {
    thread_local! {
        static PENDING: &'static Mutex<Unkept> = Box::leak(Box::default());
    }
    PENDING
        .with(|pending| *pending)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// Set while a thread tells servers of the kept sign-outs, so a call that
/// comes meanwhile starts no other.
#[cfg(not(test))]
fn telling() -> &'static AtomicBool {
    static TELLING: AtomicBool = AtomicBool::new(false);
    &TELLING
}

/// The same for each test thread, as each keeps a credential store of its own.
#[cfg(test)]
fn telling() -> &'static AtomicBool {
    thread_local! {
        static TELLING: &'static AtomicBool = Box::leak(Box::default());
    }
    TELLING.with(|flag| *flag)
}

/// Lets a later call tell again once a telling ends, also by a panic or as
/// a thread that never started.
struct Telling;

impl Drop for Telling {
    fn drop(&mut self) {
        telling().store(false, Ordering::Release);
    }
}

/// Set once no kept sign-out is left, so most calls read nothing.
#[cfg(not(test))]
fn none_pending() -> &'static AtomicBool {
    static NONE_PENDING: AtomicBool = AtomicBool::new(false);
    &NONE_PENDING
}

/// The same for each test thread, as each keeps a credential store of its own.
#[cfg(test)]
fn none_pending() -> &'static AtomicBool {
    thread_local! {
        static NONE_PENDING: &'static AtomicBool = Box::leak(Box::default());
    }
    NONE_PENDING.with(|flag| *flag)
}

/// Tells the server at `address` and `path` that the sign-in of
/// `refresh_token`, good until `until`, ended. A server that cannot be
/// reached hears of it at a later call, see `end_pending_sign_outs`.
pub(super) fn end_on_server(address: &str, path: &str, refresh_token: &str, until: DateTime<Utc>) {
    let pending = PendingSignOut::new(address, path, refresh_token, until, &Trust::None);
    if told(&pending) {
        return;
    }
    keep_for_later(pending);
}

/// Keeps the same sign-out for its server to hear of at a later call
/// without asking it now, for a caller that holds the record, under which
/// no request waits. The hold tells it as it ends, see `record::Writing`.
pub(super) fn end_later(address: &str, path: &str, refresh_token: &str, until: DateTime<Utc>) {
    keep_for_later(PendingSignOut::new(
        address,
        path,
        refresh_token,
        until,
        &Trust::None,
    ));
}

/// Keeps `pending` in a slot to tell its server at a later call, and in
/// this run's memory where the credential store takes it in none.
fn keep_for_later(pending: PendingSignOut) {
    // One whose token ran out on the server needs no ending.
    if pending.ran_out(Utc::now()) {
        return;
    }
    let mut unkept = sign_outs();
    if let Err(error) = keep_in_slot(&pending) {
        log::warn!(
            "the sign-out to tell the server later is kept only while Vaultime runs: {error}"
        );
        if !unkept.untold.contains(&pending) {
            unkept.untold.push(pending);
        }
        none_pending().store(false, Ordering::Relaxed);
    }
}

/// Ends the session of `refresh_token`, good until `until`, that `server`
/// opened for this device but that it does not keep, through the checks
/// `server` was made with, which may trust a certificate this device keeps
/// nowhere else, else at a later call through the same checks.
pub(super) fn end_through(server: &Server, refresh_token: &str, until: DateTime<Utc>) {
    let ended: Result<Answer<serde_json::Value>> = server.send(
        server
            .request(Method::POST, "/v2/auth/logout", None)
            .json(&json!({ "refresh_token": refresh_token })),
    );
    let heard = match &ended {
        Ok(Ok(_)) => true,
        Ok(Err(refusal)) => refusal.is_final(),
        Err(_) => false,
    };
    // Kept for a later call, as a second try at once finds the server as
    // the first did.
    if !heard {
        keep_for_later(PendingSignOut::new(
            server.address(),
            "/v2/auth/logout",
            refresh_token,
            until,
            &server.trust(),
        ));
    }
}

/// Tells the servers of the sign-outs kept for later in the background, so
/// no call waits for a server that cannot be reached.
pub fn end_pending_sign_outs() {
    if none_pending().load(Ordering::Relaxed) {
        return;
    }
    // A test thread keeps a credential store of its own, so the work stays
    // on it.
    #[cfg(test)]
    start_telling(|work| {
        work();
        Ok(())
    });
    #[cfg(not(test))]
    start_telling(|work| std::thread::Builder::new().spawn(work).map(drop));
}

/// Tells the servers of the kept sign-outs through `spawn`, unless a telling
/// runs. A `spawn` that fails drops the work, which lets a later call tell.
fn start_telling(spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<()>) {
    if telling().swap(true, Ordering::AcqRel) {
        return;
    }
    let guard = Telling;
    let started = spawn(Box::new(move || {
        let _telling = guard;
        secure_storage::quietly(tell_pending_sign_outs);
    }));
    if let Err(error) = started {
        log::warn!("could not start telling servers of sign-outs: {error}");
    }
}

/// Tells the servers of the kept sign-outs as far as they can be reached
/// now and forgets those whose refresh token ran out, each by its slot.
/// `sign_outs` is held to read and write the slots, never while a server is
/// asked.
fn tell_pending_sign_outs() {
    // A store locked to the background keeps its slots for a later call,
    // while what only this run holds is told now.
    let (held, untold) = {
        let unkept = sign_outs();
        let held = slots()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(slot, pending)| Some((slot, pending?)))
            .filter(|(_, pending)| !unkept.told.contains(&pending.refresh_token))
            .collect::<Vec<_>>();
        (held, unkept.untold.clone())
    };
    let now = Utc::now();
    for (slot, pending) in held {
        if pending.ran_out(now) || told(&pending) {
            free_slot(slot, &pending);
        }
    }
    for pending in untold {
        let done = pending.ran_out(now) || told(&pending);
        let mut unkept = sign_outs();
        // One the store takes now waits there instead.
        if done || keep_in_slot(&pending).is_ok() {
            unkept.untold.retain(|other| other != &pending);
        }
    }
    let unkept = sign_outs();
    let empty = unkept.untold.is_empty()
        && slots().is_ok_and(|slots| {
            slots
                .iter()
                .filter_map(|(_, pending)| pending.as_ref())
                .all(|pending| unkept.told.contains(&pending.refresh_token))
        });
    none_pending().store(empty, Ordering::Relaxed);
}

/// Deletes the slot of `pending`, which its server heard of or no longer
/// needs, unless a sign-out kept since took it. One the store does not
/// delete is noted as told, so no later call of this run tells it again.
fn free_slot(slot: usize, pending: &PendingSignOut) {
    let mut unkept = sign_outs();
    let still = slots().is_ok_and(|slots| {
        slots
            .iter()
            .any(|(at, held)| *at == slot && held.as_ref() == Some(pending))
    });
    if !still {
        return;
    }
    if let Err(error) = secure_storage::clear_pending_sign_out(slot) {
        log::warn!("could not let go of a sign-out told: {error}");
        if !unkept.told.contains(&pending.refresh_token) {
            unkept.told.push(pending.refresh_token.clone());
        }
    }
}

/// Whether the server heard of `pending`, or never could, as its address
/// does not read.
fn told(pending: &PendingSignOut) -> bool {
    if checked_base_url(&pending.server).is_err() {
        return true;
    }
    // A credential store that does not read the server's certificate now
    // may read it at a later call.
    let server = match &pending.anchor {
        Some(anchor) => Server::trusting(&pending.server, &Trust::Anchor(anchor.clone())),
        None => Server::with_pin(&pending.server, pending.pin.clone()),
    };
    let server = match server {
        Ok(server) => server,
        Err(error) => {
            log::warn!("the server could not be told of a sign-out yet: {error}");
            return false;
        }
    };
    let ended: Result<Answer<serde_json::Value>> = server.send(
        server
            .request(Method::POST, &pending.path, None)
            .json(&json!({ "refresh_token": pending.refresh_token })),
    );
    match ended {
        Ok(Ok(_)) => true,
        // A token the server no longer knows needs no ending, while a server
        // that failed or asks to wait may still take it later.
        Ok(Err(refusal)) if refusal.is_final() => true,
        Ok(Err(refusal)) => {
            log::warn!(
                "the server did not take a sign-out yet: {}",
                refusal.into_error()
            );
            false
        }
        Err(error) => {
            log::warn!("the server did not hear of a sign-out: {error}");
            false
        }
    }
}

/// The sign-outs left to tell.
#[cfg(test)]
fn pending_sign_outs() -> Result<Vec<PendingSignOut>> {
    let unkept = sign_outs();
    let mut listed: Vec<PendingSignOut> = held_sign_outs()?
        .into_iter()
        .filter(|pending| !unkept.told.contains(&pending.refresh_token))
        .collect();
    for pending in &unkept.untold {
        if !listed.contains(pending) {
            listed.push(pending.clone());
        }
    }
    Ok(listed)
}

/// Every slot of sign-outs the store holds, with what it holds, None where
/// that does not parse. The places 0.8 filled one after another past the
/// slots read as slots too, up to the first empty one.
fn slots() -> Result<Vec<(usize, Option<PendingSignOut>)>> {
    let mut found = Vec::new();
    let mut slot = 0;
    loop {
        match secure_storage::load_pending_sign_out(slot)? {
            Some(json) => found.push((slot, serde_json::from_str(&json).ok())),
            None if slot >= SIGN_OUT_SLOTS => break,
            None => {}
        }
        slot += 1;
    }
    Ok(found)
}

/// The sign-outs the slots hold. One that does not parse is left to the
/// server, whose tokens run out.
fn held_sign_outs() -> Result<Vec<PendingSignOut>> {
    Ok(slots()?
        .into_iter()
        .filter_map(|(_, pending)| pending)
        .collect())
}

/// Keeps `pending` in the first slot that holds no sign-out, each slot a
/// whole entry of the store, and says which. One a slot holds already stays
/// there. Fails while every slot holds one, and `sign_outs` is held.
fn keep_in_slot(pending: &PendingSignOut) -> Result<usize> {
    let slots = slots()?;
    if let Some((slot, _)) = slots
        .iter()
        .find(|(_, held)| held.as_ref() == Some(pending))
    {
        return Ok(*slot);
    }
    let slot = (0..SIGN_OUT_SLOTS)
        .find(|free| {
            !slots
                .iter()
                .any(|(slot, held)| slot == free && held.is_some())
        })
        .ok_or_else(|| VaultimeError::Cloud(OUTBOX_FULL.into()))?;
    let json = serde_json::to_string(pending)
        .map_err(|error| VaultimeError::Cloud(format!("failed to keep a sign-out: {error}")))?;
    secure_storage::store_pending_sign_out(slot, &json)?;
    none_pending().store(false, Ordering::Relaxed);
    Ok(slot)
}

/// Fails while every slot for sign-outs holds one whose token may still
/// live, as a new sign-in could not be ended then. A store that does not
/// read leaves that to the write of the sign-in.
pub(super) fn outbox_has_room() -> Result<()> {
    let now = Utc::now();
    // Not held while telling, which takes it.
    let held = {
        let _outbox = sign_outs();
        slots()
            .unwrap_or_default()
            .into_iter()
            .filter(|(slot, pending)| {
                *slot < SIGN_OUT_SLOTS
                    && pending
                        .as_ref()
                        .is_some_and(|pending| !pending.ran_out(now))
            })
            .count()
    };
    if held >= SIGN_OUT_SLOTS {
        end_pending_sign_outs();
        return Err(VaultimeError::Invalid(OUTBOX_FULL.into()));
    }
    Ok(())
}

/// The end a sign-out of 0.7 counts from, whose kept sign-in names none:
/// now, so it is told again for `SIGN_OUT_RETRY_DAYS` from now, as long as
/// its refresh token may still live.
pub(super) fn old_sign_out_until() -> DateTime<Utc> {
    Utc::now()
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::client::note_replaying;
    use super::super::fake::{Request, serve, serve_with};
    use super::*;

    fn signed_in(server: &str, expires_in: TimeDelta) -> (Stored, AccountKey) {
        let stored = Stored {
            server: server.into(),
            account_id: "account-1".into(),
            username: "anna".into(),
            device_id: "device-1".into(),
            access_token: "old-access".into(),
            refresh_token: "old-refresh".into(),
            expires_at: Utc::now() + expires_in,
            refresh_expires_at: Utc::now() + TimeDelta::days(30),
        };
        let key = AccountKey::new().unwrap();
        keep_over(&stored, &key).unwrap();
        (stored, key)
    }

    fn tokens() -> String {
        tokens_until(Utc::now() + TimeDelta::minutes(15))
    }

    fn tokens_until(expires_at: DateTime<Utc>) -> String {
        json!({
            "access_token": "new-access",
            "refresh_token": "new-refresh",
            "expires_at": expires_at,
            "refresh_expires_at": Utc::now() + TimeDelta::days(30),
        })
        .to_string()
    }

    fn expired() -> (&'static str, String) {
        (
            "401 Unauthorized",
            r#"{"error":{"message":"expired"}}"#.into(),
        )
    }

    #[test]
    fn sign_in_forgets_earlier_key() {
        // The sign in is to another account.
        let (stored, _) = signed_in("http://127.0.0.1:9", TimeDelta::minutes(15));
        let other = Stored {
            account_id: "account-2".into(),
            ..stored.clone()
        };
        // Also when the sign-in before no longer reads.
        secure_storage::store_sign_in(b"not a sign-in").unwrap();
        let key = AccountKey::new().unwrap();
        keep(&other, &key, Trust::None).unwrap();
        assert!(kept_key() == key);
        // One that reads stays, as a claim or another sign-in may have kept
        // it meanwhile.
        keep(&stored, &AccountKey::new().unwrap(), Trust::None).unwrap_err();
        assert_eq!(kept().unwrap(), Some(other));
    }

    #[test]
    fn list_read_within_largest() {
        let (address, served) = serve(vec![
            ("200 OK", "[1,2]".into()),
            ("200 OK", "[1,2,3]".into()),
        ]);
        signed_in(&address, TimeDelta::minutes(15));
        let online = Online::open().unwrap();
        let fits: Vec<u8> = online.list("/v2/devices", "[1,2]".len()).unwrap();
        assert_eq!(fits, [1, 2]);
        let error = online
            .list::<Vec<u8>>("/v2/devices", "[1,2]".len())
            .unwrap_err();
        assert!(error.to_string().contains("more than such an answer holds"));
        served.join().unwrap();
    }

    #[test]
    fn refused_token_renewed_then_retried() {
        let (address, served) = serve(vec![
            expired(),
            ("200 OK", tokens()),
            ("200 OK", r#"{"backup_bytes":1}"#.into()),
        ]);
        signed_in(&address, TimeDelta::minutes(10));
        let online = Online::open().unwrap();
        let storage: Value = online
            .call(Method::GET, "/v2/storage", None::<&()>)
            .unwrap();
        assert_eq!(storage["backup_bytes"], 1);

        let requests = served.join().unwrap();
        assert_eq!(
            requests[0].header("authorization"),
            Some("Bearer old-access")
        );
        assert!(requests[1].head.starts_with("POST /v2/auth/refresh "));
        assert_eq!(requests[1].json()["refresh_token"], "old-refresh");
        // The token the server refused goes with the renewal.
        assert_eq!(
            requests[1].header("authorization"),
            Some("Bearer old-access")
        );
        assert_eq!(
            requests[2].header("authorization"),
            Some("Bearer new-access")
        );
        assert_eq!(kept().unwrap().unwrap().refresh_token, "new-refresh");
    }

    #[test]
    fn lost_renewal_goes_again() {
        // Under its id, at once and at the next use, also after a restart.
        let lost = || ("502 Bad Gateway", String::new());
        let (address, served) = serve(vec![lost(), lost(), ("200 OK", tokens())]);
        note_replaying(&address);
        let (stored, key) = signed_in(&address, TimeDelta::seconds(5));
        let error = Online::open().err().unwrap();
        assert_ne!(error.kind(), "signed_out");
        // The old token stays, with the renewal named for the next try.
        assert_eq!(kept().unwrap(), Some(stored));
        assert!(kept_key() == key);
        assert!(kept_renewal().is_some());
        secure_storage::forget_held();
        assert_eq!(Online::open().unwrap().tokens().access_token, "new-access");
        assert_eq!(kept_renewal(), None);
        let requests = served.join().unwrap();
        assert_eq!(requests.len(), 3);
        let id = requests[0].header("idempotency-key");
        assert!(id.is_some());
        for request in &requests {
            assert!(request.head.starts_with("POST /v2/auth/refresh "));
            assert_eq!(request.json()["refresh_token"], "old-refresh");
            assert_eq!(request.header("idempotency-key"), id);
        }
    }

    #[test]
    fn expiring_token_renewed_first() {
        let (address, served) = serve(vec![("200 OK", tokens())]);
        signed_in(&address, TimeDelta::seconds(5));
        let online = Online::open().unwrap();
        assert_eq!(online.tokens().access_token, "new-access");
        let requests = served.join().unwrap();
        assert_eq!(
            requests[0].header("authorization"),
            Some("Bearer old-access")
        );
    }

    #[test]
    fn expired_token_goes_with_renewal() {
        let (address, served) = serve(vec![("200 OK", tokens())]);
        signed_in(&address, -TimeDelta::hours(1));
        assert_eq!(Online::open().unwrap().tokens().access_token, "new-access");
        let requests = served.join().unwrap();
        assert!(requests[0].head.starts_with("POST /v2/auth/refresh "));
        assert_eq!(
            requests[0].header("authorization"),
            Some("Bearer old-access")
        );
    }

    #[test]
    fn clock_ahead_still_asks_renewal() {
        // The refresh token looks expired by this device's clock.
        let (address, served) = serve(vec![("200 OK", tokens())]);
        let (stored, key) = signed_in(&address, TimeDelta::seconds(5));
        let ahead = Stored {
            refresh_expires_at: Utc::now() - TimeDelta::days(1),
            ..stored
        };
        keep_over(&ahead, &key).unwrap();
        assert_eq!(Online::open().unwrap().tokens().access_token, "new-access");
        assert_eq!(kept().unwrap().unwrap().refresh_token, "new-refresh");
        served.join().unwrap();
    }

    /// The refresh token the credential store holds.
    fn stored_refresh_token() -> String {
        let bytes = secure_storage::load_sign_in().unwrap().unwrap();
        let record: Value = serde_json::from_slice(&bytes).unwrap();
        record["state"]["signed_in"]["refresh_token"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// The renewal the record names ahead.
    fn kept_renewal() -> Option<RequestId> {
        record::read(&record::writing())
            .unwrap()
            .unwrap()
            .renewal()
            .cloned()
    }

    /// The account key the record holds.
    fn kept_key() -> AccountKey {
        record::read(&record::writing())
            .unwrap()
            .unwrap()
            .key()
            .unwrap()
    }

    #[test]
    fn replayed_renewal_renews_again() {
        // The server answers from what it kept for the id, days after the
        // renewal, with tokens that ran out since.
        let stale = tokens_until(Utc::now() - TimeDelta::days(2));
        let fresh = json!({
            "access_token": "newer-access",
            "refresh_token": "newer-refresh",
            "expires_at": Utc::now() + TimeDelta::minutes(15),
            "refresh_expires_at": Utc::now() + TimeDelta::days(30),
        });
        let (address, served) = serve(vec![
            ("200 OK\r\nIdempotent-Replayed: true", stale),
            ("200 OK", fresh.to_string()),
        ]);
        signed_in(&address, TimeDelta::seconds(5));
        let online = Online::open().unwrap();
        assert_eq!(online.tokens().access_token, "newer-access");
        assert_eq!(stored_refresh_token(), "newer-refresh");
        assert!(!clock_ahead().load(Ordering::Relaxed));
        let requests = served.join().unwrap();
        assert_eq!(requests[1].json()["refresh_token"], "new-refresh");
        // With the token of the answer, which ran out.
        assert_eq!(
            requests[1].header("authorization"),
            Some("Bearer new-access")
        );
        assert_ne!(
            requests[1].header("idempotency-key"),
            requests[0].header("idempotency-key")
        );
    }

    #[test]
    fn unkept_renewal_goes_again() {
        // The store takes the renewal named ahead but not its answer, so it
        // goes again under its id at the next use.
        let (address, served) = serve(vec![("200 OK", tokens()), ("200 OK", tokens())]);
        signed_in(&address, TimeDelta::seconds(5));
        secure_storage::fail_after(1, 1, false);
        let online = Online::open().unwrap();
        assert_eq!(online.tokens().access_token, "new-access");
        assert_eq!(stored_refresh_token(), "old-refresh");
        drop(online);
        assert_eq!(Online::open().unwrap().tokens().access_token, "new-access");
        assert_eq!(stored_refresh_token(), "new-refresh");
        let requests = served.join().unwrap();
        assert_eq!(requests[1].json()["refresh_token"], "old-refresh");
        assert_eq!(
            requests[1].header("idempotency-key"),
            requests[0].header("idempotency-key")
        );
    }

    #[test]
    fn store_refusing_writes_renews_nothing() {
        let (address, served) = serve(Vec::new());
        signed_in(&address, TimeDelta::seconds(5));
        secure_storage::fail_next(2, false);
        let error = Online::open().err().unwrap();
        assert!(error.to_string().contains("secure storage"), "{error}");
        assert_eq!(kept().unwrap().unwrap().refresh_token, "old-refresh");
        assert!(served.join().unwrap().is_empty());
    }

    #[test]
    fn clock_far_ahead_renews_once() {
        // Then only when the server asks, as its tokens run a day behind.
        // Fresh tokens of a server whose clock runs a day behind this one's.
        let behind = || ("200 OK", tokens_until(Utc::now() - TimeDelta::days(1)));
        let storage = || ("200 OK", r#"{"backup_bytes":1}"#.to_owned());
        let (address, served) = serve(vec![
            behind(),
            storage(),
            storage(),
            expired(),
            behind(),
            storage(),
        ]);
        signed_in(&address, -TimeDelta::days(1));
        for _ in 0..3 {
            Online::open()
                .unwrap()
                .call::<Value>(Method::GET, "/v2/storage", None::<&()>)
                .unwrap();
        }
        let requests = served.join().unwrap();
        let sent: Vec<&str> = requests
            .iter()
            .map(|request| request.head.split(" HTTP/").next().unwrap())
            .collect();
        assert_eq!(
            sent,
            [
                "POST /v2/auth/refresh",
                "GET /v2/storage",
                "GET /v2/storage",
                "GET /v2/storage",
                "POST /v2/auth/refresh",
                "GET /v2/storage",
            ]
        );
    }

    #[test]
    fn refused_renewal_signs_out() {
        let (address, served) = serve(vec![
            expired(),
            (
                "401 Unauthorized",
                r#"{"error":{"message":"this device was removed from the account"}}"#.into(),
            ),
        ]);
        let (stored, _) = signed_in(&address, TimeDelta::minutes(10));
        let online = Online::open().unwrap();
        let error = online
            .call::<Value>(Method::GET, "/v2/storage", None::<&()>)
            .unwrap_err();
        assert_eq!(error.kind(), "signed_out");
        assert!(error.to_string().contains("removed"), "{error}");
        assert_eq!(kept().unwrap(), None);
        assert_eq!(
            secure_storage::load_account_key(&stored.account_id).unwrap(),
            None
        );
        served.join().unwrap();
        assert_eq!(
            Online::open().err().map(|error| error.kind()),
            Some("signed_out")
        );
    }

    /// Opens a sign-in about to run out, while `meanwhile` changes the kept
    /// one before the server's answer to the renewal comes. Hands back what
    /// the open did and what the server heard.
    fn renewed_while(
        answers: Vec<(&'static str, String)>,
        meanwhile: impl FnOnce() + Send + 'static,
    ) -> (Result<Online>, Vec<Request>) {
        let secrets = secure_storage::shared();
        let mut meanwhile = Some(meanwhile);
        let (address, served) = serve_with(answers, move |index| {
            if let (0, Some(change)) = (index, meanwhile.take()) {
                secure_storage::share(secrets.clone());
                change();
            }
        });
        signed_in(&address, TimeDelta::seconds(5));
        let opened = Online::open();
        (opened, served.join().unwrap())
    }

    #[test]
    fn late_renewal_ends_new_tokens() {
        // The renewal ends after the player signed out.
        let ended = ("200 OK", r#"{"success":true}"#.to_owned());
        let (opened, requests) = renewed_while(vec![("200 OK", tokens()), ended], || {
            forget().unwrap();
        });
        assert_eq!(opened.err().map(|error| error.kind()), Some("signed_out"));
        assert!(requests[1].head.starts_with("POST /v2/auth/logout "));
        assert_eq!(requests[1].json()["refresh_token"], "new-refresh");
        assert_eq!(kept().unwrap(), None);
    }

    #[test]
    fn late_renewal_spares_other_account() {
        // Whether the server renews or refuses, after a sign in to another account.
        let ended = ("200 OK", r#"{"success":true}"#.to_owned());
        for answers in [vec![("200 OK", tokens()), ended], vec![expired()]] {
            let other = Stored {
                account_id: "account-2".into(),
                refresh_token: "other-refresh".into(),
                ..signed_in("https://cloud.example.com", TimeDelta::minutes(15)).0
            };
            let key = AccountKey::new().unwrap();
            let signed_in_again = (other.clone(), key.clone());
            let (opened, _) = renewed_while(answers, move || {
                keep_over(&signed_in_again.0, &signed_in_again.1).unwrap();
            });
            assert_eq!(opened.err().map(|error| error.kind()), Some("signed_out"));
            assert_eq!(kept().unwrap(), Some(other));
            assert!(kept_key() == key);
        }
    }

    #[test]
    fn takes_tokens_renewed_meanwhile() {
        // Another request renewed them while this one waited.
        let (address, served) = serve(vec![expired(), ("200 OK", r#"{"backup_bytes":2}"#.into())]);
        let (stored, key) = signed_in(&address, TimeDelta::minutes(10));
        let online = Online::open().unwrap();
        let renewed = Stored {
            access_token: "renewed-access".into(),
            refresh_token: "renewed-refresh".into(),
            ..stored
        };
        keep_over(&renewed, &key).unwrap();
        let storage: Value = online
            .call(Method::GET, "/v2/storage", None::<&()>)
            .unwrap();
        assert_eq!(storage["backup_bytes"], 2);
        let requests = served.join().unwrap();
        assert_eq!(
            requests[1].header("authorization"),
            Some("Bearer renewed-access")
        );
    }

    #[test]
    fn older_server_takes_backups_and_renewals() {
        // Never asked whether it replays. The renewal carries the id the
        // record named for it, which such a server leaves aside.
        let (address, served) = serve(vec![("200 OK", tokens()), ("201 Created", "{}".into())]);
        signed_in(&address, TimeDelta::seconds(5));
        let online = Online::open().unwrap();
        let _: Value = online
            .call(
                Method::POST,
                "/v2/backups",
                Some(&json!({ "checksum": "c" })),
            )
            .unwrap();
        let requests = served.join().unwrap();
        assert!(requests[0].head.starts_with("POST /v2/auth/refresh "));
        assert!(requests[0].header("idempotency-key").is_some());
        assert!(requests[1].head.starts_with("POST /v2/backups "));
        assert!(requests[1].header("idempotency-key").is_some());
    }

    #[test]
    fn renewal_keeps_change_id() {
        // The change goes again with the new token, under its id.
        let (address, served) = serve(vec![
            expired(),
            ("200 OK", tokens()),
            ("201 Created", "{}".into()),
        ]);
        signed_in(&address, TimeDelta::minutes(10));
        let online = Online::open().unwrap();
        let _: Value = online
            .call(
                Method::POST,
                "/v2/backups",
                Some(&json!({ "checksum": "c" })),
            )
            .unwrap();
        let requests = served.join().unwrap();
        assert_eq!(
            requests[2].header("authorization"),
            Some("Bearer new-access")
        );
        assert!(requests[0].header("idempotency-key").is_some());
        assert_eq!(
            requests[2].header("idempotency-key"),
            requests[0].header("idempotency-key")
        );
    }

    #[test]
    fn change_signs_server_challenge() {
        let (address, served) = serve(vec![
            ("200 OK", r#"{"challenge":"c1"}"#.into()),
            ("204 No Content", String::new()),
        ]);
        let (_, key) = signed_in(&address, TimeDelta::minutes(10));
        let online = Online::open().unwrap();
        let answer: Answer<Value> = online
            .change(Method::DELETE, "/v2/devices/7", None::<&()>)
            .unwrap();
        assert!(answer.is_ok());
        let requests = served.join().unwrap();
        assert!(requests[0].head.starts_with("GET /v2/account/challenge "));
        let expected = super::super::client::change_signature(
            &key.signing_key(),
            "c1",
            "DELETE",
            "/v2/devices/7",
            b"",
        );
        assert_eq!(
            requests[1].header("vaultime-signature"),
            Some(expected.as_str())
        );
    }

    /// Keeps `stored` with `key` as 0.8 did, in two entries, with the
    /// certificate `pin` trusted for its server.
    fn kept_by_old(stored: &Stored, key: &AccountKey, pin: Option<&str>) {
        let json = serde_json::to_string(stored).unwrap();
        secure_storage::store_account_session(&json).unwrap();
        secure_storage::store_account_key(&stored.account_id, &key.stored()).unwrap();
        if let Some(pin) = pin {
            secure_storage::store_server_certificate(&stored.server, pin).unwrap();
        }
    }

    #[test]
    fn old_sign_in_moves_once() {
        let (stored, _) = signed_in("https://cloud.example.com", TimeDelta::minutes(15));
        forget().unwrap();
        let key = AccountKey::new().unwrap();
        kept_by_old(&stored, &key, Some("AB:CD"));
        let moved = record::read(&record::writing()).unwrap().unwrap();
        assert_eq!(moved.stored().as_ref(), Some(&stored));
        assert_eq!(moved.trust, Trust::Leaf("AB:CD".into()));
        assert!(moved.key().unwrap() == key);
        assert_eq!(secure_storage::load_account_session().unwrap(), None);
        assert_eq!(
            secure_storage::load_account_key(&stored.account_id).unwrap(),
            None
        );
        // The address keeps its certificate for Connect.
        assert!(
            secure_storage::load_server_certificate(&stored.server)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn halfway_move_keeps_record() {
        // A crash between the record's write and the deletes left both.
        let (stored, key) = signed_in("https://cloud.example.com", TimeDelta::minutes(15));
        let older = Stored {
            refresh_token: "older-refresh".into(),
            ..stored.clone()
        };
        kept_by_old(&older, &key, None);
        assert_eq!(kept().unwrap(), Some(stored.clone()));
        assert!(secure_storage::load_account_session().unwrap().is_some());
        // The next read in front deletes them.
        assert!(unlock().unwrap());
        assert_eq!(secure_storage::load_account_session().unwrap(), None);
        assert_eq!(kept().unwrap(), Some(stored));
    }

    #[test]
    fn old_sign_in_moves_in_front() {
        // A new run after an update, whose store stays locked to calls
        // that never ask, as a Mac's after an update.
        let (stored, _) = signed_in("https://cloud.example.com", TimeDelta::minutes(15));
        forget().unwrap();
        kept_by_old(&stored, &AccountKey::new().unwrap(), None);
        secure_storage::forget_held();
        secure_storage::lock_quietly(true);
        assert_eq!(secure_storage::quietly(kept).unwrap_err().kind(), "locked");
        assert!(unlock().unwrap());
        assert_eq!(secure_storage::quietly(kept).unwrap(), Some(stored));
        secure_storage::lock_quietly(false);
        assert_eq!(secure_storage::load_account_session().unwrap(), None);
    }

    /// A Mac moves the sign-in of 0.8 only in front, as its keychain reads
    /// the entries of 0.8 only once the player let this build in.
    #[cfg(target_os = "macos")]
    #[test]
    fn mac_moves_old_sign_in_in_front() {
        let (stored, _) = signed_in("https://cloud.example.com", TimeDelta::minutes(15));
        forget().unwrap();
        kept_by_old(&stored, &AccountKey::new().unwrap(), None);
        assert_eq!(secure_storage::quietly(kept).unwrap_err().kind(), "locked");
        assert_eq!(kept().unwrap(), Some(stored));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn background_moves_old_sign_in() {
        let (stored, _) = signed_in("https://cloud.example.com", TimeDelta::minutes(15));
        forget().unwrap();
        kept_by_old(&stored, &AccountKey::new().unwrap(), None);
        assert_eq!(secure_storage::quietly(kept).unwrap(), Some(stored));
        assert_eq!(secure_storage::load_account_session().unwrap(), None);
    }

    #[test]
    fn keyless_old_sign_in_ends() {
        // Its key is another account's, so nothing opens it. The server
        // answers only while nothing holds the record, as the move does
        // while it reads.
        let (address, served) = serve_with(vec![("200 OK", "{}".into())], |_| {
            drop(record::writing());
        });
        let (stored, _) = signed_in(&address, TimeDelta::minutes(10));
        forget().unwrap();
        kept_by_old(&stored, &AccountKey::new().unwrap(), None);
        secure_storage::store_account_key("account-2", &AccountKey::new().unwrap().stored())
            .unwrap();
        assert_eq!(kept().unwrap(), None);
        assert_eq!(secure_storage::load_account_session().unwrap(), None);
        let requests = served.join().unwrap();
        assert!(requests[0].head.starts_with("POST /v2/auth/logout "));
        assert_eq!(requests[0].json()["refresh_token"], &*stored.refresh_token);
        assert!(pending_sign_outs().unwrap().is_empty());
    }

    #[test]
    fn failing_server_keeps_sign_out() {
        let (address, served) = serve(vec![
            ("503 Service Unavailable", "{}".into()),
            ("200 OK", "{}".into()),
            // A token the server no longer knows needs no ending.
            ("401 Unauthorized", "{}".into()),
        ]);
        let until = Utc::now() + TimeDelta::days(1);
        end_on_server(&address, "/v2/auth/logout", "kept-token", until);
        assert_eq!(pending_sign_outs().unwrap().len(), 1);
        end_pending_sign_outs();
        assert!(pending_sign_outs().unwrap().is_empty());
        end_on_server(&address, "/v2/auth/logout", "unknown-token", until);
        assert!(pending_sign_outs().unwrap().is_empty());
        assert_eq!(served.join().unwrap().len(), 3);
    }

    #[test]
    fn missed_sign_out_told_later() {
        let (address, served) = serve(vec![
            (super::super::fake::NO_ANSWER, String::new()),
            (super::super::fake::NO_ANSWER, String::new()),
            ("200 OK", "{}".into()),
        ]);
        let until = Utc::now() + TimeDelta::days(1);
        end_on_server(&address, "/v2/auth/logout", "kept-token", until);
        // One that ran out on the server is never kept. Its server hangs up,
        // as Windows takes two seconds to refuse a port nothing listens on.
        let gone = Utc::now() - TimeDelta::days(SIGN_OUT_RETRY_DAYS);
        let (silent, heard) = serve(vec![(super::super::fake::NO_ANSWER, String::new())]);
        end_on_server(&silent, "/v2/auth/logout", "gone", gone);
        assert_eq!(heard.join().unwrap().len(), 1);
        assert_eq!(pending_sign_outs().unwrap().len(), 1);
        end_pending_sign_outs();
        assert_eq!(
            pending_sign_outs().unwrap().len(),
            1,
            "the server still did not answer"
        );
        end_pending_sign_outs();
        assert!(pending_sign_outs().unwrap().is_empty());
        assert!(slots().unwrap().is_empty());
        let requests = served.join().unwrap();
        assert_eq!(requests.len(), 3);
        assert_eq!(requests[2].json()["refresh_token"], "kept-token");
    }

    #[test]
    fn locked_store_keeps_sign_outs() {
        let (address, served) = serve(vec![
            (super::super::fake::NO_ANSWER, String::new()),
            ("200 OK", "{}".into()),
        ]);
        let until = Utc::now() + TimeDelta::days(1);
        end_on_server(&address, "/v2/auth/logout", "kept-token", until);
        // A new run, whose store stays locked to the background.
        secure_storage::forget_held();
        secure_storage::lock_quietly(true);
        secure_storage::quietly(end_pending_sign_outs);
        // The player's unlock reads the list, so the background tells it.
        assert!(!unlock().unwrap());
        secure_storage::quietly(end_pending_sign_outs);
        // The store still lists it, as it took no write, but no call tells
        // it again.
        assert!(
            secure_storage::quietly(pending_sign_outs)
                .unwrap()
                .is_empty()
        );
        secure_storage::quietly(end_pending_sign_outs);
        secure_storage::lock_quietly(false);
        assert_eq!(served.join().unwrap().len(), 2);
    }

    #[test]
    fn unread_sign_outs_keep_session() {
        signed_in("http://127.0.0.1:9", TimeDelta::minutes(15));
        // The fourth read, of the list, fails, as a prompt the player
        // turned down.
        secure_storage::fail_after(3, 1, true);
        assert!(unlock().unwrap());
    }

    #[test]
    fn unlock_reads_each_server_once() {
        let (stored, _) = signed_in("http://127.0.0.1:9", TimeDelta::minutes(15));
        let other = "http://127.0.0.1:7".to_owned();
        for (server, token) in [(&stored.server, "a"), (&stored.server, "b"), (&other, "c")] {
            keep_for_later(PendingSignOut {
                server: server.clone(),
                path: "/v2/auth/logout".into(),
                refresh_token: token.into(),
                until: Utc::now() + TimeDelta::days(1),
                pin: None,
                anchor: None,
            });
        }
        // The record, the deletes of what 0.8 kept, every slot and the place
        // after them, and the two certificates, so the read after them fails.
        secure_storage::fail_after(5 + SIGN_OUT_SLOTS + 1, 1, true);
        assert!(unlock().unwrap());
        secure_storage::load_account_session().unwrap_err();
    }

    /// A sign-out to a server that is never asked, with `token`.
    fn sign_out(token: &str) -> PendingSignOut {
        PendingSignOut {
            server: "https://vaultime.example.com:8443".into(),
            path: "/v2/auth/logout".into(),
            refresh_token: token.into(),
            until: Utc::now() + TimeDelta::days(1),
            pin: None,
            anchor: None,
        }
    }

    #[test]
    fn full_outbox_keeps_rest_in_memory() {
        for index in 0..SIGN_OUT_SLOTS + 2 {
            keep_for_later(sign_out(&format!("{index:0>43}")));
        }
        assert_eq!(held_sign_outs().unwrap().len(), SIGN_OUT_SLOTS);
        assert_eq!(sign_outs().untold.len(), 2);
        // A new sign-in waits.
        let error = may_begin().unwrap_err();
        assert!(error.to_string().contains("earlier sign-outs"), "{error}");
    }

    #[test]
    fn told_slot_frees_its_place() {
        let kept = ["a", "b", "c"].map(sign_out);
        for pending in &kept {
            keep_for_later(pending.clone());
        }
        free_slot(0, &kept[0]);
        // One a sign-out kept since took stays.
        free_slot(1, &sign_out("x"));
        keep_for_later(sign_out("d"));
        let slots: Vec<(usize, String)> = slots()
            .unwrap()
            .into_iter()
            .map(|(slot, held)| (slot, held.unwrap().refresh_token))
            .collect();
        assert_eq!(slots, [(0, "d".into()), (1, "b".into()), (2, "c".into())]);
    }

    #[test]
    fn old_places_read_as_slots() {
        // 0.8 kept them one after another, also past the slots, as text,
        // which Windows keeps as UTF-16 and the others as UTF-8.
        for place in 0..SIGN_OUT_SLOTS + 2 {
            let json = serde_json::to_string(&sign_out(&place.to_string())).unwrap();
            if place % 2 == 0 {
                secure_storage::store_pending_sign_out_as_utf16(place, &json).unwrap();
            } else {
                secure_storage::store_pending_sign_out(place, &json).unwrap();
            }
        }
        assert_eq!(held_sign_outs().unwrap().len(), SIGN_OUT_SLOTS + 2);
    }

    #[test]
    fn largest_slot_fits() {
        // Every part at its longest, with the largest authority.
        let largest = PendingSignOut {
            server: record::longest_address(),
            path: "/v2/auth/logout".into(),
            // 32 random bytes in base64url.
            refresh_token: "r".repeat(43),
            until: DateTime::<Utc>::MAX_UTC,
            pin: None,
            anchor: Some(super::super::anchor::largest()),
        };
        keep_for_later(largest.clone());
        assert_eq!(held_sign_outs().unwrap(), [largest]);
    }

    #[test]
    fn slot_takes_whole_credential() {
        // More than a credential of Windows holds as text.
        let long = sign_out(&"r".repeat(crate::constants::CREDENTIAL_MAX_BYTES * 3 / 4));
        keep_for_later(long.clone());
        assert_eq!(held_sign_outs().unwrap(), [long]);
    }

    #[test]
    fn refused_slot_tells_at_once() {
        // Before the sign-in goes, as nothing would keep its token after.
        let (address, served) = serve(vec![("200 OK", "{}".into())]);
        signed_in(&address, TimeDelta::minutes(15));
        // The slot's write fails, the delete of the sign-in does not.
        secure_storage::fail_next(1, false);
        forget_and_end().unwrap();
        assert_eq!(kept().unwrap(), None);
        let requests = served.join().unwrap();
        assert!(requests[0].head.starts_with("POST /v2/auth/logout "));
        assert!(pending_sign_outs().unwrap().is_empty());
    }

    #[test]
    fn renewal_meanwhile_still_signs_out() {
        // The renewal's answer lands while the server hears of the sign-out
        // no slot took, between the sign-out's two holds of the record.
        let secrets = secure_storage::shared();
        let renewing = std::sync::Arc::new(Mutex::new(None::<(Stored, AccountKey)>));
        let landing = std::sync::Arc::clone(&renewing);
        let (address, served) = serve_with(vec![("200 OK", "{}".into())], move |index| {
            let signed_in = landing.lock().unwrap().take();
            if let (0, Some((stored, key))) = (index, signed_in) {
                secure_storage::share(secrets.clone());
                let renewed = Stored {
                    access_token: "renewed-access".into(),
                    refresh_token: "renewed-refresh".into(),
                    ..stored
                };
                put(&renewed, &key).unwrap();
            }
        });
        *renewing.lock().unwrap() = Some(signed_in(&address, TimeDelta::minutes(15)));
        // The slot's write fails, the delete of the sign-in does not.
        secure_storage::fail_next(1, false);
        forget_and_end().unwrap();
        let requests = served.join().unwrap();
        // The family of the renewed tokens ends with the old one.
        assert_eq!(requests[0].json()["refresh_token"], "old-refresh");
        assert_eq!(kept_record().unwrap(), None);
        assert!(pending_sign_outs().unwrap().is_empty());
    }

    #[test]
    fn unread_sign_in_stays() {
        // A store that gives neither the record nor its authority's key
        // fails the sign-out and keeps both, while a record that does not
        // read goes, as nothing could end it.
        signed_in("http://127.0.0.1:9", TimeDelta::minutes(15));
        let mut record = kept_record().unwrap().unwrap();
        let authority = super::super::fake::TestAuthority::new();
        record.trust = Trust::Anchor(super::super::anchor::of_root(&authority.root()));
        record::write(&record::writing(), &record).unwrap();
        for skip in [0, 1] {
            secure_storage::fail_after(skip, 1, true);
            forget_and_end().unwrap_err();
            secure_storage::fail_next(0, false);
            assert_eq!(kept_record().unwrap(), Some(record.clone()));
        }
        assert!(pending_sign_outs().unwrap().is_empty());
        secure_storage::store_sign_in(b"{}").unwrap();
        forget_and_end().unwrap();
        assert_eq!(secure_storage::load_sign_in().unwrap(), None);
    }

    #[test]
    fn old_logout_lasts_token_life() {
        // A sign out of 0.7 is told until its refresh token would run out.
        let old = PendingSignOut {
            server: "https://cloud.example.com".into(),
            path: "/v1/auth/logout".into(),
            refresh_token: "old".into(),
            until: old_sign_out_until(),
            pin: None,
            anchor: None,
        };
        let life = TimeDelta::days(SIGN_OUT_RETRY_DAYS);
        let minute = TimeDelta::minutes(1);
        assert!(!old.ran_out(Utc::now() + life - minute));
        assert!(old.ran_out(Utc::now() + life + minute));
    }

    #[test]
    fn latest_end_never_runs_out() {
        // As a slot of 0.8 may hold it.
        let latest = PendingSignOut {
            until: DateTime::<Utc>::MAX_UTC,
            ..sign_out("latest")
        };
        assert!(!latest.ran_out(DateTime::<Utc>::MAX_UTC));
    }

    #[test]
    fn far_end_held_no_longer() {
        // A server may name the latest end there is, which counts from when
        // the sign-out was kept.
        let (address, served) = serve(vec![(super::super::fake::NO_ANSWER, String::new())]);
        let kept = Utc::now();
        end_on_server(&address, "/v2/auth/logout", "far", DateTime::<Utc>::MAX_UTC);
        served.join().unwrap();
        let [held] = <[PendingSignOut; 1]>::try_from(held_sign_outs().unwrap()).unwrap();
        let end = kept + TimeDelta::days(SIGN_OUT_END_MAX_DAYS + SIGN_OUT_RETRY_DAYS);
        let minute = TimeDelta::minutes(1);
        assert!(!held.ran_out(end - minute));
        assert!(held.ran_out(end + minute));
    }

    #[test]
    fn expired_sign_outs_pruned() {
        let stale = PendingSignOut {
            // Longer ago than a clock that runs ahead explains.
            until: Utc::now() - TimeDelta::days(SIGN_OUT_RETRY_DAYS) - TimeDelta::minutes(1),
            ..sign_out("stale")
        };
        // Kept while its token still ran, and let go of without asking.
        secure_storage::store_pending_sign_out(0, &serde_json::to_string(&stale).unwrap()).unwrap();
        end_pending_sign_outs();
        assert!(held_sign_outs().unwrap().is_empty());
        // Nor does it take room from a new sign-in.
        secure_storage::store_pending_sign_out(0, &serde_json::to_string(&stale).unwrap()).unwrap();
        for index in 1..SIGN_OUT_SLOTS {
            keep_for_later(sign_out(&index.to_string()));
        }
        may_begin().unwrap();
    }

    #[test]
    fn fast_clock_still_tells() {
        let (address, served) = serve(vec![("200 OK", "{}".into())]);
        // Its end has passed by this device's clock, which runs ahead.
        keep_for_later(PendingSignOut {
            server: address,
            path: "/v2/auth/logout".into(),
            refresh_token: "early".into(),
            until: Utc::now() - TimeDelta::hours(1),
            pin: None,
            anchor: None,
        });
        end_pending_sign_outs();
        assert!(pending_sign_outs().unwrap().is_empty());
        assert_eq!(served.join().unwrap().len(), 1);
    }

    #[test]
    fn unkept_sign_out_told_later() {
        let (address, served) = serve(vec![
            (super::super::fake::NO_ANSWER, String::new()),
            ("200 OK", "{}".into()),
        ]);
        // The store takes no write of the list either.
        secure_storage::fail_next(1, false);
        end_on_server(
            &address,
            "/v2/auth/logout",
            "lost-token",
            Utc::now() + TimeDelta::days(1),
        );
        assert!(slots().unwrap().is_empty());
        end_pending_sign_outs();
        assert!(pending_sign_outs().unwrap().is_empty());
        assert_eq!(served.join().unwrap().len(), 2);
    }

    #[test]
    fn unheard_end_kept_once() {
        let (address, served) = serve(vec![
            (super::super::fake::NO_ANSWER, String::new()),
            ("200 OK", "{}".into()),
        ]);
        let api = Server::new(&address).unwrap();
        end_through(&api, "handed-out", Utc::now() + TimeDelta::days(1));
        // Kept for a later call, not sent again at once.
        assert_eq!(pending_sign_outs().unwrap().len(), 1);
        end_pending_sign_outs();
        assert!(pending_sign_outs().unwrap().is_empty());
        assert_eq!(served.join().unwrap().len(), 2);
    }

    #[test]
    fn unkept_sign_in_leaves_nothing() {
        let stored = Stored {
            server: "https://cloud.example.com".into(),
            account_id: "account-1".into(),
            username: "anna".into(),
            device_id: "device-1".into(),
            access_token: "access".into(),
            refresh_token: "refresh".into(),
            expires_at: Utc::now() + TimeDelta::minutes(15),
            refresh_expires_at: Utc::now() + TimeDelta::days(30),
        };
        let key = AccountKey::new().unwrap();
        // The store does not take the sign-in.
        secure_storage::fail_next(1, false);
        keep(&stored, &key, Trust::None).unwrap_err();
        assert_eq!(kept().unwrap(), None);
        assert_eq!(secure_storage::load_sign_in().unwrap(), None);
    }

    #[test]
    fn telling_ends_after_panic() {
        telling().store(true, Ordering::Release);
        let guard = Telling;
        let ended = std::panic::catch_unwind(move || {
            let _telling = guard;
            panic!("a telling that fails");
        });
        assert!(ended.is_err());
        assert!(!telling().load(Ordering::Acquire));
    }

    #[test]
    fn unstarted_telling_tells_later() {
        let (address, served) = serve(vec![
            (super::super::fake::NO_ANSWER, String::new()),
            ("200 OK", "{}".into()),
        ]);
        let until = Utc::now() + TimeDelta::days(1);
        end_on_server(&address, "/v2/auth/logout", "kept-token", until);
        // No thread starts, as the system has none to give.
        start_telling(|work| {
            drop(work);
            Err(std::io::Error::other("no thread"))
        });
        end_pending_sign_outs();
        assert_eq!(served.join().unwrap().len(), 2);
    }

    #[test]
    fn background_reads_unlocked_sign_in() {
        let (stored, _) = signed_in("https://cloud.example.com", TimeDelta::minutes(10));
        // A new run, whose store stays locked to the background.
        secure_storage::forget_held();
        secure_storage::lock_quietly(true);
        let open = || {
            secure_storage::quietly(Online::open)
                .err()
                .map(|error| error.kind())
        };
        assert_eq!(open(), Some("locked"));
        assert_eq!(secure_storage::quietly(kept).unwrap_err().kind(), "locked");
        assert!(unlock().unwrap());
        assert_eq!(open(), None);
        assert_eq!(secure_storage::quietly(kept).unwrap(), Some(stored));
        secure_storage::lock_quietly(false);
    }

    #[test]
    fn background_renewal_needs_open_store() {
        let (address, served) = serve(vec![("200 OK", tokens())]);
        signed_in(&address, TimeDelta::seconds(5));
        secure_storage::forget_held();
        secure_storage::lock_quietly(true);
        assert!(unlock().unwrap());
        // The refresh token stays unspent while the store would ask.
        assert_eq!(
            secure_storage::quietly(Online::open)
                .err()
                .map(|error| error.kind()),
            Some("locked")
        );
        secure_storage::lock_quietly(false);
        let online = secure_storage::quietly(Online::open).unwrap();
        assert_eq!(online.tokens().refresh_token, "new-refresh");
        assert_eq!(kept().unwrap().unwrap().refresh_token, "new-refresh");
        // The server heard only the renewal that the store could keep.
        assert_eq!(served.join().unwrap().len(), 1);
    }

    #[test]
    fn sign_out_kept_on_failure() {
        let (address, served) = serve(vec![("200 OK", "{}".into())]);
        // The read of the certificate trusted for the server fails.
        secure_storage::fail_next(1, true);
        end_on_server(
            &address,
            "/v2/auth/logout",
            "kept-token",
            Utc::now() + TimeDelta::days(1),
        );
        assert_eq!(pending_sign_outs().unwrap().len(), 1);
        end_pending_sign_outs();
        assert!(pending_sign_outs().unwrap().is_empty());
        assert_eq!(
            served.join().unwrap()[0].json()["refresh_token"],
            "kept-token"
        );
    }

    #[test]
    fn opening_reads_record_once() {
        signed_in("https://cloud.example.com", TimeDelta::minutes(15));
        // No slot holds a sign-out, which the opening tells first.
        end_pending_sign_outs();
        // The second read of the store fails.
        secure_storage::fail_after(1, 1, true);
        let opened = Online::open();
        secure_storage::fail_next(0, false);
        opened.unwrap();
    }

    #[test]
    fn claim_beside_keeps_renewed_sign_in() {
        // Overlapping claims of one join get the same sign-in, whose tokens
        // a renewal swapped once the first claim kept it, so the second
        // ends nothing.
        let (stored, key) = signed_in("https://cloud.example.com", TimeDelta::minutes(15));
        let renewed = Stored {
            access_token: "renewed-access".into(),
            refresh_token: "renewed-refresh".into(),
            ..stored.clone()
        };
        put(&renewed, &key).unwrap();
        assert!(!keep(&stored, &key, Trust::None).unwrap());
        assert_eq!(kept().unwrap(), Some(renewed));
        let other = Stored {
            device_id: "device-2".into(),
            ..stored
        };
        keep(&other, &key, Trust::None).unwrap_err();
    }

    #[test]
    fn forget_drops_tokens_and_key() {
        let (stored, _) = signed_in("https://cloud.example.com", TimeDelta::minutes(10));
        assert_eq!(kept().unwrap(), Some(stored.clone()));
        assert_eq!(forget().unwrap(), Some(stored.clone()));
        assert_eq!(forget().unwrap(), None);
        assert_eq!(kept().unwrap(), None);
        assert_eq!(
            secure_storage::load_account_key(&stored.account_id).unwrap(),
            None
        );
    }
}
