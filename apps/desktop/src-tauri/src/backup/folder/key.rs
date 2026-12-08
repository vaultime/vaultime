// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The key of an encrypted sync folder. The first PC makes 32 random bytes
//! and a random folder id and writes a key file into the folder, which holds
//! the key only sealed with the folder's recovery key. Every PC keeps the
//! key in the system's credential store, never in a backup, and work in the
//! background reads it there only while the store answers without asking.

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};

use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::{Zeroize, Zeroizing};

use super::seal::SealKey;
use crate::cloud::keys::RecoveryKey;
use crate::constants::{
    BACKUP_KEY_BYTES, KEY_CHECK_BYTES, SYNC_FOLDER_SEALED_SETTING, SYNC_KEY_FILE_MAX_BYTES,
    SYNC_KEYS_DIR,
};
use crate::db::connection::Database;
use crate::db::repo::settings;
use crate::error::{Result, VaultimeError};
use crate::secure_storage::{self, Quiet};

/// The version of the key file, which older versions refuse as newer.
const KEY_FILE_VERSION: u32 = 1;
const FOLDER_ID_BYTES: usize = 16;
/// Bytes of a PC tag, a folder name of 32 hex characters.
const TAG_BYTES: usize = 16;
const KEY_CHECK_LABEL: &[u8] = b"vaultime sync key check v1";
const FILES_INFO: &[u8] = b"vaultime sync files v1";
const NAMES_INFO: &[u8] = b"vaultime sync names v1";
const RECOVERY_INFO: &[u8] = b"vaultime sync recovery v1";
/// The check characters of the folder's recovery key, apart from those of
/// the cloud account's.
pub(super) const RECOVERY_CHECK_LABEL: &[u8] = crate::cloud::keys::SYNC_FOLDER_RECOVERY_CHECK_LABEL;
/// First byte of a wrapped key, for the format of what follows.
const WRAP_VERSION: u8 = 1;
const WRAP_NONCE_BYTES: usize = 24;

/// One generation of the key of a sync folder.
#[derive(Clone)]
pub(crate) struct FolderKey {
    folder: String,
    generation: u32,
    key: Zeroizing<[u8; BACKUP_KEY_BYTES]>,
}

impl FolderKey {
    /// The first key of a new folder, with a new folder id.
    pub(super) fn first() -> Result<Self> {
        Ok(Self {
            folder: crate::hex::encode(&random::<FOLDER_ID_BYTES>()?),
            generation: 1,
            key: Zeroizing::new(random()?),
        })
    }

    pub(super) fn folder(&self) -> &str {
        &self.folder
    }

    pub(super) fn generation(&self) -> u32 {
        self.generation
    }

    /// Tells whether two keys are the same without telling anything about
    /// either.
    pub(super) fn check(&self) -> [u8; KEY_CHECK_BYTES] {
        let mut mac = mac(self.key.as_slice());
        mac.update(KEY_CHECK_LABEL);
        let mut check = [0; KEY_CHECK_BYTES];
        check.copy_from_slice(&mac.finalize().into_bytes()[..KEY_CHECK_BYTES]);
        check
    }

    pub(super) fn check_hex(&self) -> String {
        crate::hex::encode(&self.check())
    }

    /// The key that seals the files of this generation.
    pub(super) fn seal_key(&self) -> SealKey {
        SealKey {
            generation: self.generation,
            check: self.check(),
            key: Zeroizing::new(expand(self.key.as_slice(), FILES_INFO)),
        }
    }

    /// The folder `device_id` seals its backups in: a keyed tag, so the
    /// folder names no PC, which changes with the key.
    pub(super) fn tag(&self, device_id: &str) -> String {
        let mut mac = mac(&*Zeroizing::new(expand::<BACKUP_KEY_BYTES>(
            self.key.as_slice(),
            NAMES_INFO,
        )));
        mac.update(device_id.as_bytes());
        crate::hex::encode(&mac.finalize().into_bytes()[..TAG_BYTES])
    }
}

/// The keys a PC reads its sync folder with, newest first, the first of
/// which seals what it writes.
pub(super) struct Ring {
    keys: Vec<FolderKey>,
}

