// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The sign-in of this device as one entry of the credential store,
//! `cloud-sign-in`: its server and what it trusts there beyond the system's
//! checks, the account with its key, and the tokens of the session. It
//! names every request that would change it before that request goes, a
//! step that opens a sign-in or a change of a signed-in device, and the
//! answer, first or sent again under the request's id, completes it. Every
//! write puts the whole record and counts once the store gave it back, so
//! no step leaves part of a sign-in behind. The sign-in of 0.8, kept in two
//! entries, moves into it once. While signed in it holds the certificate
//! or, on a phone that joined through a PC, the authority its server is
//! trusted by, `Server::trusting` reaches the server by it, and the address
//! entry serves Connect.
//!
//! The authority a phone trusts takes more room than the record has, as a
//! key of RSA does, so the record names it by the pin of its key, and the
//! key waits in an entry of its own, `cloud-sign-in-authority`, written and
//! read back before the record. A read takes the key only where it matches
//! the pin. Only one sign-in is kept at a time, and a renewal keeps its
//! authority, so a crash between the two writes leaves only a key no record
//! names, which the next write replaces and a sign-out deletes. A record of
//! a development build that holds the key whole still reads.

use std::cell::Cell;
use std::io;
use std::sync::{Mutex, MutexGuard, PoisonError};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::anchor::{Anchor, PIN_BYTES};
use super::certificate::colons;
use super::client::RequestId;
use super::keys::AccountKey;
use super::session::{self, Stored};
use crate::constants::{CREDENTIAL_MAX_BYTES, SIGN_IN_RECORD_VERSION};
use crate::error::{Result, VaultimeError};
use crate::secure_storage::{self, SecretText};

/// Shown for a record that does not fit one credential.
const TOO_LONG: &str = concat!(
    "this does not fit the credential store of this ",
    device!(),
    ", as the server address, a name or a password takes too much room."
);

/// Shown for a record a newer Vaultime wrote.
const NEWER: &str = "the sign-in was kept by a newer Vaultime. Update Vaultime, or sign out \
    and sign in again.";

/// Held over every write of the record and over each read, which may move
/// the sign-in of 0.8 into it, so a renewal that ends late never writes
/// over a sign-out or another sign-in, and a move never over a renewal.
static WRITES: Mutex<()> = Mutex::new(());

/// The hold on the record, which its reads and writes take as proof.
pub struct Writing {
    held: Option<MutexGuard<'static, ()>>,
    /// Set once a sign-out was kept under the hold, which its server hears
    /// of once the hold ends, as no request waits under it.
    tells: Cell<bool>,
}

pub fn writing() -> Writing {
    Writing {
        held: Some(WRITES.lock().unwrap_or_else(PoisonError::into_inner)),
        tells: Cell::new(false),
    }
}

impl Drop for Writing {
    fn drop(&mut self) {
        drop(self.held.take());
        if self.tells.get() {
            session::end_pending_sign_outs();
        }
    }
}

/// What a sign-in trusts on its server beyond the system's checks. The
/// record writes it as `Written`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Trust {
    /// The system's checks alone.
    #[default]
    None,
    /// The one certificate of this fingerprint, as the player compared it
    /// or a code passed it on, for a server whose own no authority signs.
    Leaf(String),
    /// The authority the server's chain ended in as a phone joined through
    /// a PC that trusts it, which the phone's own checks did not know, for
    /// the certificates it renews, each checked for the server's name.
    Anchor(Anchor),
}

impl Trust {
    /// The fingerprint of the certificate trusted, if one is.
    pub fn leaf(&self) -> Option<&str> {
        match self {
            Self::Leaf(fingerprint) => Some(fingerprint),
            Self::None | Self::Anchor(_) => None,
        }
    }

    /// The authority trusted, if one is.
    pub fn anchor(&self) -> Option<&Anchor> {
        match self {
            Self::Anchor(anchor) => Some(anchor),
            Self::None | Self::Leaf(_) => None,
        }
    }
}

/// What a sign-in trusts as its record writes it.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Written {
    None,
    Leaf(String),
    Anchor(WrittenAnchor),
}

/// An authority as the record writes it.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum WrittenAnchor {
    /// The pin of its key, whose entry keeps the key, and the last second
    /// its certificate is valid.
    Pinned { pin: Pin, until: u64 },
    /// Its key itself, as development builds wrote it before the pin.
    Whole(Anchor),
}

