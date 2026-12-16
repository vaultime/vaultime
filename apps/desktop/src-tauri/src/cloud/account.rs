// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Signing up, in and out, and the changes a signed-in device makes to its
//! account. Each takes what the player typed and keeps the sign-in in the
//! credential store, and the page learns only whether it worked. Every
//! change the server keeps is signed with the account key.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::json;
use zeroize::Zeroizing;

use super::client::{Answer, Change, Once, Refusal, RequestId, Server};
use super::keys::{
    AccountKey, KdfSettings, KdfWire, PasswordKeys, RecoveryKey, SecretHex, stretch,
};
use super::record::{Pending, Record, Step};
use super::session::{self, Online, Stored, Tokens};
use super::tags::Tags;
use crate::backup::crypto::seal_pc_name;
#[cfg(unix)]
use crate::constants::PRIVATE_FILE_MODE;
use crate::constants::{
    BACKUP_KEY_BYTES, CLOUD_BACKUP_LIST_MAX_BYTES, MIN_PASSWORD_CHARS, MIN_PASSWORD_DISTINCT_CHARS,
    SIGNUP_CODE_MAX_BYTES,
};
use crate::error::{Result, VaultimeError};
use crate::hex;
use crate::secure_storage::{self, SecretText};

/// This device as it names itself to the server.
pub struct ThisDevice {
    /// The id this install registers with, the same on every sign-in.
    pub client_device_id: String,
    /// The name the player gave it, sealed so only the account's devices
    /// read it.
    pub name: Option<String>,
}

#[derive(Serialize)]
struct DeviceBody {
    /// The id's tag, see `tags`.
    client_device_id: String,
    device_name: &'static str,
    platform: &'static str,
    app_version: &'static str,
    sealed_name: Option<String>,
}

impl ThisDevice {
    fn body(&self, key: &AccountKey) -> Result<DeviceBody> {
        Ok(DeviceBody {
            client_device_id: Tags::of(key).tag(&self.client_device_id),
            device_name: plain_label(),
            platform: std::env::consts::OS,
            app_version: env!("CARGO_PKG_VERSION"),
            sealed_name: self
                .name
                .as_deref()
                .map(|name| seal_pc_name(name, &key.names_key()))
                .transpose()?,
        })
    }
}

/// What the server shows for a device whose name the reader cannot open.
fn plain_label() -> &'static str {
    plain_label_for(std::env::consts::OS)
}

/// The same for a device of `platform`, as a phone that joins by QR code.
pub(super) fn plain_label_for(platform: &str) -> &'static str {
    match platform {
        "windows" => "Vaultime Windows Desktop",
        "linux" => "Vaultime Linux Desktop",
        "macos" => "Vaultime macOS Desktop",
        "android" => "Vaultime Android Phone",
        _ => "Vaultime Desktop",
    }
}

#[derive(Deserialize)]
pub(super) struct SessionReply {
    #[serde(flatten)]
    pub(super) tokens: Tokens,
    pub(super) account: AccountReply,
    pub(super) device: DeviceReply,
}

#[derive(Deserialize)]
pub(super) struct AccountReply {
    pub(super) id: String,
    pub(super) username: String,
}

#[derive(Deserialize)]
pub(super) struct DeviceReply {
    pub(super) id: String,
    pub(super) client_device_id: String,
}

#[derive(Deserialize)]
struct SignInReply {
    challenge: String,
    password_wrap: String,
    key_id: String,
}

#[derive(Deserialize)]
struct RecoveryReply {
    challenge: String,
    recovery_wrap: String,
    key_id: String,
}

/// A new password: how it is stretched, its login key and the account key
/// it wraps.
#[derive(Serialize)]
struct NewPassword {
    kdf: KdfWire,
    login_key: SecretHex,
    password_wrap: String,
    sign_out_others: bool,
}

impl NewPassword {
    /// The new password with the keys it gives and how it was stretched.
    fn with_keys(
        password: &str,
        key: &AccountKey,
        sign_out_others: bool,
    ) -> Result<(Self, PasswordKeys, KdfSettings)> {
        if let Some(problem) = new_password_problem(password) {
            return Err(VaultimeError::Invalid(problem));
        }
        let settings = KdfSettings::new()?;
        let keys = stretch(password, &settings)?;
        let new = Self {
            kdf: settings.wire(),
            login_key: SecretHex::of(&keys.login_key),
            password_wrap: key.wrap_with_password(&keys, &settings)?,
            sign_out_others,
        };
        Ok((new, keys, settings))
    }
}

/// What proves to the server that the player knows the current password
/// and that a change of keys wraps the account's key.
#[derive(Serialize)]
struct Proof {
    current_login_key: SecretHex,
    key_id: String,
}

impl Proof {
    /// The proof of `password`, stretched as the server says the account's
    /// current password is.
    fn of(online: &Online, password: &str) -> Result<Self> {
        let username = online.tokens().username;
        let wire: KdfWire = online.server.call(
            Method::POST,
            "/v2/auth/params",
            None,
            Some(&json!({ "username": username })),
        )?;
        let keys = stretch(password, &KdfSettings::from_wire(&wire)?)?;
        Ok(Self {
            current_login_key: SecretHex::of(&keys.login_key),
            key_id: online.key.key_id(),
        })
    }
}

/// A change of keys with its proof.
#[derive(Serialize)]
struct Proven<T: Serialize> {
    #[serde(flatten)]
    change: T,
    #[serde(flatten)]
    proof: Proof,
}

#[derive(Serialize)]
struct LogIn<'a> {
    username: &'a str,
    login_key: SecretHex,
}

/// The recovery key's login key, which the server answers with the account
/// key wrapped by the recovery key.
#[derive(Serialize)]
struct RecoveryProbe<'a> {
    username: &'a str,
    recovery_login_key: SecretHex,
}

#[derive(Serialize)]
struct NewRecovery {
    recovery_login_key: SecretHex,
    recovery_wrap: String,
}

/// Why a new password would be easy to guess, if it would.
pub fn new_password_problem(password: &str) -> Option<String> {
    let mut chars: Vec<char> = password.chars().collect();
    let count = chars.len();
    chars.sort_unstable();
    chars.dedup();
    if count < MIN_PASSWORD_CHARS {
        Some(format!(
            "use at least {MIN_PASSWORD_CHARS} characters for the password. This one has {count}."
        ))
    } else if chars.len() < MIN_PASSWORD_DISTINCT_CHARS {
        Some("this password repeats too few characters. Use more different ones.".into())
    } else {
        None
    }
}

/// Shown when a step is not finished, as its answer got lost.
const UNFINISHED: &str = "the server's answer got lost, so this is not finished yet. Pick \
    Finish on the Cloud page once the server answers, also after a restart.";

/// Shown when the server ended this device's sign-in while its deletion
/// of the account was not finished.
const DELETE_SIGNED_OUT: &str = concat!(
    "the server ended the sign-in of this ",
    device!(),
    " before Vaultime heard whether it deleted the account. Sign in to see whether it is ",
    "still there."
);

/// Shown when the server ended this device's sign-in while a change of the
/// account was not finished.
const CHANGE_SIGNED_OUT: &str = concat!(
    "the server ended the sign-in of this ",
    device!(),
    " before Vaultime heard whether the change went through. Sign in again to see."
);

/// Shown for a sign-up code longer than the app sends.
const CODE_TOO_LONG: &str = concat!(
    "this sign-up code is too long to keep on this ",
    device!(),
    " while the server answers."
);

/// The label a new account's keys sign the body of a sign-up under. Same
/// as in the API.
const SIGN_UP_LABEL: &str = "vaultime signup v1";

/// The label a new account's keys sign the body of a move from 0.7 under.
/// Same as in the API.
const MOVE_LABEL: &str = "vaultime upgrade v1";

/// A recovery key to show once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct ShownKey {
    pub key: String,
}

impl ShownKey {
    fn of(recovery: &RecoveryKey) -> Self {
        Self {
            key: String::clone(&recovery.display()),
        }
    }
}

/// What a step that is not finished does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub enum PendingKind {
    SignUp,
    Move,
    SignIn,
    Recover,
    NewPassword,
    NewRecoveryKey,
    DeleteAccount,
}

impl PendingKind {
    fn of(step: &Step) -> Self {
        match step {
            Step::SignUp => Self::SignUp,
            Step::Move { .. } => Self::Move,
            Step::Register { .. } => Self::SignIn,
            Step::Recover { .. } => Self::Recover,
            Step::NewPassword => Self::NewPassword,
            Step::NewRecoveryKey => Self::NewRecoveryKey,
            Step::DeleteAccount => Self::DeleteAccount,
        }
    }
}

/// A step the sign-in record names that is not finished yet, which Finish
/// takes up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct PendingStep {
    pub step: PendingKind,
    pub server: String,
    pub username: String,
}

/// The step the sign-in record names that is not finished yet, if any.
pub fn pending() -> Result<Option<PendingStep>> {
    Ok(session::kept_record()?.and_then(|kept| {
        let pending = kept.pending_step().or(kept.change())?;
        // A move names its account by the sign-in of 0.7.
        let username = match &pending.step {
            Step::Move { .. } => old_session()
                .ok()
                .flatten()
                .map_or_else(String::new, |old| old.user.username),
            _ => kept.username.clone(),
        };
        Some(PendingStep {
            step: PendingKind::of(&pending.step),
            server: kept.server.clone(),
            username,
        })
    }))
}

/// Finishes the step the sign-in record names: sends it again under its id,
/// which a server answers with what it answered the first time, if the
/// step came through then. Returns the recovery key it makes, to show once.
pub fn finish(device: &ThisDevice) -> Result<Option<ShownKey>> {
    match session::kept_record()? {
        Some(kept) => finish_kept(&kept, device),
        None => Ok(None),
    }
}

/// `finish` for the step `kept` names.
fn finish_kept(kept: &Record, device: &ThisDevice) -> Result<Option<ShownKey>> {
    if let Some(pending) = kept.pending_step().cloned() {
        let shown = shown_of(&pending);
        let at_hand = AtHand {
            resent: true,
            ..AtHand::default()
        };
        finish_sign_in(kept, pending, at_hand, device)?;
        return Ok(shown);
    }
    let Some(change) = kept.change().cloned() else {
        return Ok(None);
    };
    // With the token it went with, renewed only once the server refuses
    // it, as a server that made it answers by what it kept, also once the
    // token ran out or a deletion ended the sign-in.
    finish_change(&Online::open_as_kept()?, change, true)
}

/// Finishes by itself the step the sign-in record names when it shows
/// nothing once done, as a sign-in, a password set with the recovery key, a
/// new password or a deletion, so a step whose answer got lost never holds
/// backups up until the player picks Finish. A step that makes a recovery
/// key waits for Finish, which shows it. Returns what it finished.
pub fn finish_quietly(device: &ThisDevice) -> Result<Option<PendingKind>> {
    let Some(kept) = session::kept_record()? else {
        return Ok(None);
    };
    let Some(waiting) = kept.pending_step().or(kept.change()) else {
        return Ok(None);
    };
    if waiting.key_to_show.is_some() {
        return Ok(None);
    }
    let finished = PendingKind::of(&waiting.step);
    // The very step read here, never one the player began since.
    finish_kept(&kept, device)?;
    Ok(Some(finished))
}

/// The recovery key `pending` makes, to show once it is done.
fn shown_of(pending: &Pending) -> Option<ShownKey> {
    pending.key_to_show.as_ref().map(|key| ShownKey {
        key: key.to_string(),
    })
}

/// What the first send of a step has at hand, which a later one fetches.
#[derive(Default)]
struct AtHand {
    /// A challenge the sign-in or the recovery handed out.
    challenge: Option<String>,
    /// The access token of the sign-in of 0.7, renewed for the move.
    old_access_token: Option<SecretText>,
    /// Whether the step goes again from the record, as at Finish, after a
    /// send whose answer got lost.
    resent: bool,
}

/// How a request whose answer the server keeps ended.
enum Ended<T> {
    Done(T),
    /// The server refused it for good and made nothing.
    Refused(Refusal),
}

/// What `once` says of a request whose answer the server keeps, failing
/// while it is not finished: its answer got lost, or the server turned it
/// down for now.
fn ended<T>(once: Once<T>) -> Result<Ended<T>> {
    match once {
        Once::Answered(Ok(answer)) => Ok(Ended::Done(answer)),
        Once::Answered(Err(refusal)) if refusal.is_final() => Ok(Ended::Refused(refusal)),
        Once::Answered(Err(refusal)) => Err(refusal.into_error()),
        Once::Lost(error) => {
            log::warn!("the answer to a step got lost: {error}");
            Err(VaultimeError::Offline(UNFINISHED.into()))
        }
    }
}

/// Names `pending`, a step that opens a sign-in to `server` as `username`
/// with `key`, in the sign-in record before it goes, then sends it.
fn open(
    server: &Server,
    username: &str,
    key: &AccountKey,
    pending: Pending,
    at_hand: AtHand,
    device: &ThisDevice,
) -> Result<()> {
    // Told in the background, as a sign-in may follow one ended before.
    session::end_pending_sign_outs();
    let record = Record::pending(
        server.address(),
        server.trust(),
        username,
        key,
        pending.clone(),
    );
    session::begin(&record)?;
    finish_sign_in(&record, pending, at_hand, device)
}