impl Ring {
    pub(super) fn newest(&self) -> &FolderKey {
        &self.keys[0]
    }

    pub(super) fn folder(&self) -> &str {
        &self.keys[0].folder
    }

    pub(super) fn seal_keys(&self) -> Vec<SealKey> {
        self.keys.iter().map(FolderKey::seal_key).collect()
    }

    /// The folders `device_id` seals its backups in with each key.
    pub(super) fn tags(&self, device_id: &str) -> Vec<String> {
        self.keys.iter().map(|key| key.tag(device_id)).collect()
    }
}

/// What this PC can do with its sync folder.
pub(super) enum Access {
    /// No key file, and no key here: backups go in plain.
    Plain,
    /// It holds the key, so it seals what it writes and opens the others.
    Open(Ring),
    /// The folder is encrypted, and this PC holds no key for it.
    Locked,
    /// The credential store keeps the key locked until the player unlocks it.
    KeyringLocked,
    /// A key file of a newer Vaultime.
    Newer,
}

/// What this PC can do with the sync folder at `root`, reading its key the
/// way `reading` allows. A key it holds for a folder whose key file went
/// still seals, so a PC with the key never writes plain again.
pub(super) fn access(db: &Database, root: &Path, reading: Reading) -> Result<Access> {
    let found = key_files(root);
    if found.newer {
        return Ok(Access::Newer);
    }
    let held = match held(db, reading) {
        Ok(held) => held,
        // A store that does not work holds no key of a folder this PC never
        // kept a key for, which stays plain without a key file, as on a
        // system without a keyring.
        Err(error) if found.files.is_empty() => {
            log::info!("the key of the sync folder did not read: {error}");
            Held::Missing
        }
        Err(error) => return Err(error),
    };
    Ok(match held {
        // A store that keeps no key, or keeps it locked, holds none of a
        // plain folder this PC never kept a key for, which stays plain. A
        // folder this PC kept a key for never goes plain without it.
        Held::Missing | Held::Locked if found.files.is_empty() && !sealed_here(db)? => {
            Access::Plain
        }
        Held::Locked => Access::KeyringLocked,
        Held::Missing => Access::Locked,
        Held::Keys(keys) => {
            let ours = |file: &KeyFile| file.folder == keys[0].folder;
            if found.files.is_empty() || found.files.iter().any(ours) {
                // Keys without their note, as after a restore of older
                // settings, bring it back, so the folder never goes plain.
                if !sealed_here(db)? {
                    let noted = note_of(&keys[0].folder, &keys[0].check_hex(), &picked_text(db));
                    settings::set_setting(db, SYNC_FOLDER_SEALED_SETTING, &noted)?;
                }
                Access::Open(Ring { keys })
            } else {
                Access::Locked
            }
        }
    })
}

/// Whether this PC kept a key for the sync folder as picked now, as
/// `SYNC_FOLDER_SEALED_SETTING` notes. A note that does not read names any
/// folder.
fn sealed_here(db: &Database) -> Result<bool> {
    let noted = settings::get_setting(db, SYNC_FOLDER_SEALED_SETTING)?.unwrap_or_default();
    let now = picked_text(db);
    Ok(!noted.is_empty() && note_parts(&noted).is_none_or(|(_, _, picked)| picked == now))
}

/// The note of the key whose check is `check`, of the folder id `folder`,
/// kept for the sync folder as picked at `picked`.
fn note_of(folder: &str, check: &str, picked: &str) -> String {
    format!("{check} {folder} {picked}")
}

/// The check, the folder id and the folder as picked that `noted` names,
/// see `note_of`, none for a note that does not read, as one whose check or
/// folder id is not lowercase hex of its length.
fn note_parts(noted: &str) -> Option<(&str, &str, &str)> {
    let (check, rest) = noted.split_once(' ')?;
    let (folder, picked) = rest.split_once(' ')?;
    (is_hex(check, KEY_CHECK_BYTES) && is_hex(folder, FOLDER_ID_BYTES))
        .then_some((check, folder, picked))
}

