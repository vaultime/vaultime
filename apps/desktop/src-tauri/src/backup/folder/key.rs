// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The key of an encrypted sync folder. The first PC makes 32 random bytes
//! and a random folder id and writes a key file into the folder, which holds
//! the key only sealed with the folder's recovery key. Every PC keeps the
//! key in the system's credential store, never in a backup, and work in the
//! background reads it there only while the store answers without asking.
//! The setting `sync_folder_sealed` names the folder as picked, the check of
//! the key this PC keeps and its folder id.
//!
//! A change of the key writes the key file of the next generation, which
//! holds the key before sealed with the new key, so a PC that joins later
//! still opens the files of PCs that did not move yet, a check made with
//! the key before, so every PC that holds it tells a real change from a file
//! someone without it wrote, and who changed it.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::SystemTime;

use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::{Zeroize, Zeroizing};

use super::seal::SealKey;
use crate::cloud::folder_keys::FolderKeyCopy;
use crate::cloud::keys::RecoveryKey;
use crate::constants::{
    BACKUP_KEY_BYTES, KEY_CHECK_BYTES, SYNC_FOLDER_SEALED_SETTING, SYNC_KEY_FILE_MAX_BYTES,
    SYNC_KEYS_DIR, SYNC_UNUSED_KEY_FILE,
};
use crate::db::connection::Database;
use crate::db::repo::settings;
use crate::error::{Result, VaultimeError};
use crate::secure_storage::{self, Quiet};

