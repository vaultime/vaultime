// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Signing up, in and out, and the changes a signed-in device makes to its
//! account. Each takes what the player typed and keeps the sign-in in the
//! credential store, and the page learns only whether it worked. Every
//! change the server keeps is signed with the account key.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use chrono::{DateTime, Utc};
use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::json;
use zeroize::Zeroizing;

use super::client::{Answer, Change, Once, Refusal, Server};
use super::keys::{
    AccountKey, KdfSettings, KdfWire, PasswordKeys, RecoveryKey, SecretHex, stretch,
};
use super::session::{self, Online, Stored, Tokens};
use super::tags::Tags;
use crate::backup::crypto::seal_pc_name;
#[cfg(unix)]
use crate::constants::PRIVATE_FILE_MODE;
use crate::constants::{
    BACKUP_KEY_BYTES, CLOUD_BACKUP_LIST_MAX_BYTES, LOST_ANSWER_RESENDS, MIN_PASSWORD_CHARS,
    MIN_PASSWORD_DISTINCT_CHARS,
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
    id: String,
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

// What a change the server makes once says when its answer got lost.
const PASSWORD_UNKNOWN: &str = "the server's answer got lost and the server did not answer \
    again, so the password may have changed. If the old one no longer works, use the new one.";
const PASSWORD_LOST: &str = "the server's answers got lost, and the password has not changed \
    yet. Try again once the server answers, and if the old password no longer works by then, \
    use the new one.";
const RECOVERY_KEY_UNSETTLED: &str = "the server's answer got lost, so Vaultime could not tell \
    whether this recovery key replaced the one you saved before. Keep both, and make a new one \
    once the server answers.";
const DELETE_UNKNOWN: &str = concat!(
    "the server's answer got lost and the server did not answer again, so the account may ",
    "have been deleted. Pick Delete account again once the server answers, and if it was, ",
    "this ",
    device!(),
    " signs out."
);
const DELETE_SIGNED_OUT: &str = concat!(
    "the server's answer got lost, and the server ended the sign-in of this ",
    device!(),
    " meanwhile, so the account may have been deleted. Sign in to see whether it is still ",
    "there."
);
const DELETE_LOST: &str = concat!(
    "the server's answers got lost, and the account was still there when Vaultime last asked. ",
    "Pick Delete account again once the server answers. If this ",
    device!(),
    " is signed out by then, the account may be gone."
);

/// What a sign-up or a move from 0.7 says when its answer got lost.
struct LostTexts {
    /// The server did not say whether it made the change.
    unsettled: &'static str,
    /// It made the change, but this device could not sign in to it yet.
    sign_in_later: &'static str,
    /// Every answer got lost, and the server said it made nothing so far.
    resent: &'static str,
    /// It made the change with the password typed the first time.
    first_password: &'static str,
}

static SIGN_UP_LOST: LostTexts = LostTexts {
    unsettled: "the server's answer got lost and the server did not answer again, so Vaultime \
        could not tell whether it made the account. Keep the recovery key it showed, which is \
        the account's if it did, and pick Create account again once the server answers: \
        Vaultime then finishes the account with the same keys.",
    sign_in_later: concat!(
        "the server made the account, but this ",
        device!(),
        " could not sign in to it yet. Pick Create account again to sign in."
    ),
    resent: "the server's answers got lost, and it held no such account when Vaultime last \
        asked. Keep the recovery key it showed, in case the last try still came through, and \
        pick Create account again once the server answers.",
    first_password: "the server made this account with the password you typed the first time. \
        Type that one again to finish the account.",
};

static MOVE_LOST: LostTexts = LostTexts {
    unsettled: "the server's answer got lost and the server did not answer again, so Vaultime \
        could not tell whether the account moved. Keep the recovery key it showed, which is \
        the account's if it did, and pick Move the account again once the server answers: \
        Vaultime then finishes the move with the same keys.",
    sign_in_later: concat!(
        "the account moved, but this ",
        device!(),
        " could not sign in to it yet. Pick Move the account again to sign in."
    ),
    resent: "the server's answers got lost, and the account had not moved when Vaultime last \
        asked. Keep the recovery key it showed, in case the last try still came through, and \
        pick Move the account again once the server answers.",
    first_password: "the account moved with the new password you typed the first time. Type \
        that one again to finish the move.",
};

/// A recovery key to show once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct ShownKey {
    pub key: String,
    /// What is not finished yet and what to do, when the server's answer
    /// got lost before Vaultime could finish. None once the key works.
    pub unsettled: Option<String>,
}

impl ShownKey {
    fn of(recovery: &RecoveryKey, unsettled: Option<&str>) -> Self {
        Self {
            key: String::clone(&recovery.display()),
            unsettled: unsettled.map(str::to_owned),
        }
    }

    /// The key once it works, else what is not finished as the error, for
    /// tests.
    #[cfg(test)]
    fn settled(self) -> Result<String> {
        match self.unsettled {
            None => Ok(self.key),
            Some(unsettled) => Err(VaultimeError::Offline(unsettled)),
        }
    }
}

/// The keys of a new account, made once, so a change sent again after its
/// answer got lost sends the same.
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

    /// Whether these keys came from `password`.
    fn of_password(&self, password: &str) -> Result<bool> {
        Ok(stretch(password, &self.settings)?.login_key == self.keys.login_key)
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

    /// Whether the account `username` on `server` has these keys, by the
    /// random salt of their password, which the server names for it.
    fn landed(&self, server: &Server, username: &str) -> Landed {
        landed(server, username, &self.settings)
    }

    /// Signs this device in to the account these keys made.
    fn sign_in(&self, server: &Server, username: &str, device: &ThisDevice) -> Result<()> {
        let reply = log_in_with(server, username, &self.keys)?;
        open_and_register(server, &reply, &self.keys, &self.settings, device)
    }
}

/// Whether a change whose answer got lost went through, as the server
/// tells when asked.
enum Landed {
    Yes,
    No,
    Unknown,
}

/// Whether the password of the account `username` is stretched with
/// `settings`, whose salt is random, so only a change this device made
/// names it.
fn landed(server: &Server, username: &str, settings: &KdfSettings) -> Landed {
    let named: Result<KdfWire> = server.call(
        Method::POST,
        "/v2/auth/params",
        None,
        Some(&json!({ "username": username })),
    );
    match named {
        Ok(wire) if wire.salt.eq_ignore_ascii_case(&settings.wire().salt) => Landed::Yes,
        Ok(_) => Landed::No,
        Err(error) => {
            log::warn!("could not ask whether a change went through: {error}");
            Landed::Unknown
        }
    }
}

/// How a change the server makes once ended.
enum Settled<T> {
    /// The server answered.
    Answered(T),
    /// Its answer got lost, and the server says it made the change.
    Landed,
    /// Its answer got lost, and the server did not say whether it made it.
    Unknown,
    /// Every answer got lost, or the server turned the last try down for
    /// now, with the reason it gave if it gave one, and it says it made
    /// nothing yet.
    Lost(Option<String>),
}

/// `text`, followed by the reason the server gave when it turned the last
/// try down for now, if it did.
fn with_reason(text: &str, reason: Option<&str>) -> String {
    match reason {
        Some(reason) => format!("{text} The server said: {reason}"),
        None => text.to_owned(),
    }
}