/// The sync folder as picked, as `SYNC_FOLDER_SEALED_SETTING` names it,
/// empty without one.
fn picked_text(db: &Database) -> String {
    super::picked(db).map_or_else(String::new, |picked| picked.to_string_lossy().into_owned())
}

/// Notes `noted` in `SYNC_FOLDER_SEALED_SETTING`, as what a keep that failed
/// found there.
fn put_sealed(db: &Database, noted: &str) {
    if let Err(error) = settings::set_setting(db, SYNC_FOLDER_SEALED_SETTING, noted) {
        log::warn!("could not note the sync folder this PC keeps a key for: {error}");
    }
}

/// What a key file holds: the folder, the generation and the check of its
/// key, and the key sealed with the recovery key. Nothing in it is secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct KeyFile {
    vaultime_sync_folder: u32,
    pub(super) folder: String,
    pub(super) generation: u32,
    pub(super) key_check: String,
    recovery: String,
    /// What a change of the key adds to the key file of the new generation.
    previous: Option<Previous>,
}

/// The generation before, in the key file of a key that changed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Previous {
    key: String,
    by: String,
    check: String,
}

impl KeyFile {
    /// The name it has in the folder of key files, written once.
    pub(super) fn name(&self) -> String {
        format!("{:06}-{}.json", self.generation, self.key_check)
    }
}

/// The key files of a folder, newest generation first, and whether one of
/// them comes from a Vaultime newer than this one.
#[derive(Debug, Default)]
pub(super) struct KeyFiles {
    pub(super) files: Vec<KeyFile>,
    pub(super) newer: bool,
}

/// Reads the key files of the folder at `root`. One that does not read, or
/// whose name is not the one its content gives, is left out.
pub(super) fn key_files(root: &Path) -> KeyFiles {
    let mut found = KeyFiles::default();
    for entry in fs::read_dir(root.join(SYNC_KEYS_DIR))
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        let mut text = String::new();
        let read = entry.file_type().is_ok_and(|kind| kind.is_file())
            && fs::File::open(entry.path())
                .and_then(|file| file.take(SYNC_KEY_FILE_MAX_BYTES).read_to_string(&mut text))
                .is_ok();
        let Some(file) = read
            .then(|| serde_json::from_str::<KeyFile>(&text).ok())
            .flatten()
        else {
            continue;
        };
        if file.vaultime_sync_folder > KEY_FILE_VERSION {
            found.newer = true;
        } else if file.vaultime_sync_folder == KEY_FILE_VERSION
            && is_hex(&file.folder, FOLDER_ID_BYTES)
            && is_hex(&file.key_check, KEY_CHECK_BYTES)
            && file.generation >= 1
            && (file.generation == 1) == file.previous.is_none()
            && file.name() == name
        {
            found.files.push(file);
        }
    }
    found.files.sort_by(|a, b| {
        b.generation
            .cmp(&a.generation)
            .then(a.name().cmp(&b.name()))
    });
    found
}

