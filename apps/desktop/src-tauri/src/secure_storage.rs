// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The cloud sign-in and keys, kept in the system's credential store. Work
//! in the background calls it only `quietly`, which never lets the store ask
//! the player to unlock it, and finds what this run read or wrote while the
//! store stays locked. Every write but one on a Mac reads back what it
//! wrote, as a store may say done for a write it did not keep. A Mac's
//! keychain names the build that wrote an entry by its code hash, also for
//! an app signed alike, so after an update a quiet read finds the entry
//! locked until the player lets the new build in.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use argon2::Argon2;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use zeroize::Zeroizing;

use crate::constants::BACKUP_KEY_BYTES;
use crate::error::{Result, VaultimeError};

// Renaming the service or an account would lose the stored logins and keys.
// Development builds keep their own entries, as a renewal from one would end
// the sign-in of the installed app, and they pair with a key of their own.
const INSTALLED_SERVICE: &str = "de.codfish.vaultime";
const KEYRING_SERVICE: &str = if cfg!(debug_assertions) {
    "de.codfish.vaultime.dev"
} else {
    INSTALLED_SERVICE
};
const CLOUD_SESSION_ACCOUNT: &str = "cloud-session";
const CLOUD_BACKUP_KEY_ACCOUNT_PREFIX: &str = "cloud-backup-key:";
/// The sign-in from 0.9 on, one record of all its parts, see
/// `cloud::record`.
const SIGN_IN_ACCOUNT: &str = "cloud-sign-in";
/// The key of the authority a phone's sign-in trusts for its server, its
/// whole public key info, which the record names by its pin, as a key of
/// RSA takes more room than the record has.
const SIGN_IN_AUTHORITY_ACCOUNT: &str = "cloud-sign-in-authority";
/// The sign-in of 0.8, which moves into the record.
const ACCOUNT_SESSION_ACCOUNT: &str = "cloud-account";
/// The account key of the sign-in of 0.8 with the id of its account.
const ACCOUNT_KEY_ACCOUNT: &str = "cloud-account-key";
/// A sign-out whose server did not hear of it yet, to tell it later, by
/// its place from 0. Each has an entry of its own, as a list outgrows what
/// one credential of Windows holds.
const PENDING_SIGN_OUT_ACCOUNT_PREFIX: &str = "cloud-sign-out:";
/// The fingerprint of a server's own certificate the player trusted, by
/// its address. It stays with this device, as backups leave the store out.
const SERVER_CERTIFICATE_ACCOUNT_PREFIX: &str = "cloud-server-certificate:";
/// This install's static key for pairings over the network at home.
const PAIRING_KEY_ACCOUNT: &str = "pairing-key";
/// A key this PC signs its ledger with, by its public half in hex. It
/// belongs to the data folder, which development builds share with the
/// installed app, so it stays under the installed app's service in every
/// build.
const LEDGER_KEY_ACCOUNT_PREFIX: &str = "ledger-key:";
/// The key of the sync folder this install uses, see
/// `backup::folder::key`. One install uses one folder at a time, so Stop
/// forgets it also while the folder is away. It belongs to the data folder
/// as the ledger key does and is kept the same way.
const SYNC_FOLDER_KEY_ACCOUNT: &str = "sync-folder-key";

/// What a write says whose value the store did not give back.
const NOT_KEPT: &str = "secure storage error: the store did not keep what Vaultime wrote";

/// The file Android's store keeps its entries in, which its defaults name,
/// so the entries of earlier versions stay found.
#[cfg(target_os = "android")]
pub const ANDROID_STORE_FILE: &str = "keyring-default";

/// What a call says that the store would have answered only by asking.
const LOCKED: &str = concat!(
    "the credential store of this ",
    device!(),
    " is locked, and Vaultime asks to unlock it only while you use it."
);

#[cfg(not(test))]
use keyring_store as store;
#[cfg(test)]
use memory_store as store;

thread_local! {
    /// Whether calls of this thread keep the store from asking the player.
    static QUIET: Cell<bool> = const { Cell::new(false) };
}

/// Runs `work` with every call of this thread on the store kept from asking
/// the player to unlock it, as work in the background does. A read the
/// store could answer only by asking finds what this run read or wrote
/// last, else fails as locked, and such a write fails as locked.
pub fn quietly<T>(work: impl FnOnce() -> T) -> T {
    struct Back(bool);
    impl Drop for Back {
        fn drop(&mut self) {
            QUIET.set(self.0);
        }
    }
    let _back = Back(QUIET.replace(true));
    work()
}

/// Whether no call of this run may have the store ask, see `never_ask`.
static NEVER_ASK: AtomicBool = AtomicBool::new(false);

/// Keeps every call of this run from asking the player, as `quietly` keeps
/// those of one thread, for a run without a window, like one in the Steam
/// Deck's Game Mode, where no player is in front to answer.
#[cfg(target_os = "linux")]
pub fn never_ask() {
    NEVER_ASK.store(true, Ordering::SeqCst);
}

/// Whether calls of this thread keep the store from asking.
pub fn is_quiet() -> bool {
    QUIET.get() || NEVER_ASK.load(Ordering::SeqCst)
}

/// A secret as the store gave it, wiped from memory once dropped.
pub type Secret = Zeroizing<String>;

/// Bytes as the store gave them, wiped from memory once dropped.
pub type SecretBytes = Zeroizing<Vec<u8>>;

/// How an entry keeps its value: as text, which Windows keeps as UTF-16, or
/// as bytes, which every store keeps as they are, so up to 2,560 of them fit
/// a credential of Windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    Text,
    Bytes,
}

/// A value to keep, in its form.
#[derive(Clone, Copy)]
enum Kept<'a> {
    Text(&'a str),
    Bytes(&'a [u8]),
}

impl<'a> Kept<'a> {
    fn form(self) -> Form {
        match self {
            Self::Text(_) => Form::Text,
            Self::Bytes(_) => Form::Bytes,
        }
    }

    fn bytes(self) -> &'a [u8] {
        match self {
            Self::Text(text) => text.as_bytes(),
            Self::Bytes(bytes) => bytes,
        }
    }
}

/// Secret text inside what is kept or sent as JSON, like the tokens of a
/// sign-in, wiped from memory once dropped and never shown in debug output.
#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct SecretText(String);

impl Drop for SecretText {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.0);
    }
}