/// Sends `pending`, the step of `kept` that opens a sign-in, under its id
/// and puts the sign-in it opened in place of it. A step the server refused
/// for good goes from the record.
fn finish_sign_in(
    kept: &Record,
    pending: Pending,
    at_hand: AtHand,
    device: &ThisDevice,
) -> Result<()> {
    let server = Server::trusting(&kept.server, &kept.trust)?;
    let key = kept.key()?;
    let signer = key.signing_key();
    let id = pending.request_id.clone();
    let resent = at_hand.resent;
    let body = pending.body.as_bytes().to_vec();
    let sent = match &pending.step {
        Step::SignUp => {
            let change = Change::named(id.clone(), Method::POST, "/v2/auth/signup", body)
                .signed_by_keys(SIGN_UP_LABEL, &signer);
            server.send_change::<SessionReply>(&change, None)?
        }
        Step::Move { old_account_id } => {
            let change = Change::named(id.clone(), Method::POST, "/v2/auth/upgrade", body)
                .signed_by_keys(MOVE_LABEL, &signer);
            let kept_token = match at_hand.old_access_token {
                Some(token) => Some(token),
                None => old_session()?.and_then(|old| old.access_token),
            };
            let first = match kept_token {
                Some(token) => match server.send_change::<SessionReply>(&change, Some(&token))? {
                    Once::Answered(Err(refusal)) if refusal.status == StatusCode::UNAUTHORIZED => {
                        None
                    }
                    sent => Some(sent),
                },
                None => None,
            };
            match first {
                Some(sent) => sent,
                None => match renewed_for_move(&server)? {
                    Some(token) => server.send_change(&change, Some(&token))?,
                    None => return moved_before(kept, &server, &pending, old_account_id, device),
                },
            }
        }
        Step::Register { login_key } => {
            let change = Change::named(id.clone(), Method::POST, "/v2/devices/register", body);
            let mut first = at_hand.challenge;
            server.send_signed::<SessionReply>(&change, None, &signer, || match first.take() {
                Some(challenge) => Ok(challenge),
                None => Ok(logged_in(&server, &kept.username, login_key)?.challenge),
            })?
        }
        Step::Recover {
            recovery_login_key,
            login_key,
        } => {
            let change = Change::named(id.clone(), Method::POST, "/v2/auth/recover/password", body);
            let mut first = at_hand.challenge;
            let sent = server.send_signed::<()>(&change, None, &signer, || match first.take() {
                Some(challenge) => Ok(challenge),
                None => Ok(recovery_reply(&server, &kept.username, recovery_login_key)?.challenge),
            })?;
            return match ended(sent)? {
                // With the login key of the new password.
                Ended::Done(()) => register_next(
                    kept,
                    &id,
                    (&kept.username, login_key.clone()),
                    None,
                    None,
                    device,
                ),
                Ended::Refused(refusal) => refused(&id, refusal),
            };
        }
        Step::NewPassword | Step::NewRecoveryKey | Step::DeleteAccount => {
            return Err(VaultimeError::Cloud(
                "the kept sign-in names a change where a sign-in belongs".into(),
            ));
        }
    };
    match ended(sent)? {
        Ended::Done(reply) => {
            let opened = stored_of(&server, reply);
            if !session::complete(&id, |kept| Some(kept.opened(&opened)))? {
                // A Finish beside this one kept the same answer, which the
                // server handed to both, and may have renewed it since.
                if session::kept()?.is_some_and(|now| {
                    now.account_id == opened.account_id && now.device_id == opened.device_id
                }) {
                    return Ok(());
                }
                // A sign-out or another step took its place meanwhile.
                session::end_through(&server, &opened.refresh_token, opened.refresh_expires_at);
                return Err(VaultimeError::Invalid(session::STEP_LEFT.into()));
            }
            if let Step::Move { old_account_id } = &pending.step {
                forget_old(old_account_id);
            }
            crate::backup::folder::forget_shared();
            Ok(())
        }
        Ended::Refused(refusal)
            if pending.step == Step::SignUp
                && (resent || refusal.status == StatusCode::CONFLICT) =>
        {
            made_before(kept, &server, &pending, refusal, device)
        }
        Ended::Refused(refusal) => refused(&id, refusal),
    }
}

/// A sign-up the server refused for good where it may have made the
/// account already: one whose name the server says is taken, or one sent
/// again, which a server that no longer keeps the answer it gave the first
/// time refuses as it would a new one, as once its sign-ups closed, its
/// code changed or its cap filled. The login key of the sign-up's body
/// opens the account's key only for the account this sign-up made, which
/// this device then registers with, showing the recovery key the account
/// was made with. Otherwise the refusal stands, and the sign-up goes.
fn made_before(
    kept: &Record,
    server: &Server,
    pending: &Pending,
    taken: Refusal,
    device: &ThisDevice,
) -> Result<()> {
    let id = &pending.request_id;
    let key = kept.key()?;
    let login_key = sent_login_key(pending)?;
    let reply = match logged_in(server, &kept.username, &login_key) {
        Ok(reply) if reply.key_id == key.key_id() => reply,
        Ok(_) | Err(VaultimeError::Invalid(_)) => return refused(id, taken),
        Err(error) => return Err(error),
    };
    let key_to_show = pending.key_to_show.clone();
    register_next(
        kept,
        id,
        (&kept.username, login_key),
        key_to_show,
        Some(reply.challenge),
        device,
    )
}

/// A move sent again once the server ended the sign-in of 0.7, as it does
/// when the move came through, also once it no longer keeps that answer.
/// The login key of the move's new password opens the account's key only
/// once this move came through, and this device then registers with it,
/// as the account of the name of 0.7, showing the recovery key the move
/// made. Otherwise the move goes, as the sign-in it needs is gone. The
/// sign-in of 0.7 stays until then, as it names the account.
fn moved_before(
    kept: &Record,
    server: &Server,
    pending: &Pending,
    old_account_id: &str,
    device: &ThisDevice,
) -> Result<()> {
    let id = &pending.request_id;
    let gone = |id: &RequestId| -> Result<()> {
        forget_old(old_account_id);
        session::complete(id, |_| None)?;
        Err(VaultimeError::SignedOut(OLD_SIGN_IN_GONE.into()))
    };
    let Some(old) = old_session()? else {
        return gone(id);
    };
    let key = kept.key()?;
    let login_key = sent_login_key(pending)?;
    let reply = match logged_in(server, &old.user.username, &login_key) {
        Ok(reply) if reply.key_id == key.key_id() => reply,
        Ok(_) | Err(VaultimeError::Invalid(_)) => return gone(id),
        Err(error) => return Err(error),
    };
    let key_to_show = pending.key_to_show.clone();
    let registering = register_next(
        kept,
        id,
        (&old.user.username, login_key),
        key_to_show,
        Some(reply.challenge),
        device,
    );
    // The register is named in the record by now, also where it failed.
    if session::kept_record()?
        .is_none_or(|now| now.pending_step().is_none_or(|step| step.request_id != *id))
    {
        forget_old(old_account_id);
    }
    registering
}

/// The login key the body of `pending`, a sign-up, a move or a new
/// password, sent.
fn sent_login_key(pending: &Pending) -> Result<SecretText> {
    #[derive(Deserialize)]
    struct Sent {
        login_key: SecretText,
    }
    serde_json::from_str::<Sent>(&pending.body)
        .map(|sent| sent.login_key)
        .map_err(|error| VaultimeError::Cloud(format!("the kept step is damaged: {error}")))
}

/// Lets go of the step of `id` the server refused for good, failing with
/// what it said.
fn refused(id: &RequestId, refusal: Refusal) -> Result<()> {
    session::complete(id, |_| None)?;
    Err(refusal.into_error())
}

/// The access token of the sign-in of 0.7 for a move sent again, renewed
/// with its refresh token, or None once that sign-in is gone, as the server
/// ends it when the move came through.
fn renewed_for_move(server: &Server) -> Result<Option<SecretText>> {
    match old_session()? {
        Some(old) => renewed_old(server, &old),
        None => Ok(None),
    }
}

/// Puts this device's register as the account `username` with
/// `login_key` in the record in place of the step of `id`, which the server
/// took, as a step of its own, then sends it, signed over `challenge` when
/// one is at hand. The register shows `key_to_show` once it is done.
fn register_next(
    kept: &Record,
    id: &RequestId,
    (username, login_key): (&str, SecretText),
    key_to_show: Option<SecretText>,
    challenge: Option<String>,
    device: &ThisDevice,
) -> Result<()> {
    let key = kept.key()?;
    let register = Pending {
        request_id: RequestId::new()?,
        step: Step::Register { login_key },
        body: json_text(&device.body(&key)?)?,
        key_to_show,
    };
    let next = |kept: &Record| kept.with_pending(register.clone()).named(username);
    if !session::complete(id, |kept| Some(next(kept)))? {
        return Err(VaultimeError::Invalid(session::STEP_LEFT.into()));
    }
    let at_hand = AtHand {
        challenge,
        ..AtHand::default()
    };
    finish_sign_in(&next(kept), register, at_hand, device)
}

/// The sign-in a server opened with `reply`.
pub(super) fn stored_of(server: &Server, reply: SessionReply) -> Stored {
    Stored {
        server: server.address().to_owned(),
        account_id: reply.account.id,
        username: reply.account.username,
        device_id: reply.device.id,
        access_token: reply.tokens.access_token,
        refresh_token: reply.tokens.refresh_token,
        expires_at: reply.tokens.expires_at,
        refresh_expires_at: reply.tokens.refresh_expires_at,
    }
}

/// `value` as the JSON a body carries, wiped once dropped.
fn json_text(value: &impl Serialize) -> Result<SecretText> {
    serde_json::to_string(value)
        .map(|text| SecretText::from(Zeroizing::new(text)))
        .map_err(|error| VaultimeError::Cloud(format!("failed to write a request: {error}")))
}

/// `bytes` as the hex the record keeps of a key, wiped once dropped.
fn hex_text(bytes: &[u8]) -> SecretText {
    SecretText::from(Zeroizing::new(hex::encode(bytes)))
}

/// Names the change `step` with `body` of the signed-in account in the
/// sign-in record before it goes, then sends it.
fn change(
    online: &Online,
    step: Step,
    body: &impl Serialize,
    key_to_show: Option<SecretText>,
) -> Result<Option<ShownKey>> {
    let change = Pending {
        request_id: RequestId::new()?,
        step,
        body: json_text(body)?,
        key_to_show,
    };
    session::begin_change(&online.account_id, &change)?;
    finish_change(online, change, false)
}

/// Sends `change`, the change the sign-in record names, under its id,
/// signed over a challenge for each send, and lets go of it once the server
/// answered. `resent` says it goes again from the record, as at Finish.
fn finish_change(online: &Online, change: Pending, resent: bool) -> Result<Option<ShownKey>> {
    let (method, path) = match change.step {
        Step::NewPassword => (Method::POST, "/v2/account/password"),
        Step::NewRecoveryKey => (Method::POST, "/v2/account/recovery"),
        Step::DeleteAccount => (Method::DELETE, "/v2/account"),
        _ => {
            return Err(VaultimeError::Cloud(
                "the kept sign-in names a sign-in where a change belongs".into(),
            ));
        }
    };
    let id = change.request_id.clone();
    let sent = Change::named(id.clone(), method, path, change.body.as_bytes().to_vec());
    let deletion = change.step == Step::DeleteAccount;
    let once = match online.account_change::<()>(&sent) {
        // The server ended the sign-in, as a deletion that went through
        // does, so only an answer it kept tells how the change went.
        Err(VaultimeError::SignedOut(_)) => {
            let token = online.tokens().access_token;
            match online.server.kept_answer::<()>(&sent, &token) {
                Ok(Some(())) => Once::Answered(Ok(())),
                kept => {
                    if let Err(error) = kept {
                        log::warn!("could not ask for the answer of a change: {error}");
                    }
                    if let Err(error) = session::complete(&id, |_| None) {
                        log::warn!("the sign-in the server ended was not forgotten: {error}");
                    }
                    let text = if deletion {
                        DELETE_SIGNED_OUT
                    } else {
                        CHANGE_SIGNED_OUT
                    };
                    return Err(VaultimeError::SignedOut(text.into()));
                }
            }
        }
        other => other?,
    };
    let done = |kept: &Record| Some(kept.with_change(None));
    match ended(once)? {
        Ended::Done(()) if deletion => {
            // The server holds nothing of it anymore, so a sign-in kept by
            // mistake is refused and forgotten at its next use.
            if let Err(error) = session::complete(&id, |_| None) {
                log::warn!("the account is deleted, but its sign-in was not forgotten: {error}");
            }
            Ok(None)
        }
        Ended::Done(()) => {
            // One the store did not let go of goes again at Finish, which
            // the server answers as now.
            if let Err(error) = session::complete(&id, done) {
                log::warn!("the change went through, but the record still names it: {error}");
            }
            Ok(shown_of(&change))
        }
        Ended::Refused(refusal) => {
            if resent
                && change.step == Step::NewPassword
                && refusal.status == StatusCode::FORBIDDEN
                && new_password_took(online, &change)?
            {
                if let Err(error) = session::complete(&id, done) {
                    log::warn!("the new password holds, but the record still names it: {error}");
                }
                return Ok(None);
            }
            session::complete(&id, done)?;
            Err(refusal.into_error())
        }
    }
}

/// Whether the new password of `change`, a change sent again, holds on the
/// server: the old one proves nothing once the server let the answer go,
/// which it kept for a day, so it refuses the proof though the change came
/// through. The new password's login key opens the account's key only
/// then.
fn new_password_took(online: &Online, change: &Pending) -> Result<bool> {
    let login_key = sent_login_key(change)?;
    match logged_in(&online.server, &online.tokens().username, &login_key) {
        Ok(reply) => Ok(reply.key_id == online.key.key_id()),
        Err(VaultimeError::Invalid(_)) => Ok(false),
        Err(error) => Err(error),
    }
}

/// The keys of a new account, made once.
struct NewAccount {
    key: AccountKey,
    recovery: RecoveryKey,
    settings: KdfSettings,
    keys: PasswordKeys,
}