/// Lowercase hex of `bytes` bytes, as Vaultime writes every id and check.
fn is_hex(text: &str, bytes: usize) -> bool {
    text.len() == 2 * bytes
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Makes the key of a new folder at `root` and writes its key file, with
/// the key sealed with a new recovery key, which the player sees once.
pub(super) fn make(root: &Path) -> Result<(FolderKey, RecoveryKey)> {
    let key = FolderKey::first()?;
    let recovery = RecoveryKey::new()?;
    let file = KeyFile {
        vaultime_sync_folder: KEY_FILE_VERSION,
        folder: key.folder.clone(),
        generation: key.generation,
        key_check: key.check_hex(),
        recovery: wrap(
            key.key.as_slice(),
            &recovery.derive(RECOVERY_INFO),
            &recovery_aad(&key.folder, key.generation),
        )?,
        previous: None,
    };
    write_key_file(root, &file)?;
    Ok((key, recovery))
}

/// Writes `file` into the folder of key files under its name, unless one
/// of that name, which holds the same key, is there already.
fn write_key_file(root: &Path, file: &KeyFile) -> Result<()> {
    let keys = root.join(SYNC_KEYS_DIR);
    super::super::create_dir(&keys)?;
    if super::is_link(&keys) {
        return Err(VaultimeError::Backup(format!(
            "{} is a link, which Vaultime never writes through",
            keys.display()
        )));
    }
    if keys.join(file.name()).is_file() {
        return Ok(());
    }
    let json = serde_json::to_vec_pretty(file)
        .map_err(|error| VaultimeError::Backup(format!("could not write the key file: {error}")))?;
    super::put_file(&keys, &file.name(), |out| {
        out.write_all(&json).map_err(|error| {
            VaultimeError::Backup(format!("could not write the key file: {error}"))
        })
    })
}

/// The key `file` holds, opened with the folder's `recovery` key. None when
/// that is not the key it was sealed with.
pub(super) fn open_with_recovery(file: &KeyFile, recovery: &RecoveryKey) -> Option<FolderKey> {
    let key = unwrap(
        &file.recovery,
        &recovery.derive(RECOVERY_INFO),
        &recovery_aad(&file.folder, file.generation),
    )?;
    let key = FolderKey {
        folder: file.folder.clone(),
        generation: file.generation,
        key: Zeroizing::new(key.as_slice().try_into().ok()?),
    };
    (key.check_hex() == file.key_check).then_some(key)
}

fn recovery_aad(folder: &str, generation: u32) -> String {
    format!("vaultime sync recovery v1\n{folder}\n{generation}")
}

/// `secret` sealed with `key` and bound to `aad`, as hex of the version, the
/// nonce and the sealed bytes.
fn wrap(secret: &[u8], key: &[u8; BACKUP_KEY_BYTES], aad: &str) -> Result<String> {
    let nonce: [u8; WRAP_NONCE_BYTES] = random()?;
    let sealed = XChaCha20Poly1305::new(key.into())
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: secret,
                aad: aad.as_bytes(),
            },
        )
        .map_err(|error| VaultimeError::Backup(format!("could not seal the key: {error}")))?;
    Ok(crate::hex::encode(
        &[&[WRAP_VERSION][..], &nonce, &sealed].concat(),
    ))
}

/// What `wrap` sealed, None with another key or binding, or when changed.
fn unwrap(text: &str, key: &[u8; BACKUP_KEY_BYTES], aad: &str) -> Option<Zeroizing<Vec<u8>>> {
    let bytes = crate::hex::decode(text)?;
    let (&version, rest) = bytes.split_first()?;
    let (nonce, sealed) = rest.split_at_checked(WRAP_NONCE_BYTES)?;
    if version != WRAP_VERSION {
        return None;
    }
    XChaCha20Poly1305::new(key.into())
        .decrypt(
            &XNonce::from(<[u8; WRAP_NONCE_BYTES]>::try_from(nonce).ok()?),
            Payload {
                msg: sealed,
                aad: aad.as_bytes(),
            },
        )
        .ok()
        .map(Zeroizing::new)
}

/// How the credential store keeps the key: the newest generation and the
/// one before, so files of a PC that has not moved to the newest still
/// open.
#[derive(Serialize, Deserialize)]
struct Stored {
    folder: String,
    keys: Vec<StoredKey>,
}

#[derive(Serialize, Deserialize)]
struct StoredKey {
    generation: u32,
    key: String,
}

impl Drop for StoredKey {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

/// Who reads the key: work in the background, which never lets the store
/// ask the player, or the player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reading {
    Background,
    Player,
}

/// The keys this PC holds for its sync folder, newest first.
pub(super) enum Held {
    Keys(Vec<FolderKey>),
    Missing,
    /// The store keeps them locked until the player unlocks it.
    Locked,
}

/// The keys read once, by the database they belong to, held for the run.
static HELD: LazyLock<Mutex<HashMap<PathBuf, Vec<FolderKey>>>> = LazyLock::new(Mutex::default);

fn place(db: &Database) -> PathBuf {
    db.path().map_or_else(PathBuf::new, Path::to_path_buf)
}

/// The name the store keeps the key under besides its own: none, but one
/// for each test PC, as tests share one store.
fn scope(db: &Database) -> String {
    if cfg!(test) {
        format!(":{}", place(db).display())
    } else {
        String::new()
    }
}