impl std::ops::Deref for SecretText {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl From<&str> for SecretText {
    fn from(text: &str) -> Self {
        Self(text.to_owned())
    }
}

impl From<Secret> for SecretText {
    fn from(mut secret: Secret) -> Self {
        Self(std::mem::take(&mut *secret))
    }
}

impl PartialEq<&str> for SecretText {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

impl std::fmt::Debug for SecretText {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("SecretText(..)")
    }
}

/// What this run read from the store or wrote to it last, by entry, with
/// the turn of that call, so a slower call never takes a newer one's place.
/// Text is held as its UTF-8 bytes.
type Held = BTreeMap<String, (u64, Option<SecretBytes>)>;

/// Hands out the turns of the calls on the store.
static TURNS: AtomicU64 = AtomicU64::new(1);

fn next_turn() -> u64 {
    TURNS.fetch_add(1, Ordering::Relaxed)
}

#[cfg(not(test))]
static HELD: std::sync::Mutex<Held> = std::sync::Mutex::new(BTreeMap::new());

#[cfg(test)]
thread_local! {
    /// The entries a test thread holds, as each keeps a store of its own.
    static HELD: std::cell::RefCell<Held> = const { std::cell::RefCell::new(BTreeMap::new()) };
}

/// Runs `call` on the held entries. The store is called outside, so a read
/// that never asks never waits on one that asks the player.
fn holding<T>(call: impl FnOnce(&mut Held) -> T) -> T {
    #[cfg(not(test))]
    return call(
        &mut HELD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    );
    #[cfg(test)]
    HELD.with_borrow_mut(call)
}

/// Lets go of what the test thread held, as a new run of the app would.
#[cfg(test)]
pub fn forget_held() {
    HELD.with_borrow_mut(BTreeMap::clear);
}

/// The error of a call the store would have answered only by asking.
pub fn locked() -> VaultimeError {
    VaultimeError::Locked(LOCKED.into())
}

/// Whether the store answers for the sign-in without asking, so it would
/// take a renewed one too.
pub fn sign_in_open() -> Result<bool> {
    Ok(store::get_quietly(SIGN_IN_ACCOUNT, Form::Bytes)? != Quiet::Locked)
}

/// Holds `value` for `account` as the call of `turn` found it, unless a
/// newer call left its answer.
fn hold(account: &str, turn: u64, value: Option<SecretBytes>) {
    holding(|held| {
        if held.get(account).is_none_or(|(noted, _)| *noted < turn) {
            held.insert(account.to_owned(), (turn, value));
        }
    });
}

fn read(account: &str) -> Result<Option<Secret>> {
    read_kept(account, Form::Text)?.map(into_text).transpose()
}

fn read_kept(account: &str, form: Form) -> Result<Option<SecretBytes>> {
    // A read counts from its start, as a write that ended meanwhile may be
    // in its answer or not.
    let turn = next_turn();
    let value = if is_quiet() {
        match store::get_quietly(account, form)? {
            Quiet::Found(value) => Some(value),
            Quiet::Missing => None,
            Quiet::Locked => holding(|held| held.get(account).map(|(_, value)| value.clone()))
                .ok_or_else(locked)?,
        }
    } else {
        store::get(account, form)?
    };
    hold(account, turn, value.clone());
    Ok(value)
}

/// The text of `bytes`, leaving no copy of it behind unwiped.
fn into_text(mut bytes: SecretBytes) -> Result<Secret> {
    match String::from_utf8(std::mem::take(&mut *bytes)) {
        Ok(text) => Ok(Zeroizing::new(text)),
        Err(error) => {
            drop(Zeroizing::new(error.into_bytes()));
            Err(VaultimeError::Cloud(
                "secure storage error: a secret that is no text".into(),
            ))
        }
    }
}

fn write(account: &str, value: &str) -> Result<()> {
    write_kept(account, Kept::Text(value))
}

/// Writes `value` for `account` and, but on a Mac, reads it back. Android's
/// store also says whether its file took the write, see `keyring_store::set`.
fn write_kept(account: &str, value: Kept) -> Result<()> {
    if is_quiet() {
        if !store::set_quietly(account, value)? {
            return Err(locked());
        }
    } else {
        store::set(account, value)?;
    }
    // The keychain says itself when a write fails, and a read after it
    // would ask a player who allowed Vaultime only once a second time.
    if !cfg!(target_os = "macos") {
        read_back(account, value)?;
    }
    // A write counts from its end, as every read that starts after sees it.
    hold(
        account,
        next_turn(),
        Some(Zeroizing::new(value.bytes().to_vec())),
    );
    Ok(())
}

/// Fails unless the store gives back for `account` what it took.
fn read_back(account: &str, value: Kept) -> Result<()> {
    let back = if is_quiet() {
        match store::get_quietly(account, value.form())? {
            Quiet::Found(back) => Some(back),
            Quiet::Missing | Quiet::Locked => None,
        }
    } else {
        store::get(account, value.form())?
    };
    if back.as_deref().map(Vec::as_slice) != Some(value.bytes()) {
        log::warn!("the credential store gave back another value than it took");
        return Err(VaultimeError::Cloud(NOT_KEPT.into()));
    }
    Ok(())
}

fn remove(account: &str) -> Result<()> {
    if is_quiet() {
        if !store::delete_quietly(account)? {
            return Err(locked());
        }
    } else {
        store::delete(account)?;
    }
    hold(account, next_turn(), None);
    Ok(())
}

pub fn store_cloud_session(session_json: &str) -> Result<()> {
    write(CLOUD_SESSION_ACCOUNT, session_json)
}

pub fn load_cloud_session() -> Result<Option<Secret>> {
    read(CLOUD_SESSION_ACCOUNT)
}

pub fn clear_cloud_session() -> Result<()> {
    remove(CLOUD_SESSION_ACCOUNT)
}

/// Keeps the sign-in record, which every store keeps as the bytes it is.
pub fn store_sign_in(record: &[u8]) -> Result<()> {
    write_kept(SIGN_IN_ACCOUNT, Kept::Bytes(record))
}

pub fn load_sign_in() -> Result<Option<SecretBytes>> {
    read_kept(SIGN_IN_ACCOUNT, Form::Bytes)
}

pub fn clear_sign_in() -> Result<()> {
    remove(SIGN_IN_ACCOUNT)
}

/// Keeps the key of the authority a phone's sign-in trusts, whose pin the
/// record names, as the bytes it is.
pub fn store_sign_in_authority(key: &[u8]) -> Result<()> {
    write_kept(SIGN_IN_AUTHORITY_ACCOUNT, Kept::Bytes(key))
}

pub fn load_sign_in_authority() -> Result<Option<SecretBytes>> {
    read_kept(SIGN_IN_AUTHORITY_ACCOUNT, Form::Bytes)
}

pub fn clear_sign_in_authority() -> Result<()> {
    remove(SIGN_IN_AUTHORITY_ACCOUNT)
}

/// Keeps a sign-in as 0.8 did, for tests of its move.
#[cfg(test)]
pub fn store_account_session(json: &str) -> Result<()> {
    write(ACCOUNT_SESSION_ACCOUNT, json)
}

/// The sign-in of 0.8, if it is still kept.
pub fn load_account_session() -> Result<Option<Secret>> {
    read(ACCOUNT_SESSION_ACCOUNT)
}

pub fn clear_account_session() -> Result<()> {
    remove(ACCOUNT_SESSION_ACCOUNT)
}

/// Keeps an account key as 0.8 did, for tests of its move.
#[cfg(test)]
pub fn store_account_key(account_id: &str, stored: &str) -> Result<()> {
    write(
        ACCOUNT_KEY_ACCOUNT,
        &Zeroizing::new(format!("{account_id}\n{stored}")),
    )
}

/// The account key of 0.8 kept for `account_id`, None when the one kept
/// belongs to another account.
pub fn load_account_key(account_id: &str) -> Result<Option<Secret>> {
    Ok(read(ACCOUNT_KEY_ACCOUNT)?.and_then(|kept| {
        let (owner, stored) = kept.split_once('\n')?;
        (owner == account_id).then(|| Secret::new(stored.to_owned()))
    }))
}

/// Keeps a sign-out as bytes, so it may take a whole credential of
/// Windows, which keeps text as UTF-16 in twice the room.
pub fn store_pending_sign_out(place: usize, json: &str) -> Result<()> {
    write_kept(
        &format!("{PENDING_SIGN_OUT_ACCOUNT_PREFIX}{place}"),
        Kept::Bytes(json.as_bytes()),
    )
}

/// The sign-out kept at `place`, also one 0.8 kept as text.
pub fn load_pending_sign_out(place: usize) -> Result<Option<Secret>> {
    read_kept(
        &format!("{PENDING_SIGN_OUT_ACCOUNT_PREFIX}{place}"),
        Form::Bytes,
    )?
    .map(json_text)
    .transpose()
}

/// Keeps a sign-out as Windows keeps text, as 0.8 did there.
#[cfg(test)]
pub fn store_pending_sign_out_as_utf16(place: usize, json: &str) -> Result<()> {
    let bytes: Vec<u8> = json.encode_utf16().flat_map(u16::to_le_bytes).collect();
    write_kept(
        &format!("{PENDING_SIGN_OUT_ACCOUNT_PREFIX}{place}"),
        Kept::Bytes(&bytes),
    )
}

/// The text of the JSON `bytes`, kept as bytes or as text, which Windows
/// keeps as UTF-16: JSON starts with a character of ASCII, whose second
/// byte in UTF-16 is zero, which UTF-8 never has there.
fn json_text(bytes: SecretBytes) -> Result<Secret> {
    if bytes.get(1) != Some(&0) {
        return into_text(bytes);
    }
    let units = Zeroizing::new(
        bytes
            .chunks(2)
            .map(|pair| match pair {
                [low, high] => Some(u16::from_le_bytes([*low, *high])),
                _ => None,
            })
            .collect::<Option<Vec<u16>>>(),
    );
    units
        .as_deref()
        .and_then(|units| String::from_utf16(units).ok())
        .map(Zeroizing::new)
        .ok_or_else(|| {
            VaultimeError::Cloud("secure storage error: a secret that is no text".into())
        })
}

pub fn clear_pending_sign_out(place: usize) -> Result<()> {
    remove(&format!("{PENDING_SIGN_OUT_ACCOUNT_PREFIX}{place}"))
}

pub fn store_server_certificate(address: &str, fingerprint: &str) -> Result<()> {
    write(
        &format!("{SERVER_CERTIFICATE_ACCOUNT_PREFIX}{address}"),
        fingerprint,
    )
}

/// The fingerprint trusted for `address`, which is no secret, so it comes
/// back plain.
pub fn load_server_certificate(address: &str) -> Result<Option<String>> {
    read(&format!("{SERVER_CERTIFICATE_ACCOUNT_PREFIX}{address}"))
        .map(|pin| pin.map(|pin| pin.as_str().to_owned()))
}

pub fn clear_server_certificate(address: &str) -> Result<()> {
    remove(&format!("{SERVER_CERTIFICATE_ACCOUNT_PREFIX}{address}"))
}

pub fn store_pairing_key(stored: &str) -> Result<()> {
    write(PAIRING_KEY_ACCOUNT, stored)
}

pub fn load_pairing_key() -> Result<Option<Secret>> {
    read(PAIRING_KEY_ACCOUNT)
}

/// What a read of a secret that never asks the player found.
#[derive(Debug, PartialEq, Eq)]
pub enum Quiet<T = Secret> {
    Found(T),
    Missing,
    /// The store keeps it locked until the player unlocks it.
    Locked,
}

impl Quiet<SecretBytes> {
    /// What was found, as text.
    fn into_text(self) -> Result<Quiet> {
        Ok(match self {
            Self::Found(bytes) => Quiet::Found(into_text(bytes)?),
            Self::Missing => Quiet::Missing,
            Self::Locked => Quiet::Locked,
        })
    }
}

/// Reads the pairing key without letting the store ask the player to unlock
/// it, as work in the background does.
pub fn load_pairing_key_quietly() -> Result<Quiet> {
    store::get_quietly(PAIRING_KEY_ACCOUNT, Form::Text)?.into_text()
}

/// Keeps the sync folder's key. `scope` is empty outside tests, where each
/// test PC keeps its own in the store they share.
pub fn store_sync_folder_key(scope: &str, stored: &str) -> Result<()> {
    write(&format!("{SYNC_FOLDER_KEY_ACCOUNT}{scope}"), stored)
}

pub fn load_sync_folder_key(scope: &str) -> Result<Option<Secret>> {
    read(&format!("{SYNC_FOLDER_KEY_ACCOUNT}{scope}"))
}

/// Reads the sync folder's key without letting the store ask the player
/// to unlock it, as work in the background does.
pub fn load_sync_folder_key_quietly(scope: &str) -> Result<Quiet> {
    store::get_quietly(&format!("{SYNC_FOLDER_KEY_ACCOUNT}{scope}"), Form::Text)?.into_text()
}

pub fn clear_sync_folder_key(scope: &str) -> Result<()> {
    remove(&format!("{SYNC_FOLDER_KEY_ACCOUNT}{scope}"))
}

pub fn clear_account_key() -> Result<()> {
    remove(ACCOUNT_KEY_ACCOUNT)
}

/// Keeps the seed of the ledger key `public`, both in hex.
pub fn store_ledger_key(public: &str, seed: &str) -> Result<()> {
    write(&format!("{LEDGER_KEY_ACCOUNT_PREFIX}{public}"), seed)
}

/// The seed of the ledger key `public` in hex, None when the store holds
/// none. Quietly, a store that would ask fails as locked, also when it
/// holds no such entry, as only a store open to the call can tell.
pub fn load_ledger_key(public: &str) -> Result<Option<Secret>> {
    read(&format!("{LEDGER_KEY_ACCOUNT_PREFIX}{public}"))
}

pub fn clear_ledger_key(public: &str) -> Result<()> {
    remove(&format!("{LEDGER_KEY_ACCOUNT_PREFIX}{public}"))
}

/// Stores the key a passphrase gives. With `expected_key_check`, the key check
/// of the newest cloud backup, a passphrase that does not open it is refused.
pub fn store_cloud_backup_key(
    account_id: &str,
    passphrase: &str,
    expected_key_check: Option<&str>,
) -> Result<()> {
    let key = Zeroizing::new(derive_cloud_backup_key(account_id, passphrase)?);
    if let Some(expected) = expected_key_check
        && expected != crate::backup::crypto::key_check(&key)?
    {
        return Err(VaultimeError::Invalid(
            "This passphrase does not open the cloud backups of this account.".into(),
        ));
    }
    let encoded = Zeroizing::new(STANDARD.encode(key.as_slice()));
    write(&backup_key_account(account_id), &encoded)
}

/// The account's backup key, None while no passphrase is set on this PC.
pub fn find_cloud_backup_key(
    account_id: &str,
) -> Result<Option<Zeroizing<[u8; BACKUP_KEY_BYTES]>>> {
    let Some(encoded) = load_cloud_backup_key_encoded(account_id)? else {
        return Ok(None);
    };
    let decoded =
        Zeroizing::new(STANDARD.decode(encoded.as_bytes()).map_err(|error| {
            VaultimeError::Cloud(format!("invalid stored backup key: {error}"))
        })?);
    if decoded.len() != BACKUP_KEY_BYTES {
        return Err(VaultimeError::Cloud(
            "stored backup key has an unexpected length".into(),
        ));
    }
    let mut bytes = Zeroizing::new([0; BACKUP_KEY_BYTES]);
    bytes.copy_from_slice(&decoded);
    Ok(Some(bytes))
}

pub fn clear_cloud_backup_key(account_id: &str) -> Result<()> {
    remove(&backup_key_account(account_id))
}

fn derive_cloud_backup_key(
    account_id: &str,
    passphrase: &str,
) -> Result<Zeroizing<[u8; BACKUP_KEY_BYTES]>> {
    let salt = format!("vaultime-cloud-backup-passphrase:{account_id}");
    let mut output = Zeroizing::new([0_u8; BACKUP_KEY_BYTES]);
    Argon2::default()
        .hash_password_into(passphrase.as_bytes(), salt.as_bytes(), &mut *output)
        .map_err(|error| VaultimeError::Cloud(format!("failed to derive backup key: {error}")))?;
    Ok(output)
}

fn backup_key_account(account_id: &str) -> String {
    format!("{CLOUD_BACKUP_KEY_ACCOUNT_PREFIX}{account_id}")
}

fn load_cloud_backup_key_encoded(account_id: &str) -> Result<Option<Secret>> {
    read(&backup_key_account(account_id))
}

/// The system's credential store: the Windows Credential Manager, the
/// Secret Service on Linux, the Keychain on macOS, or on Android a file of
/// its own sealed with a key in the Keystore.
mod keyring_store {
    #[cfg(desktop)]
    use keyring::Entry;
    // A phone's store is set when the app starts (`phone::android`).
    #[cfg(mobile)]
    use keyring_core::Entry;
    use keyring_core::Error;