/// The version of the key file, which older versions refuse as newer.
const KEY_FILE_VERSION: u32 = 1;
const FOLDER_ID_BYTES: usize = 16;
/// Bytes of a PC tag, a folder name of 32 hex characters.
pub(super) const TAG_BYTES: usize = 16;
const KEY_CHECK_LABEL: &[u8] = b"vaultime sync key check v1";
const FILES_INFO: &[u8] = b"vaultime sync files v1";
const NAMES_INFO: &[u8] = b"vaultime sync names v1";
const RECOVERY_INFO: &[u8] = b"vaultime sync recovery v1";
/// Seals the key before in the key file of a change.
const PREVIOUS_INFO: &[u8] = b"vaultime sync previous v1";
/// Seals who changed the key, with the key before.
const BY_INFO: &[u8] = b"vaultime sync by v1";
/// Checks a change, with the key before.
const NEXT_INFO: &[u8] = b"vaultime sync next v1";
/// Binds the copy the cloud account keeps to its folder and generation.
const ACCOUNT_INFO: &[u8] = b"vaultime sync folder wrap v1";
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
    /// The key of generation `generation` of `folder`, as another PC handed
    /// it on.
    pub(super) fn from_parts(
        folder: &str,
        generation: u32,
        key: Zeroizing<[u8; BACKUP_KEY_BYTES]>,
    ) -> Self {
        Self {
            folder: folder.to_owned(),
            generation,
            key,
        }
    }

    /// The key itself, only for handing it on to another PC.
    pub(super) fn secret(&self) -> &[u8; BACKUP_KEY_BYTES] {
        &self.key
    }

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

    /// The name of its key file, as `KeyFile::name` gives it.
    pub(super) fn file_name(&self) -> String {
        format!("{:06}-{}.json", self.generation, self.check_hex())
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
/// which seals what it writes, and the key files of the folder.
pub(super) struct Ring {
    keys: Vec<FolderKey>,
    files: Vec<KeyFile>,
    /// Key files of another folder id, as when two PCs encrypted the folder
    /// at once.
    foreign: Vec<KeyFile>,
}

impl Ring {
    /// The ring of `keys`, newest first, with the keys before them that the
    /// key files hold sealed with each.
    fn new(mut keys: Vec<FolderKey>, files: Vec<KeyFile>, foreign: Vec<KeyFile>) -> Self {
        let mut at = 0;
        while at < keys.len() {
            let before = files.iter().find_map(|file| previous_key(file, &keys[at]));
            if let Some(before) =
                before.filter(|before| !keys.iter().any(|key| key.check() == before.check()))
            {
                keys.push(before);
            }
            at += 1;
        }
        Self {
            keys,
            files,
            foreign,
        }
    }

    pub(super) fn newest(&self) -> &FolderKey {
        &self.keys[0]
    }

    /// Whether it holds the key whose check is `check`.
    pub(super) fn holds(&self, check: &str) -> bool {
        self.keys.iter().any(|key| key.check_hex() == check)
    }

    /// The checks of its keys, newest first.
    pub(super) fn checks(&self) -> Vec<String> {
        self.keys.iter().map(FolderKey::check_hex).collect()
    }

    /// Whether it holds another key of the newest key's folder and
    /// generation, as after two PCs changed the key at once and a way in
    /// brought the other's.
    pub(super) fn holds_twin(&self) -> bool {
        let newest = self.newest();
        self.keys[1..]
            .iter()
            .any(|key| key.generation() == newest.generation() && key.folder() == newest.folder())
    }

    /// Whether the key file of the newest key is in the folder.
    pub(super) fn has_key_file(&self) -> bool {
        self.key_file_of_newest().is_some()
    }

    /// The key file of the newest key, one of a change only when it checks
    /// out with the key before, so a file someone put beside it with the
    /// same check says nothing about it.
    pub(super) fn key_file_of_newest(&self) -> Option<&KeyFile> {
        let newest = self.newest();
        let check = newest.check_hex();
        self.files.iter().find(|file| {
            file.generation == newest.generation
                && file.key_check == check
                && (file.generation == 1 || self.verifies(file))
        })
    }

    /// Whether `file` is a change that checks out with a key it holds.
    pub(super) fn verifies(&self, file: &KeyFile) -> bool {
        self.keys.iter().any(|key| checks_out(file, key))
    }

    /// Whether `key`, newer than its keys, comes from one of them by
    /// changes that each check out with the key before: the key file of each
    /// generation holds the key before sealed with it, down to a key it
    /// holds.
    pub(super) fn descends(&self, key: &FolderKey) -> bool {
        let mut at = key.clone();
        while !self.holds(&at.check_hex()) {
            let Some(before) = self
                .files
                .iter()
                .filter(|file| file.key_check == at.check_hex())
                .find_map(|file| previous_key(file, &at).filter(|before| checks_out(file, before)))
            else {
                return false;
            };
            at = before;
        }
        true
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
    /// The key changed on another PC, so this one copies nothing until it
    /// has the new key, as its key may be the one that got out. It still
    /// reads what its keys open.
    Behind(Ring, Change),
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
    access_in(db, root, picked_now(db).as_deref(), reading)
}

/// `access` for a copy into the sync folder as picked at `picked`, whose
/// folder is `root`, both read once at the copy's start: it reads only the
/// keys of that folder, so a pick meanwhile never has it seal one folder
/// with the keys of another.
pub(super) fn access_at(
    db: &Database,
    picked: &Path,
    root: &Path,
    reading: Reading,
) -> Result<Access> {
    access_in(db, root, Some(&picked.to_string_lossy()), reading)
}

/// `access` with the sync folder as picked `now`.
fn access_in(db: &Database, root: &Path, now: Option<&str>, reading: Reading) -> Result<Access> {
    let found = key_files(root);
    // Sealed backups whose key file has not come make no plain folder.
    let plain = || found.files.is_empty() && !super::sealed::holds_sealed(root);
    let held = held_in(db, reading, now);
    // A newer Vaultime's key file of another folder stops no PC with a key.
    let ours = match &held {
        Ok(Held::Keys(keys)) => Some(keys[0].folder.as_str()),
        _ => None,
    };
    if found
        .newer_folders
        .iter()
        .any(|folder| ours.is_none() || folder.as_deref().is_none_or(|folder| Some(folder) == ours))
    {
        return Ok(Access::Newer);
    }
    // A store that gives no key, as it keeps none or does not answer, locked,
    // failing or not there, holds no key only of a plain folder that no note
    // names, see `unsealed_now`, which stays plain, as on a system without a
    // keyring. A folder this PC kept a key for never goes plain without it.
    if !matches!(held, Ok(Held::Keys(_))) && plain() && unsealed_now(db, now)? {
        if let Err(error) = &held {
            log::info!("the key of the sync folder did not read: {error}");
        }
        return Ok(Access::Plain);
    }
    Ok(match held {
        Ok(Held::Missing) => Access::Locked,
        Ok(Held::Locked) | Err(VaultimeError::Locked(_)) => Access::KeyringLocked,
        // One that fails or is not there leaves a plain folder a note names
        // locked, and says why for one that holds key files or sealed files.
        Err(error) if plain() => {
            log::info!("the key of the sync folder did not read: {error}");
            Access::Locked
        }
        Err(error) => return Err(error),
        Ok(Held::Keys(keys)) => {
            let any = !found.files.is_empty();
            let (ours, foreign): (Vec<KeyFile>, Vec<KeyFile>) = found
                .files
                .into_iter()
                .partition(|file| file.folder == keys[0].folder);
            if any && ours.is_empty() {
                Access::Locked
            } else {
                if !sealed_here(db, now)? {
                    note_kept(db, now, &keys[0])?;
                }
                let ring = Ring::new(keys, ours, foreign);
                match change_of(&ring, &super::sealed::keys_named_in(root)) {
                    Some(change) => Access::Behind(ring, change),
                    None => Access::Open(ring),
                }
            }
        }
    })
}

/// Whether this PC kept no key for the sync folder as picked `now`, see
/// `sealed_here`, while that is still the folder picked now, both read
/// under the lock of the keys, under which a pick sets the folder with its
/// note, so a copy that read the folder before a pick never writes plain
/// by a note the pick replaced.
fn unsealed_now(db: &Database, now: Option<&str>) -> Result<bool> {
    let _held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    Ok(picked_now(db).as_deref() == now && !sealed_here(db, now)?)
}

/// Whether this PC kept a key for the sync folder as picked `now`, as
/// `SYNC_FOLDER_SEALED_SETTING` notes. A note that does not read names any
/// folder, and no folder has none, so Stop clears such a note.
pub(super) fn sealed_here(db: &Database, now: Option<&str>) -> Result<bool> {
    let Some(now) = now else {
        return Ok(false);
    };
    let noted = noted(db)?;
    Ok(!noted.is_empty() && note_parts(&noted).is_none_or(|(_, _, picked)| picked == now))
}

/// Notes `newest`, a key the store gave for the sync folder as picked `now`
/// while no note names that folder, as after a restore of older settings,
/// so the folder never goes plain. Only keys of the sync folder come here,
/// never those of a pick under way, whose note is its commit, see
/// `Keys::fold`. Under the lock of the keys, which a pick sets the folder
/// under, see `holding_keys`, so a copy that read the folder before a pick
/// never notes the folder before.
fn note_kept(db: &Database, now: Option<&str>, newest: &FolderKey) -> Result<()> {
    let _held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    match now {
        Some(now) if picked_now(db).as_deref() == Some(now) && !sealed_here(db, Some(now))? => {
            settings::set_setting(
                db,
                SYNC_FOLDER_SEALED_SETTING,
                &note_of(&newest.folder, &newest.check_hex(), now),
            )
        }
        _ => Ok(()),
    }
}

/// Runs `change`, which sets the sync folder, under the lock of the keys,
/// so no key written meanwhile notes the folder before, see `write_in`.
pub(super) fn holding_keys<T>(change: impl FnOnce() -> T) -> T {
    let _held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    change()
}

/// Puts back `noted`, the note Encrypt found, see `sealed_here`, as it
/// failed. Nothing else writes the note of that folder meanwhile: Encrypt
/// holds the lock of the folder, so no copy takes a key for it, and no
/// other step runs, see `super::one_step`.
pub(super) fn note_back(db: &Database, noted: &str) {
    holding_keys(|| put_sealed(db, noted));
}

/// Runs `put`, which puts back what a step at `picked` found, under the lock
/// of the keys and only while the sync folder is still as picked there and
/// `left` says that what the step set is still there, as a copy in the
/// background may meanwhile have taken a key from the account and noted
/// it, which then stays. Every write of the folder or its note runs under
/// that lock, see `holding_keys`. Whether it ran.
pub(super) fn putting_back(
    db: &Database,
    picked: &str,
    left: impl FnOnce() -> Result<bool>,
    put: impl FnOnce() -> Result<()>,
) -> Result<bool> {
    let _held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    if picked_now(db).as_deref().unwrap_or_default() != picked || !left()? {
        return Ok(false);
    }
    put().map(|()| true)
}

/// What `SYNC_FOLDER_SEALED_SETTING` notes, empty for no folder.
pub(super) fn noted(db: &Database) -> Result<String> {
    Ok(settings::get_setting(db, SYNC_FOLDER_SEALED_SETTING)?.unwrap_or_default())
}

/// The note of the key whose check is `check`, of the folder id `folder`,
/// kept for the sync folder as picked at `picked`. The folder id tells a
/// pick that gives the folder a new one which copy of the account's to
/// drop, see `account::drop_copy`.
pub(super) fn note_of(folder: &str, check: &str, picked: &str) -> String {
    format!("{check} {folder} {picked}")
}

/// The check, the folder id and the folder as picked that `noted` names,
/// see `note_of`, none for a note that does not read, as one whose check or
/// folder id is not lowercase hex of its length.
pub(super) fn note_parts(noted: &str) -> Option<(&str, &str, &str)> {
    let (check, rest) = noted.split_once(' ')?;
    let (folder, picked) = rest.split_once(' ')?;
    (is_hex(check, KEY_CHECK_BYTES) && is_hex(folder, FOLDER_ID_BYTES))
        .then_some((check, folder, picked))
}

/// Whether `folder` is the id of a sync folder as Vaultime writes it.
pub(super) fn is_folder_id(folder: &str) -> bool {
    is_hex(folder, FOLDER_ID_BYTES)
}

/// The note for a pick of `picked` that makes no key: the one before, at
/// `picked` where that is the same folder, as a key file there has the
/// check it names or the keys of the sync folder this PC read are its, see
/// `belongs`, as the same folder at another path keeps its keys, see
/// `held`.
pub(super) fn note_for(db: &Database, picked: &Path) -> Result<String> {
    let noted = noted(db)?;
    let Some((check, folder, _)) = note_parts(&noted) else {
        return Ok(noted);
    };
    let root = super::root_in(picked);
    let kept = HELD
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&place(db))
        .map_or_else(Vec::new, |keys| keys.folder.clone());
    let same = key_files(&root)
        .files
        .iter()
        .any(|file| file.key_check == check)
        || (!kept.is_empty() && belongs(&root, &kept)?);
    Ok(if same {
        note_of(folder, check, &picked.to_string_lossy())
    } else {
        noted
    })
}

/// Whether the folder at `picked` is the sync folder before, picked at
/// `before`, told by what it holds, never by paths and without a look at
/// `before`, which may not answer: a key file of the key the note names for
/// `before`, or of the folder id of the keys this PC holds for it, see
/// `belongs`. A folder that holds none tells nothing.
pub(super) fn same_folder(db: &Database, before: &str, picked: &Path) -> Result<bool> {
    let noted = noted(db)?;
    let check = note_parts(&noted)
        .filter(|(_, _, folder)| !before.is_empty() && *folder == before)
        .map(|(check, _, _)| check);
    let kept = HELD
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&place(db))
        .filter(|keys| !before.is_empty() && keys.folder_at.as_deref() == Some(before))
        .map_or_else(Vec::new, |keys| keys.folder.clone());
    let root = super::root_in(picked);
    Ok(check.is_some_and(|check| {
        key_files(&root)
            .files
            .iter()
            .any(|file| file.key_check == check)
    }) || (!kept.is_empty() && belongs(&root, &kept)?))
}

/// Notes `noted` in `SYNC_FOLDER_SEALED_SETTING`, as what a write that
/// failed found there, or no folder once no key stays.
fn put_sealed(db: &Database, noted: &str) {
    if let Err(error) = settings::set_setting(db, SYNC_FOLDER_SEALED_SETTING, noted) {
        log::warn!("could not note the sync folder this PC keeps a key for: {error}");
    }
}

/// Who changed the key, sealed in the key file of the change with the key
/// before: only a hint from a PC that held that key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct ChangedBy {
    pub(super) device: String,
    pub(super) name: Option<String>,
}

/// A newer key of the folder this PC lacks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Change {
    /// Who changed it, None when no key file this PC can check names them.
    pub(super) by: Option<ChangedBy>,
    /// Key files of a newer key this PC cannot check, as the key file
    /// between is missing.
    pub(super) unchecked: Vec<String>,
    /// Whether backups in the folder name a newer key whose key file is
    /// not there.
    pub(super) key_file_missing: bool,
}