/// The keys this PC holds for its sync folder, read from the store the way
/// `reading` allows and held for the run.
pub(super) fn held(db: &Database, reading: Reading) -> Result<Held> {
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(keys) = held.get(&place(db)) {
        return Ok(Held::Keys(keys.clone()));
    }
    let stored = match reading {
        Reading::Background => match secure_storage::load_sync_folder_key_quietly(&scope(db))? {
            Quiet::Found(stored) => Some(stored),
            Quiet::Missing => None,
            Quiet::Locked => return Ok(Held::Locked),
        },
        Reading::Player => secure_storage::load_sync_folder_key(&scope(db))?,
    };
    let Some(stored) = stored else {
        return Ok(Held::Missing);
    };
    // A damaged entry holds no key, so the ways in stay open, and the next
    // keep writes over it.
    let Some(keys) = decoded(&stored) else {
        log::warn!("the key of the sync folder in the credential store is damaged");
        return Ok(Held::Missing);
    };
    held.insert(place(db), keys.clone());
    Ok(Held::Keys(keys))
}

fn decoded(stored: &str) -> Option<Vec<FolderKey>> {
    let stored: Stored = serde_json::from_str(stored).ok()?;
    let keys = stored
        .keys
        .into_iter()
        .map(|key| {
            let secret = Zeroizing::new(crate::hex::decode(&key.key)?);
            Some(FolderKey {
                folder: stored.folder.clone(),
                generation: key.generation,
                key: Zeroizing::new(secret.as_slice().try_into().ok()?),
            })
        })
        .collect::<Option<Vec<_>>>()?;
    (!keys.is_empty() && is_hex(&stored.folder, FOLDER_ID_BYTES)).then_some(keys)
}

/// Keeps `keys`, newest first, of which the store takes the newest two,
/// and holds them for the run. Fails while the store takes no key, and
/// then holds none, so a folder never goes on without its key kept. The
/// sync folder as picked is noted first, see `sealed_here`, so no crash
/// leaves a key kept without that note.
pub(super) fn keep(db: &Database, mut keys: Vec<FolderKey>) -> Result<()> {
    keys.sort_by_key(|key| std::cmp::Reverse(key.generation));
    keys.truncate(2);
    let before = settings::get_setting(db, SYNC_FOLDER_SEALED_SETTING)?.unwrap_or_default();
    if let Some(newest) = keys.first() {
        let noted = note_of(&newest.folder, &newest.check_hex(), &picked_text(db));
        settings::set_setting(db, SYNC_FOLDER_SEALED_SETTING, &noted)?;
    }
    let folder = keys
        .first()
        .map_or_else(String::new, |key| key.folder.clone());
    let stored = Zeroizing::new(
        serde_json::to_string(&Stored {
            folder,
            keys: keys
                .iter()
                .map(|key| StoredKey {
                    generation: key.generation,
                    key: crate::hex::encode(key.key.as_slice()),
                })
                .collect(),
        })
        .map_err(|error| VaultimeError::Backup(error.to_string()))?,
    );
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    held.remove(&place(db));
    if let Err(error) = secure_storage::store_sync_folder_key(&scope(db), &stored) {
        put_sealed(db, &before);
        return Err(VaultimeError::Invalid(format!(
            "Vaultime cannot keep the key of the sync folder in the system's credential store, so the folder stays as it was: {}",
            error.user_message()
        )));
    }
    held.insert(place(db), keys);
    Ok(())
}

/// Forgets the key on this PC, as when it leaves the folder, and then its
/// note, see `sealed_here`.
pub(super) fn forget(db: &Database) -> Result<()> {
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    held.remove(&place(db));
    secure_storage::clear_sync_folder_key(&scope(db))?;
    settings::set_setting(db, SYNC_FOLDER_SEALED_SETTING, "")
}

fn mac(key: &[u8]) -> Hmac<Sha256> {
    <Hmac<Sha256> as hmac::KeyInit>::new_from_slice(key).expect("HMAC takes keys of any length")
}