/// The pin of an authority's key, written in base64url without padding.
#[derive(Clone, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
struct Pin([u8; PIN_BYTES]);

impl TryFrom<String> for Pin {
    type Error = String;

    fn try_from(text: String) -> std::result::Result<Self, Self::Error> {
        URL_SAFE_NO_PAD
            .decode(text)
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .map(Self)
            .ok_or_else(|| "an authority's pin that does not read".to_owned())
    }
}

impl From<Pin> for String {
    fn from(pin: Pin) -> Self {
        URL_SAFE_NO_PAD.encode(pin.0)
    }
}

/// The sign-in as the record keeps it, in memory with what it trusts as
/// `Trust`, and in the store as `Written`, so no authority's key goes into
/// it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record<T = Trust> {
    version: u32,
    pub server: String,
    pub trust: T,
    pub username: String,
    account_key: SecretText,
    state: State,
}

impl<T> Record<T> {
    /// The same record trusting `trust`.
    fn with_trust<U>(self, trust: U) -> Record<U> {
        Record {
            version: self.version,
            server: self.server,
            trust,
            username: self.username,
            account_key: self.account_key,
            state: self.state,
        }
    }
}

/// Where the sign-in stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum State {
    /// A step that opens a sign-in went or is about to go.
    Pending(Pending),
    SignedIn(SignedIn),
}

/// A request named before it goes, whose answer is not written yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    pub request_id: RequestId,
    pub step: Step,
    /// The body as it went, which every send carries byte for byte.
    pub body: SecretText,
    /// The recovery key the step makes, shown once it is done.
    pub key_to_show: Option<SecretText>,
}

/// What a pending request does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "route", rename_all = "snake_case")]
pub enum Step {
    /// A new account, whose body its new keys sign.
    SignUp,
    /// The move of an account of 0.7, whose body its new keys sign and its
    /// sign-in of 0.7 proves, with the access token as kept, renewed once
    /// the server refuses it. That sign-in stays until the move came
    /// through.
    Move {
        old_account_id: String,
    },
    /// This device's register, signed over a challenge the login key of
    /// the password fetches for each send.
    Register {
        login_key: SecretText,
    },
    /// A new password the recovery key sets, signed over a challenge the
    /// recovery key's login key fetches for each send. This device then
    /// registers with the login key of the new password.
    Recover {
        recovery_login_key: SecretText,
        login_key: SecretText,
    },
    /// The changes of a signed-in device, signed over a challenge of its
    /// session.
    NewPassword,
    NewRecoveryKey,
    DeleteAccount,
}

/// A sign-in the server opened, with the tokens of its session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct SignedIn {
    account_id: String,
    /// The server's row of this device, which every token is bound to.
    device_id: String,
    access_token: SecretText,
    expires_at: DateTime<Utc>,
    refresh_token: SecretText,
    refresh_expires_at: DateTime<Utc>,
    /// The id of the renewal of these tokens, named before it goes and
    /// kept until its answer was written, so every send of it, also after
    /// a restart, carries the same.
    renewal: Option<RequestId>,
    /// A change of the account named before it goes.
    change: Option<Pending>,
}

impl Record {
    /// The record of the sign-in `stored` with `key`, trusting `trust` on
    /// its server.
    pub fn signed_in(stored: &Stored, key: &AccountKey, trust: Trust) -> Self {
        Self {
            version: SIGN_IN_RECORD_VERSION,
            server: stored.server.clone(),
            trust,
            username: stored.username.clone(),
            account_key: SecretText::from(key.stored().as_str()),
            state: State::SignedIn(SignedIn {
                account_id: stored.account_id.clone(),
                device_id: stored.device_id.clone(),
                access_token: stored.access_token.clone(),
                expires_at: stored.expires_at,
                refresh_token: stored.refresh_token.clone(),
                refresh_expires_at: stored.refresh_expires_at,
                renewal: None,
                change: None,
            }),
        }
    }