    use super::{Form, Kept, Quiet, SecretBytes};
    use crate::error::{Result, VaultimeError};

    /// The ignored test writes to a service of its own, never to the app's.
    const TEST_SERVICE: &str = "de.codfish.vaultime.test";

    fn service(account: &str) -> &'static str {
        if cfg!(test) {
            TEST_SERVICE
        } else {
            app_service(account)
        }
    }

    /// The service the app keeps an entry under: the installed app's for
    /// the keys that belong to the data folder every build shares.
    pub(super) fn app_service(account: &str) -> &'static str {
        if is_data_folder_key(account) {
            super::INSTALLED_SERVICE
        } else {
            super::KEYRING_SERVICE
        }
    }

    /// Whether `account` is a key of the data folder: a ledger key or the
    /// sync folder's key.
    fn is_data_folder_key(account: &str) -> bool {
        account.starts_with(super::LEDGER_KEY_ACCOUNT_PREFIX)
            || account.starts_with(super::SYNC_FOLDER_KEY_ACCOUNT)
    }

    /// Held through every call on macOS, so none overlaps a quiet read,
    /// which turns the keychain's prompts off for the whole app.
    #[cfg(target_os = "macos")]
    static CALLING: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn calling() -> Option<std::sync::MutexGuard<'static, ()>> {
        #[cfg(target_os = "macos")]
        return Some(
            CALLING
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        #[cfg(not(target_os = "macos"))]
        None
    }

    pub(super) fn get(account: &str, form: Form) -> Result<Option<SecretBytes>> {
        let _calling = calling();
        match read_entry(&entry(account)?, form) {
            Ok(value) => Ok(Some(value)),
            Err(Error::NoEntry) => Ok(None),
            Err(error) => Err(failed(error)),
        }
    }

    /// Keeps `value`, failing on Android also when the store's file did not
    /// take it, see `android::written`.
    pub(super) fn set(account: &str, value: Kept) -> Result<()> {
        let _calling = calling();
        write_entry(&entry(account)?, value).map_err(failed)?;
        #[cfg(target_os = "android")]
        android::written()?;
        Ok(())
    }

    pub(super) fn delete(account: &str) -> Result<()> {
        let _calling = calling();
        match entry(account)?.delete_credential() {
            Ok(()) => {
                #[cfg(target_os = "android")]
                android::written()?;
                Ok(())
            }
            Err(Error::NoEntry) => Ok(()),
            Err(error) => Err(failed(error)),
        }
    }

    /// The value of `entry` in `form`. The bytes of text are its own, as
    /// the store turns them into text and back.
    fn read_entry(entry: &Entry, form: Form) -> keyring_core::Result<SecretBytes> {
        match form {
            Form::Text => entry
                .get_password()
                .map(|text| zeroize::Zeroizing::new(text.into_bytes())),
            Form::Bytes => entry.get_secret().map(zeroize::Zeroizing::new),
        }
    }

    fn write_entry(entry: &Entry, value: Kept) -> keyring_core::Result<()> {
        match value {
            Kept::Text(text) => entry.set_password(text),
            Kept::Bytes(bytes) => entry.set_secret(bytes),
        }
    }

    /// Windows' and Android's stores never ask.
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(super) fn get_quietly(account: &str, form: Form) -> Result<Quiet<SecretBytes>> {
        Ok(get(account, form)?.map_or(Quiet::Missing, Quiet::Found))
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(super) fn set_quietly(account: &str, value: Kept) -> Result<bool> {
        set(account, value).map(|()| true)
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(super) fn delete_quietly(account: &str) -> Result<bool> {
        delete(account).map(|()| true)
    }

    /// The Secret Service unlocks an item it reads, which asks the player,
    /// so only an item it holds unlocked is read. It tells an entry missing
    /// only while its default collection is open, as a locked one may keep
    /// its items out of a search. It keeps text as its UTF-8 bytes, so both
    /// forms read alike.
    #[cfg(target_os = "linux")]
    pub(super) fn get_quietly(account: &str, _form: Form) -> Result<Quiet<SecretBytes>> {
        secrets::with_item(account, |item| match item {
            secrets::Item::Unlocked(item) => Ok(Quiet::Found(zeroize::Zeroizing::new(
                item.get_secret().map_err(secrets::failed)?,
            ))),
            secrets::Item::Missing(Some(_)) => Ok(Quiet::Missing),
            secrets::Item::Missing(None) | secrets::Item::Locked => Ok(Quiet::Locked),
        })
    }

    /// Only an item the Secret Service holds unlocked takes a new secret
    /// without asking, and a new item goes only into an open default
    /// collection, where the keyring's store puts it too.
    #[cfg(target_os = "linux")]
    pub(super) fn set_quietly(account: &str, value: Kept) -> Result<bool> {
        secrets::with_item(account, |item| match item {
            secrets::Item::Unlocked(item) => item
                .set_secret(value.bytes(), secrets::CONTENT_TYPE)
                .map(|()| true)
                .map_err(secrets::failed),
            secrets::Item::Missing(Some(collection)) => collection
                .create_item(
                    &format!("keyring:{account}@{}", service(account)),
                    secrets::attributes(account),
                    value.bytes(),
                    true,
                    secrets::CONTENT_TYPE,
                )
                .map(|_| true)
                .map_err(secrets::failed),
            secrets::Item::Missing(None) | secrets::Item::Locked => Ok(false),
        })
    }

    #[cfg(target_os = "linux")]
    pub(super) fn delete_quietly(account: &str) -> Result<bool> {
        secrets::with_item(account, |item| match item {
            secrets::Item::Unlocked(item) => item.delete().map(|()| true).map_err(secrets::failed),
            secrets::Item::Missing(_) => Ok(true),
            secrets::Item::Locked => Ok(false),
        })
    }

    /// The Secret Service as the keyring's store keeps its items, called
    /// without unlocking anything, over a connection of its own that waits
    /// at most `QUIET_STORE_CALL_TIMEOUT` for each answer, so a service that
    /// hangs or is missing holds up nothing.
    #[cfg(target_os = "linux")]
    mod secrets {
        use std::collections::HashMap;

        use secret_service::EncryptionType;
        use secret_service::blocking::{Collection, SecretService};

        use crate::constants::QUIET_STORE_CALL_TIMEOUT;
        use crate::error::{Result, VaultimeError};

        /// What the keyring's store marks its secrets as.
        pub const CONTENT_TYPE: &str = "application/octet-stream";

        /// The one item of an entry, found without unlocking it.
        pub enum Item<'a> {
            Unlocked(&'a secret_service::blocking::Item<'a>),
            Locked,
            /// No item, with the default collection while it is open.
            Missing(Option<&'a Collection<'a>>),
        }

        pub fn failed(error: secret_service::Error) -> VaultimeError {
            super::classified(&error, missing(&error))
        }

        /// Whether `error` says that no Secret Service runs: none serves its
        /// name, the session bus could not start one, or there is no session
        /// bus, see `no_session`, the one meaning of missing that both ways
        /// to the store share.
        pub fn missing(error: &secret_service::Error) -> bool {
            match error {
                secret_service::Error::Unavailable => true,
                secret_service::Error::ZbusFdo(error) => bus_missing(error),
                secret_service::Error::Zbus(zbus::Error::FDO(error)) => bus_missing(error),
                secret_service::Error::Zbus(zbus::Error::MethodError(name, ..)) => {
                    missing_name(name.as_str())
                }
                secret_service::Error::Zbus(error) => no_session(error),
                _ => false,
            }
        }

        /// Whether the session bus says with `error` that no program serves
        /// a name or none could start for it.
        fn bus_missing(error: &zbus::fdo::Error) -> bool {
            use zbus::fdo::Error as Bus;
            matches!(
                error,
                Bus::ServiceUnknown(_)
                    | Bus::SpawnExecFailed(_)
                    | Bus::SpawnForkFailed(_)
                    | Bus::SpawnChildExited(_)
                    | Bus::SpawnChildSignaled(_)
                    | Bus::SpawnFailed(_)
                    | Bus::SpawnFailedToSetup(_)
                    | Bus::SpawnConfigInvalid(_)
                    | Bus::SpawnServiceNotValid(_)
                    | Bus::SpawnServiceNotFound(_)
                    | Bus::SpawnPermissionsInvalid(_)
                    | Bus::SpawnFileInvalid(_)
                    | Bus::SpawnNoMemory(_)
            )
        }

        /// Whether the session bus names with `name` an error that says no
        /// program serves a name or none could start for it.
        pub fn missing_name(name: &str) -> bool {
            /// What the session bus says of a name no program serves.
            const SERVICE_UNKNOWN: &str = "org.freedesktop.DBus.Error.ServiceUnknown";
            /// How the names of the errors start that say the session bus
            /// could not start a program for a name.
            const SPAWN: &str = "org.freedesktop.DBus.Error.Spawn.";
            name == SERVICE_UNKNOWN || name.starts_with(SPAWN)
        }

        /// Whether `error`, of a connection to the session bus, says that
        /// there is none, as the Secret Service crate reads it.
        pub fn no_session(error: &zbus::Error) -> bool {
            use std::io::ErrorKind;
            match error {
                zbus::Error::InterfaceNotFound | zbus::Error::Address(_) => true,
                zbus::Error::InputOutput(error) => error.kind() == ErrorKind::NotFound,
                zbus::Error::Connection(error, _) => matches!(
                    error.kind(),
                    ErrorKind::NotFound | ErrorKind::ConnectionRefused
                ),
                _ => false,
            }
        }

        /// The attributes the keyring's store finds an entry by.
        pub fn attributes(account: &str) -> HashMap<&str, &str> {
            HashMap::from([("service", super::service(account)), ("username", account)])
        }

        /// Runs `call` on the item of `account`. One locked among more
        /// counts as locked, as the keyring's store would unlock it.
        pub fn with_item<T>(account: &str, call: impl FnOnce(Item) -> Result<T>) -> Result<T> {
            let connection = zbus::blocking::connection::Builder::session()
                .and_then(|builder| builder.method_timeout(QUIET_STORE_CALL_TIMEOUT).build())
                .map_err(|error| super::classified(&error, no_session(&error)))?;
            let secrets = SecretService::connect_with_existing(EncryptionType::Dh, connection)
                .map_err(failed)?;
            let found = secrets.search_items(attributes(account)).map_err(failed)?;
            match (found.unlocked.as_slice(), found.locked.is_empty()) {
                ([item], true) => call(Item::Unlocked(item)),
                ([], true) => {
                    // No default collection, or one that does not answer,
                    // tells nothing about its items.
                    let collection = secrets.get_default_collection().ok();
                    let open = collection
                        .as_ref()
                        .filter(|collection| collection.is_locked().is_ok_and(|locked| !locked));
                    call(Item::Missing(open))
                }
                ([] | [_], false) => call(Item::Locked),
                _ => Err(VaultimeError::Cloud(
                    "secure storage error: more than one entry of that name".into(),
                )),
            }
        }
    }

    /// The keychain asks when it is locked or when the app's signature
    /// changed since it wrote the entry, so prompts are off for the read.
    #[cfg(target_os = "macos")]
    pub(super) fn get_quietly(account: &str, form: Form) -> Result<Quiet<SecretBytes>> {
        let _calling = calling();
        let _quiet = keychain_quiet()?;
        match read_entry(&entry(account)?, form) {
            Ok(value) => Ok(Quiet::Found(value)),
            Err(Error::NoEntry) => Ok(Quiet::Missing),
            Err(error) if would_ask(&error) => Ok(Quiet::Locked),
            Err(error) => Err(failed(error)),
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn set_quietly(account: &str, value: Kept) -> Result<bool> {
        let _calling = calling();
        let _quiet = keychain_quiet()?;
        match write_entry(&entry(account)?, value) {
            Ok(()) => Ok(true),
            Err(error) if would_ask(&error) => Ok(false),
            Err(error) => Err(failed(error)),
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn delete_quietly(account: &str) -> Result<bool> {
        let _calling = calling();
        let _quiet = keychain_quiet()?;
        match entry(account)?.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => Ok(true),
            Err(error) if would_ask(&error) => Ok(false),
            Err(error) => Err(failed(error)),
        }
    }

    /// Keeps the keychain from asking until it is dropped.
    #[cfg(target_os = "macos")]
    fn keychain_quiet()
    -> Result<security_framework::os::macos::keychain::KeychainUserInteractionLock> {
        security_framework::os::macos::keychain::SecKeychain::disable_user_interaction()
            .map_err(|error| VaultimeError::Cloud(format!("secure storage error: {error}")))
    }

    /// Whether the keychain refused a call as it would have had to ask: to
    /// unlock itself, or to let this build at an entry another one wrote.
    /// An entry names the build that wrote it by its code hash, so a Mac
    /// asks after every update, also of an app signed alike.
    #[cfg(target_os = "macos")]
    fn would_ask(error: &Error) -> bool {
        /// The keychain's answer to a call that would have to unlock it.
        const INTERACTION_NOT_ALLOWED: i32 = -25_308;
        /// The keychain's answer to a call on an entry that only the
        /// player may open to this build.
        const AUTH_FAILED: i32 = -25_293;
        matches!(error, Error::PlatformFailure(inner) if inner
            .downcast_ref::<security_framework::base::Error>()
            .is_some_and(|error| matches!(error.code(), INTERACTION_NOT_ALLOWED | AUTH_FAILED)))
    }

    fn entry(account: &str) -> Result<Entry> {
        #[cfg(windows)]
        if is_data_folder_key(account) {
            return local_entry(account).map_err(failed);
        }
        #[cfg(target_os = "linux")]
        if Entry::store_status().is_err() {
            return set_up_again(account).map_err(failed);
        }
        Entry::new(service(account), account).map_err(failed)
    }

    /// An entry of the Secret Service set up anew, as keyring sets its store
    /// up once a run and fails every call after a first that found no
    /// Secret Service, as when the app started before the keyring at login.
    /// Each call tries again until one sets it up, and one that fails says
    /// why, so only a Secret Service that is still missing counts as no
    /// store, see `missing`.
    #[cfg(target_os = "linux")]
    fn set_up_again(account: &str) -> keyring_core::Result<Entry> {
        if keyring_core::get_default_store().is_none() {
            keyring_core::set_default_store(zbus_secret_service_keyring_store::Store::new()?);
        }
        keyring_core::Entry::new(service(account), account).map(|inner| Entry { inner })
    }

    /// An entry Windows keeps on this PC alone, as the keys of the data
    /// folder belong to it, where the default roams with a roaming profile.
    #[cfg(windows)]
    fn local_entry(account: &str) -> keyring_core::Result<Entry> {
        // Sets the store up, as keyring does on its first entry.
        if Entry::store_status().is_err() {
            return Err(Error::NoDefaultStore);
        }
        let modifiers = std::collections::HashMap::from([("persistence", "local")]);
        keyring_core::Entry::new_with_modifiers(service(account), account, &modifiers)
            .map(|inner| Entry { inner })
    }

    /// Android's store answers reads from memory, which its writes change
    /// at once, and drops the result of the commit that then writes its
    /// file. A commit without changes writes the file again while it lags
    /// behind memory, and says whether the file holds what memory does.
    #[cfg(target_os = "android")]
    mod android {
        use jni::objects::JValue;
        use jni::{jni_sig, jni_str};

        use crate::error::{Result, VaultimeError};

        /// `Context.MODE_PRIVATE`, as the store opens its file.
        const MODE_PRIVATE: i32 = 0;

        /// Fails unless the store's file holds what its last write put in
        /// memory. It reaches the file through the application's context
        /// that `phone::android::prepare` kept, which also a process the
        /// worker started has, where ndk-context stays empty.
        pub fn written() -> Result<()> {
            let took = crate::phone::android::with_app(|env, app| {
                let name = env.new_string(super::super::ANDROID_STORE_FILE)?;
                let file = env
                    .call_method(
                        app,
                        jni_str!("getSharedPreferences"),
                        jni_sig!("(Ljava/lang/String;I)Landroid/content/SharedPreferences;"),
                        &[JValue::Object(&name), JValue::Int(MODE_PRIVATE)],
                    )?
                    .l()?;
                let editor = env
                    .call_method(
                        &file,
                        jni_str!("edit"),
                        jni_sig!("()Landroid/content/SharedPreferences$Editor;"),
                        &[],
                    )?
                    .l()?;
                env.call_method(&editor, jni_str!("commit"), jni_sig!("()Z"), &[])?
                    .z()
            });
            match took {
                Some(Ok(true)) => Ok(()),
                Some(Ok(false)) => {
                    log::warn!("the file of the credential store did not take a write");
                    Err(VaultimeError::Cloud(super::super::NOT_KEPT.into()))
                }
                Some(Err(error)) => Err(VaultimeError::Cloud(format!(
                    "secure storage error: {error}"
                ))),
                // Never with the store open, as it opens only once the
                // context is kept.
                None => Err(VaultimeError::Cloud(super::super::NOT_KEPT.into())),
            }
        }
    }

    fn failed(error: Error) -> VaultimeError {
        classified(&error, missing(&error))
    }

    /// `error` as the store failed with it, as missing where no store is
    /// there, which trying again never changes, apart from one that is there
    /// but fails, like one whose prompt was dismissed or that timed out.
    fn classified(error: &impl std::fmt::Display, missing: bool) -> VaultimeError {
        let message = format!("secure storage error: {error}");
        if missing {
            VaultimeError::NoStore(message)
        } else {
            VaultimeError::Cloud(message)
        }
    }

    /// Whether `error` says that no credential store is there: on Windows
    /// none in this logon session, as for a service, on macOS no keychain,
    /// and on Linux no Secret Service, see `secrets::missing`. One that is
    /// locked or turned the call down is there, and so is one that keyring
    /// did not set up, as on Linux `entry` sets it up again and says why
    /// that fails.
    fn missing(error: &Error) -> bool {
        /// The keychain's answer where no keychain is available.
        #[cfg(target_os = "macos")]
        const NOT_AVAILABLE: i32 = -25_291;
        /// The keychain's answer where the keychain it was asked for is not
        /// there.
        #[cfg(target_os = "macos")]
        const NO_SUCH_KEYCHAIN: i32 = -25_294;
        #[cfg(windows)]
        return matches!(error, Error::NoStorageAccess(_));
        #[cfg(target_os = "macos")]
        return matches!(error, Error::NoStorageAccess(inner) if inner
            .downcast_ref::<security_framework::base::Error>()
            .is_some_and(|error| matches!(error.code(), NOT_AVAILABLE | NO_SUCH_KEYCHAIN)));
        #[cfg(target_os = "linux")]
        return matches!(error, Error::PlatformFailure(inner) if inner
            .downcast_ref::<secret_service::Error>()
            .is_some_and(secrets::missing));
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
        {
            let _ = error;
            false
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn unset_store_counts_as_failing() {
            assert!(!missing(&Error::NoDefaultStore));
            let failed = failed(Error::NoDefaultStore);
            assert!(matches!(failed, VaultimeError::Cloud(_)), "{failed:?}");
        }

        #[cfg(windows)]
        #[test]
        fn no_logon_session_is_missing() {
            let inner: Box<dyn std::error::Error + Send + Sync> = "no logon session".into();
            assert!(missing(&Error::NoStorageAccess(inner)));
            let inner: Box<dyn std::error::Error + Send + Sync> = "access denied".into();
            assert!(!missing(&Error::PlatformFailure(inner)));
        }

        #[cfg(target_os = "macos")]
        #[test]
        fn missing_keychain_is_missing() {
            let code = |code| {
                Error::NoStorageAccess(Box::new(security_framework::base::Error::from_code(code)))
            };
            assert!(missing(&code(-25_291)));
            assert!(missing(&code(-25_294)));
            assert!(!missing(&code(-25_308)));
        }

        #[cfg(target_os = "macos")]
        #[test]
        fn locked_or_unconfirmed_would_ask() {
            let code = |code| {
                Error::PlatformFailure(Box::new(security_framework::base::Error::from_code(code)))
            };
            // A locked keychain, then an entry that an earlier build wrote.
            assert!(would_ask(&code(-25_308)));
            assert!(would_ask(&code(-25_293)));
            assert!(!would_ask(&code(-50)));
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn missing_secret_service_is_missing() {
            use zbus::fdo::Error as Bus;
            let platform = |error: secret_service::Error| Error::PlatformFailure(Box::new(error));
            assert!(missing(&platform(secret_service::Error::Unavailable)));
            assert!(missing(&platform(secret_service::Error::ZbusFdo(
                Bus::ServiceUnknown(String::new())
            ))));
            assert!(missing(&platform(secret_service::Error::ZbusFdo(
                Bus::SpawnChildExited(String::new())
            ))));
            assert!(!missing(&platform(secret_service::Error::Prompt)));
            assert!(!missing(&platform(secret_service::Error::ZbusFdo(
                Bus::AccessDenied(String::new())
            ))));
            assert!(!missing(&Error::NoStorageAccess(Box::new(
                secret_service::Error::Locked
            ))));
            let gone = std::sync::Arc::new(std::io::Error::from(std::io::ErrorKind::NotFound));
            let address = "unix:path=/nowhere".parse().unwrap();
            assert!(missing(&platform(secret_service::Error::Zbus(
                zbus::Error::Connection(gone, address)
            ))));
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn bus_names_tell_missing() {
            assert!(secrets::missing_name(
                "org.freedesktop.DBus.Error.ServiceUnknown"
            ));
            assert!(secrets::missing_name(
                "org.freedesktop.DBus.Error.Spawn.ServiceNotFound"
            ));
            assert!(!secrets::missing_name(
                "org.freedesktop.DBus.Error.AccessDenied"
            ));
            assert!(!secrets::missing_name(
                "org.freedesktop.Secret.Error.IsLocked"
            ));
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn no_session_bus_is_missing() {
            use std::io::{Error as Io, ErrorKind};
            let io = |kind| zbus::Error::InputOutput(std::sync::Arc::new(Io::from(kind)));
            assert!(secrets::no_session(&io(ErrorKind::NotFound)));
            assert!(!secrets::no_session(&io(ErrorKind::PermissionDenied)));
            assert!(secrets::no_session(&zbus::Error::Address("none".into())));
            assert!(!secrets::no_session(&zbus::Error::Unsupported));
            let gone = std::sync::Arc::new(Io::from(ErrorKind::ConnectionRefused));
            let address = "unix:path=/nowhere".parse().unwrap();
            assert!(secrets::no_session(&zbus::Error::Connection(gone, address)));
        }
    }
}

#[cfg(test)]
pub use memory_store::{
    drop_writes, fail_after, fail_next, lock_quietly, share, shared, without_store,
    without_store_for_player,
};

/// Secrets of the test thread, so tests never touch the system's store. A
/// test that runs on more threads hands them on with `shared` and `share`.
#[cfg(test)]
mod memory_store {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, PoisonError};

    use super::{Form, Kept, Quiet, SecretBytes};
    use crate::error::{Result, VaultimeError};

    /// The bytes of each entry, those of text in UTF-8.
    pub type Secrets = Arc<Mutex<HashMap<String, Vec<u8>>>>;

    thread_local! {
        static SECRETS: RefCell<Secrets> = RefCell::default();
        /// The calls of this thread to let through first, those left to
        /// fail, and whether reads count.
        static FAILING: Cell<(usize, usize, bool)> = const { Cell::new((0, 0, false)) };
        /// Whether reads that never ask find the store locked.
        static LOCKED: Cell<bool> = const { Cell::new(false) };
        /// Whether every call of this thread finds no store.
        static MISSING: Cell<bool> = const { Cell::new(false) };
        /// Whether the calls of this thread that may ask find no store.
        static MISSING_FOR_PLAYER: Cell<bool> = const { Cell::new(false) };
        /// Whether writes of this thread say done and keep nothing.
        static DROPPING: Cell<bool> = const { Cell::new(false) };
    }

    /// Makes writes of this thread say done and keep nothing, as Android's
    /// store does when the commit of its file fails.
    pub fn drop_writes(dropping: bool) {
        DROPPING.set(dropping);
    }

    /// Makes every call of this thread find no store, as on a system
    /// without a keyring.
    pub fn without_store(missing: bool) {
        MISSING.set(missing);
    }

    /// Makes the calls of this thread that may ask find no store, while
    /// those that never ask work, as when the one and the other reach the
    /// store each their own way and only one of them finds it.
    pub fn without_store_for_player(missing: bool) {
        MISSING_FOR_PLAYER.set(missing);
    }

    fn answers_player(read: bool) -> Result<()> {
        if MISSING_FOR_PLAYER.get() {
            return Err(VaultimeError::NoStore(
                "secure storage error: no credential store".into(),
            ));
        }
        answers(read)
    }

    /// Makes reads of this thread that never ask find the store locked, as
    /// a keyring the player did not unlock, while reads that may ask work.
    pub fn lock_quietly(locked: bool) {
        LOCKED.set(locked);
    }

    /// Makes the next `count` writes of this thread fail, and its reads too
    /// with `reads`, as a store that stops answering.
    pub fn fail_next(count: usize, reads: bool) {
        fail_after(0, count, reads);
    }

    /// The same once `skip` calls that count went through.
    pub fn fail_after(skip: usize, count: usize, reads: bool) {
        FAILING.set((skip, count, reads));
    }

    fn answers(read: bool) -> Result<()> {
        if MISSING.get() {
            return Err(VaultimeError::NoStore(
                "secure storage error: no credential store".into(),
            ));
        }
        let (skip, count, reads) = FAILING.get();
        if count == 0 || (read && !reads) {
            return Ok(());
        }
        if skip > 0 {
            FAILING.set((skip - 1, count, reads));
            return Ok(());
        }
        FAILING.set((0, count - 1, reads));
        Err(VaultimeError::Cloud(
            "secure storage error: the store did not answer".into(),
        ))
    }

    /// The secrets of this thread, for another thread of the same test.
    pub fn shared() -> Secrets {
        SECRETS.with_borrow(Arc::clone)
    }

    /// Makes `secrets` the ones of this thread.
    pub fn share(secrets: Secrets) {
        SECRETS.set(secrets);
    }

    fn with<T>(change: impl FnOnce(&mut HashMap<String, Vec<u8>>) -> T) -> T {
        SECRETS.with_borrow(|secrets| {
            change(&mut secrets.lock().unwrap_or_else(PoisonError::into_inner))
        })
    }

    /// Both forms read alike, as an entry keeps its bytes.
    pub(super) fn get(account: &str, _form: Form) -> Result<Option<SecretBytes>> {
        answers_player(true)?;
        Ok(fetch(account))
    }

    fn fetch(account: &str) -> Option<SecretBytes> {
        with(|secrets| secrets.get(account).cloned().map(zeroize::Zeroizing::new))
    }

    pub(super) fn get_quietly(account: &str, _form: Form) -> Result<Quiet<SecretBytes>> {
        if LOCKED.get() {
            return Ok(Quiet::Locked);
        }
        answers(true)?;
        Ok(fetch(account).map_or(Quiet::Missing, Quiet::Found))
    }

    pub(super) fn set_quietly(account: &str, value: Kept) -> Result<bool> {
        if LOCKED.get() {
            return Ok(false);
        }
        answers(false)?;
        keep(account, value).map(|()| true)
    }

    pub(super) fn delete_quietly(account: &str) -> Result<bool> {
        if LOCKED.get() {
            return Ok(false);
        }
        answers(false)?;
        with(|secrets| secrets.remove(account));
        Ok(true)
    }

    /// The most bytes a credential of Windows holds, which keeps a password
    /// as UTF-16 and bytes as they are, so every value a test keeps fits
    /// there too.
    const WINDOWS_CREDENTIAL_BYTES: usize = 2560;

    pub(super) fn set(account: &str, value: Kept) -> Result<()> {
        answers_player(false)?;
        keep(account, value)
    }

    /// Keeps `value` as Windows would, unless writes are dropped.
    fn keep(account: &str, value: Kept) -> Result<()> {
        let size = match value {
            Kept::Text(text) => text.encode_utf16().count() * 2,
            Kept::Bytes(bytes) => bytes.len(),
        };
        if size > WINDOWS_CREDENTIAL_BYTES {
            return Err(VaultimeError::Cloud(
                "secure storage error: the value is longer than a credential holds".into(),
            ));
        }
        if !DROPPING.get() {
            with(|secrets| secrets.insert(account.into(), value.bytes().to_vec()));
        }
        Ok(())
    }

    pub(super) fn delete(account: &str) -> Result<()> {
        answers_player(false)?;
        with(|secrets| secrets.remove(account));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCOUNT: &str = "account-1";

    /// `text` as the store gives a secret back.
    fn secret(text: &str) -> Option<Secret> {
        Some(Zeroizing::new(text.to_owned()))
    }

    /// `text` as the store gives its bytes back.
    fn secret_bytes(text: &str) -> Option<SecretBytes> {
        Some(Zeroizing::new(text.as_bytes().to_vec()))
    }
    const PASSPHRASE: &str = "correct horse battery staple";

    #[test]
    fn late_answer_keeps_newer() {
        let account = "test-turns";
        forget_held();
        // What this run holds, as a read the store turns away answers.
        let held = || {
            lock_quietly(true);
            let held = quietly(|| read(account));
            lock_quietly(false);
            held.unwrap()
        };
        // A read that began before a write ended answers after it, with
        // what the store held before.
        let began = next_turn();
        write(account, "new").unwrap();
        hold(account, began, secret_bytes("old"));
        assert_eq!(held(), secret("new"));
        // One that began after it counts.
        let began = next_turn();
        hold(account, began, secret_bytes("newer"));
        assert_eq!(held(), secret("newer"));
        // So does a removal that ended after a read began.
        let began = next_turn();
        remove(account).unwrap();
        hold(account, began, secret_bytes("newer"));
        assert_eq!(held(), None);
    }

    #[test]
    fn held_values_wipe() {
        // Fails to compile once the entries held keep plain bytes.
        fn wiped(_: Option<&Zeroizing<Vec<u8>>>) {}
        forget_held();
        write("test-wipe", "secret").unwrap();
        holding(|held| wiped(held["test-wipe"].1.as_ref()));
    }

    // Writes to the real OS credential store, so it only runs on request:
    // cargo test -- --ignored os_credential_store
    #[test]
    #[ignore = "touches the OS credential store"]
    fn os_credential_store_round_trip() {
        let account = "test-round-trip";
        let get = |form| keyring_store::get(account, form).unwrap();
        keyring_store::set(account, Kept::Text("secret-value")).unwrap();
        assert_eq!(get(Form::Text), secret_bytes("secret-value"));
        // An unlocked store answers calls that never ask the same.
        assert_eq!(
            keyring_store::get_quietly(account, Form::Text).unwrap(),
            Quiet::Found(secret_bytes("secret-value").unwrap())
        );
        assert!(keyring_store::set_quietly(account, Kept::Text("renewed")).unwrap());
        assert_eq!(get(Form::Text), secret_bytes("renewed"));
        // Bytes that are no text come back as they went, also quietly.
        let bytes = [0, 0x9f, 0xff, 1];
        keyring_store::set(account, Kept::Bytes(&bytes)).unwrap();
        assert_eq!(
            get(Form::Bytes).as_deref().map(Vec::as_slice),
            Some(&bytes[..])
        );
        assert!(keyring_store::set_quietly(account, Kept::Bytes(&bytes[1..])).unwrap());
        assert_eq!(
            keyring_store::get_quietly(account, Form::Bytes).unwrap(),
            Quiet::Found(Zeroizing::new(bytes[1..].to_vec()))
        );
        assert!(keyring_store::delete_quietly(account).unwrap());
        assert_eq!(get(Form::Text), None);
        keyring_store::set(account, Kept::Text("secret-value")).unwrap();
        keyring_store::delete(account).unwrap();
        assert_eq!(get(Form::Text), None);
        keyring_store::delete(account).unwrap();
    }

    #[test]
    fn bytes_come_back_as_kept() {
        // Also bytes that are no text, and quietly.
        let account = "test-bytes";
        let bytes = [0, 0x9f, 0xff, 1];
        write_kept(account, Kept::Bytes(&bytes)).unwrap();
        let back = store::get(account, Form::Bytes).unwrap();
        assert_eq!(back.as_deref().map(Vec::as_slice), Some(&bytes[..]));
        quietly(|| write_kept(account, Kept::Bytes(&bytes[1..]))).unwrap();
        assert_eq!(
            store::get_quietly(account, Form::Bytes).unwrap(),
            Quiet::Found(Zeroizing::new(bytes[1..].to_vec()))
        );
        // As many as a credential of Windows holds, which text fills at half.
        let most = vec![7_u8; 2560];
        write_kept(account, Kept::Bytes(&most)).unwrap();
        write_kept(account, Kept::Bytes(&[most.as_slice(), &[7]].concat())).unwrap_err();
        write(account, &"a".repeat(1281)).unwrap_err();
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn dropped_write_fails() {
        // The store says done and keeps nothing, as Android's may.
        forget_held();
        store_account_session("{}").unwrap();
        drop_writes(true);
        let error = store_account_session("[]").unwrap_err();
        assert!(error.to_string().contains("did not keep"), "{error}");
        quietly(|| store_account_session("[]")).unwrap_err();
        drop_writes(false);
        // What this run holds stays what the store kept.
        lock_quietly(true);
        assert_eq!(quietly(load_account_session).unwrap(), secret("{}"));
        lock_quietly(false);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn failed_read_back_fails_write() {
        // The write goes through, the read after it fails.
        fail_after(1, 1, true);
        store_pairing_key("key").unwrap_err();
        fail_next(0, false);
        // A write the store takes and gives back counts.
        store_pairing_key("key").unwrap();
    }

    #[test]
    fn background_never_asks() {
        store_account_session("{}").unwrap();
        // A new run, whose store stays locked to calls that never ask.
        forget_held();
        lock_quietly(true);
        assert_eq!(quietly(load_account_session).unwrap_err().kind(), "locked");
        assert!(quietly(is_quiet) && !is_quiet());
        // Read once as the player asked, it is held for the run.
        assert_eq!(load_account_session().unwrap(), secret("{}"));
        assert_eq!(quietly(load_account_session).unwrap(), secret("{}"));
        // A write waits for the player, and what is held stays as it was.
        assert_eq!(
            quietly(|| store_account_session("[]")).unwrap_err().kind(),
            "locked"
        );
        assert_eq!(quietly(clear_account_session).unwrap_err().kind(), "locked");
        assert_eq!(quietly(load_account_session).unwrap(), secret("{}"));
        assert!(!sign_in_open().unwrap());
        // What the player writes is held too.
        clear_account_session().unwrap();
        assert_eq!(quietly(load_account_session).unwrap(), None);
        lock_quietly(false);
        assert!(sign_in_open().unwrap());
        quietly(|| store_account_session("[]")).unwrap();
        assert_eq!(load_account_session().unwrap(), secret("[]"));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn development_builds_spare_installed_entries() {
        assert_eq!(KEYRING_SERVICE, "de.codfish.vaultime.dev");
    }

    #[test]
    fn data_folder_keys_stay_installed() {
        let ledger = format!("{LEDGER_KEY_ACCOUNT_PREFIX}ab");
        assert_eq!(keyring_store::app_service(&ledger), INSTALLED_SERVICE);
        assert_eq!(
            keyring_store::app_service(SYNC_FOLDER_KEY_ACCOUNT),
            INSTALLED_SERVICE
        );
        assert_eq!(
            keyring_store::app_service(PAIRING_KEY_ACCOUNT),
            KEYRING_SERVICE
        );
    }

    // Existing cloud backups must stay decryptable across crate upgrades.
    #[test]
    fn backup_key_derivation_is_stable() {
        let key = derive_cloud_backup_key(ACCOUNT, PASSPHRASE).unwrap();
        assert_eq!(
            crate::hex::encode(&*key),
            "b1b95eb48a327cdd6aeb2d20d560f2798763232685640fbe390ccbf5d8ecdcc9"
        );
    }

    #[test]
    fn keeps_sign_in_until_cleared() {
        assert_eq!(load_cloud_session().unwrap(), None);
        store_cloud_session("{}").unwrap();
        assert_eq!(load_cloud_session().unwrap(), secret("{}"));
        clear_cloud_session().unwrap();
        clear_cloud_session().unwrap();
        assert_eq!(load_cloud_session().unwrap(), None);
    }

    #[test]
    fn keeps_backup_key_per_account() {
        assert_eq!(find_cloud_backup_key(ACCOUNT).unwrap(), None);
        store_cloud_backup_key(ACCOUNT, PASSPHRASE, None).unwrap();
        assert_eq!(
            find_cloud_backup_key(ACCOUNT).unwrap(),
            Some(derive_cloud_backup_key(ACCOUNT, PASSPHRASE).unwrap())
        );
        assert_eq!(find_cloud_backup_key("account-2").unwrap(), None);

        clear_cloud_backup_key(ACCOUNT).unwrap();
        assert_eq!(find_cloud_backup_key(ACCOUNT).unwrap(), None);
    }

    #[test]
    fn refuses_wrong_passphrase() {
        // The passphrase does not open the newest backup.
        let key = derive_cloud_backup_key(ACCOUNT, PASSPHRASE).unwrap();
        let check = crate::backup::crypto::key_check(&key).unwrap();
        assert!(store_cloud_backup_key(ACCOUNT, "wrong passphrase", Some(&check)).is_err());
        assert_eq!(find_cloud_backup_key(ACCOUNT).unwrap(), None);
        store_cloud_backup_key(ACCOUNT, PASSPHRASE, Some(&check)).unwrap();
        assert_eq!(find_cloud_backup_key(ACCOUNT).unwrap(), Some(key));
    }

    #[test]
    fn damaged_stored_key_errors() {
        store::set(&backup_key_account(ACCOUNT), Kept::Text("not base64!")).unwrap();
        assert!(find_cloud_backup_key(ACCOUNT).is_err());
        let short = STANDARD.encode([1_u8; 3]);
        store::set(&backup_key_account(ACCOUNT), Kept::Text(&short)).unwrap();
        assert!(find_cloud_backup_key(ACCOUNT).is_err());
    }
}