impl NewAccount {
    fn new(password: &str, legacy: Option<&[u8; BACKUP_KEY_BYTES]>) -> Result<Self> {
        if let Some(problem) = new_password_problem(password) {
            return Err(VaultimeError::Invalid(problem));
        }
        let settings = KdfSettings::new()?;
        Ok(Self {
            keys: stretch(password, &settings)?,
            settings,
            key: match legacy {
                Some(legacy) => AccountKey::keeping(legacy)?,
                None => AccountKey::new()?,
            },
            recovery: RecoveryKey::new()?,
        })
    }

    fn body(&self, device: &ThisDevice) -> Result<NewKeys> {
        Ok(NewKeys {
            kdf: self.settings.wire(),
            login_key: SecretHex::of(&self.keys.login_key),
            recovery_login_key: SecretHex::of(&*self.recovery.login_key()),
            password_wrap: self.key.wrap_with_password(&self.keys, &self.settings)?,
            recovery_wrap: self.key.wrap_with_recovery(&self.recovery)?,
            key_id: self.key.key_id(),
            signing_key: hex::encode(self.key.signing_key().verifying_key().as_bytes()),
            device: device.body(&self.key)?,
        })
    }

    /// The step of this account with `body`, its recovery key to show.
    fn pending(&self, step: Step, body: &impl Serialize) -> Result<Pending> {
        Ok(Pending {
            request_id: RequestId::new()?,
            step,
            body: json_text(body)?,
            key_to_show: Some(SecretText::from(self.recovery.display())),
        })
    }
}

/// Makes an account with new keys and signs this device in. Returns the
/// recovery key to show once. A sign-up whose answer got lost stays in the
/// sign-in record, and Finish sends it again under its id.
pub fn sign_up(
    address: &str,
    username: &str,
    password: &str,
    signup_code: Option<&str>,
    device: &ThisDevice,
) -> Result<ShownKey> {
    session::may_begin()?;
    let server = Server::new(address)?;
    server.require_replay()?;
    let username = username.trim();
    let signup_code = signup_code.map(str::trim).filter(|code| !code.is_empty());
    if signup_code.is_some_and(|code| code.len() > SIGNUP_CODE_MAX_BYTES) {
        return Err(VaultimeError::Invalid(CODE_TOO_LONG.into()));
    }
    let account = NewAccount::new(password, None)?;
    let body = SignUp {
        keys: account.body(device)?,
        username,
        signup_code,
    };
    let pending = account.pending(Step::SignUp, &body)?;
    open(
        &server,
        username,
        &account.key,
        pending,
        AtHand::default(),
        device,
    )?;
    Ok(ShownKey::of(&account.recovery))
}

/// The keys of a new account, as a sign-up and a move from 0.7 send them.
#[derive(Serialize)]
struct NewKeys {
    kdf: KdfWire,
    login_key: SecretHex,
    recovery_login_key: SecretHex,
    password_wrap: String,
    recovery_wrap: String,
    key_id: String,
    signing_key: String,
    device: DeviceBody,
}

#[derive(Serialize)]
struct SignUp<'a> {
    #[serde(flatten)]
    keys: NewKeys,
    username: &'a str,
    signup_code: Option<&'a str>,
}

#[derive(Serialize)]
struct Upgrade<'a> {
    #[serde(flatten)]
    keys: NewKeys,
    old_password: &'a str,
}

/// The sign-in of 0.7 an install keeps until its account moves.
#[derive(Deserialize)]
struct OldSession {
    server: String,
    /// What a move sent again tries first, as a server that took it
    /// answers by what it kept also once the token ran out.
    #[serde(default)]
    access_token: Option<SecretText>,
    refresh_token: SecretText,
    user: OldUser,
}

#[derive(Deserialize)]
struct OldUser {
    id: String,
    #[serde(default, alias = "email")]
    username: String,
}

/// An account of 0.7 this install is still signed in to, which can move to
/// the keys of 0.8.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct OldAccount {
    pub server: String,
    pub username: String,
    /// Whether this install holds the account's 0.7 backup key, which the
    /// move takes along. Without it the backup passphrase comes first.
    pub has_backup_key: bool,
}

/// Shown when the sign-in of 0.7 on this PC no longer works.
const OLD_SIGN_IN_GONE: &str = concat!(
    "the sign-in of the older Vaultime on this ",
    device!(),
    " no longer works. The account moved from another device, or the sign-in ran out. ",
    "Sign in with the account's new password, or make a new account."
);

fn old_session() -> Result<Option<OldSession>> {
    Ok(secure_storage::load_cloud_session()?.and_then(|json| serde_json::from_str(&json).ok()))
}

pub fn old_account() -> Result<Option<OldAccount>> {
    let Some(old) = old_session()? else {
        return Ok(None);
    };
    let has_backup_key =
        Zeroizing::new(secure_storage::find_cloud_backup_key(&old.user.id)?).is_some();
    Ok(Some(OldAccount {
        server: old.server,
        username: old.user.username,
        has_backup_key,
    }))
}

/// Shown when the move has no password of 0.7 to prove.
const OLD_PASSWORD_MISSING: &str = "enter the password you signed in with on the older Vaultime.";

/// Shown when the move would leave the account's older backups behind.
const OLD_BACKUP_KEY_MISSING: &str = "this account has backups from the older Vaultime. \
    Enter the backup passphrase you used for them, so they move along.";

/// Moves the account this install is signed in to with 0.7 to the keys of
/// 0.8, with its password of 0.7, which the server checks against the hash
/// it kept, and a new password, and signs this device in. The account's 0.7
/// backup key comes along inside the new wraps, so its older backups still
/// open: the one this install keeps, else the one of `old_passphrase`,
/// which the newest backup checks. An account without backups needs no old
/// key. Returns the recovery key to show once. A move whose answer got lost
/// stays in the sign-in record, with the password of 0.7 in its body until
/// the answer, and Finish sends it again under its id. The sign-in of 0.7
/// stays until the move came through, so a move the server refused, as for
/// a wrong password, can go again.
pub fn move_old_account(
    old_password: &str,
    new_password: &str,
    old_passphrase: Option<&str>,
    device: &ThisDevice,
) -> Result<ShownKey> {
    session::may_begin()?;
    let old = old_session()?.ok_or_else(|| VaultimeError::SignedOut(OLD_SIGN_IN_GONE.into()))?;
    if old_password.is_empty() {
        return Err(VaultimeError::Invalid(OLD_PASSWORD_MISSING.into()));
    }
    if let Some(problem) = new_password_problem(new_password) {
        return Err(VaultimeError::Invalid(problem));
    }
    let server = Server::new(&old.server)?;
    // A server still on 0.7 or 0.8 says so, instead of failing the move
    // halfway or taking it twice.
    server.require_replay()?;
    let access_token = renew_old(&server, &old)?;
    // The server takes the move once, so a key left behind stays behind.
    let legacy = match secure_storage::find_cloud_backup_key(&old.user.id)? {
        Some(legacy) => Some(legacy),
        None => old_key_from(&server, &access_token, &old.user.id, old_passphrase)?,
    };
    let account = NewAccount::new(new_password, legacy.as_deref())?;
    let body = Upgrade {
        keys: account.body(device)?,
        old_password,
    };
    let step = Step::Move {
        old_account_id: old.user.id.clone(),
    };
    let pending = account.pending(step, &body)?;
    let at_hand = AtHand {
        old_access_token: Some(access_token),
        ..AtHand::default()
    };
    open(&server, "", &account.key, pending, at_hand, device)?;
    Ok(ShownKey::of(&account.recovery))
}

/// Renews the sign-in of 0.7, whose kept access token may have run out, and
/// keeps the new tokens, so a move that fails later can be tried again.
/// Returns the new access token. A sign-in the server ended is forgotten.
fn renew_old(server: &Server, old: &OldSession) -> Result<SecretText> {
    renewed_old(server, old)?.ok_or_else(|| {
        forget_old(&old.user.id);
        VaultimeError::SignedOut(OLD_SIGN_IN_GONE.into())
    })
}

/// `renew_old`, None once the server ended the sign-in of 0.7, which then
/// stays kept for the caller to let go of.
fn renewed_old(server: &Server, old: &OldSession) -> Result<Option<SecretText>> {
    let renewed: Answer<serde_json::Value> = server.send(
        server
            .request(Method::POST, "/v1/auth/refresh", None)
            .json(&json!({ "refresh_token": old.refresh_token })),
    )?;
    let renewed = match renewed {
        Ok(renewed) => renewed,
        Err(refusal) if refusal.status == StatusCode::UNAUTHORIZED => return Ok(None),
        Err(refusal) => return Err(refusal.into_error()),
    };
    keep_old_tokens(&renewed)?;
    renewed["access_token"]
        .as_str()
        .map(|token| Some(SecretText::from(token)))
        .ok_or_else(|| VaultimeError::Cloud("the server sent no access token".into()))
}

/// A backup as the API of 0.7 lists it.
#[derive(Deserialize)]
struct OldBackup {
    status: String,
    uploaded_at: DateTime<Utc>,
    metadata_json: Option<serde_json::Value>,
}

/// The 0.7 backup key of `passphrase`, checked against the account's newest
/// backup and kept as 0.7 kept it. None for an account without backups.
fn old_key_from(
    server: &Server,
    access_token: &str,
    account_id: &str,
    passphrase: Option<&str>,
) -> Result<Option<Zeroizing<[u8; BACKUP_KEY_BYTES]>>> {
    let backups: Vec<OldBackup> = server
        .send_within(
            server.request(Method::GET, "/v1/backups", Some(access_token)),
            CLOUD_BACKUP_LIST_MAX_BYTES,
        )?
        .map_err(Refusal::into_error)?;
    let complete: Vec<&OldBackup> = backups
        .iter()
        .filter(|backup| backup.status == "complete")
        .collect();
    if complete.is_empty() {
        return Ok(None);
    }
    // 0.7 trimmed the passphrase before it made the key.
    let passphrase = passphrase
        .map(str::trim)
        .filter(|passphrase| !passphrase.is_empty())
        .ok_or_else(|| VaultimeError::Invalid(OLD_BACKUP_KEY_MISSING.into()))?;
    // The newest backup that names one, as backups from before key checks
    // name none and would take any passphrase.
    let key_check = complete
        .iter()
        .filter_map(|backup| {
            let check = backup.metadata_json.as_ref()?["key_check"].as_str()?;
            Some((backup.uploaded_at, check))
        })
        .max_by_key(|(uploaded_at, _)| *uploaded_at)
        .map(|(_, check)| check);
    secure_storage::store_cloud_backup_key(account_id, passphrase, key_check)?;
    secure_storage::find_cloud_backup_key(account_id)
}

/// Puts the tokens of a renewed sign-in of 0.7 in place of the kept ones.
fn keep_old_tokens(renewed: &serde_json::Value) -> Result<()> {
    let Some(kept) = secure_storage::load_cloud_session()? else {
        return Ok(());
    };
    let mut kept: serde_json::Value = serde_json::from_str(&kept)
        .map_err(|error| VaultimeError::Cloud(format!("the kept sign-in of 0.7: {error}")))?;
    for field in [
        "access_token",
        "refresh_token",
        "expires_at",
        "refresh_expires_at",
    ] {
        if let Some(value) = renewed.get(field) {
            kept[field] = value.clone();
        }
    }
    secure_storage::store_cloud_session(&kept.to_string())
}

/// Forgets the sign-in of 0.7 and its backup key, which the server no longer
/// takes.
fn forget_old(account_id: &str) {
    let forgotten = secure_storage::clear_cloud_session()
        .and_then(|()| secure_storage::clear_cloud_backup_key(account_id));
    if let Err(error) = forgotten {
        log::warn!("could not forget the sign-in of 0.7: {error}");
    }
}

/// Signs this device in with the password. A register whose answer got
/// lost stays in the sign-in record, and Finish sends it again under its
/// id, signed over a challenge the password's login key fetches.
pub fn sign_in(address: &str, username: &str, password: &str, device: &ThisDevice) -> Result<()> {
    session::may_begin()?;
    let server = Server::new(address)?;
    let username = username.trim();
    let (reply, keys, settings) = log_in(&server, username, password)?;
    let key = AccountKey::open_password_wrap(&reply.password_wrap, &keys, &settings, &reply.key_id)
        .ok_or_else(foreign_key)?;
    let pending = Pending {
        request_id: RequestId::new()?,
        step: Step::Register {
            login_key: hex_text(&keys.login_key),
        },
        body: json_text(&device.body(&key)?)?,
        key_to_show: None,
    };
    let at_hand = AtHand {
        challenge: Some(reply.challenge),
        ..AtHand::default()
    };
    open(&server, username, &key, pending, at_hand, device)
}

/// Sets a new password with the recovery key and signs this device in with
/// it. The other devices stay signed in. A new password whose answer got
/// lost stays in the sign-in record, and Finish sends it again under its id.
pub fn recover(
    address: &str,
    username: &str,
    recovery_key: &str,
    new_password: &str,
    device: &ThisDevice,
) -> Result<()> {
    let recovery = RecoveryKey::parse(recovery_key).ok_or_else(|| {
        VaultimeError::Invalid(
            "this is not the recovery key. Check each group of four characters.".into(),
        )
    })?;
    session::may_begin()?;
    let server = Server::new(address)?;
    server.require_replay()?;
    let username = username.trim();
    let recovery_login_key = hex_text(&*recovery.login_key());
    let reply = recovery_reply(&server, username, &recovery_login_key)?;
    let key = AccountKey::open_recovery_wrap(&reply.recovery_wrap, &recovery, &reply.key_id)
        .ok_or_else(foreign_key)?;
    let (body, keys, _) = NewPassword::with_keys(new_password, &key, false)?;
    let pending = Pending {
        request_id: RequestId::new()?,
        step: Step::Recover {
            recovery_login_key,
            login_key: hex_text(&keys.login_key),
        },
        body: json_text(&body)?,
        key_to_show: None,
    };
    let at_hand = AtHand {
        challenge: Some(reply.challenge),
        ..AtHand::default()
    };
    open(&server, username, &key, pending, at_hand, device)
}