    /// The record of a step that opens a sign-in to `server` as `username`
    /// with `key`, trusting `trust` there, before it goes. A move from 0.7
    /// names no account, as its sign-in of 0.7 does.
    pub fn pending(
        server: &str,
        trust: Trust,
        username: &str,
        key: &AccountKey,
        pending: Pending,
    ) -> Self {
        Self {
            version: SIGN_IN_RECORD_VERSION,
            server: server.to_owned(),
            trust,
            username: username.to_owned(),
            account_key: SecretText::from(key.stored().as_str()),
            state: State::Pending(pending),
        }
    }

    /// The same record with the sign-in `stored` that the pending step
    /// opened in place of it.
    #[must_use]
    pub fn opened(&self, stored: &Stored) -> Self {
        Self {
            username: stored.username.clone(),
            state: State::SignedIn(SignedIn {
                account_id: stored.account_id.clone(),
                device_id: stored.device_id.clone(),
                access_token: stored.access_token.clone(),
                expires_at: stored.expires_at,
                refresh_token: stored.refresh_token.clone(),
                refresh_expires_at: stored.refresh_expires_at,
                renewal: None,
                change: None,
            }),
            ..self.clone()
        }
    }

    /// The sign-in as requests use it, None while a step that opens it is
    /// pending.
    pub fn stored(&self) -> Option<Stored> {
        let State::SignedIn(signed_in) = &self.state else {
            return None;
        };
        Some(Stored {
            server: self.server.clone(),
            account_id: signed_in.account_id.clone(),
            username: self.username.clone(),
            device_id: signed_in.device_id.clone(),
            access_token: signed_in.access_token.clone(),
            refresh_token: signed_in.refresh_token.clone(),
            expires_at: signed_in.expires_at,
            refresh_expires_at: signed_in.refresh_expires_at,
        })
    }

    /// The step that opens a sign-in, while it is pending.
    pub fn pending_step(&self) -> Option<&Pending> {
        match &self.state {
            State::Pending(pending) => Some(pending),
            State::SignedIn(_) => None,
        }
    }

    /// The same record naming its account `username`, as the register a
    /// move turns into names the account of the name of 0.7.
    #[must_use]
    pub fn named(&self, username: &str) -> Self {
        Self {
            username: username.to_owned(),
            ..self.clone()
        }
    }

    /// The same record with `pending` in place of the step before.
    #[must_use]
    pub fn with_pending(&self, pending: Pending) -> Self {
        Self {
            state: State::Pending(pending),
            ..self.clone()
        }
    }

    /// The change of the signed-in account named ahead, if one is.
    pub fn change(&self) -> Option<&Pending> {
        match &self.state {
            State::SignedIn(signed_in) => signed_in.change.as_ref(),
            State::Pending(_) => None,
        }
    }

    /// The same sign-in with `change` named ahead, or none.
    #[must_use]
    pub fn with_change(&self, change: Option<Pending>) -> Self {
        self.signed_in_as(|signed_in| SignedIn {
            change,
            ..signed_in.clone()
        })
    }

    /// The same record with the sign-in `make` makes of the one kept, for
    /// a record that is signed in, as the callers know it is.
    fn signed_in_as(&self, make: impl FnOnce(&SignedIn) -> SignedIn) -> Self {
        match &self.state {
            State::SignedIn(signed_in) => Self {
                state: State::SignedIn(make(signed_in)),
                ..self.clone()
            },
            State::Pending(_) => self.clone(),
        }
    }

    pub fn key(&self) -> Result<AccountKey> {
        AccountKey::from_stored(&self.account_key)
            .ok_or_else(|| VaultimeError::Cloud("the kept sign-in holds a damaged key".into()))
    }

    /// The renewal of the tokens named ahead, if one is.
    pub fn renewal(&self) -> Option<&RequestId> {
        match &self.state {
            State::SignedIn(signed_in) => signed_in.renewal.as_ref(),
            State::Pending(_) => None,
        }
    }

    /// The same sign-in with the renewal of `id` named ahead.
    #[must_use]
    pub fn renewing(&self, id: RequestId) -> Self {
        self.signed_in_as(|signed_in| SignedIn {
            renewal: Some(id),
            ..signed_in.clone()
        })
    }

    /// The same sign-in with the tokens of `renewed`, whose renewal ended.
    #[must_use]
    pub fn renewed(&self, renewed: &Stored) -> Self {
        self.signed_in_as(|signed_in| SignedIn {
            access_token: renewed.access_token.clone(),
            expires_at: renewed.expires_at,
            refresh_token: renewed.refresh_token.clone(),
            refresh_expires_at: renewed.refresh_expires_at,
            renewal: None,
            ..signed_in.clone()
        })
    }
}