/// The change of the key that leaves `ring` behind: a key file of the next
/// generation that checks out with its newest key, or, failing safe, one of
/// a later generation it cannot check. A key file of its own generation is
/// never a change, so two PCs that change the key at once each keep theirs.
/// Heads that name a newer key, by `heads` read from their clear headers,
/// whose key file is not there leave it behind too, as someone may have
/// taken the key file away so this PC keeps sealing with the old key.
fn change_of(ring: &Ring, heads: &[(u32, String)]) -> Option<Change> {
    let newest = ring.newest().generation;
    let next = newest.checked_add(1)?;
    let real = ring.files.iter().find_map(|file| {
        ring.keys
            .iter()
            .filter(|key| key.generation == newest)
            .find(|key| checks_out(file, key))
            .map(|key| changed_by(file, key))
    });
    if let Some(by) = real {
        return Some(Change {
            by,
            unchecked: Vec::new(),
            key_file_missing: false,
        });
    }
    let unchecked: Vec<String> = ring
        .files
        .iter()
        .filter(|file| file.generation > next)
        .map(KeyFile::name)
        .collect();
    let key_file_missing = heads.iter().any(|(generation, check)| {
        *generation > newest
            && !ring
                .files
                .iter()
                .chain(&ring.foreign)
                .any(|file| file.key_check == *check)
    });
    (!unchecked.is_empty() || key_file_missing).then_some(Change {
        by: None,
        unchecked,
        key_file_missing,
    })
}

/// Key files of the folder no PC that held its key wrote: one of the first
/// key with another key than the first this PC holds, or one of a change
/// that does not check out with the key before it, which this PC holds, and
/// that no key it lacks may have made, see `lacked_files`.
pub(super) fn forged(ring: &Ring) -> Vec<String> {
    let lacked = lacked_files(ring);
    ring.files
        .iter()
        .filter(|file| !lacked.iter().any(|known| known.key_check == file.key_check))
        .filter(|file| {
            let mut before = ring
                .keys
                .iter()
                .filter(|key| Some(key.generation) == file.generation.checked_sub(1))
                .peekable();
            if file.generation == 1 {
                let mut first = ring
                    .keys
                    .iter()
                    .filter(|key| key.generation == 1)
                    .peekable();
                first.peek().is_some() && !first.any(|key| key.check_hex() == file.key_check)
            } else {
                before.peek().is_some() && !before.any(|key| checks_out(file, key))
            }
        })
        .map(KeyFile::name)
        .collect()
}

/// The checks of keys this PC lacks that a PC with the key may have made,
/// see `lacked_files`, and those of another folder id, as when two PCs
/// encrypted the folder at once.
pub(super) fn lacked(ring: &Ring) -> HashSet<String> {
    lacked_files(ring)
        .into_iter()
        .chain(&ring.foreign)
        .map(|file| file.key_check.clone())
        .collect()
}

/// The key files of keys this PC lacks that a PC with the key may have
/// written: changes that check out with a key it holds, as another PC
/// changed the key at the same time with its own, and the changes after
/// such a key, which this PC cannot check.
fn lacked_files(ring: &Ring) -> Vec<&KeyFile> {
    let mut lacked: Vec<&KeyFile> = ring
        .files
        .iter()
        .filter(|file| {
            !ring.holds(&file.key_check) && ring.keys.iter().any(|key| checks_out(file, key))
        })
        .collect();
    loop {
        let after: Vec<&KeyFile> = ring
            .files
            .iter()
            .filter(|file| {
                !ring.holds(&file.key_check)
                    && !lacked.iter().any(|known| known.key_check == file.key_check)
                    && lacked
                        .iter()
                        .any(|known| known.generation.checked_add(1) == Some(file.generation))
            })
            .collect();
        if after.is_empty() {
            return lacked;
        }
        lacked.extend(after);
    }
}