/// Sends a change the server makes once with `send`, where a change with an
/// id goes again under it first while its answers get lost, see
/// `Server::deliver`. When its answer still got lost, asks the server with
/// `landed` whether it made the change, and sends it again while it says
/// no. Once a change went out before, as
/// `sent_before` says at first, the one before may still come through late,
/// so a refusal for good is the server's only when `landed` says it made nothing,
/// and a send that fails leaves it unknown.
fn settle<T>(
    mut sent_before: bool,
    mut send: impl FnMut() -> Result<Once<T>>,
    landed: impl Fn() -> Landed,
) -> Result<Settled<T>> {
    for _ in 0..=LOST_ANSWER_RESENDS {
        let once = match send() {
            Ok(once) => once,
            Err(error) if sent_before => {
                log::warn!("sending a change again failed: {error}");
                return Ok(Settled::Unknown);
            }
            Err(error) => return Err(error),
        };
        let answer = match once {
            Once::Answered(answer) => answer,
            Once::Lost(error) => {
                log::warn!("the answer to a change got lost: {error}");
                sent_before = true;
                match landed() {
                    Landed::Yes => return Ok(Settled::Landed),
                    Landed::No => continue,
                    Landed::Unknown => return Ok(Settled::Unknown),
                }
            }
        };
        return match answer {
            Ok(answer) => Ok(Settled::Answered(answer)),
            Err(refusal) if sent_before => match landed() {
                Landed::Yes => Ok(Settled::Landed),
                Landed::No if refusal.is_final() => Err(refusal.into_error()),
                // A server that failed or asked to wait may still make the
                // one sent before.
                Landed::No => {
                    let said = refusal.said();
                    let reason = refusal.into_error().user_message();
                    log::warn!("a change sent again was not taken: {reason}");
                    Ok(Settled::Lost(said.then_some(reason)))
                }
                Landed::Unknown => {
                    log::warn!("a change sent again was refused: {}", refusal.into_error());
                    Ok(Settled::Unknown)
                }
            },
            Err(refusal) => Err(refusal.into_error()),
        };
    }
    Ok(Settled::Lost(None))
}

/// A sign-up or a move whose answer got lost before Vaultime could tell
/// whether the server made it, kept while Vaultime runs, so trying again
/// asks first and finishes it with the same keys.
struct Unsettled {
    server: String,
    username: String,
    /// The account of 0.7 a move is for, None for a sign-up.
    old_id: Option<String>,
    account: Box<NewAccount>,
}

#[cfg(not(test))]
fn unsettled() -> MutexGuard<'static, Option<Unsettled>> {
    static UNSETTLED: Mutex<Option<Unsettled>> = Mutex::new(None);
    UNSETTLED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The same for each test thread, as each keeps a credential store of its own.
#[cfg(test)]
fn unsettled() -> MutexGuard<'static, Option<Unsettled>> {
    thread_local! {
        static UNSETTLED: &'static Mutex<Option<Unsettled>> = Box::leak(Box::default());
    }
    UNSETTLED.with(|unsettled| unsettled.lock().unwrap_or_else(PoisonError::into_inner))
}

/// A sign-up or a move from 0.7: a change the server makes once, which
/// gives the account new keys and signs this device in.
struct Making<'a> {
    server: &'a Server,
    username: &'a str,
    /// The account of 0.7 a move is for, None for a sign-up.
    old_id: Option<&'a str>,
    device: &'a ThisDevice,
    lost: &'static LostTexts,
}

/// Where a sign-up or a move begun before stands.
enum Begun {
    /// None was begun for the account, or one with another password that
    /// the server did not make.
    No,
    /// The server did not make it, so its keys go again.
    Again(Box<NewAccount>),
    /// Its key, finished now or still unsettled.
    Shown(ShownKey),
}

impl Making<'_> {
    /// Takes up the change begun before for the same account, asking the
    /// server whether it made it.
    fn begun(&self, password: &str) -> Result<Begun> {
        let taken = unsettled().take();
        let account = match taken {
            Some(begun)
                if begun.server == self.server.address()
                    && begun.username == self.username
                    && begun.old_id.as_deref() == self.old_id =>
            {
                begun.account
            }
            other => {
                *unsettled() = other;
                return Ok(Begun::No);
            }
        };
        let same = account.of_password(password)?;
        match account.landed(self.server, self.username) {
            Landed::Yes if same => self.finish(account).map(Begun::Shown),
            Landed::No if same => Ok(Begun::Again(account)),
            Landed::No => Ok(Begun::No),
            Landed::Yes => {
                self.keep(account, self.lost.first_password);
                Err(VaultimeError::Invalid(self.lost.first_password.into()))
            }
            Landed::Unknown if same => Ok(Begun::Shown(self.keep(account, self.lost.unsettled))),
            Landed::Unknown => {
                self.keep(account, self.lost.unsettled);
                Err(VaultimeError::Offline(self.lost.unsettled.into()))
            }
        }
    }

    /// Sends `account` with `send` until the server made it or tells
    /// nothing more. `again` when it went out before.
    fn send(
        &self,
        account: Box<NewAccount>,
        again: bool,
        mut send: impl FnMut(&NewAccount) -> Result<Once<SessionReply>>,
    ) -> Result<ShownKey> {
        let settled = settle(
            again,
            || send(&account),
            || account.landed(self.server, self.username),
        )?;
        match settled {
            Settled::Answered(reply) => match keep_or_end(self.server, reply, &account.key) {
                Ok(()) => {
                    self.done();
                    Ok(ShownKey::of(&account.recovery, None))
                }
                Err(error) => {
                    log::warn!("the server made the change, but its sign-in was not kept: {error}");
                    Ok(self.keep(account, self.lost.sign_in_later))
                }
            },
            Settled::Landed => self.finish(account),
            Settled::Unknown => Ok(self.keep(account, self.lost.unsettled)),
            // The last one may still come through.
            Settled::Lost(reason) => {
                Ok(self.keep(account, &with_reason(self.lost.resent, reason.as_deref())))
            }
        }
    }

    /// Signs this device in to the account the server made with `account`
    /// when its answer got lost.
    fn finish(&self, account: Box<NewAccount>) -> Result<ShownKey> {
        if let Err(error) = account.sign_in(self.server, self.username, self.device) {
            log::warn!("the server made the change, but signing in after it failed: {error}");
            return Ok(self.keep(account, self.lost.sign_in_later));
        }
        self.done();
        Ok(ShownKey::of(&account.recovery, None))
    }

    /// Forgets the sign-in of 0.7 once its account moved.
    fn done(&self) {
        if let Some(old_id) = self.old_id {
            forget_old(old_id);
        }
    }

    /// Keeps `account` for the next try, and returns its key with what is
    /// not finished.
    fn keep(&self, account: Box<NewAccount>, unsettled_text: &str) -> ShownKey {
        let shown = ShownKey::of(&account.recovery, Some(unsettled_text));
        *unsettled() = Some(Unsettled {
            server: self.server.address().to_owned(),
            username: self.username.to_owned(),
            old_id: self.old_id.map(str::to_owned),
            account,
        });
        shown
    }
}