/// The record, with the sign-in of 0.8 moved into it first when only that
/// is kept.
pub fn read(writing: &Writing) -> Result<Option<Record>> {
    match secure_storage::load_sign_in()?.map(|bytes| parse(&bytes)) {
        Some(Parsed::Reads(record)) => trusting(*record).map(Some),
        Some(Parsed::Newer) => Err(VaultimeError::Cloud(NEWER.into())),
        Some(Parsed::Damaged(error)) => Err(VaultimeError::Cloud(format!(
            "the kept sign-in is damaged: {error}"
        ))),
        None => moved_from_old(writing),
    }
}

/// Whether the store keeps a sign-in that reads, which a new one never
/// takes the place of. One that does not read can be replaced, as nothing
/// could end it.
pub fn reads(writing: &Writing) -> Result<bool> {
    match secure_storage::load_sign_in()?.map(|bytes| parse(&bytes)) {
        Some(Parsed::Reads(_) | Parsed::Newer) => Ok(true),
        Some(Parsed::Damaged(_)) => Ok(false),
        None => Ok(read(writing)?.is_some()),
    }
}

/// The record a sign-out ends, None where none is kept or the one kept
/// does not read, as one of a newer Vaultime or a damaged one, whose token
/// no server could be told. Only a store that does not read fails it, so a
/// sign-out never drops a token its server could hear of.
pub fn to_end(writing: &Writing) -> Result<Option<Record>> {
    match secure_storage::load_sign_in()?.map(|bytes| parse(&bytes)) {
        Some(Parsed::Reads(record)) => trusting(*record).map(Some),
        Some(Parsed::Newer | Parsed::Damaged(_)) => Ok(None),
        None => moved_from_old(writing),
    }
}

/// `written` with what it trusts: an authority by the key its entry keeps
/// where that matches the pin. Only a store that does not read fails it.
fn trusting(written: Record<Written>) -> Result<Record> {
    let trust = match &written.trust {
        Written::None => Trust::None,
        Written::Leaf(fingerprint) => Trust::Leaf(fingerprint.clone()),
        Written::Anchor(WrittenAnchor::Whole(anchor)) => Trust::Anchor(anchor.clone()),
        Written::Anchor(WrittenAnchor::Pinned { pin, until }) => pinned(&pin.0, *until)?,
    };
    Ok(written.with_trust(trust))
}

/// The authority of `pin` whose certificate is valid until `until`, by the
/// key its entry keeps. An entry that is missing or keeps another key
/// leaves the sign-in no authority: it trusts the pin in place of a
/// certificate's fingerprint, which no certificate has, as the pin hashes
/// a key, so a phone trusts nothing beyond its own checks and asks as for
/// a changed certificate, also once the record is written again.
fn pinned(pin: &[u8; PIN_BYTES], until: u64) -> Result<Trust> {
    let kept = secure_storage::load_sign_in_authority()?
        .and_then(|key| Anchor::of_der(&key, until))
        .filter(|anchor| anchor.pin() == *pin);
    if let Some(anchor) = kept {
        return Ok(Trust::Anchor(anchor));
    }
    log::warn!("the key of the authority the sign-in trusts is gone, so it trusts none");
    Ok(Trust::Leaf(colons(pin)))
}

/// What the bytes of a record read as.
enum Parsed {
    Reads(Box<Record<Written>>),
    /// A record in a layout of a newer Vaultime.
    Newer,
    Damaged(serde_json::Error),
}

fn parse(bytes: &[u8]) -> Parsed {
    #[derive(Deserialize)]
    struct Layout {
        version: u32,
    }
    match serde_json::from_slice::<Layout>(bytes) {
        Ok(layout) if layout.version != SIGN_IN_RECORD_VERSION => Parsed::Newer,
        Ok(_) => match serde_json::from_slice(bytes) {
            Ok(record) => Parsed::Reads(Box::new(record)),
            Err(error) => Parsed::Damaged(error),
        },
        Err(error) => Parsed::Damaged(error),
    }
}

/// Bytes up to what one credential holds, never grown, so no copy of a
/// secret is left behind unwiped.
struct Bounded(Zeroizing<Vec<u8>>);