/// Deletes the key files of `ring`'s folder whose key it does not hold and
/// no backup uses, by the checks in `in_use`, once they are
/// `SYNC_UNUSED_KEY_FILE` old: those of a change that lost to another of the
/// same generation, and forged ones. A newer one that is not forged stays.
pub(super) fn tidy(root: &Path, ring: &Ring, in_use: &HashSet<String>) {
    let newest = ring.newest().generation;
    let forged = forged(ring);
    for file in ring.files.iter().chain(&ring.foreign) {
        let name = file.name();
        let ours = file.folder == ring.folder();
        if (ours && file.generation > newest && !forged.contains(&name))
            || ring.holds(&file.key_check)
            || in_use.contains(&file.key_check)
        {
            continue;
        }
        let path = root.join(SYNC_KEYS_DIR).join(&name);
        let old = fs::metadata(&path)
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            .is_some_and(|age| age >= SYNC_UNUSED_KEY_FILE);
        if old {
            log::info!("the key file {name}, which no backup uses, goes from the sync folder");
            super::remove(&path);
        }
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
    /// Whether the account's server may keep a copy of the key for the
    /// account's devices, which a change can turn off.
    pub(super) account: bool,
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
    /// The folder ids those of a newer Vaultime name, None where it reads
    /// none.
    pub(super) newer_folders: Vec<Option<String>>,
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
        let Some(value) = read
            .then(|| serde_json::from_str::<serde_json::Value>(&text).ok())
            .flatten()
        else {
            continue;
        };
        let version = value
            .get("vaultime_sync_folder")
            .and_then(serde_json::Value::as_u64);
        if version.is_some_and(|version| version > u64::from(KEY_FILE_VERSION)) {
            found.newer = true;
            let folder = value.get("folder").and_then(serde_json::Value::as_str);
            found.newer_folders.push(folder.map(str::to_owned));
            continue;
        }
        let Ok(file) = serde_json::from_value::<KeyFile>(value) else {
            continue;
        };
        if file.vaultime_sync_folder == KEY_FILE_VERSION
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
pub(super) fn is_hex(text: &str, bytes: usize) -> bool {
    text.len() == 2 * bytes
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Makes the key of a new folder at `root` and writes its key file, with
/// the key sealed with a new recovery key, which the player sees once.
#[cfg(test)]
pub(super) fn make(root: &Path) -> Result<(FolderKey, RecoveryKey)> {
    let (key, recovery, file) = first_key()?;
    write_key_file(root, &file)?;
    Ok((key, recovery))
}

/// The key of a new folder, its recovery key and its key file, not written
/// yet.
pub(super) fn first_key() -> Result<(FolderKey, RecoveryKey, KeyFile)> {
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
            &bound(RECOVERY_INFO, &key.folder, key.generation),
        )?,
        account: true,
        previous: None,
    };
    Ok((key, recovery, file))
}

/// Makes the next generation of the key after `before`, the newest this PC
/// holds, with a new recovery key, and writes its key file, see the module.
/// With `account` the account's server may keep a copy of it.
#[cfg(test)]
pub(super) fn change(
    root: &Path,
    before: &FolderKey,
    by: &ChangedBy,
    account: bool,
) -> Result<(FolderKey, RecoveryKey)> {
    let (key, recovery, file) = next_key(before, by, account)?;
    write_key_file(root, &file)?;
    Ok((key, recovery))
}

/// The next generation of the key after `before`, its recovery key and its
/// key file, not written yet, see the module.
pub(super) fn next_key(
    before: &FolderKey,
    by: &ChangedBy,
    account: bool,
) -> Result<(FolderKey, RecoveryKey, KeyFile)> {
    let generation = before.generation.checked_add(1).ok_or_else(|| {
        VaultimeError::Invalid("The key of the sync folder cannot change again.".into())
    })?;
    let key = FolderKey {
        folder: before.folder.clone(),
        generation,
        key: Zeroizing::new(random()?),
    };
    let recovery = RecoveryKey::new()?;
    let by = serde_json::to_vec(by).map_err(|error| VaultimeError::Backup(error.to_string()))?;
    let mut file = KeyFile {
        vaultime_sync_folder: KEY_FILE_VERSION,
        folder: key.folder.clone(),
        generation,
        key_check: key.check_hex(),
        recovery: wrap(
            key.key.as_slice(),
            &recovery.derive(RECOVERY_INFO),
            &bound(RECOVERY_INFO, &key.folder, generation),
        )?,
        account,
        previous: Some(Previous {
            key: wrap(
                before.key.as_slice(),
                &subkey(&key, PREVIOUS_INFO),
                &bound(PREVIOUS_INFO, &key.folder, generation),
            )?,
            by: wrap(
                &by,
                &subkey(before, BY_INFO),
                &bound(BY_INFO, &key.folder, generation),
            )?,
            check: String::new(),
        }),
    };
    let check =
        change_mac(&file, before).map(|mac| crate::hex::encode(&mac.finalize().into_bytes()));
    if let (Some(previous), Some(check)) = (file.previous.as_mut(), check) {
        previous.check = check;
    }
    Ok((key, recovery, file))
}

/// The check of the change `file` makes, keyed with the key before it.
fn change_mac(file: &KeyFile, before: &FolderKey) -> Option<Hmac<Sha256>> {
    let previous = file.previous.as_ref()?;
    let signed = serde_json::to_vec(&(
        file.vaultime_sync_folder,
        &file.folder,
        file.generation,
        &file.key_check,
        &file.recovery,
        &previous.key,
        &previous.by,
        file.account,
    ))
    .ok()?;
    let mut mac = mac(&*subkey(before, NEXT_INFO));
    mac.update(&signed);
    Some(mac)
}

/// Whether `file` is a change that a PC holding `before`, the key of the
/// generation before, made.
fn checks_out(file: &KeyFile, before: &FolderKey) -> bool {
    file.folder == before.folder
        && before.generation.checked_add(1) == Some(file.generation)
        && file
            .previous
            .as_ref()
            .zip(change_mac(file, before))
            .is_some_and(|(previous, mac)| {
                crate::hex::decode(&previous.check)
                    .is_some_and(|check| mac.verify_slice(&check).is_ok())
            })
}

/// Who `file`, a change that checks out with `before`, names.
fn changed_by(file: &KeyFile, before: &FolderKey) -> Option<ChangedBy> {
    let previous = file.previous.as_ref()?;
    let by = unwrap(
        &previous.by,
        &subkey(before, BY_INFO),
        &bound(BY_INFO, &file.folder, file.generation),
    )?;
    serde_json::from_slice(&by).ok()
}

/// The key before `key` that `file`, the key file of `key`, holds sealed
/// with it.
fn previous_key(file: &KeyFile, key: &FolderKey) -> Option<FolderKey> {
    let previous = file.previous.as_ref()?;
    if file.folder != key.folder
        || file.generation != key.generation
        || file.key_check != key.check_hex()
    {
        return None;
    }
    let secret = unwrap(
        &previous.key,
        &subkey(key, PREVIOUS_INFO),
        &bound(PREVIOUS_INFO, &file.folder, file.generation),
    )?;
    Some(FolderKey {
        folder: file.folder.clone(),
        generation: file.generation.checked_sub(1)?,
        key: Zeroizing::new(secret.as_slice().try_into().ok()?),
    })
}

/// `key` sealed for the cloud account with `wrap_key`, the account's key
/// for it, bound to its folder and generation.
pub(super) fn seal_for_account(
    key: &FolderKey,
    wrap_key: &[u8; BACKUP_KEY_BYTES],
) -> Result<String> {
    wrap(
        key.key.as_slice(),
        wrap_key,
        &bound(ACCOUNT_INFO, &key.folder, key.generation),
    )
}

/// The key of `folder` that `copy`, the account's, holds sealed with
/// `wrap_key`. None when it does not open or is not the key it names.
pub(super) fn open_from_account(
    folder: &str,
    copy: &FolderKeyCopy,
    wrap_key: &[u8; BACKUP_KEY_BYTES],
) -> Option<FolderKey> {
    let secret = unwrap(
        &copy.sealed_key,
        wrap_key,
        &bound(ACCOUNT_INFO, folder, copy.generation),
    )?;
    let key = FolderKey {
        folder: folder.to_owned(),
        generation: copy.generation,
        key: Zeroizing::new(secret.as_slice().try_into().ok()?),
    };
    (key.check_hex() == copy.key_check).then_some(key)
}

fn subkey(key: &FolderKey, info: &[u8]) -> Zeroizing<[u8; BACKUP_KEY_BYTES]> {
    Zeroizing::new(expand(key.key.as_slice(), info))
}

/// Writes `file` into the folder of key files under its name, unless one
/// of that name, which holds the same key, is there already.
pub(super) fn write_key_file(root: &Path, file: &KeyFile) -> Result<()> {
    #[cfg(test)]
    super::tests::wait_while_stalled(root);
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
        &bound(RECOVERY_INFO, &file.folder, file.generation),
    )?;
    let key = FolderKey {
        folder: file.folder.clone(),
        generation: file.generation,
        key: Zeroizing::new(key.as_slice().try_into().ok()?),
    };
    (key.check_hex() == file.key_check).then_some(key)
}