/// The account key of `username` wrapped by the recovery key whose login
/// key is `recovery_login_key`, in hex, with a challenge for a new
/// password, as the server hands them out for the recovery key.
fn recovery_reply(
    server: &Server,
    username: &str,
    recovery_login_key: &str,
) -> Result<RecoveryReply> {
    let answer: Answer<RecoveryReply> =
        server.send(server.request(Method::POST, "/v2/auth/recover", None).json(
            &RecoveryProbe {
                username,
                recovery_login_key: SecretHex::kept(recovery_login_key),
            },
        ))?;
    answer.map_err(|refusal| {
        if refusal.status == StatusCode::UNAUTHORIZED {
            VaultimeError::Invalid("the username or the recovery key is wrong.".into())
        } else {
            refusal.into_error()
        }
    })
}

/// Sets a new password from this signed-in device, with the current one,
/// which the server checks. With `sign_out_others`, every other device
/// signs in again. A change whose answer got lost stays in the sign-in
/// record, and Finish sends it again under its id.
pub fn change_password(current: &str, new: &str, sign_out_others: bool) -> Result<()> {
    let online = Online::open()?;
    online.server.require_replay()?;
    let (change_body, _, _) = NewPassword::with_keys(new, &online.key, sign_out_others)?;
    let body = Proven {
        change: change_body,
        proof: Proof::of(&online, current)?,
    };
    change(&online, Step::NewPassword, &body, None).map(drop)
}

/// Tells the server this device's name, system and version again, as after
/// a rename or an update.
pub fn describe(device: &ThisDevice) -> Result<()> {
    let online = Online::open()?;
    online
        .change::<()>(
            Method::POST,
            "/v2/devices/current",
            Some(&device.body(&online.key)?),
        )?
        .map_err(Refusal::into_error)
}

/// Replaces the recovery key, with the current password, which the server
/// checks. Returns the new one to show once. A change whose answer got lost
/// stays in the sign-in record with the new key, and Finish sends it again
/// under its id and shows the key once it went through.
pub fn new_recovery_key(password: &str) -> Result<ShownKey> {
    let online = Online::open()?;
    online.server.require_replay()?;
    let proof = Proof::of(&online, password)?;
    let recovery = RecoveryKey::new()?;
    let body = Proven {
        change: NewRecovery {
            recovery_login_key: SecretHex::of(&*recovery.login_key()),
            recovery_wrap: online.key.wrap_with_recovery(&recovery)?,
        },
        proof,
    };
    let key_to_show = Some(SecretText::from(recovery.display()));
    change(&online, Step::NewRecoveryKey, &body, key_to_show)?;
    Ok(ShownKey::of(&recovery))
}

/// Deletes the account on the server, with its current password, which the
/// server checks, and forgets this device's sign-in. A deletion whose
/// answer got lost stays in the sign-in record, and Finish sends it again
/// under its id with the token it went with, which a server that made it
/// answers by what it kept.
pub fn delete_account(password: &str) -> Result<()> {
    let online = Online::open()?;
    online.server.require_replay()?;
    let proof = Proof::of(&online, password)?;
    change(&online, Step::DeleteAccount, &proof, None).map(drop)
}

/// Signs this device out and forgets its keys. The server ends the session
/// when it can be reached.
pub fn sign_out() -> Result<()> {
    // Kept for the server before the sign-in goes, also through a renewal
    // meanwhile, whose tokens end with the rest. A server that cannot be
    // reached hears of it later.
    let ended = session::forget_and_end();
    // A sign-in of 0.7 that never moved goes as well, also when a delete
    // above failed.
    if let Some(old) = old_session().ok().flatten() {
        session::end_on_server(
            &old.server,
            "/v1/auth/logout",
            &old.refresh_token,
            session::old_sign_out_until(),
        );
        forget_old(&old.user.id);
    }
    ended
}

/// Writes `recovery_key` to `path`, a text file, as a short note that
/// names the account, for the player to keep. Returns where it went, with
/// the extension a save dialog on Linux leaves off.
pub fn save_recovery_key(path: &Path, recovery_key: &str) -> Result<PathBuf> {
    let path = match path.extension().and_then(|extension| extension.to_str()) {
        None => path.with_extension("txt"),
        Some(extension) if extension.eq_ignore_ascii_case("txt") => path.to_path_buf(),
        Some(_) => {
            return Err(VaultimeError::Invalid(
                "the recovery key can only be saved as a .txt file".into(),
            ));
        }
    };
    let key = RecoveryKey::parse(recovery_key)
        .ok_or_else(|| VaultimeError::Invalid("this is not a recovery key".into()))?;
    let account = session::kept()
        .ok()
        .flatten()
        .map_or_default(|kept| format!("Account: {} on {}\n", kept.username, kept.server));
    let shown = key.display();
    let parts = [
        "Vaultime recovery key\n\n",
        &account,
        "Recovery key: ",
        &shown,
        "\n\nIt sets a new password for the account if you forget yours.\n\
         Keep it where only you can reach it.\n",
    ];
    // Made in one buffer, so no copy of the key is left behind unwiped.
    let mut note = Zeroizing::new(String::with_capacity(
        parts.iter().map(|part| part.len()).sum(),
    ));
    for part in parts {
        note.push_str(part);
    }
    write_private(&path, note.as_bytes()).map_err(|error| {
        VaultimeError::Invalid(format!("could not save the recovery key: {error}"))
    })?;
    Ok(path)
}

/// Writes a file that only its owner may read, where the system knows owners.
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, PRIVATE_FILE_MODE);
    let mut file = options.open(path)?;
    // The mode above is only for a file it makes.
    #[cfg(unix)]
    file.set_permissions(
        <fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(PRIVATE_FILE_MODE),
    )?;
    file.write_all(bytes)
}

/// Asks the server for the account's settings and its sign-in with the
/// login key `password` gives.
fn log_in(
    server: &Server,
    username: &str,
    password: &str,
) -> Result<(SignInReply, PasswordKeys, KdfSettings)> {
    let username = username.trim();
    let wire: KdfWire = server.call(
        Method::POST,
        "/v2/auth/params",
        None,
        Some(&json!({ "username": username })),
    )?;
    let settings = KdfSettings::from_wire(&wire)?;
    let keys = stretch(password, &settings)?;
    Ok((log_in_with(server, username, &keys)?, keys, settings))
}

/// Asks the server for the sign-in with the login key of `keys`.
fn log_in_with(server: &Server, username: &str, keys: &PasswordKeys) -> Result<SignInReply> {
    logged_in(server, username, &hex_text(&keys.login_key))
}

/// Asks the server for the sign-in with `login_key`, in hex.
fn logged_in(server: &Server, username: &str, login_key: &str) -> Result<SignInReply> {
    let answer: Answer<SignInReply> = server.send(
        server
            .request(Method::POST, "/v2/auth/login", None)
            .json(&LogIn {
                username,
                login_key: SecretHex::kept(login_key),
            }),
    )?;
    answer.map_err(|refusal| {
        if refusal.status != StatusCode::UNAUTHORIZED {
            return refusal.into_error();
        }
        // Accounts of 0.7 are named by an email and have no keys yet.
        let hint = if username.contains('@') {
            " An account made with Vaultime 0.7 moves to this version on a device that is still signed in to it."
        } else {
            ""
        };
        VaultimeError::Invalid(format!("the username or password is wrong.{hint}"))
    })
}