/// HKDF-SHA256 of `key` under `info`, without a salt, as every input is a
/// random key already.
fn expand<const N: usize>(key: &[u8], info: &[u8]) -> [u8; N] {
    let mut out = [0; N];
    Hkdf::<Sha256>::new(None, key)
        .expand(info, &mut out)
        .expect("HKDF gives up to 8160 bytes");
    out
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes)
        .map_err(|error| VaultimeError::Backup(format!("no randomness for a key: {error}")))?;
    Ok(bytes)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::backup::testing::Pc;

    /// A recovery key with fixed bytes, for outputs that must stay the same.
    pub(in crate::backup::folder) fn fixed_recovery() -> RecoveryKey {
        RecoveryKey::parse("0000-0000-0000-0000-0000-0000-00E3").unwrap()
    }

    /// A key with fixed bytes, for outputs that must stay the same.
    pub(in crate::backup::folder) fn fixed(generation: u32) -> FolderKey {
        FolderKey {
            folder: "5f0c9a7e2b1d4c8a9e6f3b2d1c0a9f8e".into(),
            generation,
            key: Zeroizing::new([7; BACKUP_KEY_BYTES]),
        }
    }

    // Folders encrypted today must open with every later version. The
    // values were checked against Python's standard library.
    #[test]
    fn folder_key_values_fixed() {
        let key = fixed(1);
        assert_eq!(key.check_hex(), "68a95be535ae0f4587e4d1d0b1ab35a5");
        assert_eq!(key.tag("laptop"), "afc024d460b07e0b171dc8607c6b868a");
        assert_eq!(
            crate::hex::encode(key.seal_key().key.as_slice()),
            "370ba086ca3ad0676318591598d04f9f92a716d0bec94f43f5211172f099f077"
        );
        assert_ne!(key.tag("laptop"), key.tag("desktop"));
        let other = FolderKey {
            key: Zeroizing::new([8; BACKUP_KEY_BYTES]),
            ..fixed(1)
        };
        assert_ne!(
            key.tag("laptop"),
            other.tag("laptop"),
            "a new key moves the folder"
        );
        let first = FolderKey::first().unwrap();
        assert!(is_hex(first.folder(), FOLDER_ID_BYTES) && first.generation() == 1);
        assert_ne!(first.check(), FolderKey::first().unwrap().check());
    }

    #[test]
    fn new_folder_gets_key_file() {
        let pc = Pc::new("laptop");
        let root = pc.context.app_dir.join("Vaultime");
        let (key, recovery) = make(&root).unwrap();
        let found = key_files(&root);
        assert!(!found.newer);
        let [file] = found.files.as_slice() else {
            panic!("{found:?}")
        };
        assert_eq!((file.folder.as_str(), file.generation), (key.folder(), 1));
        let text = fs::read_to_string(root.join(SYNC_KEYS_DIR).join(file.name())).unwrap();
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(json["vaultime_sync_folder"], 1);
        assert_eq!(json["previous"], serde_json::Value::Null);
        assert!(!text.contains(&crate::hex::encode(key.key.as_slice())));
        assert!(
            root.join(SYNC_KEYS_DIR).read_dir().unwrap().count() == 1,
            "no partial file left"
        );

        let opened = open_with_recovery(file, &recovery).unwrap();
        assert_eq!(opened.check(), key.check());
        assert!(open_with_recovery(file, &RecoveryKey::new().unwrap()).is_none());
        // Moved to another folder or generation, the wrap does not open.
        let moved = KeyFile {
            folder: "0".repeat(32),
            ..file.clone()
        };
        assert!(open_with_recovery(&moved, &recovery).is_none());
        let later = KeyFile {
            generation: 2,
            ..file.clone()
        };
        assert!(open_with_recovery(&later, &recovery).is_none());

        // Each form tells the folder's recovery key from the account's.
        let shown = recovery.display_checked(RECOVERY_CHECK_LABEL);
        assert!(RecoveryKey::parse_checked(&shown, RECOVERY_CHECK_LABEL) == Some(recovery.clone()));
        let other = fixed_recovery();
        assert!(RecoveryKey::parse(&other.display_checked(RECOVERY_CHECK_LABEL)).is_none());
        assert!(RecoveryKey::parse_checked(&other.display(), RECOVERY_CHECK_LABEL).is_none());
    }

    #[test]
    fn unreadable_key_file_left_out() {
        let pc = Pc::new("laptop");
        let root = pc.context.app_dir.join("Vaultime");
        let (key, _) = make(&root).unwrap();
        let keys = root.join(SYNC_KEYS_DIR);
        let name = format!("000001-{}.json", key.check_hex());
        let good = fs::read_to_string(keys.join(&name)).unwrap();
        fs::write(keys.join("000002-renamed.json"), &good).unwrap();
        fs::write(
            keys.join(name.replace(".json", " (conflicted copy).json")),
            &good,
        )
        .unwrap();
        fs::write(keys.join("000003-broken.json"), "{").unwrap();
        fs::write(
            keys.join("000009-big.json"),
            " ".repeat(SYNC_KEY_FILE_MAX_BYTES as usize + 1),
        )
        .unwrap();
        assert_eq!(key_files(&root).files.len(), 1);
        assert!(!key_files(&root).newer);
        let newer = good.replace("\"vaultime_sync_folder\": 1", "\"vaultime_sync_folder\": 2");
        fs::write(keys.join("000004-newer.json"), newer).unwrap();
        assert!(key_files(&root).newer);
        // Written once: a second write of the same key changes nothing.
        let file = key_files(&root).files.remove(0);
        fs::write(keys.join(&name), b"what a sync service brought").unwrap();
        write_key_file(&root, &file).unwrap();
        assert_eq!(
            fs::read(keys.join(&name)).unwrap(),
            b"what a sync service brought"
        );
    }

    #[test]
    fn key_kept_in_credential_store() {
        let pc = Pc::new("laptop");
        assert!(matches!(
            held(&pc.db, Reading::Background).unwrap(),
            Held::Missing
        ));
        keep(&pc.db, vec![fixed(1), fixed(3), fixed(2)]).unwrap();
        let generations = |held: Held| match held {
            Held::Keys(keys) => keys.iter().map(FolderKey::generation).collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        assert_eq!(
            generations(held(&pc.db, Reading::Background).unwrap()),
            [3, 2]
        );

        // A new run reads it quietly, which a locked store does not answer.
        HELD.lock().unwrap().remove(&place(&pc.db));
        secure_storage::lock_quietly(true);
        assert!(matches!(
            held(&pc.db, Reading::Background).unwrap(),
            Held::Locked
        ));
        assert_eq!(generations(held(&pc.db, Reading::Player).unwrap()), [3, 2]);
        assert_eq!(
            generations(held(&pc.db, Reading::Background).unwrap()),
            [3, 2]
        );
        secure_storage::lock_quietly(false);

        // Another PC of the test keeps its own.
        let other = Pc::new("desktop");
        assert!(matches!(
            held(&other.db, Reading::Player).unwrap(),
            Held::Missing
        ));

        // A store that takes no key keeps none, and nothing is held.
        forget(&pc.db).unwrap();
        secure_storage::fail_next(1, false);
        let refused = keep(&pc.db, vec![fixed(1)]).unwrap_err();
        assert!(
            refused.to_string().contains("credential store"),
            "{refused}"
        );
        assert!(matches!(
            held(&pc.db, Reading::Player).unwrap(),
            Held::Missing
        ));
        // A damaged entry holds no key.
        secure_storage::store_sync_folder_key(&scope(&pc.db), "{}").unwrap();
        assert!(matches!(
            held(&pc.db, Reading::Player).unwrap(),
            Held::Missing
        ));
    }

    #[test]
    fn note_reads_strictly() {
        let check = "ab".repeat(KEY_CHECK_BYTES);
        let folder = "cd".repeat(FOLDER_ID_BYTES);
        let noted = note_of(&folder, &check, "D:\\Drop box");
        assert_eq!(
            note_parts(&noted),
            Some((check.as_str(), folder.as_str(), "D:\\Drop box"))
        );
        for unread in [
            format!("{check} D:\\Dropbox"),
            note_of(&folder.to_uppercase(), &check, "D:\\Dropbox"),
            note_of(&folder, &check[1..], "D:\\Dropbox"),
            note_of("../../x", &check, "D:\\Dropbox"),
        ] {
            assert_eq!(note_parts(&unread), None, "{unread}");
        }
    }

    #[test]
    fn broken_store_leaves_plain() {
        let pc = Pc::new("laptop");
        let root = pc.context.app_dir.join("Vaultime");
        fs::create_dir_all(&root).unwrap();
        // A system without a keyring, where this PC never kept a key.
        secure_storage::fail_next(usize::MAX, true);
        let plain = access(&pc.db, &root, Reading::Background);
        make(&root).unwrap();
        let encrypted = access(&pc.db, &root, Reading::Background);
        secure_storage::fail_next(0, false);
        assert!(matches!(plain.unwrap(), Access::Plain));
        assert!(
            encrypted.is_err(),
            "an encrypted folder waits for the store"
        );
    }

    /// Points `pc` at a sync folder and returns the folder backups go in.
    fn sync_root(pc: &Pc) -> PathBuf {
        super::super::tests::sync_folder(pc, &pc.context.app_dir.join("Dropbox"))
    }

    /// Has `pc` keep a key for its folder at `root`, which someone then
    /// empties, as when its drive is away and the place it was mounted
    /// shows, and lets go of what it read, as a new run of the app would.
    fn emptied(pc: &Pc, root: &Path) {
        let (key, _) = make(root).unwrap();
        keep(&pc.db, vec![key]).unwrap();
        fs::remove_dir_all(root).unwrap();
        fs::create_dir_all(root).unwrap();
        HELD.lock().unwrap().remove(&place(&pc.db));
    }

    #[test]
    fn emptied_folder_waits_for_store() {
        let pc = Pc::new("laptop");
        let root = sync_root(&pc);
        emptied(&pc, &root);
        secure_storage::fail_next(usize::MAX, true);
        let failing = access(&pc.db, &root, Reading::Background);
        secure_storage::fail_next(0, false);
        secure_storage::lock_quietly(true);
        let locked = access(&pc.db, &root, Reading::Background);
        secure_storage::lock_quietly(false);
        assert!(matches!(failing.unwrap(), Access::Locked));
        assert!(matches!(locked.unwrap(), Access::KeyringLocked));
    }

    #[test]
    fn reset_keyring_never_plain() {
        let pc = Pc::new("laptop");
        let root = sync_root(&pc);
        emptied(&pc, &root);
        secure_storage::clear_sync_folder_key(&scope(&pc.db)).unwrap();
        assert!(matches!(
            access(&pc.db, &root, Reading::Background).unwrap(),
            Access::Locked
        ));
        // Leaving forgets the note with the key.
        forget(&pc.db).unwrap();
        assert!(matches!(
            access(&pc.db, &root, Reading::Background).unwrap(),
            Access::Plain
        ));
    }

    #[test]
    fn failed_keep_puts_note_back() {
        let pc = Pc::new("laptop");
        let root = sync_root(&pc);
        fs::create_dir_all(&root).unwrap();
        secure_storage::fail_next(1, false);
        assert!(keep(&pc.db, vec![fixed(1)]).is_err());
        assert!(matches!(
            access(&pc.db, &root, Reading::Background).unwrap(),
            Access::Plain
        ));
    }

    #[test]
    fn kept_keys_restore_note() {
        let pc = Pc::new("laptop");
        let root = sync_root(&pc);
        let (key, _) = make(&root).unwrap();
        keep(&pc.db, vec![key]).unwrap();
        // A restore of older settings took the note.
        settings::set_setting(&pc.db, SYNC_FOLDER_SEALED_SETTING, "").unwrap();
        assert!(matches!(
            access(&pc.db, &root, Reading::Background).unwrap(),
            Access::Open(_)
        ));
        // The keyring then loses the key, and the folder is emptied.
        secure_storage::clear_sync_folder_key(&scope(&pc.db)).unwrap();
        HELD.lock().unwrap().remove(&place(&pc.db));
        fs::remove_dir_all(&root).unwrap();
        assert!(matches!(
            access(&pc.db, &root, Reading::Background).unwrap(),
            Access::Locked
        ));
    }
}