/// What a key sealed in a key file is bound to: what it is for, its folder
/// and its generation.
fn bound(info: &[u8], folder: &str, generation: u32) -> String {
    format!("{}\n{folder}\n{generation}", String::from_utf8_lossy(info))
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

/// How the credential store keeps the keys: those of the sync folder, the
/// newest generation and the one before, so files of a PC that has not
/// moved to the newest still open, and while the player picks a folder that
/// the pick encrypts, its key beside them until the pick is done, so a pick
/// that fails or stops halfway leaves the folder before open. That key
/// counts only once the pick is committed, see `Keys::fold`. Each names the
/// folder as picked, as only that one is offered its keys.
#[derive(Serialize, Deserialize)]
struct Stored {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    folder: Option<StoredFolder>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    picked: Option<StoredFolder>,
}

#[derive(Serialize, Deserialize)]
struct StoredFolder {
    /// The folder as picked when the keys were kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    picked: Option<String>,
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

/// What the store keeps for a PC, as `Stored` says.
#[derive(Clone, Default)]
struct Keys {
    folder: Vec<FolderKey>,
    /// The sync folder as picked when those were kept, which alone is
    /// offered them.
    folder_at: Option<String>,
    /// The folder a pick under way encrypts, as picked, and its key, which
    /// counts only once the pick is committed, see `fold`.
    picked: Option<(String, Vec<FolderKey>)>,
    /// Whether what the store keeps does not read, which the next keep
    /// writes over.
    damaged: bool,
}

impl Keys {
    fn is_empty(&self) -> bool {
        self.folder.is_empty() && self.picked.is_none()
    }

    /// Whether the pick under way is committed: `noted`, the note
    /// `set_folder` writes with the folder in one transaction, names the
    /// check of its key for its folder. Until then its key counts for
    /// nothing but its removal, see `settled`, also where its folder is the
    /// one picked now, and no note but the commit names it, see `write_in`.
    fn committed(&self, noted: &str) -> bool {
        self.picked.as_ref().is_some_and(|(picked, keys)| {
            keys.first()
                .is_some_and(|newest| noted == note_of(&newest.folder, &newest.check_hex(), picked))
        })
    }

    /// Makes the key of a pick that is committed, see `committed`, that of
    /// the sync folder, as every write does. Whether it moved.
    fn fold(&mut self, noted: &str) -> bool {
        let committed = self.committed(noted);
        if committed && let Some((picked, keys)) = self.picked.take() {
            self.folder = keys;
            self.folder_at = Some(picked);
        }
        committed
    }

    /// The keys of the folder now picked as `now`, with the note `noted`:
    /// those of a pick that is committed, see `committed`, once its folder
    /// is the one picked, else those of the sync folder while it is the one
    /// they were kept for, so a copy that read the folder before a pick
    /// still seals it with its own keys. A pick of another folder never
    /// seals it with them, unless its key files name their folder, see
    /// `held`.
    fn current(&self, now: Option<&str>, noted: &str) -> &[FolderKey] {
        match &self.picked {
            Some((picked, keys)) if now == Some(picked.as_str()) && self.committed(noted) => keys,
            _ if self.folder_at.as_deref() == now => &self.folder,
            _ => &[],
        }
    }

    /// Whether `other` keeps the same keys for the same folders.
    fn same(&self, other: &Self) -> bool {
        let checks = |keys: &[FolderKey]| keys.iter().map(FolderKey::check_hex).collect::<Vec<_>>();
        let picked = |keys: &Self| {
            keys.picked
                .as_ref()
                .map(|(picked, kept)| (picked.clone(), checks(kept)))
        };
        self.folder_at == other.folder_at
            && checks(&self.folder) == checks(&other.folder)
            && picked(self) == picked(other)
            && self.damaged == other.damaged
    }
}

/// The keys read once, by the database they belong to, held for the run,
/// and held while a pick sets the sync folder, see `holding_keys`.
static HELD: LazyLock<Mutex<HashMap<PathBuf, Keys>>> = LazyLock::new(Mutex::default);

/// Whether what the store keeps for `db` did not read when it was read
/// last, which holds no key.
pub(super) fn damaged(db: &Database) -> bool {
    HELD.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&place(db))
        .is_some_and(|keys| keys.damaged)
}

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

/// The sync folder as picked, as `Keys` names a picked one.
fn picked_now(db: &Database) -> Option<String> {
    super::picked(db).map(|picked| picked.to_string_lossy().into_owned())
}

/// What the store keeps for `db`, read the way `reading` allows and held
/// for the run, None while the store keeps it locked.
fn read_in(
    held: &mut HashMap<PathBuf, Keys>,
    db: &Database,
    reading: Reading,
) -> Result<Option<Keys>> {
    if let Some(keys) = held.get(&place(db)) {
        return Ok(Some(keys.clone()));
    }
    let stored = match reading {
        Reading::Background => match secure_storage::load_sync_folder_key_quietly(&scope(db))? {
            Quiet::Found(stored) => Some(stored),
            Quiet::Missing => None,
            Quiet::Locked => return Ok(None),
        },
        Reading::Player => secure_storage::load_sync_folder_key(&scope(db))?,
    };
    // A damaged entry holds no key, so the ways in stay open, and the next
    // keep writes over it.
    let keys = stored.map_or_else(Keys::default, |stored| {
        decoded(&stored).unwrap_or_else(|| {
            log::warn!("the key of the sync folder in the credential store is damaged");
            Keys {
                damaged: true,
                ..Keys::default()
            }
        })
    });
    held.insert(place(db), keys.clone());
    Ok(Some(keys))
}

/// The keys this PC holds for its sync folder, read from the store the way
/// `reading` allows and held for the run.
pub(super) fn held(db: &Database, reading: Reading) -> Result<Held> {
    held_in(db, reading, picked_now(db).as_deref())
}

/// `held` for the sync folder as picked at `picked`, see `access_at`.
pub(super) fn held_at(db: &Database, picked: &Path, reading: Reading) -> Result<Held> {
    held_in(db, reading, Some(&picked.to_string_lossy()))
}

/// `held` with the sync folder as picked `now`.
fn held_in(db: &Database, reading: Reading, now: Option<&str>) -> Result<Held> {
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(keys) = read_in(&mut held, db, reading)? else {
        return Ok(Held::Locked);
    };
    let noted = noted(db)?;
    drop(held);
    let mut current = keys.current(now, &noted);
    // The same folder picked at another path keeps its keys, which `settle`
    // then notes for that path.
    if current.is_empty()
        && !keys.folder.is_empty()
        && now.is_some_and(|now| {
            belongs(&super::root_in(Path::new(now)), &keys.folder).unwrap_or(false)
        })
    {
        current = &keys.folder;
    }
    Ok(if current.is_empty() {
        Held::Missing
    } else {
        Held::Keys(current.to_vec())
    })
}

fn decoded(stored: &str) -> Option<Keys> {
    let stored: Stored = serde_json::from_str(stored).ok()?;
    let (folder, folder_at) = match &stored.folder {
        Some(folder) => (keys_of(folder)?, folder.picked.clone()),
        None => (Vec::new(), None),
    };
    let picked = match &stored.picked {
        Some(pick) => Some((pick.picked.clone()?, keys_of(pick)?)),
        None => None,
    };
    (!folder.is_empty() || picked.is_some()).then_some(Keys {
        folder,
        folder_at,
        picked,
        damaged: false,
    })
}

fn keys_of(stored: &StoredFolder) -> Option<Vec<FolderKey>> {
    let keys = stored
        .keys
        .iter()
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

fn stored_folder(picked: Option<&str>, keys: &[FolderKey]) -> Option<StoredFolder> {
    Some(StoredFolder {
        picked: picked.map(str::to_owned),
        folder: keys.first()?.folder.clone(),
        keys: keys
            .iter()
            .map(|key| StoredKey {
                generation: key.generation,
                key: crate::hex::encode(key.key.as_slice()),
            })
            .collect(),
    })
}

/// The keys of the newest two generations among `keys`, newest first,
/// which the store keeps, so a key of the same generation as another, as
/// after two PCs changed the key at once, stays as long as that one.
fn newest_two(mut keys: Vec<FolderKey>) -> Vec<FolderKey> {
    keys.sort_by_key(|key| std::cmp::Reverse(key.generation));
    let mut generations: Vec<u32> = keys.iter().map(|key| key.generation).collect();
    generations.dedup();
    if let Some(&oldest) = generations.get(1) {
        keys.retain(|key| key.generation >= oldest);
    }
    keys
}

/// What the store keeps for `db`, for a change to write back: read as the
/// player, nothing where it does not read, and a pick that is committed
/// folded in, see `Keys::fold`.
fn to_change(held: &mut HashMap<PathBuf, Keys>, db: &Database) -> Result<Keys> {
    let mut keys = as_found(held, db)?;
    keys.fold(&noted(db)?);
    Ok(keys)
}

/// What the store keeps for `db`, read as the player, nothing where it does
/// not read.
fn as_found(held: &mut HashMap<PathBuf, Keys>, db: &Database) -> Result<Keys> {
    let keys = read_in(held, db, Reading::Player)?.unwrap_or_default();
    Ok(if keys.damaged { Keys::default() } else { keys })
}

/// Writes `keys` to the store and holds them for the run. While the store
/// takes them not, it keeps what it kept, which the next read takes again.
/// The keys of the sync folder as picked now are noted first, see
/// `sealed_here`, so no crash leaves them kept without that note, which
/// goes once no key of a sync folder stays and it names a folder that is
/// not the one picked now, as after Stop. A note of the folder picked now
/// stays, as when the store lost its keys, so a pick of another folder that
/// fails never makes that one plain. The note comes from the keys of the
/// sync folder only, never from those of a pick under way, as a note that
/// names those commits the pick, see `Keys::fold`.
fn write_in(held: &mut HashMap<PathBuf, Keys>, db: &Database, keys: Keys) -> Result<()> {
    let now = picked_now(db);
    let before = noted(db)?;
    let noted = keys
        .folder
        .first()
        .filter(|_| keys.folder_at == now)
        .map(|newest| {
            note_of(
                &newest.folder,
                &newest.check_hex(),
                now.as_deref().unwrap_or_default(),
            )
        });
    let clears = noted.is_none() && keys.folder.is_empty() && !sealed_here(db, now.as_deref())?;
    if let Some(noted) = &noted {
        settings::set_setting(db, SYNC_FOLDER_SEALED_SETTING, noted)?;
    }
    held.remove(&place(db));
    if let Err(error) = store(db, &keys) {
        if noted.is_some() {
            put_sealed(db, &before);
        }
        return Err(error);
    }
    if clears {
        put_sealed(db, "");
    }
    held.insert(place(db), keys);
    Ok(())
}

/// Writes `keys` to the store, see `write_in`.
fn store(db: &Database, keys: &Keys) -> Result<()> {
    if keys.is_empty() {
        secure_storage::clear_sync_folder_key(&scope(db))?;
    } else {
        let stored = Zeroizing::new(
            serde_json::to_string(&Stored {
                folder: stored_folder(keys.folder_at.as_deref(), &keys.folder),
                picked: keys
                    .picked
                    .as_ref()
                    .and_then(|(picked, keys)| stored_folder(Some(picked), keys)),
            })
            .map_err(|error| VaultimeError::Backup(error.to_string()))?,
        );
        secure_storage::store_sync_folder_key(&scope(db), &stored).map_err(|error| match error {
            // One that would ask waits for the player's Unlock.
            VaultimeError::Locked(_) => error,
            _ => VaultimeError::Invalid(format!(
                "Vaultime cannot keep the key of the sync folder in the system's credential store, so the folder stays as it was: {}",
                error.user_message()
            )),
        })?;
    }
    Ok(())
}

/// Keeps `keys`, newest first, as those of the sync folder as picked now,
/// of which the store takes the newest two, and holds them for the run. No
/// keys forget them. Fails while the store takes no key, and then the store
/// keeps what it kept, so a folder never goes on without its key kept.
pub(super) fn keep(db: &Database, keys: Vec<FolderKey>) -> Result<()> {
    keep_in(db, keys, None)
}

/// `keep`, with `at` only while the sync folder is still as picked at `at`,
/// which a copy in the background read at its start, as a pick since may
/// have made the keys of another folder those of the sync folder. The key
/// of a pick that is not committed stays beside them for its removal, see
/// `settled`.
fn keep_in(db: &Database, keys: Vec<FolderKey>, at: Option<&str>) -> Result<()> {
    keep_with(db, |_| keys, at)
}

/// `keep_in` of the keys `change` works out from those the store keeps for
/// the sync folder now, under the lock it writes them under, so no key kept
/// in between goes.
fn keep_with(
    db: &Database,
    change: impl FnOnce(&[FolderKey]) -> Vec<FolderKey>,
    at: Option<&str>,
) -> Result<()> {
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    // Read under the lock, as a pick sets the folder under it.
    let now = picked_now(db);
    if at.is_some_and(|at| now.as_deref() != Some(at)) {
        return Err(VaultimeError::Invalid(
            "The sync folder changed meanwhile, so Vaultime keeps no key for the folder before."
                .into(),
        ));
    }
    let mut all = to_change(&mut held, db)?;
    all.folder = newest_two(change(&all.folder));
    all.folder_at = now;
    write_in(&mut held, db, all)
}

/// `keys` with the keys of the folder id `folder` among `stored`, those the
/// store keeps now, that they lack, so a key kept since `keys` were read, as
/// by a change of the key meanwhile, stays.
fn beside_stored(mut keys: Vec<FolderKey>, stored: &[FolderKey], folder: &str) -> Vec<FolderKey> {
    for stored in stored {
        if stored.folder == folder && !keys.iter().any(|kept| kept.check() == stored.check()) {
            keys.push(stored.clone());
        }
    }
    keys
}

/// Keeps `keys` as those of the folder `picked`, which a pick encrypts,
/// beside the keys of the sync folder until `settle` takes them in or
/// drops them. Refuses while the key of an earlier pick stays, see
/// `settle_pick`, until the player lets it go, so no key of a folder that
/// holds what it sealed is lost.
pub(super) fn keep_picked(db: &Database, picked: &Path, keys: Vec<FolderKey>) -> Result<()> {
    let keys = newest_two(keys);
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    let mut all = to_change(&mut held, db)?;
    if let Some((earlier, _)) = &all.picked {
        return Err(left_pick(earlier));
    }
    all.picked = Some((picked.to_string_lossy().into_owned(), keys));
    write_in(&mut held, db, all)
}

/// Refuses a pick of `picked` while it holds the key file of an earlier
/// pick that stays, see `settle_pick`, as that key file would open with a
/// key whose recovery key the player never saw. Told by that key file in
/// the folder picked, never by paths, and without a look at the earlier
/// pick's own folder, which may not answer. A store that is not there
/// holds no earlier pick to read, and one it keeps once back goes at the
/// next settle, see `Keys::fold`.
pub(super) fn refuse_left_pick_of(db: &Database, picked: &Path) -> Result<()> {
    let left = {
        let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
        match to_change(&mut held, db) {
            Ok(all) => all.picked,
            Err(VaultimeError::NoStore(_)) => return Ok(()),
            Err(error) => return Err(error),
        }
    };
    let Some((earlier, keys)) = left else {
        return Ok(());
    };
    let named = |file: &KeyFile| {
        keys.iter()
            .any(|key| file.folder == key.folder && file.key_check == key.check_hex())
    };
    if key_files(&super::root_in(picked)).files.iter().any(named) {
        return Err(left_pick(&earlier));
    }
    Ok(())
}

/// What a pick says while the key of an earlier one at `earlier` stays,
/// for a new folder to encrypt or one that holds its key file.
fn left_pick(earlier: &str) -> VaultimeError {
    VaultimeError::PickLeft(format!(
        "Vaultime still keeps the key of an earlier pick of the sync folder that stopped halfway, {earlier}, until it can remove what that pick wrote, once that folder is back at that path. Choose again then, or let that pick go: what it wrote then stays unreadable, for you to delete."
    ))
}

/// What a step that changes the keys says while the credential store fails
/// with `error` and keeps the key of the sync folder this PC kept, so the
/// folder stays as it is until the store answers, or, for a store that is
/// not there, which no unlock or restart brings back, until it is set up
/// again.
pub(super) fn store_fails(error: &VaultimeError) -> VaultimeError {
    VaultimeError::Invalid(match error {
        VaultimeError::NoStore(_) => format!(
            concat!(
                "The system's credential store is not there, as when no keyring is set up or none runs for this session, and this ",
                device!(),
                " kept the key of the sync folder in it, so Vaultime keeps the folder as it is until the store is back. Set up a keyring, or have one start with your session, then try again. The store said: {}"
            ),
            error.user_message()
        ),
        _ => format!(
            concat!(
                "The system's credential store does not answer, and it keeps the key of the sync folder this ",
                device!(),
                " kept, so Vaultime keeps the folder as it is until the store answers. When the keyring is locked, unlock it. When it does not run, start it or restart this ",
                device!(),
                ". Then try again. The store said: {}"
            ),
            error.user_message()
        ),
    })
}

/// Lets go of the key of an earlier pick that stays, see `settle_pick`, as
/// the player asked, without looking at its folder, which may be on a
/// share that does not answer: what that pick wrote there stays and opens
/// nowhere, for the player to delete. A folder that came back is cleaned
/// up by the settle of the pick that refused, before it asks.
pub(super) fn let_go_of_pick(db: &Database) -> Result<()> {
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    let mut all = to_change(&mut held, db)?;
    // A pick that is committed is the sync folder's key now, see
    // `Keys::fold`, and only one that is not stays here.
    if all.picked.take().is_some() {
        write_in(&mut held, db, all)
    } else {
        Ok(())
    }
}

/// Whether the folder at `root` holds the key file of a pick on this PC
/// that was never committed and whose key the store still keeps, as read
/// last, which the next settle removes, see `settle_pick`, so the section
/// offers no way in for a key nobody else has.
pub(super) fn left_here(db: &Database, root: &Path) -> Result<bool> {
    let noted = noted(db)?;
    let left = HELD
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&place(db))
        .cloned()
        .and_then(|mut keys| {
            keys.fold(&noted);
            keys.picked
        });
    Ok(left.is_some_and(|(_, keys)| {
        key_files(root).files.iter().any(|file| {
            keys.iter()
                .any(|key| file.folder == key.folder && file.key_check == key.check_hex())
        })
    }))
}

/// Ends a pick of the sync folder: the key of a pick that is committed
/// becomes the key of the sync folder, see `settle_pick`, and the keys of
/// the folder before go unless they are those of the sync folder now, as at
/// another path, as this PC left that one. Without a sync folder every key
/// goes.
pub(super) fn settle(db: &Database, wait: Wait) -> Result<()> {
    settle_with(db, true, Reading::Player, wait)
}

/// Whether a settle waits for a copy into a folder it removes from, at most
/// what is left of its step's wait, see `super::within_wait`, or leaves
/// that folder for a later settle at once, as one more settle of a command
/// that settled before does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Wait {
    Bounded,
    Never,
}