/// The server handed out a key that is not this account's.
fn foreign_key() -> VaultimeError {
    VaultimeError::Cloud("the server sent a key this password does not open.".into())
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};
    use serde_json::Value;
    use sha2::{Digest, Sha256};

    use super::super::client::{SERVER_OUTDATED, note_replaying};
    use std::thread::JoinHandle;

    use super::super::record;

    use super::super::fake::{NO_ANSWER, Request, serve, serve_fn};
    use super::*;

    const PASSWORD: &str = "correct horse battery staple";
    /// What an account of 0.7 signed in with.
    const OLD_PASSWORD: &str = "an old password 1";

    fn device() -> ThisDevice {
        ThisDevice {
            client_device_id: "install-1".into(),
            name: Some("Desk".into()),
        }
    }

    fn session_reply(username: &str) -> String {
        json!({
            "access_token": "access",
            "refresh_token": "refresh",
            "expires_at": Utc::now() + TimeDelta::minutes(15),
            "refresh_expires_at": Utc::now() + TimeDelta::days(30),
            "account": { "id": "account-1", "username": username },
            "device": { "id": "device-1", "client_device_id": "a tag of install-1" },
        })
        .to_string()
    }

    /// Checks that `header` signs `body` under `label` with `public`.
    fn verify(public: &str, message: &str, signature: &str) {
        let public: [u8; 32] = hex::decode(public).unwrap().try_into().unwrap();
        let signature = Signature::from_slice(&hex::decode(signature).unwrap()).unwrap();
        VerifyingKey::from_bytes(&public)
            .unwrap()
            .verify(message.as_bytes(), &signature)
            .unwrap();
    }

    fn digest(body: &str) -> String {
        hex::encode(&Sha256::digest(body.as_bytes()))
    }

    #[test]
    fn new_account_signed_and_kept() {
        // The name and the code are trimmed, and the recovery key opens the wrap.
        let (address, served) = serve(vec![("201 Created", session_reply("anna"))]);
        note_replaying(&address);
        let shown = sign_up(&address, " Anna ", PASSWORD, Some(" code "), &device()).unwrap();
        let recovery = shown.key;
        assert!(RecoveryKey::parse(&recovery).is_some());

        let requests = served.join().unwrap();
        let sent = requests[0].json();
        assert_eq!(sent["username"], "Anna");
        assert_eq!(sent["signup_code"], "code");
        let key = Online::open().unwrap().key;
        assert_eq!(
            sent["device"]["client_device_id"],
            Tags::of(&key).tag("install-1")
        );
        assert!(sent["device"]["sealed_name"].is_string());
        let public = sent["signing_key"].as_str().unwrap();
        let signature = requests[0].header("vaultime-signature").unwrap();
        verify(
            public,
            &format!("vaultime signup v1\n{}", digest(&requests[0].body)),
            signature,
        );

        let kept = session::kept().unwrap().unwrap();
        assert_eq!(
            (kept.username.as_str(), kept.device_id.as_str()),
            ("anna", "device-1")
        );
        let online = session::Online::open().unwrap();
        assert_eq!(online.key.key_id(), sent["key_id"].as_str().unwrap());
        // The recovery key the player saves opens the wrap the server keeps.
        let recovery = RecoveryKey::parse(&recovery).unwrap();
        let opened = AccountKey::open_recovery_wrap(
            sent["recovery_wrap"].as_str().unwrap(),
            &recovery,
            sent["key_id"].as_str().unwrap(),
        );
        assert!(opened == Some(online.key));
    }

    #[test]
    fn login_opens_wrap_and_registers() {
        // The device registers with a change signed over the server's challenge.
        let key = AccountKey::new().unwrap();
        let settings = KdfSettings::new().unwrap();
        let keys = stretch(PASSWORD, &settings).unwrap();
        let login = json!({
            "account_id": "account-1",
            "challenge": "c7",
            "password_wrap": key.wrap_with_password(&keys, &settings).unwrap(),
            "key_id": key.key_id(),
        });
        let (address, served) = serve(vec![
            ("200 OK", serde_json::to_string(&settings.wire()).unwrap()),
            ("200 OK", login.to_string()),
            ("200 OK", session_reply("anna")),
        ]);
        sign_in(&address, "anna", PASSWORD, &device()).unwrap();

        let requests = served.join().unwrap();
        assert_eq!(
            requests[1].json()["login_key"],
            hex::encode(&keys.login_key)
        );
        let header = requests[2].header("vaultime-signature").unwrap();
        let (challenge, signature) = header.split_once('.').unwrap();
        assert_eq!(challenge, "c7");
        verify(
            &hex::encode(key.signing_key().verifying_key().as_bytes()),
            &format!(
                "vaultime change v1\nc7\nPOST /v2/devices/register\n{}",
                digest(&requests[2].body)
            ),
            signature,
        );
        assert!(session::Online::open().unwrap().key == key);
    }

    #[test]
    fn unwritable_store_stops_move() {
        let (address, served) = serve(Vec::new());
        signed_in_with_old(&address);
        secure_storage::fail_next(usize::MAX, true);
        let error = move_old_account(OLD_PASSWORD, NEW_PASSWORD, None, &device()).unwrap_err();
        secure_storage::fail_next(0, false);
        assert!(error.to_string().contains("secure storage"), "{error}");
        assert!(served.join().unwrap().is_empty());
        assert!(old_account().unwrap().is_some());
        let error = move_old_account("", NEW_PASSWORD, None, &device()).unwrap_err();
        assert_eq!(error.kind(), "invalid");
    }

    #[test]
    fn unwritable_store_stops_sign_in() {
        // Before the server makes anything, for a sign up, a sign in or a
        // recovery. A store that answers reads but takes no writes is a
        // locked one.
        let (address, served) = serve(Vec::new());
        note_replaying(&address);
        let recovery = RecoveryKey::new().unwrap().display();
        secure_storage::fail_next(usize::MAX, true);
        for error in [
            sign_up(&address, "anna", PASSWORD, None, &device()).unwrap_err(),
            sign_in(&address, "anna", PASSWORD, &device()).unwrap_err(),
            recover(&address, "anna", &recovery, PASSWORD, &device()).unwrap_err(),
        ] {
            assert!(error.to_string().contains("secure storage"), "{error}");
        }
        secure_storage::fail_next(usize::MAX, false);
        let error = sign_up(&address, "anna", PASSWORD, None, &device()).unwrap_err();
        secure_storage::fail_next(0, false);
        assert!(error.to_string().contains("secure storage"), "{error}");
        assert!(served.join().unwrap().is_empty());
    }

    #[test]
    fn unwritable_store_registers_nothing() {
        let key = AccountKey::new().unwrap();
        let settings = KdfSettings::new().unwrap();
        let (address, served) = serve(vec![kdf(&settings), login(&key, &settings, "c7")]);
        secure_storage::fail_next(usize::MAX, false);
        let error = sign_in(&address, "anna", PASSWORD, &device()).unwrap_err();
        secure_storage::fail_next(0, false);
        assert!(error.to_string().contains("secure storage"), "{error}");
        assert_eq!(served.join().unwrap().len(), 2);
    }

    #[test]
    fn sign_up_tells_sign_outs() {
        // Ended before, whose server did not answer then.
        let (address, served) = serve(vec![no_answer(), ("200 OK", "{}".into())]);
        note_replaying(&address);
        let until = Utc::now() + TimeDelta::days(1);
        session::end_on_server(&address, "/v2/auth/logout", "kept-token", until);
        // The store takes no write from here on.
        secure_storage::fail_next(usize::MAX, false);
        let error = sign_up(&address, "anna", PASSWORD, None, &device()).unwrap_err();
        secure_storage::fail_next(0, false);
        assert!(error.to_string().contains("secure storage"), "{error}");
        assert_eq!(served.join().unwrap().len(), 2);
    }

    /// The sign-in of an account with `key`, handing out `challenge`.
    fn login(key: &AccountKey, settings: &KdfSettings, challenge: &str) -> (&'static str, String) {
        let keys = stretch(PASSWORD, settings).unwrap();
        let login = json!({
            "challenge": challenge,
            "password_wrap": key.wrap_with_password(&keys, settings).unwrap(),
            "key_id": key.key_id(),
        });
        ("200 OK", login.to_string())
    }

    /// The step the record names, by kind.
    fn pending_kind() -> Option<PendingKind> {
        pending().unwrap().map(|pending| pending.step)
    }

    #[test]
    fn long_code_never_sent() {
        let (address, served) = serve(Vec::new());
        note_replaying(&address);
        let code = "\u{E9}".repeat(SIGNUP_CODE_MAX_BYTES / 2 + 1);
        let error = sign_up(&address, "anna", PASSWORD, Some(&code), &device()).unwrap_err();
        assert_eq!(error.kind(), "invalid", "{error}");
        assert_eq!(pending_kind(), None);
        assert!(served.join().unwrap().is_empty());
    }

    #[test]
    fn signed_in_refuses_sign_in() {
        // Before the server is asked.
        let (address, served) = serve(Vec::new());
        signed_in(&address, &AccountKey::new().unwrap());
        let error = sign_in(&address, "anna", PASSWORD, &device()).unwrap_err();
        assert!(
            error
                .to_string()
                .contains(concat!("This ", device!(), " is signed in already")),
            "{error}"
        );
        assert!(served.join().unwrap().is_empty());
    }

    #[test]
    fn lost_sign_up_finished_later() {
        // Every send carries one id and one body, signed by the new keys.
        let (address, served) = serve(vec![
            no_answer(),
            ("504 Gateway Timeout", String::new()),
            ("201 Created", session_reply("anna")),
        ]);
        note_replaying(&address);
        let error = sign_up(&address, "anna", PASSWORD, None, &device()).unwrap_err();
        assert_eq!(error.kind(), "offline", "{error}");
        assert!(error.to_string().contains("Finish"), "{error}");
        assert_eq!(pending_kind(), Some(PendingKind::SignUp));
        assert_eq!(session::kept().unwrap(), None);
        // As after a restart, from the record alone.
        let shown = finish(&device()).unwrap().unwrap();
        assert_eq!(pending_kind(), None);
        let requests = served.join().unwrap();
        let id = requests[0].header("idempotency-key").unwrap();
        for sent in &requests[1..] {
            assert_eq!(sent.header("idempotency-key"), Some(id));
            assert_eq!(sent.body, requests[0].body);
            assert_eq!(
                sent.header("vaultime-signature"),
                requests[0].header("vaultime-signature")
            );
        }
        signed_up_with(&shown, &requests);
    }

    #[test]
    fn refused_sign_up_lets_go() {
        let wrong = r#"{"error":{"message":"the sign-up code is not right"}}"#;
        let (address, served) = serve(vec![
            no_answer(),
            no_answer(),
            ("403 Forbidden", wrong.into()),
            // Its own login key opens nothing, as it made no account.
            ("401 Unauthorized", WRONG_LOGIN.into()),
        ]);
        note_replaying(&address);
        sign_up(&address, "anna", PASSWORD, None, &device()).unwrap_err();
        let error = finish(&device()).unwrap_err();
        assert!(error.to_string().contains("not right"), "{error}");
        assert_eq!(pending_kind(), None);
        assert_eq!(finish(&device()).unwrap(), None);
        let requests = served.join().unwrap();
        assert!(requests[3].head.starts_with("POST /v2/auth/login "));
    }

    #[test]
    fn closed_sign_ups_still_sign_in() {
        // The account came through, and once the server let its answer go
        // it refuses the sign-up anew, as its sign-ups closed meanwhile.
        let closed = r#"{"error":{"message":"this server takes no new accounts"}}"#;
        let (address, served) = serve_fn(5, move |requests| match requests.len() {
            1 | 2 => no_answer(),
            3 => ("403 Forbidden", closed.into()),
            4 => {
                let sent = requests[0].json();
                let login = json!({
                    "challenge": "c4",
                    "password_wrap": sent["password_wrap"],
                    "key_id": sent["key_id"],
                });
                ("200 OK", login.to_string())
            }
            _ => ("200 OK", session_reply("anna")),
        });
        note_replaying(&address);
        sign_up(&address, "anna", PASSWORD, None, &device()).unwrap_err();
        let shown = finish(&device()).unwrap().unwrap();
        assert_eq!(pending_kind(), None);
        let requests = served.join().unwrap();
        assert!(requests[4].head.starts_with("POST /v2/devices/register "));
        signed_up_with(&shown, &requests);
    }

    /// A server that made the account of a sign-up, whose answer it no
    /// longer keeps when the sign-up goes again, and that signs in whoever
    /// holds `login_key`, else the sign-up's own, for `count` requests.
    fn made_and_forgot(
        login_key: Option<String>,
        count: usize,
    ) -> (String, JoinHandle<Vec<Request>>) {
        serve_fn(count, move |requests| {
            let sent = requests[0].json();
            match requests.len() {
                1 | 2 => no_answer(),
                3 => {
                    let taken = r#"{"error":{"message":"that username is taken"}}"#;
                    ("409 Conflict", taken.into())
                }
                4 if login_key
                    .as_deref()
                    .is_some_and(|key| requests[3].json()["login_key"] != key) =>
                {
                    let wrong = r#"{"error":{"message":"invalid username or password"}}"#;
                    ("401 Unauthorized", wrong.into())
                }
                4 => {
                    let login = json!({
                        "challenge": "c4",
                        "password_wrap": sent["password_wrap"],
                        "key_id": sent["key_id"],
                    });
                    ("200 OK", login.to_string())
                }
                _ => ("200 OK", session_reply("anna")),
            }
        })
    }

    #[test]
    fn forgotten_sign_up_signs_in() {
        // Its own login key opens the account, which then shows its key.
        let (address, served) = made_and_forgot(None, 5);
        note_replaying(&address);
        sign_up(&address, "anna", PASSWORD, None, &device()).unwrap_err();
        let shown = finish(&device()).unwrap().unwrap();
        assert_eq!(pending_kind(), None);
        let requests = served.join().unwrap();
        assert_eq!(
            requests[3].json()["login_key"],
            requests[0].json()["login_key"]
        );
        assert!(requests[4].head.starts_with("POST /v2/devices/register "));
        assert!(
            requests[4]
                .header("vaultime-signature")
                .unwrap()
                .starts_with("c4.")
        );
        signed_up_with(&shown, &requests);
    }

    #[test]
    fn taken_name_lets_go() {
        let (address, served) = made_and_forgot(Some("another key".into()), 4);
        note_replaying(&address);
        sign_up(&address, "anna", PASSWORD, None, &device()).unwrap_err();
        let error = finish(&device()).unwrap_err();
        assert!(error.to_string().contains("taken"), "{error}");
        assert_eq!(pending_kind(), None);
        assert_eq!(served.join().unwrap().len(), 4);
    }

    #[test]
    fn pending_step_refuses_another() {
        let (address, served) = serve(vec![no_answer(), no_answer()]);
        note_replaying(&address);
        sign_up(&address, "anna", PASSWORD, None, &device()).unwrap_err();
        let error = sign_in(&address, "anna", PASSWORD, &device()).unwrap_err();
        assert!(error.to_string().contains("Finish"), "{error}");
        assert_eq!(served.join().unwrap().len(), 2);
        // Signing out leaves it, and a new one may go.
        sign_out().unwrap();
        assert_eq!(pending_kind(), None);
        session::may_begin().unwrap();
    }

    #[test]
    fn unkept_answer_finished_later() {
        // The server made the account, whose sign-in the store did not take.
        let (address, served) = serve(vec![
            ("201 Created", session_reply("anna")),
            ("201 Created", session_reply("anna")),
        ]);
        note_replaying(&address);
        // The record of the step goes in, the sign-in it opened does not.
        secure_storage::fail_after(1, 1, false);
        let error = sign_up(&address, "anna", PASSWORD, None, &device()).unwrap_err();
        assert!(error.to_string().contains("secure storage"), "{error}");
        assert_eq!(pending_kind(), Some(PendingKind::SignUp));
        let shown = finish(&device()).unwrap().unwrap();
        let requests = served.join().unwrap();
        assert_eq!(
            requests[1].header("idempotency-key"),
            requests[0].header("idempotency-key")
        );
        signed_up_with(&shown, &requests);
    }

    #[test]
    fn lost_register_finished_later() {
        // Each send signs over a challenge of its own sign-in.
        let key = AccountKey::new().unwrap();
        let settings = KdfSettings::new().unwrap();
        let (address, served) = serve(vec![
            kdf(&settings),
            login(&key, &settings, "c7"),
            no_answer(),
            login(&key, &settings, "c8"),
            no_answer(),
            login(&key, &settings, "c9"),
            ("200 OK", session_reply("anna")),
        ]);
        note_replaying(&address);
        let error = sign_in(&address, "anna", PASSWORD, &device()).unwrap_err();
        assert_eq!(error.kind(), "offline", "{error}");
        assert_eq!(pending_kind(), Some(PendingKind::SignIn));
        assert_eq!(finish(&device()).unwrap(), None);
        assert!(session::Online::open().unwrap().key == key);
        let requests = served.join().unwrap();
        let keys = stretch(PASSWORD, &settings).unwrap();
        for (at, challenge) in [(2, "c7"), (4, "c8"), (6, "c9")] {
            assert!(requests[at].head.starts_with("POST /v2/devices/register "));
            assert_eq!(requests[at].body, requests[2].body);
            assert_eq!(
                requests[at].header("idempotency-key"),
                requests[2].header("idempotency-key")
            );
            let signature = requests[at].header("vaultime-signature").unwrap();
            assert!(signature.starts_with(&format!("{challenge}.")));
            assert_eq!(
                requests[at - 1].json()["login_key"],
                hex::encode(&keys.login_key)
            );
        }
    }

    #[test]
    fn recovery_key_sets_new_password() {
        // Its change is signed over the recovery's challenge, and this device
        // then registers with the keys of the new password, at a server that
        // went away meanwhile and came back.
        let key = AccountKey::new().unwrap();
        let recovery = RecoveryKey::new().unwrap();
        let reply = json!({
            "account_id": "account-1",
            "challenge": "r1",
            "recovery_wrap": key.wrap_with_recovery(&recovery).unwrap(),
            "key_id": key.key_id(),
        });
        let login = json!({ "challenge": "l2", "password_wrap": "unread", "key_id": key.key_id() });
        let (address, served) = serve(vec![
            ("200 OK", reply.to_string()),
            ("204 No Content", String::new()),
            ("503 Service Unavailable", String::new()),
            ("200 OK", login.to_string()),
            ("200 OK", session_reply("anna")),
        ]);
        note_replaying(&address);
        let typed = recovery.display().to_lowercase();
        let new = "a whole new password, long";
        assert!(recover(&address, "anna", &typed, new, &device()).is_err());
        assert_eq!(pending_kind(), Some(PendingKind::SignIn));
        assert_eq!(finish(&device()).unwrap(), None);
        assert!(session::Online::open().unwrap().key == key);

        let requests = served.join().unwrap();
        assert_eq!(
            requests[0].json()["recovery_login_key"],
            hex::encode(&*recovery.login_key())
        );
        let body = requests[1].json();
        assert_eq!(body["sign_out_others"], false);
        opens_with(&body, new, &key);
        for at in [2, 3] {
            assert!(requests[at].head.starts_with("POST /v2/auth/login "));
            assert_eq!(requests[at].json()["login_key"], body["login_key"]);
        }
        assert!(
            requests[4]
                .header("vaultime-signature")
                .unwrap()
                .starts_with("l2.")
        );
        let (challenge, signature) = requests[1]
            .header("vaultime-signature")
            .unwrap()
            .split_once('.')
            .unwrap();
        assert_eq!(challenge, "r1");
        verify(
            &hex::encode(key.signing_key().verifying_key().as_bytes()),
            &format!(
                "vaultime change v1\nr1\nPOST /v2/auth/recover/password\n{}",
                digest(&requests[1].body)
            ),
            signature,
        );
    }

    #[test]
    fn lost_recovery_key_finished_later() {
        let (address, served) = serve(vec![
            kdf(&KdfSettings::new().unwrap()),
            challenge("c5"),
            no_answer(),
            challenge("c6"),
            no_answer(),
            challenge("c7"),
            ("204 No Content", String::new()),
        ]);
        signed_in(&address, &AccountKey::new().unwrap());
        let error = new_recovery_key(PASSWORD).unwrap_err();
        assert_eq!(error.kind(), "offline", "{error}");
        assert_eq!(pending_kind(), Some(PendingKind::NewRecoveryKey));
        // Nothing else uses the account meanwhile, and only Finish, which
        // shows the key, takes it up.
        let paused = session::Online::open().err().unwrap();
        assert!(paused.to_string().contains("Finish"), "{paused}");
        assert_eq!(finish_quietly(&device()).unwrap(), None);
        let shown = finish(&device()).unwrap().unwrap();
        assert_eq!(pending_kind(), None);
        let requests = served.join().unwrap();
        for at in [4, 6] {
            assert_eq!(requests[at].body, requests[2].body);
            assert_eq!(
                requests[at].header("idempotency-key"),
                requests[2].header("idempotency-key")
            );
        }
        assert!(
            requests[6]
                .header("vaultime-signature")
                .unwrap()
                .starts_with("c7.")
        );
        let recovery = RecoveryKey::parse(&shown.key).unwrap();
        assert_eq!(
            requests[2].json()["recovery_login_key"],
            hex::encode(&*recovery.login_key())
        );
    }

    #[test]
    fn refused_change_lets_go() {
        let wrong =
            r#"{"error":{"code":"wrong_password","message":"the current password is wrong"}}"#;
        let (address, served) = serve(vec![
            kdf(&KdfSettings::new().unwrap()),
            challenge("c5"),
            no_answer(),
            challenge("c6"),
            no_answer(),
            challenge("c7"),
            ("403 Forbidden", wrong.into()),
            // The new password opens nothing either, so it never came through.
            ("401 Unauthorized", WRONG_LOGIN.into()),
        ]);
        signed_in(&address, &AccountKey::new().unwrap());
        change_password(PASSWORD, NEW_PASSWORD, false).unwrap_err();
        let error = finish(&device()).unwrap_err();
        assert_eq!(error.kind(), "invalid", "{error}");
        assert_eq!(pending_kind(), None);
        assert!(session::Online::open().is_ok());
        let requests = served.join().unwrap();
        assert_eq!(
            requests[7].json()["login_key"],
            requests[2].json()["login_key"]
        );
    }

    /// A deletion of the account whose answer got lost.
    fn lost_deletion(mut after: Vec<(&'static str, String)>) -> (String, JoinHandle<Vec<Request>>) {
        let mut answers = vec![
            kdf(&KdfSettings::new().unwrap()),
            challenge("c8"),
            no_answer(),
            challenge("c9"),
            no_answer(),
        ];
        answers.append(&mut after);
        let (address, served) = serve(answers);
        signed_in(&address, &AccountKey::new().unwrap());
        let error = delete_account(PASSWORD).unwrap_err();
        assert_eq!(error.kind(), "offline", "{error}");
        assert_eq!(pending_kind(), Some(PendingKind::DeleteAccount));
        (address, served)
    }

    #[test]
    fn resent_password_checked_by_key() {
        // A day later the server let the answer go and refuses the old
        // password, which the change replaced.
        let key = AccountKey::new().unwrap();
        let settings = KdfSettings::new().unwrap();
        let wrong =
            r#"{"error":{"code":"wrong_password","message":"the current password is wrong"}}"#;
        let (address, served) = serve(vec![
            kdf(&settings),
            challenge("c5"),
            no_answer(),
            challenge("c6"),
            no_answer(),
            challenge("c7"),
            ("403 Forbidden", wrong.into()),
            login(&key, &settings, "c9"),
        ]);
        signed_in(&address, &key);
        change_password(PASSWORD, NEW_PASSWORD, false).unwrap_err();
        assert_eq!(finish(&device()).unwrap(), None);
        assert_eq!(pending_kind(), None);
        assert!(session::Online::open().is_ok());
        let requests = served.join().unwrap();
        assert!(requests[7].head.starts_with("POST /v2/auth/login "));
        assert_eq!(
            requests[7].json()["login_key"],
            requests[2].json()["login_key"]
        );
    }

    #[test]
    fn rolled_back_server_gets_none() {
        // The health check said it replays, its challenge no longer does.
        let (address, served) = serve(vec![
            kdf(&KdfSettings::new().unwrap()),
            ("200 OK", r#"{"challenge":"c5"}"#.into()),
        ]);
        signed_in(&address, &AccountKey::new().unwrap());
        let error = new_recovery_key(PASSWORD).unwrap_err();
        assert!(error.to_string().contains("update"), "{error}");
        assert_eq!(served.join().unwrap().len(), 2);
        assert_eq!(pending_kind(), Some(PendingKind::NewRecoveryKey));
    }

    #[test]
    fn lost_deletion_finished_later() {
        let (_, served) = lost_deletion(vec![challenge("c10"), ("204 No Content", String::new())]);
        // Nothing to show, so the background takes it up.
        assert!(session::Online::open().is_err());
        assert_eq!(
            finish_quietly(&device()).unwrap(),
            Some(PendingKind::DeleteAccount)
        );
        assert_eq!(session::kept_record().unwrap(), None);
        let requests = served.join().unwrap();
        assert!(requests[6].head.starts_with("DELETE /v2/account "));
        assert_eq!(requests[6].body, requests[2].body);
    }

    #[test]
    fn ended_deletion_answers_kept() {
        // The sign-in went with the account, so only the answer the server
        // kept tells, for the token it went with.
        let (_, served) = lost_deletion(vec![
            refused(),
            refused(),
            ("204 No Content\r\nIdempotent-Replayed: true", String::new()),
        ]);
        assert_eq!(finish(&device()).unwrap(), None);
        assert_eq!(session::kept_record().unwrap(), None);
        let requests = served.join().unwrap();
        assert!(requests[6].head.starts_with("POST /v2/auth/refresh "));
        let asked = &requests[7];
        assert!(asked.head.starts_with("DELETE /v2/account "));
        assert_eq!(asked.header("authorization"), Some("Bearer access"));
        assert_eq!(asked.header("vaultime-signature"), None);
        assert_eq!(
            asked.header("idempotency-key"),
            requests[2].header("idempotency-key")
        );
    }

    #[test]
    fn ended_deletion_signs_out() {
        // A server that kept no answer made nothing of the deletion.
        let (_, served) = lost_deletion(vec![refused(), refused(), refused()]);
        let error = finish(&device()).unwrap_err();
        assert_eq!(error.kind(), "signed_out", "{error}");
        assert!(error.to_string().contains("still there"), "{error}");
        assert_eq!(session::kept_record().unwrap(), None);
        served.join().unwrap();
    }

    #[test]
    fn largest_steps_fit() {
        // Every part at its longest, the letters of four bytes each. Only
        // a new account's key keeps no key of 0.7 beside it.
        let wide = |count: usize| "\u{1F600}".repeat(count);
        let device = ThisDevice {
            client_device_id: "install-1".into(),
            name: Some(wide(crate::constants::DEVICE_NAME_MAX_CHARS)),
        };
        let new = NewAccount::new(PASSWORD, None).unwrap();
        let account = NewAccount::new(PASSWORD, Some(&[0xA5; BACKUP_KEY_BYTES])).unwrap();
        let records = |trust: record::Trust| -> Vec<Record> {
            let username = "a".repeat(64);
            let code = wide(SIGNUP_CODE_MAX_BYTES / 4);
            let body = SignUp {
                keys: new.body(&device).unwrap(),
                username: &username,
                signup_code: Some(&code),
            };
            let pending = new.pending(Step::SignUp, &body).unwrap();
            let sign_up = Record::pending(
                &record::longest_address(),
                trust.clone(),
                &username,
                &new.key,
                pending,
            );
            let old_name = wide(254);
            // The older Vaultime set no longest password.
            let old_password = wide(64);
            let body = Upgrade {
                keys: account.body(&device).unwrap(),
                old_password: &old_password,
            };
            let step = Step::Move {
                old_account_id: "0".repeat(36),
            };
            let pending = account.pending(step, &body).unwrap();
            let moving = Record::pending(
                &record::longest_address(),
                trust.clone(),
                "",
                &account.key,
                pending,
            );
            let recovery = RecoveryKey::new().unwrap();
            let proof = Proof {
                current_login_key: SecretHex::of(&[0; 32]),
                key_id: account.key.key_id(),
            };
            let body = Proven {
                change: NewRecovery {
                    recovery_login_key: SecretHex::of(&*recovery.login_key()),
                    recovery_wrap: account.key.wrap_with_recovery(&recovery).unwrap(),
                },
                proof,
            };
            let change = Pending {
                request_id: RequestId::new().unwrap(),
                step: Step::NewRecoveryKey,
                body: json_text(&body).unwrap(),
                key_to_show: Some(SecretText::from(recovery.display())),
            };
            // A name of 0.7 as long as a mail address can be, 254 bytes.
            let name = format!("{}@a", wide(63));
            let moved = moved_register(&account, &device, &name, trust.clone());
            let changing = record::largest_signed_in(name.clone(), &account.key, trust.clone())
                .with_change(Some(change));
            let (new_body, _, _) =
                NewPassword::with_keys(NEW_PASSWORD, &account.key, true).unwrap();
            let body = Proven {
                change: new_body,
                proof: Proof {
                    current_login_key: SecretHex::of(&[0; 32]),
                    key_id: account.key.key_id(),
                },
            };
            let change = Pending {
                request_id: RequestId::new().unwrap(),
                step: Step::NewPassword,
                body: json_text(&body).unwrap(),
                key_to_show: None,
            };
            let new_password = record::largest_signed_in(name, &account.key, trust.clone())
                .with_change(Some(change));
            // A deletion fits beside any name of 0.7.
            let proof = Proof {
                current_login_key: SecretHex::of(&[0; 32]),
                key_id: account.key.key_id(),
            };
            let change = Pending {
                request_id: RequestId::new().unwrap(),
                step: Step::DeleteAccount,
                body: json_text(&proof).unwrap(),
                key_to_show: None,
            };
            let deleting =
                record::largest_signed_in(old_name, &account.key, trust).with_change(Some(change));
            vec![sign_up, moving, moved, changing, new_password, deleting]
        };
        for record in record::longest_trusts().into_iter().flat_map(records) {
            record::write(&record::writing(), &record).unwrap();
            assert_eq!(session::kept_record().unwrap(), Some(record));
        }
    }

    /// The register a move of `account` turns into, as `device`, named
    /// `name`, at its longest.
    fn moved_register(
        account: &NewAccount,
        device: &ThisDevice,
        name: &str,
        trust: record::Trust,
    ) -> Record {
        let register = Pending {
            request_id: RequestId::new().unwrap(),
            step: Step::Register {
                login_key: hex_text(&[0; 32]),
            },
            body: json_text(&device.body(&account.key).unwrap()).unwrap(),
            key_to_show: Some(SecretText::from(account.recovery.display())),
        };
        Record::pending(
            &record::longest_address(),
            trust,
            name,
            &account.key,
            register,
        )
    }

    #[test]
    fn weak_settings_get_no_password() {
        // Settings from the server below the app's own.
        let weak = json!({ "salt": "00".repeat(16), "memory_kib": 1024, "passes": 1, "lanes": 1 });
        let (address, served) = serve(vec![("200 OK", weak.to_string())]);
        let error = sign_in(&address, "anna", PASSWORD, &device()).unwrap_err();
        assert!(error.to_string().contains("stretch"), "{error}");
        assert_eq!(served.join().unwrap().len(), 1);
        assert_eq!(session::kept().unwrap(), None);
    }

    #[test]
    fn wrong_password_hints_account_move() {
        // Only a name of 0.7, an email address, gets the hint.
        let settings = serde_json::to_string(&KdfSettings::new().unwrap().wire()).unwrap();
        let refused = r#"{"error":{"message":"invalid username or password"}}"#.to_owned();
        for (name, hint) in [("anna", false), ("anna@example.com", true)] {
            let (address, _served) = serve(vec![
                ("200 OK", settings.clone()),
                ("401 Unauthorized", refused.clone()),
            ]);
            let error = sign_in(&address, name, PASSWORD, &device()).unwrap_err();
            assert_eq!(error.kind(), "invalid");
            assert_eq!(error.to_string().contains("0.7"), hint, "{error}");
        }
    }

    /// Checks that a new password body opens to `key` with `password`.
    fn opens_with(body: &Value, password: &str, key: &AccountKey) {
        let wire: KdfWire = serde_json::from_value(body["kdf"].clone()).unwrap();
        let settings = KdfSettings::from_wire(&wire).unwrap();
        let keys = stretch(password, &settings).unwrap();
        assert_eq!(body["login_key"], hex::encode(&keys.login_key));
        let opened = AccountKey::open_password_wrap(
            body["password_wrap"].as_str().unwrap(),
            &keys,
            &settings,
            &key.key_id(),
        );
        assert!(opened.as_ref() == Some(key));
    }

    fn signed_in(address: &str, key: &AccountKey) {
        let stored = Stored {
            server: address.into(),
            account_id: "account-1".into(),
            username: "anna".into(),
            device_id: "device-1".into(),
            access_token: "access".into(),
            refresh_token: "refresh".into(),
            expires_at: Utc::now() + TimeDelta::minutes(15),
            refresh_expires_at: Utc::now() + TimeDelta::days(30),
        };
        session::keep_over(&stored, key).unwrap();
        note_replaying(address);
    }

    #[test]
    fn mistyped_recovery_key_never_sent() {
        let error = recover(
            "http://127.0.0.1:9",
            "anna",
            "AAAA-BBBB",
            PASSWORD,
            &device(),
        )
        .unwrap_err();
        assert_eq!(error.kind(), "invalid");
    }

    #[test]
    fn new_password_keeps_account_key() {
        let key = AccountKey::new().unwrap();
        let settings = KdfSettings::new().unwrap();
        let keys = stretch(PASSWORD, &settings).unwrap();
        let wire = serde_json::to_string(&settings.wire()).unwrap();
        let (address, served) = serve(vec![
            ("200 OK", wire.clone()),
            ("200 OK", r#"{"challenge":"c2","replay":1}"#.into()),
            ("204 No Content", String::new()),
            ("200 OK", wire),
            ("200 OK", r#"{"challenge":"c3","replay":1}"#.into()),
            (
                "403 Forbidden",
                r#"{"error":{"code":"wrong_password","message":"the current password is wrong"}}"#
                    .into(),
            ),
        ]);
        signed_in(&address, &key);
        let new = "a whole new password, long";
        change_password(PASSWORD, new, true).unwrap();
        let error = change_password("not the password at all", new, true).unwrap_err();
        assert_eq!(error.kind(), "invalid");
        assert!(error.to_string().contains("current password"), "{error}");

        let requests = served.join().unwrap();
        assert_eq!(requests[0].json()["username"], "anna");
        let body = requests[2].json();
        assert_eq!(body["sign_out_others"], true);
        assert_eq!(body["current_login_key"], hex::encode(&keys.login_key));
        assert_eq!(body["key_id"], key.key_id());
        opens_with(&body, new, &key);
        assert!(
            requests[2]
                .header("vaultime-signature")
                .unwrap()
                .starts_with("c2.")
        );
        assert_ne!(
            requests[5].json()["current_login_key"],
            body["current_login_key"]
        );
    }

    #[test]
    fn new_recovery_key_opens_wrap() {
        let key = AccountKey::new().unwrap();
        let settings = KdfSettings::new().unwrap();
        let keys = stretch(PASSWORD, &settings).unwrap();
        let (address, served) = serve(vec![
            ("200 OK", serde_json::to_string(&settings.wire()).unwrap()),
            ("200 OK", r#"{"challenge":"c3","replay":1}"#.into()),
            ("204 No Content", String::new()),
        ]);
        signed_in(&address, &key);
        let shown = new_recovery_key(PASSWORD).unwrap();
        let recovery = RecoveryKey::parse(&shown.key).unwrap();

        let requests = served.join().unwrap();
        assert_eq!(requests[0].json()["username"], "anna");
        let body = requests[2].json();
        assert_eq!(body["current_login_key"], hex::encode(&keys.login_key));
        assert_eq!(body["key_id"], key.key_id());
        assert_eq!(
            body["recovery_login_key"],
            hex::encode(&*recovery.login_key())
        );
        let opened = AccountKey::open_recovery_wrap(
            body["recovery_wrap"].as_str().unwrap(),
            &recovery,
            &key.key_id(),
        );
        assert!(opened == Some(key));
    }

    /// A request that gets no answer.
    fn no_answer() -> (&'static str, String) {
        (NO_ANSWER, String::new())
    }

    fn challenge(challenge: &str) -> (&'static str, String) {
        let replay = crate::constants::REPLAY_VERSION;
        let answer = json!({ "challenge": challenge, "replay": replay });
        ("200 OK", answer.to_string())
    }

    /// The settings of a password the server names.
    fn kdf(settings: &KdfSettings) -> (&'static str, String) {
        ("200 OK", serde_json::to_string(&settings.wire()).unwrap())
    }

    /// A refusal of the sign-in, as for a deleted account.
    fn refused() -> (&'static str, String) {
        let body = r#"{"error":{"code":"unauthorized","message":"the sign-in ended"}}"#;
        ("401 Unauthorized", body.into())
    }

    #[test]
    fn deletion_forgets_sign_in() {
        let key = AccountKey::new().unwrap();
        let current = KdfSettings::new().unwrap();
        let (address, served) = serve(vec![
            kdf(&current),
            challenge("c8"),
            ("204 No Content", String::new()),
        ]);
        signed_in(&address, &key);
        delete_account(PASSWORD).unwrap();
        assert_eq!(session::kept().unwrap(), None);
        let requests = served.join().unwrap();
        assert!(requests[2].head.starts_with("DELETE /v2/account "));
        let keys = stretch(PASSWORD, &current).unwrap();
        let body =
            json!({ "current_login_key": hex::encode(&keys.login_key), "key_id": key.key_id() });
        assert_eq!(requests[2].json(), body);
        let signature = requests[2].header("vaultime-signature").unwrap();
        assert!(signature.starts_with("c8."));
    }

    #[test]
    fn wrong_password_deletes_nothing() {
        let wrong =
            r#"{"error":{"code":"wrong_password","message":"the current password is wrong"}}"#;
        let (address, served) = serve(vec![
            kdf(&KdfSettings::new().unwrap()),
            challenge("c8"),
            ("403 Forbidden", wrong.into()),
        ]);
        signed_in(&address, &AccountKey::new().unwrap());
        let error = delete_account("not the password at all").unwrap_err();
        assert_eq!(error.kind(), "invalid");
        assert!(session::kept().unwrap().is_some());
        served.join().unwrap();
    }

    /// Checks that `shown` is the recovery key of the account the first
    /// request of `requests` made, and that this device is signed in to it.
    fn signed_up_with(shown: &ShownKey, requests: &[Request]) {
        let sent = requests[0].json();
        let opened = AccountKey::open_recovery_wrap(
            sent["recovery_wrap"].as_str().unwrap(),
            &RecoveryKey::parse(&shown.key).unwrap(),
            sent["key_id"].as_str().unwrap(),
        );
        assert!(opened == Some(session::Online::open().unwrap().key));
    }

    #[test]
    fn older_server_refuses_account_changes() {
        // A server of 0.8, asked each time, as its owner may update it.
        let old = || {
            let health = json!({ "service": "vaultime-api", "sign_in": 2 });
            ("200 OK", health.to_string())
        };
        let (address, served) = serve(vec![old(), old(), old()]);
        let outdated = |error: VaultimeError| {
            assert_eq!(
                error.to_string(),
                VaultimeError::Cloud(SERVER_OUTDATED.into()).to_string()
            );
        };
        outdated(sign_up(&address, "anna", PASSWORD, None, &device()).unwrap_err());
        let recovery = RecoveryKey::new().unwrap().display();
        outdated(recover(&address, "anna", &recovery, PASSWORD, &device()).unwrap_err());
        super::super::fake::signed_in(&address, "account-1", &AccountKey::new().unwrap());
        outdated(change_password(PASSWORD, NEW_PASSWORD, false).unwrap_err());
        let requests = served.join().unwrap();
        assert_eq!(requests.len(), 3);
        assert!(
            requests
                .iter()
                .all(|sent| sent.head.starts_with("GET /healthz "))
        );
    }

    #[test]
    fn failed_delete_still_signs_out() {
        let (address, served) = serve(vec![("200 OK", "{}".into())]);
        signed_in(&address, &AccountKey::new().unwrap());
        // The sign-in goes, the key's delete fails.
        secure_storage::fail_after(1, 1, false);
        sign_out().unwrap_err();
        let requests = served.join().unwrap();
        assert_eq!(requests[0].json()["refresh_token"], "refresh");
    }

    #[test]
    fn failed_delete_ends_old_session() {
        // A sign in of 0.7 beside the current one.
        let (address, served) = serve(vec![
            ("200 OK", "{}".into()),
            ("200 OK", r#"{"success":true}"#.into()),
        ]);
        signed_in_with_old(&address);
        signed_in(&address, &AccountKey::new().unwrap());
        // The sign-in goes, the key's delete fails.
        secure_storage::fail_after(1, 1, false);
        sign_out().unwrap_err();
        let requests = served.join().unwrap();
        assert!(requests[1].head.starts_with("POST /v1/auth/logout "));
        assert_eq!(old_account().unwrap(), None);
    }

    #[test]
    fn renamed_device_sends_sealed_name() {
        // The change is signed over the server's challenge.
        let key = AccountKey::new().unwrap();
        let (address, served) = serve(vec![
            ("200 OK", r#"{"challenge":"c4","replay":1}"#.into()),
            ("204 No Content", String::new()),
        ]);
        signed_in(&address, &key);
        describe(&device()).unwrap();

        let requests = served.join().unwrap();
        assert!(requests[1].head.starts_with("POST /v2/devices/current "));
        assert!(
            requests[1]
                .header("vaultime-signature")
                .is_some_and(|signature| signature.starts_with("c4."))
        );
        let sealed = requests[1].json()["sealed_name"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(
            crate::backup::crypto::open_pc_name(&sealed, &key.names_key()).as_deref(),
            device().name.as_deref()
        );
    }

    #[test]
    fn new_passwords_need_length_variety() {
        assert!(new_password_problem("short").is_some());
        assert!(new_password_problem(&"ab".repeat(10)).is_some());
        assert!(new_password_problem(PASSWORD).is_none());
        assert!(new_password_problem("\u{1F3AE}a\u{1F3B2}bcdefghijklmn").is_none());
    }

    /// This install signed in with 0.7, its backup key set from a passphrase.
    fn signed_in_with_old(server: &str) -> Zeroizing<[u8; 32]> {
        let old = json!({
            "server": server, "access_token": "old-access", "refresh_token": "old-refresh",
            "expires_at": Utc::now(), "refresh_expires_at": Utc::now() + TimeDelta::days(30),
            "user": { "id": "account-1", "email": "anna@example.com" },
        });
        secure_storage::store_cloud_session(&old.to_string()).unwrap();
        secure_storage::store_cloud_backup_key("account-1", PASSWORD, None).unwrap();
        secure_storage::find_cloud_backup_key("account-1")
            .unwrap()
            .unwrap()
    }

    /// Opens the account key a move sent with `password`.
    fn moved_key(sent: &Value, password: &str) -> AccountKey {
        let wire: KdfWire = serde_json::from_value(sent["kdf"].clone()).unwrap();
        let settings = KdfSettings::from_wire(&wire).unwrap();
        AccountKey::open_password_wrap(
            sent["password_wrap"].as_str().unwrap(),
            &stretch(password, &settings).unwrap(),
            &settings,
            sent["key_id"].as_str().unwrap(),
        )
        .unwrap()
    }

    const NEW_PASSWORD: &str = "a new password for the move";

    /// The health check of a server that takes the move.
    fn health() -> (&'static str, String) {
        let body = json!({
            "service": "vaultime-api",
            "sign_in": crate::constants::SIGN_IN_VERSION,
            "replay": crate::constants::REPLAY_VERSION,
        });
        ("200 OK", body.to_string())
    }

    #[test]
    fn old_server_named_before_move() {
        // A server still on 0.7 says so before anything moves.
        let body = json!({ "service": "vaultime-api", "signups_open": true });
        let (address, served) = serve(vec![("200 OK", body.to_string())]);
        signed_in_with_old(&address);
        let error = move_old_account(OLD_PASSWORD, NEW_PASSWORD, None, &device()).unwrap_err();
        assert!(error.to_string().contains("older Vaultime"), "{error}");
        assert_eq!(served.join().unwrap().len(), 1);
        assert!(old_account().unwrap().is_some());
    }

    #[test]
    fn old_tokens_wiped() {
        // Wiped once dropped, and kept out of debug output.
        let old: OldSession = serde_json::from_value(json!({
            "server": "http://old", "refresh_token": "old-refresh", "user": { "id": "user-1" },
        }))
        .unwrap();
        let _: &SecretText = &old.refresh_token;
        let _: fn(&Server, &OldSession) -> Result<SecretText> = renew_old;
    }

    #[test]
    fn old_account_keeps_backup_key() {
        // It moves with a new password, and the sign in of 0.8 replaces the old one.
        let (address, served) = serve(vec![
            health(),
            ("200 OK", r#"{"access_token":"renewed"}"#.into()),
            ("200 OK", session_reply("anna@example.com")),
        ]);
        let legacy = signed_in_with_old(&address);
        assert_eq!(
            old_account().unwrap(),
            Some(OldAccount {
                server: address.clone(),
                username: "anna@example.com".into(),
                has_backup_key: true,
            })
        );
        let recovery = move_old_account(OLD_PASSWORD, NEW_PASSWORD, None, &device()).unwrap();

        let requests = served.join().unwrap();
        assert!(requests[0].head.starts_with("GET /healthz "));
        assert!(requests[1].head.starts_with("POST /v1/auth/refresh "));
        assert_eq!(requests[1].json()["refresh_token"], "old-refresh");
        assert!(requests[2].head.starts_with("POST /v2/auth/upgrade "));
        assert_eq!(requests[2].header("authorization"), Some("Bearer renewed"));
        let sent = requests[2].json();
        assert!(sent.get("username").is_none());
        assert_eq!(sent["old_password"], OLD_PASSWORD);
        verify(
            sent["signing_key"].as_str().unwrap(),
            &format!("vaultime upgrade v1\n{}", digest(&requests[2].body)),
            requests[2].header("vaultime-signature").unwrap(),
        );
        // The new password opens the account key, with the old backup key in it.
        assert_eq!(moved_key(&sent, NEW_PASSWORD).legacy(), Some(&*legacy));
        assert!(RecoveryKey::parse(&recovery.key).is_some());
        // The sign-in of 0.8 replaces the old one.
        assert!(session::kept().unwrap().is_some());
        assert_eq!(old_account().unwrap(), None);
        assert_eq!(
            secure_storage::find_cloud_backup_key("account-1").unwrap(),
            None
        );
    }

    #[test]
    fn move_checks_passphrase_on_newest() {
        // The old backup key is missing, so the newest backup checks its passphrase.
        let legacy = signed_in_with_old("http://127.0.0.1:9");
        secure_storage::clear_cloud_backup_key("account-1").unwrap();
        assert!(!old_account().unwrap().unwrap().has_backup_key);
        let renewed = r#"{"access_token":"renewed"}"#.to_owned();
        let backups = json!([
            { "status": "complete", "uploaded_at": Utc::now() - TimeDelta::days(2),
              "metadata_json": { "key_check": "an older key" } },
            { "status": "complete", "uploaded_at": Utc::now() - TimeDelta::days(1),
              "metadata_json": { "key_check": crate::backup::crypto::key_check(&legacy).unwrap() } },
            { "status": "complete", "uploaded_at": Utc::now(), "metadata_json": null },
            { "status": "pending", "uploaded_at": Utc::now(), "metadata_json": null },
        ])
        .to_string();
        let (address, served) = serve(vec![
            health(),
            ("200 OK", renewed.clone()),
            ("200 OK", backups.clone()),
            ("200 OK", renewed.clone()),
            ("200 OK", backups.clone()),
            ("200 OK", renewed),
            ("200 OK", backups),
            ("200 OK", session_reply("anna@example.com")),
        ]);
        signed_in_with_old(&address);
        secure_storage::clear_cloud_backup_key("account-1").unwrap();
        let error = move_old_account(OLD_PASSWORD, NEW_PASSWORD, None, &device()).unwrap_err();
        assert!(error.to_string().contains("backup passphrase"), "{error}");
        let error = move_old_account(
            OLD_PASSWORD,
            NEW_PASSWORD,
            Some("not the passphrase"),
            &device(),
        )
        .unwrap_err();
        assert!(matches!(error, VaultimeError::Invalid(_)), "{error}");
        assert!(old_account().unwrap().is_some());

        // Spaces around it did not count in 0.7 either.
        move_old_account(
            OLD_PASSWORD,
            NEW_PASSWORD,
            Some(&format!(" {PASSWORD} ")),
            &device(),
        )
        .unwrap();
        let requests = served.join().unwrap();
        assert!(requests[2].head.starts_with("GET /v1/backups "));
        assert_eq!(requests[2].header("authorization"), Some("Bearer renewed"));
        assert_eq!(
            moved_key(&requests[7].json(), NEW_PASSWORD).legacy(),
            Some(&*legacy)
        );
    }

    #[test]
    fn account_without_backups_moves_keyless() {
        let (address, served) = serve(vec![
            health(),
            ("200 OK", r#"{"access_token":"renewed"}"#.into()),
            ("200 OK", "[]".into()),
            ("200 OK", session_reply("anna@example.com")),
        ]);
        signed_in_with_old(&address);
        secure_storage::clear_cloud_backup_key("account-1").unwrap();
        move_old_account(OLD_PASSWORD, NEW_PASSWORD, None, &device()).unwrap();
        let requests = served.join().unwrap();
        assert_eq!(moved_key(&requests[3].json(), NEW_PASSWORD).legacy(), None);
        assert!(session::kept().unwrap().is_some());
    }

    #[test]
    fn failed_move_keeps_renewed_tokens() {
        // For the next try, as the server already replaced the old ones.
        let renewed = json!({
            "access_token": "renewed", "refresh_token": "renewed-refresh",
            "expires_at": Utc::now(), "refresh_expires_at": Utc::now() + TimeDelta::days(30),
            "user": { "id": "account-1", "email": "anna@example.com" },
        });
        let busy = r#"{"error":{"message":"try again later"}}"#.to_owned();
        let (address, served) = serve(vec![
            health(),
            ("200 OK", renewed.to_string()),
            ("503 Service Unavailable", busy),
        ]);
        signed_in_with_old(&address);
        assert!(move_old_account(OLD_PASSWORD, NEW_PASSWORD, None, &device()).is_err());
        assert_eq!(served.join().unwrap().len(), 3);
        let kept: serde_json::Value =
            serde_json::from_str(&secure_storage::load_cloud_session().unwrap().unwrap()).unwrap();
        assert_eq!(kept["refresh_token"], "renewed-refresh");
        assert_eq!(kept["server"], address);
        assert!(old_account().unwrap().is_some());
    }

    /// The renewed sign-in of 0.7.
    fn renewed() -> (&'static str, String) {
        ("200 OK", r#"{"access_token":"renewed"}"#.into())
    }

    #[test]
    fn lost_move_finished_later() {
        // Sent again with the token of 0.7 as kept, renewed before the move.
        let (address, served) = serve(vec![
            health(),
            renewed(),
            no_answer(),
            no_answer(),
            ("200 OK", session_reply("anna@example.com")),
        ]);
        let legacy = signed_in_with_old(&address);
        let error = move_old_account(OLD_PASSWORD, NEW_PASSWORD, None, &device()).unwrap_err();
        assert_eq!(error.kind(), "offline", "{error}");
        assert_eq!(pending_kind(), Some(PendingKind::Move));
        assert!(old_account().unwrap().is_some());
        let shown = finish(&device()).unwrap().unwrap();
        assert_eq!(old_account().unwrap(), None);
        let requests = served.join().unwrap();
        for at in [3, 4] {
            assert_eq!(requests[at].body, requests[2].body);
            assert_eq!(
                requests[at].header("idempotency-key"),
                requests[2].header("idempotency-key")
            );
            assert_eq!(requests[at].header("authorization"), Some("Bearer renewed"));
        }
        assert_eq!(
            moved_key(&requests[2].json(), NEW_PASSWORD).legacy(),
            Some(&*legacy)
        );
        signed_up_with(&shown, &requests[2..]);
    }

    #[test]
    fn spent_move_ends() {
        // The server kept no answer for the token of 0.7, which ran out, and
        // ended its sign-in.
        let refused = r#"{"error":{"message":"refresh token is invalid or expired"}}"#;
        let (address, served) = serve(vec![
            health(),
            renewed(),
            no_answer(),
            no_answer(),
            ("401 Unauthorized", refused.into()),
            ("401 Unauthorized", refused.into()),
            // The move's new password opens nothing, as it never came through.
            ("401 Unauthorized", WRONG_LOGIN.into()),
        ]);
        signed_in_with_old(&address);
        move_old_account(OLD_PASSWORD, NEW_PASSWORD, None, &device()).unwrap_err();
        let error = finish(&device()).unwrap_err();
        assert_eq!(error.kind(), "signed_out", "{error}");
        assert!(error.to_string().contains("new password"), "{error}");
        assert_eq!(session::kept_record().unwrap(), None);
        assert_eq!(old_account().unwrap(), None);
        let requests = served.join().unwrap();
        assert!(requests[5].head.starts_with("POST /v1/auth/refresh "));
        assert_eq!(requests[6].json()["username"], "anna@example.com");
    }

    const WRONG_LOGIN: &str = r#"{"error":{"message":"invalid username or password"}}"#;

    #[test]
    fn spent_move_signs_in() {
        // The move came through, and the server no longer keeps its answer.
        // The register it turns into gets lost too, and goes later.
        let refused = r#"{"error":{"message":"refresh token is invalid or expired"}}"#;
        let (address, served) = serve_fn(12, move |requests| match requests.len() {
            1 => health(),
            2 => renewed(),
            3 | 4 | 8 | 10 => no_answer(),
            5 | 6 => ("401 Unauthorized", refused.into()),
            7 | 9 | 11 => {
                let sent = requests[2].json();
                let login = json!({
                    "challenge": format!("c{}", requests.len()),
                    "password_wrap": sent["password_wrap"],
                    "key_id": sent["key_id"],
                });
                ("200 OK", login.to_string())
            }
            _ => ("200 OK", session_reply("anna@example.com")),
        });
        signed_in_with_old(&address);
        move_old_account(OLD_PASSWORD, NEW_PASSWORD, None, &device()).unwrap_err();
        assert_eq!(pending().unwrap().unwrap().username, "anna@example.com");
        assert_eq!(finish(&device()).unwrap_err().kind(), "offline");
        // The register keeps the name of 0.7, as the sign-in of 0.7 went.
        assert_eq!(old_account().unwrap(), None);
        let waiting = pending().unwrap().unwrap();
        assert_eq!(
            (waiting.step, waiting.username.as_str()),
            (PendingKind::SignIn, "anna@example.com")
        );
        let shown = finish(&device()).unwrap().unwrap();
        assert_eq!(pending_kind(), None);
        let requests = served.join().unwrap();
        for at in [6, 8, 10] {
            assert_eq!(requests[at].json()["username"], "anna@example.com");
            assert_eq!(
                requests[at].json()["login_key"],
                requests[2].json()["login_key"]
            );
        }
        assert!(requests[11].head.starts_with("POST /v2/devices/register "));
        assert!(
            requests[11]
                .header("vaultime-signature")
                .unwrap()
                .starts_with("c11.")
        );
        signed_up_with(&shown, &requests[2..]);
    }

    #[test]
    fn spent_old_sign_in_forgotten() {
        // A weak new password is refused before the server is asked.
        signed_in_with_old("http://127.0.0.1:9");
        assert!(matches!(
            move_old_account(OLD_PASSWORD, "short", None, &device()),
            Err(VaultimeError::Invalid(_))
        ));
        assert!(old_account().unwrap().is_some());

        let refused = r#"{"error":{"message":"refresh token is invalid or expired"}}"#.to_owned();
        let (address, served) = serve(vec![health(), ("401 Unauthorized", refused)]);
        signed_in_with_old(&address);
        let error = move_old_account(OLD_PASSWORD, NEW_PASSWORD, None, &device()).unwrap_err();
        assert_eq!(error.kind(), "signed_out", "{error}");
        assert_eq!(served.join().unwrap().len(), 2);
        assert_eq!(old_account().unwrap(), None);
        assert_eq!(session::kept().unwrap(), None);
    }

    #[test]
    fn recovery_key_note_names_account() {
        // It takes a .txt name, and only the owner may read the file.
        let dir = crate::test_support::scratch("recovery-note");
        fs::create_dir_all(&dir).unwrap();
        let key = String::clone(&RecoveryKey::new().unwrap().display());
        assert!(save_recovery_key(&dir.join("key.exe"), &key).is_err());
        assert!(save_recovery_key(&dir.join("key.txt"), "not a key").is_err());
        assert_eq!(
            save_recovery_key(&dir.join("typed without one"), &key).unwrap(),
            dir.join("typed without one.txt")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |name: &str| fs::metadata(dir.join(name)).unwrap().permissions().mode();
            assert_eq!(mode("typed without one.txt") & 0o777, 0o600);
            // A file that was there and others could read is closed to them.
            fs::write(dir.join("there before.txt"), "").unwrap();
            fs::set_permissions(
                dir.join("there before.txt"),
                fs::Permissions::from_mode(0o644),
            )
            .unwrap();
            save_recovery_key(&dir.join("there before.txt"), &key).unwrap();
            assert_eq!(mode("there before.txt") & 0o777, 0o600);
        }

        let stored = Stored {
            server: "https://vaultime.example.com".into(),
            account_id: "account-1".into(),
            username: "anna".into(),
            device_id: "device-1".into(),
            access_token: "access".into(),
            refresh_token: "refresh".into(),
            expires_at: Utc::now(),
            refresh_expires_at: Utc::now(),
        };
        session::keep(
            &stored,
            &AccountKey::new().unwrap(),
            crate::cloud::record::Trust::None,
        )
        .unwrap();
        let path = dir.join("Vaultime recovery key.TXT");
        assert_eq!(save_recovery_key(&path, &key.to_lowercase()).unwrap(), path);
        let note = fs::read_to_string(&path).unwrap();
        assert!(
            note.contains("Account: anna on https://vaultime.example.com"),
            "{note}"
        );
        assert!(note.contains(&format!("Recovery key: {key}\n")), "{note}");
    }

    #[test]
    fn sign_out_forgets_even_offline() {
        // It ends the session on a server that answers, and keeps no keys.
        let (address, served) = serve(vec![("200 OK", r#"{"success":true}"#.into())]);
        let stored = Stored {
            server: address,
            account_id: "account-1".into(),
            username: "anna".into(),
            device_id: "device-1".into(),
            access_token: "access".into(),
            refresh_token: "refresh-1".into(),
            expires_at: Utc::now(),
            refresh_expires_at: Utc::now(),
        };
        session::keep(
            &stored,
            &AccountKey::new().unwrap(),
            crate::cloud::record::Trust::None,
        )
        .unwrap();
        sign_out().unwrap();
        let requests = served.join().unwrap();
        assert_eq!(requests[0].json()["refresh_token"], "refresh-1");
        assert_eq!(session::kept().unwrap(), None);

        // A server that hangs up at once, as a closed port on Windows takes
        // seconds to refuse.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let offline = Stored {
            server: format!("http://{}", listener.local_addr().unwrap()),
            ..stored
        };
        let hung_up = std::thread::spawn(move || drop(listener.accept().unwrap()));
        session::keep(
            &offline,
            &AccountKey::new().unwrap(),
            crate::cloud::record::Trust::None,
        )
        .unwrap();
        sign_out().unwrap();
        hung_up.join().unwrap();
        assert_eq!(session::kept().unwrap(), None);
    }

    #[test]
    fn sign_out_forgets_unmoved_account() {
        // A sign in of 0.7 that never moved, with its backup key.
        let (address, served) = serve(vec![("200 OK", r#"{"success":true}"#.into())]);
        signed_in_with_old(&address);
        sign_out().unwrap();
        let requests = served.join().unwrap();
        assert!(requests[0].head.starts_with("POST /v1/auth/logout "));
        assert_eq!(requests[0].json()["refresh_token"], "old-refresh");
        assert_eq!(old_account().unwrap(), None);
        assert_eq!(
            secure_storage::find_cloud_backup_key("account-1").unwrap(),
            None
        );
    }
}