/// `sign_up_shown`, failing while the account is not finished, for tests.
#[cfg(test)]
pub(crate) fn sign_up(
    address: &str,
    username: &str,
    password: &str,
    signup_code: Option<&str>,
    device: &ThisDevice,
) -> Result<String> {
    sign_up_shown(address, username, password, signup_code, device)?.settled()
}

/// Makes an account with new keys and signs this device in. Returns the
/// recovery key to show once, also when the account is not finished. A
/// sign-up whose answer got lost before Vaultime could tell whether the
/// server made the account is finished by the next one with the same
/// server, username and password.
pub fn sign_up_shown(
    address: &str,
    username: &str,
    password: &str,
    signup_code: Option<&str>,
    device: &ThisDevice,
) -> Result<ShownKey> {
    store_answers()?;
    let server = Server::new(address)?;
    server.require_replay()?;
    let username = username.trim();
    let signup_code = signup_code.map(str::trim).filter(|code| !code.is_empty());
    let making = Making {
        server: &server,
        username,
        old_id: None,
        device,
        lost: &SIGN_UP_LOST,
    };
    let (account, again) = match making.begun(password)? {
        Begun::Shown(shown) => return Ok(shown),
        Begun::Again(account) => (account, true),
        Begun::No => (Box::new(NewAccount::new(password, None)?), false),
    };
    making.send(account, again, |account| {
        let body = SignUp {
            keys: account.body(device)?,
            username,
            signup_code,
        };
        server.self_signed(
            "/v2/auth/signup",
            None,
            &body,
            ("vaultime signup v1", &account.key.signing_key()),
        )
    })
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

/// `move_old_account_shown`, failing while the move is not finished, for
/// tests.
#[cfg(test)]
pub(crate) fn move_old_account(
    old_password: &str,
    new_password: &str,
    old_passphrase: Option<&str>,
    device: &ThisDevice,
) -> Result<String> {
    move_old_account_shown(old_password, new_password, old_passphrase, device)?.settled()
}

/// Moves the account this install is signed in to with 0.7 to the keys of
/// 0.8, with its password of 0.7, which the server checks against the hash
/// it kept, and a new password, and signs this device in. The account's 0.7
/// backup key comes along inside the new wraps, so its older backups still
/// open: the one this install keeps, else the one of `old_passphrase`,
/// which the newest backup checks. An account without backups needs no old
/// key. Returns the recovery key to show once, also when the move is not
/// finished. A move whose answer got lost before Vaultime could tell
/// whether the server made it is finished by the next one with the same
/// new password.
pub fn move_old_account_shown(
    old_password: &str,
    new_password: &str,
    old_passphrase: Option<&str>,
    device: &ThisDevice,
) -> Result<ShownKey> {
    let old = old_session()?.ok_or_else(|| VaultimeError::SignedOut(OLD_SIGN_IN_GONE.into()))?;
    if old_password.is_empty() {
        return Err(VaultimeError::Invalid(OLD_PASSWORD_MISSING.into()));
    }
    if let Some(problem) = new_password_problem(new_password) {
        return Err(VaultimeError::Invalid(problem));
    }
    // Before the server renews the sign-in of 0.7, whose new tokens this
    // device could not keep otherwise.
    store_answers()?;
    let server = Server::new(&old.server)?;
    // A server still on 0.7 or 0.8 says so, instead of failing the move
    // halfway or taking it twice.
    server.require_replay()?;
    let making = Making {
        server: &server,
        username: &old.user.username,
        old_id: Some(&old.user.id),
        device,
        lost: &MOVE_LOST,
    };
    let begun = match making.begun(new_password)? {
        Begun::Shown(shown) => return Ok(shown),
        Begun::Again(account) => Some(account),
        Begun::No => None,
    };
    let access_token = renew_old(&server, &old)?;
    let (account, again) = if let Some(account) = begun {
        (account, true)
    } else {
        // The server takes the move once, so a key left behind stays behind.
        let legacy = match secure_storage::find_cloud_backup_key(&old.user.id)? {
            Some(legacy) => Some(legacy),
            None => old_key_from(&server, &access_token, &old.user.id, old_passphrase)?,
        };
        (
            Box::new(NewAccount::new(new_password, legacy.as_deref())?),
            false,
        )
    };
    making.send(account, again, |account| {
        let body = Upgrade {
            keys: account.body(device)?,
            old_password,
        };
        server.self_signed(
            "/v2/auth/upgrade",
            Some(&*access_token),
            &body,
            ("vaultime upgrade v1", &account.key.signing_key()),
        )
    })
}

/// Renews the sign-in of 0.7, whose kept access token may have run out, and
/// keeps the new tokens, so a move that fails later can be tried again.
/// Returns the new access token.
fn renew_old(server: &Server, old: &OldSession) -> Result<SecretText> {
    let renewed: Answer<serde_json::Value> = server.send(
        server
            .request(Method::POST, "/v1/auth/refresh", None)
            .json(&json!({ "refresh_token": old.refresh_token })),
    )?;
    let renewed = match renewed {
        Ok(renewed) => renewed,
        Err(refusal) if refusal.status == StatusCode::UNAUTHORIZED => {
            forget_old(&old.user.id);
            return Err(VaultimeError::SignedOut(OLD_SIGN_IN_GONE.into()));
        }
        Err(refusal) => return Err(refusal.into_error()),
    };
    keep_old_tokens(&renewed)?;
    renewed["access_token"]
        .as_str()
        .map(SecretText::from)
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

/// Signs this device in with the password.
pub fn sign_in(address: &str, username: &str, password: &str, device: &ThisDevice) -> Result<()> {
    store_answers()?;
    let server = Server::new(address)?;
    let (reply, keys, settings) = log_in(&server, username, password)?;
    open_and_register(&server, &reply, &keys, &settings, device)
}

/// Opens the account key a sign-in handed out with the password's `keys`
/// and registers this device with it.
fn open_and_register(
    server: &Server,
    reply: &SignInReply,
    keys: &PasswordKeys,
    settings: &KdfSettings,
    device: &ThisDevice,
) -> Result<()> {
    let key = AccountKey::open_password_wrap(&reply.password_wrap, keys, settings, &reply.key_id)
        .ok_or_else(foreign_key)?;
    register(server, &reply.challenge, &key, device)
}

/// Sets a new password with the recovery key and signs this device in with
/// it. The other devices stay signed in.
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
    store_answers()?;
    let server = Server::new(address)?;
    server.require_replay()?;
    let answer: Answer<RecoveryReply> =
        server.send(server.request(Method::POST, "/v2/auth/recover", None).json(
            &RecoveryProbe {
                username: username.trim(),
                recovery_login_key: SecretHex::of(&*recovery.login_key()),
            },
        ))?;
    let reply = answer.map_err(|refusal| {
        if refusal.status == StatusCode::UNAUTHORIZED {
            VaultimeError::Invalid("the username or the recovery key is wrong.".into())
        } else {
            refusal.into_error()
        }
    })?;
    let key = AccountKey::open_recovery_wrap(&reply.recovery_wrap, &recovery, &reply.key_id)
        .ok_or_else(foreign_key)?;
    let (body, keys, settings) = NewPassword::with_keys(new_password, &key, false)?;
    let _: () = server
        .signed(
            Method::POST,
            "/v2/auth/recover/password",
            None,
            Some(&body),
            (&reply.challenge, &key.signing_key()),
        )?
        .map_err(Refusal::into_error)?;
    // This device just stretched the new password, so it signs in with
    // those keys instead of asking how to stretch it.
    let signed_in = log_in_with(&server, username.trim(), &keys)?;
    open_and_register(&server, &signed_in, &keys, &settings, device)
}

/// Sets a new password from this signed-in device, with the current one,
/// which the server checks. With `sign_out_others`, every other device
/// signs in again. A change whose answer still got lost once it went again
/// under its id is checked with the server by the salt of the new password,
/// and sent again while the server says it made none.
pub fn change_password(current: &str, new: &str, sign_out_others: bool) -> Result<()> {
    let online = Online::open()?;
    online.server.require_replay()?;
    let (change, _, settings) = NewPassword::with_keys(new, &online.key, sign_out_others)?;
    let body = Proven {
        change,
        proof: Proof::of(&online, current)?,
    };
    let change = Change::new(Method::POST, "/v2/account/password", Some(&body))?;
    let username = online.tokens().username;
    let settled = settle(
        false,
        || online.change_once::<()>(&change),
        || landed(&online.server, &username, &settings),
    )?;
    match settled {
        Settled::Answered(()) | Settled::Landed => Ok(()),
        Settled::Unknown => Err(VaultimeError::Offline(PASSWORD_UNKNOWN.into())),
        Settled::Lost(reason) => Err(VaultimeError::Offline(with_reason(
            PASSWORD_LOST,
            reason.as_deref(),
        ))),
    }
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
/// checks. Returns the new one to show once. A change whose answer still
/// got lost once it went again under its id is checked with the server by
/// a recovery with the new key, and sent again while the server says it
/// made none. When Vaultime cannot tell, the
/// key comes back unsettled, as the earlier one may still be the one that
/// works.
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
    let change = Change::new(Method::POST, "/v2/account/recovery", Some(&body))?;
    let username = online.tokens().username;
    let settled = settle(
        false,
        || online.change_once::<()>(&change),
        || recovers(&online.server, &username, &recovery),
    )?;
    Ok(match settled {
        Settled::Answered(()) | Settled::Landed => ShownKey::of(&recovery, None),
        // One sent last may still come through.
        Settled::Unknown => ShownKey::of(&recovery, Some(RECOVERY_KEY_UNSETTLED)),
        Settled::Lost(reason) => ShownKey::of(
            &recovery,
            Some(&with_reason(RECOVERY_KEY_UNSETTLED, reason.as_deref())),
        ),
    })
}

/// Whether `recovery` is the recovery key of the account `username`, as a
/// recovery with it tells.
fn recovers(server: &Server, username: &str, recovery: &RecoveryKey) -> Landed {
    let probe = RecoveryProbe {
        username,
        recovery_login_key: SecretHex::of(&*recovery.login_key()),
    };
    let answer: Result<Answer<serde_json::Value>> = server.send(
        server
            .request(Method::POST, "/v2/auth/recover", None)
            .json(&probe),
    );
    match answer {
        Ok(Ok(_)) => Landed::Yes,
        Ok(Err(refusal)) if refusal.status == StatusCode::UNAUTHORIZED => Landed::No,
        Ok(Err(refusal)) => {
            let error = refusal.into_error();
            log::warn!("could not ask whether a new recovery key went through: {error}");
            Landed::Unknown
        }
        Err(error) => {
            log::warn!("could not ask whether a new recovery key went through: {error}");
            Landed::Unknown
        }
    }
}

/// Deletes the account on the server, with its current password, which the
/// server checks, and forgets this device's sign-in. A deletion whose answer
/// still got lost once it went again under its id is sent again while this
/// device's sign-in still works, which
/// shows that the account is still there. A sign-in the server refuses
/// tells nothing, as another device may have ended it, so Vaultime then
/// says that the account may be gone.
pub fn delete_account(password: &str) -> Result<()> {
    let online = Online::open()?;
    online.server.require_replay()?;
    let proof = Proof::of(&online, password)?;
    let change = Change::new(Method::DELETE, "/v2/account", Some(&proof))?;
    let settled = settle(
        false,
        || online.change_once::<()>(&change),
        || still_there(&online),
    )?;
    let pending = match settled {
        Settled::Answered(()) | Settled::Landed => None,
        Settled::Unknown => Some(DELETE_UNKNOWN.to_owned()),
        Settled::Lost(reason) => Some(with_reason(DELETE_LOST, reason.as_deref())),
    };
    if let Some(pending) = pending {
        // A sign-in the server refused meanwhile is forgotten already.
        return Err(if session::kept()?.is_none() {
            VaultimeError::SignedOut(DELETE_SIGNED_OUT.into())
        } else {
            VaultimeError::Offline(pending)
        });
    }
    // The server holds nothing of it anymore, so a sign-in kept by mistake
    // is refused and forgotten at its next use.
    if let Err(error) = session::forget() {
        log::warn!("the account is deleted, but its sign-in was not forgotten: {error}");
    }
    Ok(())
}

/// Whether the account is still there, as this device's sign-in still
/// working shows.
fn still_there(online: &Online) -> Landed {
    match online.call::<serde_json::Value>(Method::GET, "/v2/account/challenge", None::<&()>) {
        Ok(_) => Landed::No,
        Err(error) => {
            log::warn!("could not ask whether the account is still there: {error}");
            Landed::Unknown
        }
    }
}

/// Signs this device out and forgets its keys. The server ends the session
/// when it can be reached.
pub fn sign_out() -> Result<()> {
    // A change begun before is the player's to leave behind.
    *unsettled() = None;
    // Forgotten first, so a renewal that ends meanwhile ends its own tokens.
    // A server that cannot be reached hears of it later.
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
    let answer: Answer<SignInReply> = server.send(
        server
            .request(Method::POST, "/v2/auth/login", None)
            .json(&LogIn {
                username,
                login_key: SecretHex::of(&keys.login_key),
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

/// Registers this device with a challenge of the sign-in and keeps its
/// session.
fn register(server: &Server, challenge: &str, key: &AccountKey, device: &ThisDevice) -> Result<()> {
    let reply: SessionReply = server
        .signed(
            Method::POST,
            "/v2/devices/register",
            None,
            Some(&device.body(key)?),
            (challenge, &key.signing_key()),
        )?
        .map_err(Refusal::into_error)?;
    keep_or_end(server, reply, key)
}

/// Keeps the session of `reply`, else ends it on the server, as nothing
/// on this device would hold its token.
fn keep_or_end(server: &Server, reply: SessionReply, key: &AccountKey) -> Result<()> {
    let (token, until) = (
        reply.tokens.refresh_token.clone(),
        reply.tokens.refresh_expires_at,
    );
    keep_session(server, reply, key).inspect_err(|_| session::end_through(server, &token, until))
}

/// Starts telling servers of sign-outs kept for later in the background,
/// also while the store takes no writes. Then fails while it takes none,
/// before the server makes an account or a sign-in this device could not
/// keep, whose recovery key would never show.
fn store_answers() -> Result<()> {
    session::end_pending_sign_outs();
    secure_storage::check_writes()
}

pub(super) fn keep_session(server: &Server, reply: SessionReply, key: &AccountKey) -> Result<()> {
    let stored = Stored {
        server: server.address().to_owned(),
        account_id: reply.account.id,
        username: reply.account.username,
        device_id: reply.device.id,
        access_token: reply.tokens.access_token,
        refresh_token: reply.tokens.refresh_token,
        expires_at: reply.tokens.expires_at,
        refresh_expires_at: reply.tokens.refresh_expires_at,
    };
    session::keep(&stored, key, server.trust())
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
        let shown = sign_up_shown(&address, " Anna ", PASSWORD, Some(" code "), &device()).unwrap();
        assert_eq!(shown.unsettled, None);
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
    fn unwritable_store_stops_sign_in() {
        // Before the server hears of it, for a sign up, a sign in or a recovery.
        let (address, served) = serve(Vec::new());
        let recovery = RecoveryKey::new().unwrap().display();
        // A store that answers reads but takes no writes is a locked one.
        for reads in [true, false] {
            secure_storage::fail_next(usize::MAX, reads);
            for error in [
                sign_up(&address, "anna", PASSWORD, None, &device()).unwrap_err(),
                sign_in(&address, "anna", PASSWORD, &device()).unwrap_err(),
                recover(&address, "anna", &recovery, PASSWORD, &device()).unwrap_err(),
            ] {
                assert!(error.to_string().contains("secure storage"), "{error}");
            }
        }
        secure_storage::fail_next(0, false);
        assert!(served.join().unwrap().is_empty());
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
    fn refused_store_tells_sign_outs() {
        let (address, served) = serve(vec![(NO_ANSWER, String::new()), ("200 OK", "{}".into())]);
        let until = Utc::now() + TimeDelta::days(1);
        session::end_on_server(&address, "/v2/auth/logout", "kept-token", until);
        // The store takes no write from here on.
        secure_storage::fail_next(usize::MAX, false);
        let checked = store_answers();
        secure_storage::fail_next(0, false);
        checked.unwrap_err();
        assert_eq!(served.join().unwrap().len(), 2);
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
    fn sign_in_keeps_earlier_one() {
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
            ("200 OK", r#"{"success":true}"#.into()),
        ]);
        // A claim kept a sign-in while this one was asked.
        let earlier = AccountKey::new().unwrap();
        signed_in(&address, &earlier);
        let refused = sign_in(&address, "anna", PASSWORD, &device()).unwrap_err();
        assert!(
            refused
                .to_string()
                .contains(concat!("This ", device!(), " is signed in already")),
            "{refused}"
        );
        assert!(session::Online::open().unwrap().key == earlier);
        // The session the server handed out for this sign-in ends.
        let requests = served.join().unwrap();
        assert!(requests[3].head.starts_with("POST /v2/auth/logout "));
    }

    #[test]
    fn recovery_key_sets_new_password() {
        // Its change is signed over the recovery's challenge.
        let key = AccountKey::new().unwrap();
        let recovery = RecoveryKey::new().unwrap();
        let reply = json!({
            "account_id": "account-1",
            "challenge": "r1",
            "recovery_wrap": key.wrap_with_recovery(&recovery).unwrap(),
            "key_id": key.key_id(),
        });
        // The sign-in after it, with the keys of the new password, ends at
        // a server that went away meanwhile.
        let (address, served) = serve(vec![
            ("200 OK", reply.to_string()),
            ("204 No Content", String::new()),
            ("503 Service Unavailable", String::new()),
        ]);
        note_replaying(&address);
        let typed = recovery.display().to_lowercase();
        let new = "a whole new password, long";
        assert!(recover(&address, "anna", &typed, new, &device()).is_err());

        let requests = served.join().unwrap();
        assert_eq!(
            requests[0].json()["recovery_login_key"],
            hex::encode(&*recovery.login_key())
        );
        let body = requests[1].json();
        assert_eq!(body["sign_out_others"], false);
        opens_with(&body, new, &key);
        assert!(requests[2].head.starts_with("POST /v2/auth/login "));
        assert_eq!(requests[2].json()["login_key"], body["login_key"]);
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
            ("200 OK", r#"{"challenge":"c2"}"#.into()),
            ("204 No Content", String::new()),
            ("200 OK", wire),
            ("200 OK", r#"{"challenge":"c3"}"#.into()),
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
            ("200 OK", r#"{"challenge":"c3"}"#.into()),
            ("204 No Content", String::new()),
        ]);
        signed_in(&address, &key);
        let shown = new_recovery_key(PASSWORD).unwrap();
        assert_eq!(shown.unsettled, None);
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

    #[test]
    fn lost_recovery_key_counts() {
        let current = KdfSettings::new().unwrap();
        let (address, served) = serve_fn(6, move |requests| match requests.len() {
            1 => kdf(&current),
            2 => challenge("c5"),
            3 | 5 => no_answer(),
            4 => challenge("c6"),
            _ => ("200 OK", r#"{"challenge":"r1"}"#.into()),
        });
        signed_in(&address, &AccountKey::new().unwrap());
        let shown = new_recovery_key(PASSWORD).unwrap();
        assert_eq!(shown.unsettled, None);
        let requests = served.join().unwrap();
        assert!(requests[5].head.starts_with("POST /v2/auth/recover "));
        let (sent, probe) = (requests[2].json(), requests[5].json());
        assert_eq!(probe["username"], "anna");
        assert_eq!(probe["recovery_login_key"], sent["recovery_login_key"]);
        let recovery = RecoveryKey::parse(&shown.key).unwrap();
        assert_eq!(
            sent["recovery_login_key"],
            hex::encode(&*recovery.login_key())
        );
    }

    #[test]
    fn lost_recovery_key_sent_again() {
        let current = KdfSettings::new().unwrap();
        let (address, served) = serve(vec![
            kdf(&current),
            challenge("c5"),
            no_answer(),
            challenge("c6"),
            no_answer(),
            ("401 Unauthorized", String::new()),
            challenge("c7"),
            ("204 No Content", String::new()),
        ]);
        signed_in(&address, &AccountKey::new().unwrap());
        assert_eq!(new_recovery_key(PASSWORD).unwrap().unsettled, None);
        let requests = served.join().unwrap();
        // Every send carries the same body under the same id.
        for again in [4, 7] {
            assert_eq!(requests[again].body, requests[2].body);
            assert_eq!(
                requests[again].header("idempotency-key"),
                requests[2].header("idempotency-key")
            );
        }
    }

    #[test]
    fn busy_resend_leaves_unsettled() {
        // The server failed the second try, and the first may still come through.
        let updated = || {
            (
                "503 Service Unavailable",
                r#"{"error":{"message":"the server is being updated"}}"#.to_owned(),
            )
        };
        let (address, served) = serve(vec![
            kdf(&KdfSettings::new().unwrap()),
            challenge("c5"),
            no_answer(),
            challenge("c6"),
            no_answer(),
            ("401 Unauthorized", String::new()),
            challenge("c7"),
            updated(),
            challenge("c8"),
            updated(),
            ("401 Unauthorized", String::new()),
        ]);
        signed_in(&address, &AccountKey::new().unwrap());
        let unsettled = new_recovery_key(PASSWORD).unwrap().unsettled.unwrap();
        assert!(unsettled.contains("Keep both"));
        assert!(unsettled.contains("server is being updated"), "{unsettled}");
        served.join().unwrap();
    }

    #[test]
    fn bare_refusal_adds_no_reason() {
        // As above, from a proxy in front that answers with its own text.
        let (address, served) = serve(vec![
            kdf(&KdfSettings::new().unwrap()),
            challenge("c5"),
            no_answer(),
            challenge("c6"),
            no_answer(),
            ("401 Unauthorized", String::new()),
            challenge("c7"),
            ("503 Service Unavailable", "Down for now".into()),
            challenge("c8"),
            ("503 Service Unavailable", "Down for now".into()),
            ("401 Unauthorized", String::new()),
        ]);
        signed_in(&address, &AccountKey::new().unwrap());
        let unsettled = new_recovery_key(PASSWORD).unwrap().unsettled.unwrap();
        assert!(unsettled.contains("Keep both"));
        assert!(!unsettled.contains("server said"), "{unsettled}");
        served.join().unwrap();
    }

    #[test]
    fn failed_resend_leaves_unsettled() {
        // The first may still come through after the server said it had not.
        let (address, served) = serve(vec![
            kdf(&KdfSettings::new().unwrap()),
            challenge("c5"),
            no_answer(),
            challenge("c6"),
            no_answer(),
            ("401 Unauthorized", String::new()),
            no_answer(),
        ]);
        signed_in(&address, &AccountKey::new().unwrap());
        let shown = new_recovery_key(PASSWORD).unwrap();
        assert!(shown.unsettled.unwrap().contains("Keep both"));
        served.join().unwrap();
    }

    #[test]
    fn refused_password_resend_unknown() {
        let current = KdfSettings::new().unwrap();
        let wrong =
            r#"{"error":{"code":"wrong_password","message":"the current password is wrong"}}"#;
        let (address, served) = serve(vec![
            kdf(&current),
            challenge("c6"),
            no_answer(),
            challenge("c7"),
            no_answer(),
            kdf(&current),
            challenge("c8"),
            ("403 Forbidden", wrong.into()),
            no_answer(),
        ]);
        signed_in(&address, &AccountKey::new().unwrap());
        let error = change_password(PASSWORD, NEW_PASSWORD, false).unwrap_err();
        assert_eq!(error.kind(), "offline", "{error}");
        assert!(error.to_string().contains("may have changed"), "{error}");
        served.join().unwrap();
    }

    #[test]
    fn unknown_recovery_key_shown_unsettled() {
        let current = KdfSettings::new().unwrap();
        let (address, served) = serve(vec![
            kdf(&current),
            challenge("c5"),
            no_answer(),
            challenge("c6"),
            no_answer(),
            no_answer(),
        ]);
        signed_in(&address, &AccountKey::new().unwrap());
        let shown = new_recovery_key(PASSWORD).unwrap();
        assert!(RecoveryKey::parse(&shown.key).is_some());
        assert!(shown.unsettled.unwrap().contains("Keep both"));
        served.join().unwrap();
    }

    /// A request that gets no answer.
    fn no_answer() -> (&'static str, String) {
        (NO_ANSWER, String::new())
    }

    fn challenge(challenge: &str) -> (&'static str, String) {
        ("200 OK", json!({ "challenge": challenge }).to_string())
    }

    /// The settings of a password the server names.
    fn kdf(settings: &KdfSettings) -> (&'static str, String) {
        ("200 OK", serde_json::to_string(&settings.wire()).unwrap())
    }

    /// The settings of the password `request` sent, as the server names them.
    fn sent_kdf(request: &Request) -> (&'static str, String) {
        ("200 OK", request.json()["kdf"].to_string())
    }

    #[test]
    fn lost_password_counts_made() {
        let current = KdfSettings::new().unwrap();
        let (address, served) = serve_fn(6, move |requests| match requests.len() {
            1 => kdf(&current),
            2 => challenge("c6"),
            3 | 5 => no_answer(),
            4 => challenge("c7"),
            _ => sent_kdf(&requests[2]),
        });
        signed_in(&address, &AccountKey::new().unwrap());
        change_password(PASSWORD, NEW_PASSWORD, false).unwrap();
        let requests = served.join().unwrap();
        assert!(requests[5].head.starts_with("POST /v2/auth/params "));
        assert_eq!(requests[5].json()["username"], "anna");
    }

    #[test]
    fn lost_new_password_sent_again() {
        let current = KdfSettings::new().unwrap();
        let (address, served) = serve(vec![
            kdf(&current),
            challenge("c6"),
            no_answer(),
            challenge("c7"),
            no_answer(),
            kdf(&current),
            challenge("c8"),
            ("204 No Content", String::new()),
        ]);
        signed_in(&address, &AccountKey::new().unwrap());
        change_password(PASSWORD, NEW_PASSWORD, false).unwrap();
        let requests = served.join().unwrap();
        // The same body under the same id, signed over a new challenge.
        for (again, challenge) in [(4, "c7."), (7, "c8.")] {
            assert_eq!(requests[again].body, requests[2].body);
            assert_eq!(
                requests[again].header("idempotency-key"),
                requests[2].header("idempotency-key")
            );
            let signature = requests[again].header("vaultime-signature").unwrap();
            assert!(signature.starts_with(challenge), "{signature}");
        }
    }

    #[test]
    fn late_password_counts_refused() {
        // The first came through only after the server said it had not.
        let current = KdfSettings::new().unwrap();
        let wrong =
            r#"{"error":{"code":"wrong_password","message":"the current password is wrong"}}"#;
        let (address, served) = serve_fn(9, move |requests| match requests.len() {
            1 | 6 => kdf(&current),
            2 | 4 | 7 => challenge("c6"),
            3 | 5 => no_answer(),
            8 => ("403 Forbidden", wrong.into()),
            _ => sent_kdf(&requests[2]),
        });
        signed_in(&address, &AccountKey::new().unwrap());
        change_password(PASSWORD, NEW_PASSWORD, false).unwrap();
        served.join().unwrap();
    }

    #[test]
    fn unknown_new_password_says_so() {
        let current = KdfSettings::new().unwrap();
        let (address, served) = serve(vec![
            kdf(&current),
            challenge("c6"),
            no_answer(),
            challenge("c7"),
            no_answer(),
            no_answer(),
        ]);
        signed_in(&address, &AccountKey::new().unwrap());
        let error = change_password(PASSWORD, NEW_PASSWORD, false).unwrap_err();
        assert_eq!(error.kind(), "offline");
        assert!(error.to_string().contains("may have changed"), "{error}");
        served.join().unwrap();
    }

    #[test]
    fn password_lost_twice_says_so() {
        let current = KdfSettings::new().unwrap();
        let (address, served) = serve(vec![
            kdf(&current),
            challenge("c6"),
            no_answer(),
            challenge("c7"),
            no_answer(),
            kdf(&current),
            challenge("c8"),
            no_answer(),
            challenge("c9"),
            no_answer(),
            kdf(&current),
        ]);
        signed_in(&address, &AccountKey::new().unwrap());
        let error = change_password(PASSWORD, NEW_PASSWORD, false).unwrap_err();
        assert_eq!(error.kind(), "offline");
        assert!(error.to_string().contains("has not changed yet"), "{error}");
        served.join().unwrap();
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

    #[test]
    fn lost_deletion_says_so() {
        // Deleted, or another device ended this one's sign-in meanwhile.
        let (address, served) = serve(vec![
            kdf(&KdfSettings::new().unwrap()),
            challenge("c8"),
            no_answer(),
            challenge("c9"),
            no_answer(),
            refused(),
            refused(),
        ]);
        signed_in(&address, &AccountKey::new().unwrap());
        let error = delete_account(PASSWORD).unwrap_err();
        assert_eq!(error.kind(), "signed_out", "{error}");
        assert!(
            error.to_string().contains("may have been deleted"),
            "{error}"
        );
        assert_eq!(session::kept().unwrap(), None);
        let requests = served.join().unwrap();
        assert!(requests[5].head.starts_with("GET /v2/account/challenge "));
    }

    #[test]
    fn lost_deletion_sent_again() {
        let (address, served) = serve(vec![
            kdf(&KdfSettings::new().unwrap()),
            challenge("c8"),
            no_answer(),
            challenge("c9"),
            no_answer(),
            challenge("c10"),
            challenge("c11"),
            ("204 No Content", String::new()),
        ]);
        signed_in(&address, &AccountKey::new().unwrap());
        delete_account(PASSWORD).unwrap();
        let requests = served.join().unwrap();
        assert!(requests[7].head.starts_with("DELETE /v2/account "));
        assert_eq!(requests[7].json(), requests[2].json());
        assert_eq!(session::kept().unwrap(), None);
    }

    #[test]
    fn resent_deletion_signs_out() {
        let (address, served) = serve(vec![
            kdf(&KdfSettings::new().unwrap()),
            challenge("c8"),
            no_answer(),
            challenge("c9"),
            no_answer(),
            challenge("c10"),
            refused(),
            refused(),
        ]);
        signed_in(&address, &AccountKey::new().unwrap());
        let error = delete_account(PASSWORD).unwrap_err();
        assert_eq!(error.kind(), "signed_out", "{error}");
        assert!(
            error.to_string().contains("may have been deleted"),
            "{error}"
        );
        assert_eq!(session::kept().unwrap(), None);
        served.join().unwrap();
    }

    #[test]
    fn unknown_deletion_says_so() {
        let (address, served) = serve(vec![
            kdf(&KdfSettings::new().unwrap()),
            challenge("c8"),
            no_answer(),
            challenge("c9"),
            no_answer(),
            no_answer(),
        ]);
        signed_in(&address, &AccountKey::new().unwrap());
        let error = delete_account(PASSWORD).unwrap_err();
        assert_eq!(error.kind(), "offline", "{error}");
        assert!(
            error.to_string().contains("may have been deleted"),
            "{error}"
        );
        assert!(session::kept().unwrap().is_some());
        served.join().unwrap();
    }

    /// Answers a sign-up or a move the server made whose answer got lost,
    /// by what request `sent_at` sent: `before` answers the requests up to
    /// it and some after, then come `probes` times the settings of its
    /// password, a sign-in with its wrap and the session of its device.
    fn made_account(
        sent_at: usize,
        before: Vec<(&'static str, String)>,
        probes: usize,
    ) -> impl FnMut(&[Request]) -> (&'static str, String) {
        move |requests| {
            let index = requests.len() - 1;
            let Some(after) = index.checked_sub(before.len()) else {
                return before[index].clone();
            };
            let sent = requests[sent_at].json();
            if after < probes {
                return ("200 OK", sent["kdf"].to_string());
            }
            if after > probes {
                return ("200 OK", session_reply("anna"));
            }
            let login = json!({
                "challenge": "c1",
                "password_wrap": sent["password_wrap"],
                "key_id": sent["key_id"],
            });
            ("200 OK", login.to_string())
        }
    }

    /// Checks that `shown` is the recovery key of the account the first
    /// request of `requests` made, and that this device is signed in to it.
    fn signed_up_with(shown: &ShownKey, requests: &[Request]) {
        assert_eq!(shown.unsettled, None);
        let sent = requests[0].json();
        let opened = AccountKey::open_recovery_wrap(
            sent["recovery_wrap"].as_str().unwrap(),
            &RecoveryKey::parse(&shown.key).unwrap(),
            sent["key_id"].as_str().unwrap(),
        );
        assert!(opened == Some(session::Online::open().unwrap().key));
    }

    #[test]
    fn lost_sign_up_signs_in() {
        // A proxy that gave up waiting for the server's answer.
        let (address, served) = serve_fn(
            4,
            made_account(0, vec![("504 Gateway Timeout", String::new())], 1),
        );
        note_replaying(&address);
        let shown = sign_up_shown(&address, "anna", PASSWORD, None, &device()).unwrap();
        let requests = served.join().unwrap();
        assert!(requests[1].head.starts_with("POST /v2/auth/params "));
        assert!(requests[3].head.starts_with("POST /v2/devices/register "));
        signed_up_with(&shown, &requests);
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
    fn lost_sign_up_sent_again() {
        let made_up =
            json!({ "salt": "ab".repeat(16), "memory_kib": 65536, "passes": 3, "lanes": 4 });
        let (address, served) = serve(vec![
            (NO_ANSWER, String::new()),
            ("200 OK", made_up.to_string()),
            ("201 Created", session_reply("anna")),
        ]);
        note_replaying(&address);
        let shown = sign_up_shown(&address, "anna", PASSWORD, None, &device()).unwrap();
        let requests = served.join().unwrap();
        let (first, again) = (requests[0].json(), requests[2].json());
        assert_eq!(
            (&again["kdf"], &again["key_id"]),
            (&first["kdf"], &first["key_id"])
        );
        signed_up_with(&shown, &requests);
    }

    #[test]
    fn unknown_sign_up_finished_later() {
        let (address, served) = serve_fn(5, made_account(0, vec![no_answer(), no_answer()], 1));
        note_replaying(&address);
        let unsettled = sign_up_shown(&address, "anna", PASSWORD, None, &device()).unwrap();
        assert!(unsettled.unsettled.unwrap().contains("could not tell"));
        assert_eq!(session::kept().unwrap(), None);
        // Trying again asks the server first and finishes with the same keys.
        let shown = sign_up_shown(&address, " anna ", PASSWORD, None, &device()).unwrap();
        assert_eq!(shown.key, unsettled.key);
        signed_up_with(&shown, &served.join().unwrap());
    }

    #[test]
    fn refused_sign_up_keeps_key() {
        // Taken by the first, which came through after the server said no.
        let made_up =
            json!({ "salt": "ab".repeat(16), "memory_kib": 65536, "passes": 3, "lanes": 4 });
        let taken = r#"{"error":{"code":"conflict","message":"this username is taken"}}"#;
        let (address, served) = serve(vec![
            no_answer(),
            ("200 OK", made_up.to_string()),
            ("409 Conflict", taken.into()),
            no_answer(),
        ]);
        note_replaying(&address);
        let shown = sign_up_shown(&address, "anna", PASSWORD, None, &device()).unwrap();
        assert!(shown.unsettled.unwrap().contains("could not tell"));
        assert!(RecoveryKey::parse(&shown.key).is_some());
        served.join().unwrap();
    }

    #[test]
    fn refused_keychain_signs_in_later() {
        // The server made the account, whose sign-in the keychain did not take,
        // so its session ends on the server.
        let before = vec![
            ("201 Created", session_reply("anna")),
            ("200 OK", "{}".into()),
        ];
        let (address, served) = serve_fn(5, made_account(0, before, 1));
        note_replaying(&address);
        secure_storage::fail_after(2, 1, false);
        let pending = sign_up_shown(&address, "anna", PASSWORD, None, &device()).unwrap();
        assert!(pending.unsettled.unwrap().contains("could not sign in"));
        assert_eq!(session::kept().unwrap(), None);
        let shown = sign_up_shown(&address, "anna", PASSWORD, None, &device()).unwrap();
        assert_eq!(shown.key, pending.key);
        let requests = served.join().unwrap();
        assert!(requests[1].head.starts_with("POST /v2/auth/logout "));
        assert_eq!(requests[1].json()["refresh_token"], "refresh");
        signed_up_with(&shown, &requests);
    }

    #[test]
    fn unkept_sign_in_signs_out() {
        // The credential store takes the check but not the sign in's write.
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
            ("200 OK", "{}".into()),
        ]);
        // The write check goes through, the sign-in's write does not.
        secure_storage::fail_after(2, 1, false);
        sign_in(&address, "anna", PASSWORD, &device()).unwrap_err();
        let requests = served.join().unwrap();
        assert!(requests[3].head.starts_with("POST /v2/auth/logout "));
        assert_eq!(requests[3].json()["refresh_token"], "refresh");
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
    fn lost_sign_ups_keep_keys() {
        let made_up = || {
            let wire =
                json!({ "salt": "ab".repeat(16), "memory_kib": 65536, "passes": 3, "lanes": 4 });
            ("200 OK", wire.to_string())
        };
        let before = vec![no_answer(), made_up(), no_answer(), made_up()];
        let (address, served) = serve_fn(7, made_account(0, before, 1));
        note_replaying(&address);
        let pending = sign_up_shown(&address, "anna", PASSWORD, None, &device()).unwrap();
        assert!(pending.unsettled.unwrap().contains("in case the last try"));
        // The last one came through after all.
        let shown = sign_up_shown(&address, "anna", PASSWORD, None, &device()).unwrap();
        assert_eq!(shown.key, pending.key);
        signed_up_with(&shown, &served.join().unwrap());
    }

    #[test]
    fn sign_out_drops_unsettled() {
        let (address, served) = serve(vec![
            no_answer(),
            no_answer(),
            ("201 Created", session_reply("anna")),
        ]);
        note_replaying(&address);
        let pending = sign_up_shown(&address, "anna", PASSWORD, None, &device()).unwrap();
        assert!(pending.unsettled.is_some());
        sign_out().unwrap();
        // Asks nothing of the one before and makes new keys.
        let shown = sign_up_shown(&address, "anna", PASSWORD, None, &device()).unwrap();
        assert_ne!(shown.key, pending.key);
        let requests = served.join().unwrap();
        assert!(requests[2].head.starts_with("POST /v2/auth/signup "));
    }

    #[test]
    fn second_sign_up_keeps_unsettled() {
        let before = vec![
            no_answer(),
            no_answer(),
            ("201 Created", session_reply("bob")),
        ];
        let (address, served) = serve_fn(6, made_account(0, before, 1));
        note_replaying(&address);
        let pending = sign_up_shown(&address, "anna", PASSWORD, None, &device()).unwrap();
        sign_up_shown(&address, "bob", PASSWORD, None, &device()).unwrap();
        // Bob signs out before Anna's sign-up goes on.
        session::forget().unwrap();
        let shown = sign_up_shown(&address, "anna", PASSWORD, None, &device()).unwrap();
        assert_eq!(shown.key, pending.key);
        signed_up_with(&shown, &served.join().unwrap());
    }

    #[test]
    fn sign_up_takes_first_password() {
        let (address, served) = serve_fn(6, made_account(0, vec![no_answer(), no_answer()], 2));
        note_replaying(&address);
        sign_up_shown(&address, "anna", PASSWORD, None, &device()).unwrap();
        let error = sign_up_shown(&address, "anna", NEW_PASSWORD, None, &device()).unwrap_err();
        assert!(error.to_string().contains("first time"), "{error}");
        let shown = sign_up_shown(&address, "anna", PASSWORD, None, &device()).unwrap();
        signed_up_with(&shown, &served.join().unwrap());
    }

    #[test]
    fn renamed_device_sends_sealed_name() {
        // The change is signed over the server's challenge.
        let key = AccountKey::new().unwrap();
        let (address, served) = serve(vec![
            ("200 OK", r#"{"challenge":"c4"}"#.into()),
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
        assert!(RecoveryKey::parse(&recovery).is_some());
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
    fn lost_move_finishes_once_moved() {
        let before = vec![health(), renewed(), no_answer()];
        let (address, served) = serve_fn(6, made_account(2, before, 1));
        let legacy = signed_in_with_old(&address);
        let shown = move_old_account_shown(OLD_PASSWORD, NEW_PASSWORD, None, &device()).unwrap();
        let requests = served.join().unwrap();
        assert!(requests[3].head.starts_with("POST /v2/auth/params "));
        assert_eq!(requests[3].json()["username"], "anna@example.com");
        assert_eq!(
            moved_key(&requests[2].json(), NEW_PASSWORD).legacy(),
            Some(&*legacy)
        );
        signed_up_with(&shown, &requests[2..]);
        assert_eq!(old_account().unwrap(), None);
    }

    #[test]
    fn lost_move_sent_again() {
        let made_up =
            json!({ "salt": "ab".repeat(16), "memory_kib": 65536, "passes": 3, "lanes": 4 });
        let (address, served) = serve(vec![
            health(),
            renewed(),
            no_answer(),
            ("200 OK", made_up.to_string()),
            ("200 OK", session_reply("anna@example.com")),
        ]);
        signed_in_with_old(&address);
        let shown = move_old_account_shown(OLD_PASSWORD, NEW_PASSWORD, None, &device()).unwrap();
        let requests = served.join().unwrap();
        let (first, again) = (requests[2].json(), requests[4].json());
        assert_eq!(
            (&again["kdf"], &again["key_id"]),
            (&first["kdf"], &first["key_id"])
        );
        assert_eq!(requests[4].header("authorization"), Some("Bearer renewed"));
        signed_up_with(&shown, &requests[2..]);
        assert_eq!(old_account().unwrap(), None);
    }

    #[test]
    fn unknown_move_finished_later() {
        let before = vec![health(), renewed(), no_answer(), no_answer()];
        let (address, served) = serve_fn(7, made_account(2, before, 1));
        signed_in_with_old(&address);
        let error = move_old_account(OLD_PASSWORD, NEW_PASSWORD, None, &device()).unwrap_err();
        assert!(
            error.to_string().contains("whether the account moved"),
            "{error}"
        );
        assert!(old_account().unwrap().is_some());
        // Trying again asks the server first and finishes with the same keys.
        let shown = move_old_account_shown(OLD_PASSWORD, NEW_PASSWORD, None, &device()).unwrap();
        let requests = served.join().unwrap();
        assert!(requests[4].head.starts_with("POST /v2/auth/params "));
        signed_up_with(&shown, &requests[2..]);
        assert_eq!(old_account().unwrap(), None);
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