/// Settles a pick that failed or stopped halfway, as in a crash, read the
/// way `reading` allows: its key becomes that of the sync folder once the
/// pick is committed, see `Keys::fold`, and goes otherwise, also where its
/// folder is the one picked now, with its key file and what this PC sealed
/// with it, once no copy into that folder runs, see `publishing_within`.
/// While its folder is away or does not answer, as on a drive that
/// dropped, or one macOS guards before the window showed, or a copy holds
/// it past that wait, or one of them does not go, all stay until they can,
/// so nothing of it stays there without its key. The keys of the sync
/// folder stay.
pub(super) fn settle_pick(db: &Database, reading: Reading, wait: Wait) -> Result<()> {
    settle_with(db, false, reading, wait)
}

fn settle_with(db: &Database, ended: bool, reading: Reading, wait: Wait) -> Result<()> {
    let lock = || HELD.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        // The folder is read under the lock, as a pick sets it under it.
        let (seen, folded, now) = {
            let mut held = lock();
            let Some((seen, folded)) = to_settle(&mut held, db, reading)? else {
                return Ok(());
            };
            (seen, folded, picked_now(db))
        };
        // The folders are looked at without the lock, so one on a share that
        // hangs holds up no read of the key.
        let settled = settled(db, seen.clone(), now.as_deref(), ended, wait)?;
        let mut held = lock();
        match to_settle(&mut held, db, reading)? {
            // The keys or the sync folder changed meanwhile, which is
            // settled anew.
            Some((keys, _)) if !keys.same(&seen) || picked_now(db) != now => continue,
            Some(_) => {}
            None => return Ok(()),
        }
        return match settled {
            Some(keys) => write_in(&mut held, db, keys),
            None if folded => write_in(&mut held, db, seen),
            None => Ok(()),
        };
    }
}