impl io::Write for Bounded {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.0.len() + bytes.len() > CREDENTIAL_MAX_BYTES {
            return Err(io::Error::other(TOO_LONG));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Writes `record` whole, after the key of the authority it trusts, if
/// any. One that would not fit one credential fails before the store hears
/// of it.
pub fn write(_: &Writing, record: &Record) -> Result<()> {
    let trust = match &record.trust {
        Trust::None => Written::None,
        Trust::Leaf(fingerprint) => Written::Leaf(fingerprint.clone()),
        Trust::Anchor(anchor) => Written::Anchor(WrittenAnchor::Pinned {
            pin: Pin(anchor.pin()),
            until: anchor.until(),
        }),
    };
    let mut bytes = Bounded(Zeroizing::new(Vec::with_capacity(CREDENTIAL_MAX_BYTES)));
    serde_json::to_writer(&mut bytes, &record.clone().with_trust(trust)).map_err(|error| {
        if error.is_io() {
            VaultimeError::Invalid(TOO_LONG.into())
        } else {
            VaultimeError::Cloud(format!("failed to keep the sign-in: {error}"))
        }
    })?;
    if let Some(anchor) = record.trust.anchor() {
        keep_key(anchor)?;
    }
    secure_storage::store_sign_in(&bytes.0)
}

/// Puts the key of `anchor` in its entry, unless the entry holds it, as
/// each renewal writes the record again with the same authority.
fn keep_key(anchor: &Anchor) -> Result<()> {
    let key = anchor.der();
    if secure_storage::load_sign_in_authority()?.is_some_and(|kept| *kept == key) {
        return Ok(());
    }
    secure_storage::store_sign_in_authority(&key)
}

/// Deletes the record, what 0.8 kept of a sign-in, which would move in
/// again otherwise, and the key of the record's authority, which no record
/// names then. The secrets go first, so a delete that fails leaves at most
/// a public key.
pub fn clear(_: &Writing) -> Result<()> {
    secure_storage::clear_sign_in()?;
    forget_old()?;
    secure_storage::clear_sign_in_authority()
}

/// Deletes what 0.8 kept of a sign-in.
pub fn forget_old() -> Result<()> {
    secure_storage::clear_account_session()?;
    secure_storage::clear_account_key()
}

/// Moves the sign-in of 0.8 into the record and deletes its entries, once
/// the record reads back. A crash between leaves both, and the record wins.
fn moved_from_old(writing: &Writing) -> Result<Option<Record>> {
    let Some(json) = secure_storage::load_account_session()? else {
        return Ok(None);
    };
    // A Mac reads the entries of 0.8 only once the player let this build
    // in, so they move only in front, and the background waits.
    if cfg!(target_os = "macos") && secure_storage::is_quiet() {
        return Err(secure_storage::locked());
    }
    let old = serde_json::from_str::<Stored>(&json).ok();
    let key = match &old {
        Some(old) => secure_storage::load_account_key(&old.account_id)?
            .and_then(|stored| AccountKey::from_stored(&stored)),
        None => None,
    };
    let (Some(old), Some(key)) = (old, key) else {
        // Nothing opens a sign-in without its key, so it ends here and on
        // its server, once the hold ends, and one that does not read could
        // end nowhere.
        log::warn!("the sign-in of 0.8 has no key that opens it, so it ends");
        forget_old()?;
        if let Ok(old) = serde_json::from_str::<Stored>(&json) {
            session::end_later(
                &old.server,
                "/v2/auth/logout",
                &old.refresh_token,
                old.refresh_expires_at,
            );
            writing.tells.set(true);
        }
        return Ok(None);
    };
    // 0.8 kept the certificate by the address its sign-in names.
    let trust =
        secure_storage::load_server_certificate(&old.server)?.map_or(Trust::None, Trust::Leaf);
    let record = Record::signed_in(&old, &key, trust);
    write(writing, &record)?;
    if let Err(error) = forget_old() {
        log::warn!("the sign-in of 0.8 moved, but its entries stay for now: {error}");
    }
    Ok(Some(record))
}

/// The longest access token a server hands out: its head, its claims with
/// three ids and two times of the most digits, and an HS256 signature, each
/// in base64url, as `ACCESS_TOKEN_MAX_CHARS` in the API's constants works
/// it out.
#[cfg(test)]
fn longest_access_token() -> String {
    let base64 = |bytes: usize| (bytes * 4).div_ceil(3);
    let digits = usize::MAX.ilog10() as usize + 1;
    let claims = r#"{"sub":"","exp":,"iat":,"sid":"","did":""}"#.len() + 3 * 36 + 2 * digits;
    let head = r#"{"typ":"JWT","alg":"HS256"}"#.len();
    "a".repeat(base64(head) + 1 + base64(claims) + 1 + base64(32))
}

/// The longest server address the record takes.
#[cfg(test)]
pub fn longest_address() -> String {
    let start = "https://a.example/";
    format!(
        "{start}{}",
        "p".repeat(crate::constants::SERVER_ADDRESS_MAX_BYTES - start.len())
    )
}

/// Each kind of trust at its longest: a certificate's fingerprint, which
/// the record writes longest, and an authority as large as a phone keeps,
/// whose key waits in its entry.
#[cfg(test)]
pub fn longest_trusts() -> [Trust; 2] {
    [
        // A SHA-256 as pairs of hex digits between colons.
        Trust::Leaf(vec!["AB"; 32].join(":")),
        Trust::Anchor(super::anchor::largest()),
    ]
}

/// A key of an account moved from 0.7, which keeps the key of 0.7 beside
/// its own and so takes the most room.
#[cfg(test)]
pub fn largest_key() -> AccountKey {
    AccountKey::keeping(&[0xA5; crate::constants::ACCOUNT_KEY_BYTES]).unwrap()
}

/// A sign-in with every part at its longest, with `key`, trusting `trust`,
/// and its account named by `username`.
#[cfg(test)]
pub fn largest_signed_in(username: String, key: &AccountKey, trust: Trust) -> Record {
    let stored = Stored {
        server: longest_address(),
        account_id: "0".repeat(36),
        username,
        device_id: "0".repeat(36),
        access_token: longest_access_token().as_str().into(),
        // 32 random bytes in base64url.
        refresh_token: "r".repeat(43).as_str().into(),
        expires_at: DateTime::<Utc>::MAX_UTC,
        refresh_expires_at: DateTime::<Utc>::MAX_UTC,
    };
    Record::signed_in(&stored, key, trust).renewing(RequestId::new().unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::cloud::anchor;
    use crate::cloud::fake::TestAuthority;

    fn signed_in_as(username: String) -> Record {
        let [leaf, _] = longest_trusts();
        largest_signed_in(username, &largest_key(), leaf)
    }

    /// A sign-in trusting the authority of `anchor`.
    fn trusting_authority(anchor: &Anchor) -> Record {
        largest_signed_in("anna".into(), &largest_key(), Trust::Anchor(anchor.clone()))
    }

    #[test]
    fn largest_record_fits() {
        // A name of 0.7 at its longest, 254 letters of four bytes each,
        // beside each trust, the largest authority's key in its entry.
        for trust in longest_trusts() {
            let largest = largest_signed_in("\u{1F600}".repeat(254), &largest_key(), trust);
            write(&writing(), &largest).unwrap();
            assert_eq!(read(&writing()).unwrap(), Some(largest));
        }
    }

    #[test]
    fn leaf_writes_longest_trust() {
        let written = |trust: &Trust| {
            let record = largest_signed_in("anna".into(), &largest_key(), trust.clone());
            write(&writing(), &record).unwrap();
            secure_storage::load_sign_in().unwrap().unwrap().len()
        };
        let [leaf, authority] = longest_trusts();
        assert!(written(&leaf) > written(&authority));
    }

    #[test]
    fn authority_key_kept_beside() {
        // The record names it by its pin, and a read takes it back whole.
        let anchor = anchor::of_root(&TestAuthority::new().root());
        let record = trusting_authority(&anchor);
        write(&writing(), &record).unwrap();
        let kept = secure_storage::load_sign_in().unwrap().unwrap();
        let written: serde_json::Value = serde_json::from_slice(&kept).unwrap();
        assert_eq!(
            written["trust"]["anchor"]["pin"],
            URL_SAFE_NO_PAD.encode(anchor.pin())
        );
        assert!(written["trust"]["anchor"].get("key").is_none(), "{written}");
        assert_eq!(
            *secure_storage::load_sign_in_authority().unwrap().unwrap(),
            anchor.der()
        );
        assert_eq!(read(&writing()).unwrap(), Some(record));
        // A sign-out deletes it with the record.
        clear(&writing()).unwrap();
        assert_eq!(secure_storage::load_sign_in_authority().unwrap(), None);
    }

    #[test]
    fn clear_deletes_public_key_last() {
        // A store that stops at the authority's key has deleted the
        // record and the sign-in of 0.8 with its key.
        let anchor = anchor::of_root(&TestAuthority::new().root());
        write(&writing(), &trusting_authority(&anchor)).unwrap();
        secure_storage::store_account_session("{}").unwrap();
        secure_storage::store_account_key("account-1", "key").unwrap();
        secure_storage::fail_after(3, 1, false);
        clear(&writing()).unwrap_err();
        secure_storage::fail_next(0, false);
        assert_eq!(secure_storage::load_sign_in().unwrap(), None);
        assert!(secure_storage::load_account_session().unwrap().is_none());
        assert!(
            secure_storage::load_account_key("account-1")
                .unwrap()
                .is_none()
        );
        assert!(secure_storage::load_sign_in_authority().unwrap().is_some());
    }

    #[test]
    fn missing_authority_key_trusts_none() {
        // Gone, or another authority's: the pin as a fingerprint no
        // certificate has, also once the record is written again.
        let anchor = anchor::of_root(&TestAuthority::new().root());
        let lost = Trust::Leaf(colons(&anchor.pin()));
        let other = anchor::of_root(&TestAuthority::new().root());
        for replace in [None, Some(other.der())] {
            write(&writing(), &trusting_authority(&anchor)).unwrap();
            match &replace {
                Some(key) => secure_storage::store_sign_in_authority(key).unwrap(),
                None => secure_storage::clear_sign_in_authority().unwrap(),
            }
            let kept = read(&writing()).unwrap().unwrap();
            assert_eq!(kept.trust, lost);
            write(&writing(), &kept).unwrap();
            assert_eq!(read(&writing()).unwrap().unwrap().trust, lost);
        }
    }

    #[test]
    fn renewal_keeps_authority_key() {
        // Writes after the first leave the entry alone, so the second
        // write the store takes is the record's.
        let anchor = anchor::of_root(&TestAuthority::new().root());
        let record = trusting_authority(&anchor);
        write(&writing(), &record).unwrap();
        secure_storage::fail_after(1, 1, false);
        let renewed = record.renewing(RequestId::new().unwrap());
        write(&writing(), &renewed).unwrap();
        secure_storage::fail_next(0, false);
        assert_eq!(read(&writing()).unwrap(), Some(renewed));
    }

    #[test]
    fn whole_authority_still_reads() {
        // As development builds wrote it before the pin, with no entry.
        let anchor = anchor::of_root(&TestAuthority::new().root());
        write(&writing(), &trusting_authority(&anchor)).unwrap();
        let mut written: serde_json::Value =
            serde_json::from_slice(&secure_storage::load_sign_in().unwrap().unwrap()).unwrap();
        written["trust"]["anchor"] = serde_json::to_value(&anchor).unwrap();
        secure_storage::store_sign_in(&serde_json::to_vec(&written).unwrap()).unwrap();
        secure_storage::clear_sign_in_authority().unwrap();
        assert_eq!(
            read(&writing()).unwrap().unwrap().trust,
            Trust::Anchor(anchor)
        );
    }

    #[test]
    fn too_long_record_refused() {
        // Control characters take six bytes each in JSON.
        let kept = signed_in_as("anna".into());
        write(&writing(), &kept).unwrap();
        let error = write(&writing(), &signed_in_as("\u{1}".repeat(254))).unwrap_err();
        assert!(error.to_string().contains("does not fit"), "{error}");
        assert_eq!(read(&writing()).unwrap(), Some(kept));
    }

    #[test]
    fn newer_record_stays() {
        let newer = br#"{"version":2,"anything":"else"}"#;
        secure_storage::store_sign_in(newer).unwrap();
        let error = read(&writing()).unwrap_err();
        assert!(error.to_string().contains("newer Vaultime"), "{error}");
        assert!(reads(&writing()).unwrap());
        secure_storage::store_sign_in(b"{}").unwrap();
        assert!(!reads(&writing()).unwrap());
    }
}