/// What the store keeps for `db`, for `settle_with` to change, with a pick
/// that is committed folded in, see `Keys::fold`, and whether one was. None
/// where work in the background leaves it: a store that is locked or an
/// entry that is damaged, or a store that is not there, which holds no pick
/// to settle, and one it keeps once back goes at the next settle.
fn to_settle(
    held: &mut HashMap<PathBuf, Keys>,
    db: &Database,
    reading: Reading,
) -> Result<Option<(Keys, bool)>> {
    let keys = match reading {
        Reading::Player => Some(as_found(held, db)?),
        Reading::Background => match read_in(held, db, reading) {
            Ok(keys) => keys.filter(|keys| !keys.damaged),
            Err(VaultimeError::NoStore(_)) => None,
            Err(error) => return Err(error),
        },
    };
    let noted = noted(db)?;
    Ok(keys.map(|mut keys| {
        let folded = keys.fold(&noted);
        (keys, folded)
    }))
}

/// `all` settled with the sync folder as picked `now`, see `settle_with`,
/// none where nothing changes.
fn settled(
    db: &Database,
    mut all: Keys,
    now: Option<&str>,
    ended: bool,
    wait: Wait,
) -> Result<Option<Keys>> {
    let mut changed = false;
    // A pick that is committed is folded in already, see `Keys::fold`, so
    // only one that is not stays here, which goes.
    if let Some((picked, keys)) = all.picked.take() {
        let folder = PathBuf::from(&picked);
        let there = {
            let folder = folder.clone();
            move || folder.is_dir()
        };
        if crate::backup::guarded::may_reach(&folder)
            && super::answered(there) == Some(true)
            && removed(db, &folder, &keys, wait)?
        {
            changed = true;
        } else {
            // Away or not answering, or one macOS guards until the window
            // showed, as looking at it would have macOS ask out of nowhere,
            // or one where not all of it went.
            all.picked = Some((picked, keys));
        }
    }
    if ended && !all.folder.is_empty() && all.folder_at.as_deref() != now {
        if let Some(now) = now
            && belongs(&super::root_in(Path::new(now)), &all.folder)?
        {
            all.folder_at = Some(now.to_owned());
        } else {
            all.folder.clear();
            all.folder_at = None;
        }
        changed = true;
    }
    Ok(changed.then_some(all))
}

/// Removes what a pick that was never committed wrote in `folder` with
/// `keys`, and whether all of it went. Its key file went in only once the
/// pick was committed, which a failed pick undid, and its key stayed off
/// the account's server, as the player never said they keep its recovery
/// key, see `account::share`, so no other PC holds its key, and what this
/// PC sealed with it, as in a first copy that failed, opens nowhere once it
/// goes. Its key file goes last, so nothing sealed
/// stays without it. A copy into that folder that began while the pick was
/// committed may be writing there, which goes first, and one that holds it
/// past `publishing_within`, or at all where a settle may not `wait`,
/// leaves it all for a later settle. That the pick is still not committed
/// is read with the folder's lock held, under which a pick keeps its key
/// and commits, see `picking::choose`. The folder is looked at on a helper
/// thread, see `super::answered`, so one that stops answering leaves it all
/// for a later settle too.
fn removed(db: &Database, folder: &Path, keys: &[FolderKey], wait: Wait) -> Result<bool> {
    let publishing = match wait {
        Wait::Bounded => super::publishing_within(folder).ok(),
        Wait::Never => super::publishing_now(folder),
    };
    let Some(_publishing) = publishing else {
        log::info!(
            "a copy into {} holds what a pick left there",
            folder.display()
        );
        return Ok(false);
    };
    if !left_uncommitted(db, folder, keys)? {
        return Ok(false);
    }
    let device = crate::integrity::ledger::this_device()?;
    let tags: Vec<String> = keys.iter().map(|key| key.tag(&device)).collect();
    let file = keys[0].file_name();
    let folder = folder.to_path_buf();
    Ok(super::answered(move || remove_left(&folder, &tags, &file)).unwrap_or(false))
}

/// Whether the store, as read last, still keeps `keys` for a pick of
/// `folder` that is not committed, see `Keys::fold`, read under the lock
/// of the keys.
fn left_uncommitted(db: &Database, folder: &Path, keys: &[FolderKey]) -> Result<bool> {
    let held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    let noted = noted(db)?;
    let checks = |keys: &[FolderKey]| keys.iter().map(FolderKey::check_hex).collect::<Vec<_>>();
    Ok(held
        .get(&place(db))
        .and_then(|kept| kept.picked.as_ref())
        .is_some_and(|(picked, kept)| {
            Path::new(picked) == folder
                && checks(kept) == checks(keys)
                && noted != note_of(&kept[0].folder, &kept[0].check_hex(), picked)
        }))
}

/// Removes the folders this PC sealed with the keys of `tags` from the
/// sync folder picked at `folder`, then the key file `file`, and whether
/// each reads as gone while the folder is there.
fn remove_left(folder: &Path, tags: &[String], file: &str) -> bool {
    let root = super::root_in(folder);
    let sealed = tags.iter().map(|tag| root.join(tag));
    let file = root.join(SYNC_KEYS_DIR).join(file);
    // Gone only once each reads as missing, or as under a file, which Linux
    // and macOS report in place of missing. One that cannot be looked at
    // may still be there, and one in a folder that went away meanwhile only
    // reads as missing.
    sealed.chain([file]).all(|path| {
        super::remove(&path);
        fs::symlink_metadata(&path).is_err_and(|error| {
            matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            )
        })
    }) && folder.is_dir()
}

/// Whether `keys` are those of the folder at `root`: one of its key files
/// names their folder, or it has none and holds what this PC sealed with
/// them.
fn belongs(root: &Path, keys: &[FolderKey]) -> Result<bool> {
    let files = key_files(root).files;
    if files.iter().any(|file| file.folder == keys[0].folder) {
        return Ok(true);
    }
    let device = crate::integrity::ledger::this_device()?;
    Ok(files.is_empty() && keys.iter().any(|key| root.join(key.tag(&device)).is_dir()))
}

/// What a test runs at a seam, see `picking::SWAPPING` and `super::PLAIN_COPYING`.
#[cfg(test)]
pub(super) type Taking = Box<dyn FnOnce(&Database)>;

#[cfg(test)]
thread_local! {
    /// Runs on this thread once `take_at` read the keys it holds and before
    /// it keeps the one it takes, for tests of a key kept meanwhile.
    static TAKING: std::cell::RefCell<Option<Taking>> = const { std::cell::RefCell::new(None) };
}

/// Keeps `key`, which a code, a recovery key or the account brought, with
/// the keys of its folder this PC held, read the way `reading` allows, so
/// what those sealed still opens. The way in read the sync folder once, as
/// picked at `picked` with its folder `root`, and the key is kept only
/// while that is still the sync folder, see `keep_in`, as one from the
/// account may come in a copy in the background, see `account::open`.
pub(super) fn take_at(
    db: &Database,
    key: FolderKey,
    picked: &Path,
    root: &Path,
    reading: Reading,
) -> Result<()> {
    let picked = picked.to_string_lossy();
    let mut keys = vec![key];
    let mut foreign = Vec::new();
    if let Held::Keys(held) = held_in(db, reading, Some(&picked))? {
        let (folder, check) = (keys[0].folder.clone(), keys[0].check());
        for held in held {
            if held.folder != folder {
                foreign.push(held);
            } else if held.check() != check {
                keys.push(held);
            }
        }
    }
    let folder = keys[0].folder.clone();
    #[cfg(test)]
    if let Some(meanwhile) = TAKING.with(std::cell::RefCell::take) {
        meanwhile(db);
    }
    keep_with(
        db,
        |stored| beside_stored(keys, stored, &folder),
        Some(&picked),
    )?;
    // What this PC sealed with a key of another folder id, as after two PCs
    // encrypted the folder at once, opens for no PC that shares this one.
    if let (false, Ok(device)) = (foreign.is_empty(), crate::integrity::ledger::this_device()) {
        for key in foreign {
            super::remove(&root.join(key.tag(&device)));
        }
    }
    Ok(())
}

/// Lets go of the keys read for `db`, as a new run of the app would.
#[cfg(test)]
pub(super) fn forget_held(db: &Database) {
    HELD.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&place(db));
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
        RecoveryKey::of_bytes([0; crate::constants::RECOVERY_KEY_BYTES])
    }

    /// Damages what the store keeps for `db`, and lets go of what was read.
    pub(in crate::backup::folder) fn damage(db: &Database) {
        secure_storage::store_sync_folder_key(&scope(db), "{").unwrap();
        forget_held(db);
    }

    /// Clears what the store keeps for `db`, as a keyring that lost its
    /// keys, and lets go of what was read.
    pub(in crate::backup::folder) fn clear_store(db: &Database) {
        secure_storage::clear_sync_folder_key(&scope(db)).unwrap();
        forget_held(db);
    }

    /// A key with fixed bytes, for outputs that must stay the same.
    pub(in crate::backup::folder) fn fixed(generation: u32) -> FolderKey {
        FolderKey {
            folder: "5f0c9a7e2b1d4c8a9e6f3b2d1c0a9f8e".into(),
            generation,
            key: Zeroizing::new([7; BACKUP_KEY_BYTES]),
        }
    }

    #[test]
    fn sealed_folder_key_fits_server() {
        let sealed = seal_for_account(&fixed(1), &[3; BACKUP_KEY_BYTES]).unwrap();
        // The server's `MAX_SEALED_FOLDER_KEY_HEX_CHARS`, worked out from this.
        assert_eq!(sealed.len(), 146);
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
        keep(&pc.db, Vec::new()).unwrap();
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
        forget_held(&pc.db);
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
    fn take_keeps_key_kept_since() {
        let pc = Pc::new("laptop");
        let (root, ring) = super::super::sealed::tests::encrypted(&pc);
        let picked = super::super::picked(&pc.db).unwrap();
        let folder = ring.newest().folder().to_owned();
        let key = |generation, byte| {
            FolderKey::from_parts(
                &folder,
                generation,
                Zeroizing::new([byte; BACKUP_KEY_BYTES]),
            )
        };
        let (taken, newer) = (key(1, 1), key(3, 3));
        // A change keeps a newer key after the way in read the keys it holds
        // and before it keeps the one it takes.
        let kept = newer.clone();
        TAKING.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move |db| keep(db, vec![kept]).unwrap()));
        });
        take_at(&pc.db, taken, &picked, &root, Reading::Player).unwrap();
        let Held::Keys(held) = held(&pc.db, Reading::Player).unwrap() else {
            panic!("no keys");
        };
        assert_eq!(held[0].check(), newer.check());
    }

    #[test]
    fn put_back_needs_its_folder() {
        let pc = Pc::new("laptop");
        let picked = pc.context.app_dir.join("Dropbox");
        super::super::tests::sync_folder(&pc, &picked);
        // A step at another folder puts nothing back, also where what it set
        // is still there.
        let elsewhere = putting_back(&pc.db, "elsewhere", || Ok(true), || panic!("put back"));
        assert!(!elsewhere.unwrap());
        let here = putting_back(&pc.db, &picked.to_string_lossy(), || Ok(true), || Ok(()));
        assert!(here.unwrap());
    }

    #[test]
    fn broken_store_leaves_plain() {
        let pc = Pc::new("laptop");
        let root = pc.context.app_dir.join("Vaultime");
        fs::create_dir_all(&root).unwrap();
        // A system without a keyring, where this PC never kept a key.
        secure_storage::without_store(true);
        let plain = access(&pc.db, &root, Reading::Background);
        make(&root).unwrap();
        let encrypted = access(&pc.db, &root, Reading::Background);
        secure_storage::without_store(false);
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
        forget_held(&pc.db);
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
        super::super::picking::leave(&pc.db).unwrap();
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

    #[test]
    fn locked_write_stays_locked() {
        let pc = Pc::new("laptop");
        held(&pc.db, Reading::Player).unwrap();
        // The keyring locked after the key was read.
        secure_storage::lock_quietly(true);
        let kept = secure_storage::quietly(|| keep(&pc.db, vec![fixed(1)]));
        secure_storage::lock_quietly(false);
        assert!(matches!(kept, Err(VaultimeError::Locked(_))), "{kept:?}");
    }

    // Changes made today must check out with every later version. The
    // values were checked against Python's standard library.
    #[test]
    fn change_values_fixed() {
        let key = fixed(1);
        for (info, value) in [
            (
                PREVIOUS_INFO,
                "acdfe8431a75cef3fad725f37bd133fdb781ee8e8e67c57a58bf3c025ae356fe",
            ),
            (
                BY_INFO,
                "db1ed993dffe6dd4974832d75d2ba002fee753b68ef33db91173c3fdc4c046b1",
            ),
            (
                NEXT_INFO,
                "e1d2d12b989c6879fd8f0874da42125df52ca4263d56ebeb187da3ef2a3addd4",
            ),
        ] {
            assert_eq!(crate::hex::encode(subkey(&key, info).as_slice()), value);
        }
        let file = KeyFile {
            vaultime_sync_folder: 1,
            folder: key.folder.clone(),
            generation: 2,
            key_check: "0".repeat(32),
            recovery: "aa".into(),
            account: true,
            previous: Some(Previous {
                key: "bb".into(),
                by: "cc".into(),
                check: String::new(),
            }),
        };
        assert_eq!(
            crate::hex::encode(&change_mac(&file, &key).unwrap().finalize().into_bytes()),
            "9d1e73840eea100920ab41066fcd79dbd35794ec970da2e7593e887472ab564e"
        );
    }

    #[test]
    fn change_checks_with_key_before() {
        let pc = Pc::new("laptop");
        let root = pc.context.app_dir.join("Vaultime");
        let (first, _) = make(&root).unwrap();
        let by = ChangedBy {
            device: "laptop".into(),
            name: Some("Kim's Laptop".into()),
        };
        let (second, recovery) = change(&root, &first, &by, true).unwrap();
        assert_eq!((second.folder(), second.generation()), (first.folder(), 2));
        let files = key_files(&root).files;
        let [newest, _] = files.as_slice() else {
            panic!("{files:?}")
        };
        assert_eq!(newest.name(), second.file_name());
        assert!(checks_out(newest, &first));
        assert_eq!(changed_by(newest, &first), Some(by));
        assert!(open_with_recovery(newest, &recovery).is_some());
        let text = fs::read_to_string(root.join(SYNC_KEYS_DIR).join(newest.name())).unwrap();
        assert!(!text.contains("Kim") && !text.contains("laptop"), "{text}");

        // Another key, or any field changed, does not check out.
        let stranger = FolderKey::first().unwrap();
        let other = FolderKey {
            folder: first.folder.clone(),
            ..stranger
        };
        assert!(!checks_out(newest, &other) && !checks_out(newest, &second));
        let mut moved = newest.clone();
        moved.recovery = files[1].recovery.clone();
        assert!(!checks_out(&moved, &first));

        // The new key opens the one before, so files sealed with it open.
        let ring = Ring::new(vec![second.clone()], files.clone(), Vec::new());
        assert!(ring.holds(&first.check_hex()) && ring.has_key_file());
        assert!(change_of(&ring, &[]).is_none() && forged(&ring).is_empty());
        let behind = Ring::new(vec![first.clone()], files, Vec::new());
        assert_eq!(
            change_of(&behind, &[]).and_then(|change| change.by),
            Some(ChangedBy {
                device: "laptop".into(),
                name: Some("Kim's Laptop".into()),
            })
        );
        assert!(!behind.holds(&second.check_hex()));
        assert_eq!(lacked(&behind), HashSet::from([second.check_hex()]));
    }
}
