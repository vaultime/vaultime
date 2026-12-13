// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Picking and leaving a sync folder with its key: a folder that holds no
//! key file and no backups is encrypted as it is picked, and leaving one
//! forgets its key on this PC, so picking it again needs a way in.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::key::{self, Access, Held, Reading};
use super::{backups_in, root, root_in, sealed};
use crate::assets::is_plain_name;
use crate::cloud::keys::RecoveryKey;
use crate::constants::{
    SYNC_FOLDER_SEALED_SETTING, SYNC_FOLDER_SETTING, SYNC_RECOVERY_UNCONFIRMED_SETTING,
};
use crate::db::connection::Database;
use crate::db::repo::{devices, settings};
use crate::error::{Result, VaultimeError};
use crate::integrity::ledger;
use crate::secure_storage;

/// How the sync folder is encrypted, as this PC sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub enum Encryption {
    /// Its backups go in plain.
    Plain,
    /// This PC holds the key, so its backups go in sealed.
    Open,
    /// Another PC encrypted it, and this one holds no key for it yet.
    Locked,
    /// The credential store keeps the key locked until the player unlocks it.
    KeyringLocked,
    /// The key changed on another PC, and this one lacks the new key.
    Behind,
    /// A newer Vaultime encrypted it.
    Newer,
}

/// The key of the sync folder as the page shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the page reads each of them on its own"
)]
pub struct FolderKeyState {
    pub encryption: Encryption,
    /// Whether the folder's key file went, which a new PC needs to open it
    /// with the recovery key.
    pub key_file_gone: bool,
    /// Whether the key this PC kept in the credential store does not read,
    /// which holds no key.
    pub key_damaged: bool,
    /// Whether this PC kept a key for a folder it has no key for now.
    pub kept_key: KeptKey,
    /// Who changed the key this PC lacks, as the key file names them.
    pub changed_by: Option<String>,
    /// Whether the key file of that change names this PC, which did not
    /// make it.
    pub changed_here: bool,
    /// Key files of a newer key this PC cannot check.
    pub unchecked: Vec<String>,
    /// Key files no PC that held the key wrote, which Vaultime ignores.
    pub forged: Vec<String>,
    /// Whether backups in the folder use a newer key whose key file is not
    /// there.
    pub key_file_missing: bool,
    /// PC folders whose backups use a key this PC lacks, as another PC
    /// changed the key at the same time.
    pub unread: u32,
    /// Whether the player said they keep the recovery key of the newest key.
    pub recovery_key: RecoveryKeyState,
    /// Why the cloud account's server keeps no copy of the newest key, as it
    /// turned down the copy this PC sent, see `account::refused`.
    pub account_refused: Option<String>,
}

/// Whether a PC with no key for its sync folder kept one for it, see
/// `key::sealed_here`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub enum KeptKey {
    /// It never kept one, or it has the key.
    Never,
    /// It kept one, which the credential store does not give now.
    Missing,
    /// It kept one, and the folder holds no key file and nothing sealed now,
    /// as when its drive is away and the place it was mounted at shows.
    Emptied,
    /// The folder holds the key file of a pick here that stopped halfway,
    /// whose recovery key never showed, which Vaultime removes once it can,
    /// see `key::left_here`.
    LeftPick,
}

/// Whether the player said they keep the recovery key this PC showed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub enum RecoveryKeyState {
    /// They did, or another PC showed it.
    Kept,
    /// It showed, but a crash or a quit came before the tick.
    Unconfirmed,
}

/// A new recovery key to show once, with the check of its key, which the
/// page names once the player keeps it, see `confirm_recovery_key`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct NewRecoveryKey {
    pub key: String,
    pub check: String,
}

/// What a folder the player picked brought: where its backups go, and the
/// recovery key of a folder the pick encrypted, shown once.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct ChosenFolder {
    pub folder: Option<String>,
    pub recovery_key: Option<NewRecoveryKey>,
    /// Whether the system's credential store does not work, so a folder the
    /// pick would have encrypted stays plain.
    pub no_keyring: bool,
}

/// The key of the sync folder as this PC holds it, read without asking the
/// player, none without a folder.
pub fn key_state(db: &Database) -> Result<Option<FolderKeyState>> {
    let Some(root) = root(db) else {
        return Ok(None);
    };
    let mut state = FolderKeyState {
        encryption: Encryption::Plain,
        key_file_gone: false,
        key_damaged: false,
        kept_key: KeptKey::Never,
        changed_by: None,
        changed_here: false,
        unchecked: Vec::new(),
        forged: Vec::new(),
        key_file_missing: false,
        unread: 0,
        recovery_key: RecoveryKeyState::Kept,
        account_refused: None,
    };
    match key::access(db, &root, Reading::Background)? {
        Access::Plain => {}
        Access::Open(ring) => {
            state.encryption = Encryption::Open;
            state.key_file_gone = !ring.has_key_file();
            state.forged = key::forged(&ring);
            state.unread = sealed::unread(&root, &ring);
            if unconfirmed(db).contains(&ring.newest().check_hex()) {
                state.recovery_key = RecoveryKeyState::Unconfirmed;
            }
            state.account_refused = super::account::refused(db, &ring);
        }
        Access::Behind(ring, change) => {
            let device = ledger::this_device()?;
            state.encryption = Encryption::Behind;
            state.forged = key::forged(&ring);
            state.changed_here = change.by.as_ref().is_some_and(|by| by.device == device);
            state.changed_by = change.by.and_then(|by| by.name);
            state.unchecked = change.unchecked;
            state.key_file_missing = change.key_file_missing;
        }
        Access::Locked => {
            state.encryption = Encryption::Locked;
            state.key_damaged = key::damaged(db);
            state.kept_key = kept_key(db, &root)?;
        }
        Access::KeyringLocked => state.encryption = Encryption::KeyringLocked,
        Access::Newer => state.encryption = Encryption::Newer,
    }
    Ok(Some(state))
}

/// Whether this PC, which has no key for its sync folder at `root`, kept
/// one for it, see `KeptKey`. Keys of another folder id are no kept key
/// gone missing.
fn kept_key(db: &Database, root: &Path) -> Result<KeptKey> {
    if key::left_here(db, root)? {
        return Ok(KeptKey::LeftPick);
    }
    let now = super::picked(db).map(|picked| picked.to_string_lossy().into_owned());
    let held = matches!(key::held(db, Reading::Background), Ok(Held::Keys(_)));
    Ok(if held || !key::sealed_here(db, now.as_deref())? {
        KeptKey::Never
    } else if key::key_files(root).files.is_empty() && !sealed::holds_sealed(root) {
        KeptKey::Emptied
    } else {
        KeptKey::Missing
    })
}

/// Reads the key as the player asked, which may have the credential store
/// ask to unlock, and holds it for the run, so work in the background finds
/// it again.
pub fn unlock(db: &Database) -> Result<()> {
    key::held(db, Reading::Player).map(|_| ())
}

/// Picks the sync folder at `picked`, see `prepare`, and has `copy` put a
/// backup of this PC there, as a folder that takes no backup, like a full
/// or read-only one, is not kept. A folder without its key waits for a way
/// in, which the page offers, and copies nothing yet. The key of the folder
/// before and the mark of its recovery key stay until the new one is set,
/// so a pick that fails or stops halfway leaves that folder as it was. A
/// pick that makes a key commits it with the note `set_folder` writes,
/// see `key::Keys::fold`, and nothing else does. A copy that started
/// before goes on into the folder it read at its start. A pick of the sync
/// folder as it is picked, told by its key files, see `key::same_folder`,
/// keeps it, as it was kept already, and a copy that fails or waits for
/// another one then says why in the section, see `super::publish_problem`.
/// Its waits end together, see `super::within_wait`, and only its first
/// settle waits, see `key::Wait`.
pub fn choose(
    db: &Database,
    picked: &Path,
    copy: impl FnOnce() -> Result<()>,
) -> Result<ChosenFolder> {
    super::one_step(db, || {
        let picked_text = picked.to_string_lossy();
        // One spelling of the folder everywhere, as `super::picked` reads the
        // one kept without spaces around it.
        if picked_text.trim() != picked_text {
            return Err(VaultimeError::Invalid(
                "The path of the folder starts or ends with a space, which a sync folder cannot."
                    .into(),
            ));
        }
        super::answers(picked)?;
        let before = settings::get_setting(db, SYNC_FOLDER_SETTING)?.unwrap_or_default();
        let noted = key::noted(db)?;
        let prepared = prepare(db, picked)?;
        let again =
            matches!(prepared, Prepared::Nothing) && key::same_folder(db, before.trim(), picked)?;
        // The note this pick sets, by which its undo knows that the folder is
        // still as it set it.
        let sealed = match &prepared {
            Prepared::Key(_, file, _) => key::note_of(&file.folder, &file.key_check, &picked_text),
            _ => key::note_for(db, picked)?,
        };
        let set = (|| {
            if let Prepared::Key(_, file, _) = &prepared {
                swapping(db);
                set_folder(db, &picked_text, Some(&file.key_check), &sealed)?;
                // Written once the folder is the sync folder, so a crash
                // before leaves no key file no PC holds, and under the lock
                // of the folder, so no copy seals before it is in.
                key::write_key_file(&root_in(picked), file)?;
            } else {
                set_folder(db, &picked_text, None, &sealed)?;
            }
            Ok(())
        })();
        // The lock of the folder goes before the undo, whose settle removes
        // what the pick wrote, and before the copy, which takes it again.
        let (owned, no_keyring) = match prepared {
            Prepared::Key(recovery, file, publishing) => {
                drop(publishing);
                (Some((recovery, file)), false)
            }
            Prepared::Nothing => (None, false),
            Prepared::NoKeyring => (None, true),
        };
        let made = owned
            .as_ref()
            .map(|(recovery, file)| (recovery.as_str(), file));
        if let Err(error) = set {
            undo_pick(
                db,
                (&picked_text, &sealed),
                &before,
                &noted,
                made.map(|(_, file)| file),
            )?;
            return Err(error);
        }
        // A key that does not read copies nothing, and the section says why.
        let open = match key_state(db) {
            Ok(state) => state.is_none_or(|state| {
                matches!(state.encryption, Encryption::Plain | Encryption::Open)
            }),
            Err(error) => {
                log::info!("the key of the sync folder picked did not read: {error}");
                false
            }
        };
        let tried = if open { copy() } else { Ok(()) };
        match tried {
            Err(error) if again => {
                log::warn!("the backup of a pick of the same sync folder did not go in: {error}");
                super::note_problem(picked, &error);
            }
            Err(error) => {
                undo_pick(
                    db,
                    (&picked_text, &sealed),
                    &before,
                    &noted,
                    made.map(|(_, file)| file),
                )?;
                return Err(error);
            }
            Ok(()) => {}
        }
        // A pick that gave the folder a new folder id in place of the one
        // this PC noted for it lets go of the account's copy of that one.
        if made.is_some()
            && let (Some((check, before_id, at)), Some((_, made_id, _))) =
                (key::note_parts(&noted), key::note_parts(&sealed))
            && at == picked_text
            && before_id != made_id
        {
            super::account::drop_copy(db, before_id, check);
        }
        if let Err(error) = key::settle(db, key::Wait::Never) {
            log::warn!("could not drop the key of the sync folder before: {error}");
        }
        Ok(ChosenFolder {
            folder: root(db).map(|root| root.to_string_lossy().into_owned()),
            no_keyring,
            recovery_key: made.map(|(recovery, file)| NewRecoveryKey {
                key: recovery.to_owned(),
                check: file.key_check.clone(),
            }),
        })
    })
}

/// Puts the sync folder and the note of the key this PC keeps back as they
/// were before a pick that failed, and takes out the mark of the key the
/// pick `made`, given by its key file, which the settle then drops with its
/// key file and what it sealed. The pick set the folder and its note as
/// `set`, or failed to, and puts them back only while the note is so, see
/// `key::putting_back`, as a copy in the background may meanwhile have
/// taken the key of the folder picked from the account and noted it, which
/// then stays with that folder.
fn undo_pick(
    db: &Database,
    set: (&str, &str),
    before: &str,
    noted: &str,
    made: Option<&key::KeyFile>,
) -> Result<()> {
    let (picked, sealed) = set;
    let put = key::putting_back(
        db,
        picked,
        || Ok(key::noted(db)? == sealed),
        || put_folder(db, before, None, noted),
    )?;
    if !put {
        log::info!(
            "the note of the sync folder is not the one the pick set, as the pick never set it or a copy in the background noted a key of the folder picked since, so it stays"
        );
    }
    if let Some(file) = made
        && let Err(error) = mark_keys(db, None, &[&file.key_check])
    {
        log::warn!("could not take back the mark of a recovery key nobody saw: {error}");
    }
    if let Err(settled) = key::settle_pick(db, Reading::Player, key::Wait::Never) {
        log::warn!("could not drop the key of a sync folder left again: {settled}");
    }
    Ok(())
}

/// Sets the sync folder as picked, the mark of the recovery key of the key
/// whose check is `add`, which the pick made, and the note of the key this
/// PC keeps for it, see `key::sealed_here`, together, so a crash never
/// leaves a new key without its mark or its note, and under the lock of the
/// keys, so no key written meanwhile notes the folder before, see
/// `key::holding_keys`.
fn set_folder(db: &Database, picked: &str, add: Option<&str>, sealed: &str) -> Result<()> {
    key::holding_keys(|| put_folder(db, picked, add, sealed))
}

/// `set_folder` for a caller that holds the lock of the keys, under which
/// every change of the mark runs, see `mark_keys`.
fn put_folder(db: &Database, picked: &str, add: Option<&str>, sealed: &str) -> Result<()> {
    let mark = marked(&mark(db)?, add, &[]);
    Database::live_writes(|| {
        db.with_transaction(|conn| {
            settings::put_setting(conn, SYNC_FOLDER_SETTING, picked)?;
            settings::put_setting(conn, SYNC_RECOVERY_UNCONFIRMED_SETTING, &mark)?;
            settings::put_setting(conn, SYNC_FOLDER_SEALED_SETTING, sealed)
        })
    })
}

/// What `prepare` readied for a pick.
#[derive(Debug)]
enum Prepared {
    /// A new key, with its recovery key to show once, its key file and the
    /// lock of the folder, held from before the key was kept until its key
    /// file is in, see `key::removed`.
    Key(String, key::KeyFile, parking_lot::MutexGuard<'static, ()>),
    /// No key, as the folder holds a key file or backups already.
    Nothing,
    /// No key, as the system has no credential store, so the folder stays
    /// plain.
    NoKeyring,
}

/// Readies the folder the player picked at `picked`. A pick that stopped
/// halfway goes first, see `key::settle_pick`, so its own folder, once back,
/// starts anew with a key whose recovery key the player sees, and while its
/// key file stays there, that folder is refused. A folder with no key file,
/// no backups and no key the store gives for it gets a new key, kept beside
/// the key of the sync folder until the pick is done, with its recovery key
/// to show once and its key file for `choose` to write. A store that takes
/// no key gets no encrypted folder, and the folder stays as it was. A store
/// that does not answer counts as holding no key only while no note names
/// one, see `key::sealed_here`: then a folder that needs no key is picked,
/// and one that needs a key stays plain where the system has no store, as
/// without a keyring, and fails where the store is there but fails, as when
/// its prompt was dismissed, which the player tries again. Else it says so,
/// see `key::store_fails`.
fn prepare(db: &Database, picked: &Path) -> Result<Prepared> {
    let failed = match key::settle_pick(db, Reading::Player, key::Wait::Bounded) {
        Ok(()) => None,
        Err(error @ (VaultimeError::NoStore(_) | VaultimeError::Cloud(_))) => Some(error),
        Err(error) => return Err(error),
    };
    let noted = !key::noted(db)?.is_empty();
    if let Some(error @ VaultimeError::Cloud(_)) = &failed
        && noted
    {
        return Err(key::store_fails(error));
    }
    if failed.is_none() {
        key::refuse_left_pick_of(db, picked)?;
    }
    let root = root_in(picked);
    let holds_any = || {
        let found = key::key_files(&root);
        found.newer || !found.files.is_empty() || holds_backups(&root)
    };
    if holds_any() {
        return Ok(Prepared::Nothing);
    }
    match failed {
        Some(error @ VaultimeError::NoStore(_)) if !noted => {
            log::info!(
                "the system has no credential store, so the sync folder stays plain: {error}"
            );
            return Ok(Prepared::NoKeyring);
        }
        Some(error @ VaultimeError::NoStore(_)) => return Err(key::store_fails(&error)),
        Some(error) => return Err(error),
        None => {}
    }
    // The same folder, whose key file went, keeps the key the store gives.
    if matches!(key::held_at(db, picked, Reading::Player)?, Held::Keys(_)) {
        return Ok(Prepared::Nothing);
    }
    let publishing = super::publishing_within(picked)?;
    // Read again under the lock, as a copy that held it may have put a
    // backup there meanwhile.
    if holds_any() {
        return Ok(Prepared::Nothing);
    }
    let (made, recovery, file) = key::first_key()?;
    key::keep_picked(db, picked, vec![made])?;
    Ok(Prepared::Key(
        String::clone(&recovery.display_checked(key::RECOVERY_CHECK_LABEL)),
        file,
        publishing,
    ))
}

/// Encrypts the sync folder of plain backups on the player's click and
/// returns its recovery key to show once. Then `copy` puts this PC's
/// backup in sealed, whose problem the section says, see
/// `super::first_copy`, and its plain backups give way, see
/// `signpost::settle`. It reads the folder once and encrypts that one only.
pub fn encrypt(db: &Database, copy: impl FnOnce() -> Result<()>) -> Result<NewRecoveryKey> {
    super::one_step(db, || {
        let picked = super::picked(db)
            .ok_or_else(|| VaultimeError::Invalid("No sync folder is set.".into()))?;
        super::answers(&picked)?;
        let recovery = encrypt_at(db, &picked)?;
        super::first_copy(&picked, copy);
        Ok(recovery)
    })
}

/// `encrypt` of the sync folder as picked at `picked`.
fn encrypt_at(db: &Database, picked: &Path) -> Result<NewRecoveryKey> {
    let root = root_in(picked);
    // No copy runs from before the folder is read until the key and its key
    // file are in or back, as one meanwhile may take a key from the account,
    // or seal with a key that may go again and let go of the plain backups.
    let _publishing = super::publishing_within(picked)?;
    if !matches!(
        key::access_at(db, picked, &root, Reading::Player)?,
        Access::Plain
    ) {
        return Err(VaultimeError::Invalid(
            "The sync folder is encrypted already.".into(),
        ));
    }
    let (made, recovery, file) = key::first_key()?;
    // Marked and kept before its file is written, so a crash between leaves
    // a key whose file is gone, which Change the key mends, never a file
    // nobody holds. Its mark goes when the key or its file does not go in.
    let noted = key::noted(db)?;
    shows_recovery(db, &file)?;
    if let Err(error) = key::keep(db, vec![made]) {
        unmark(db, &file.key_check);
        return Err(error);
    }
    swapping(db);
    if let Err(error) = key::write_key_file(&root, &file) {
        match key::keep(db, Vec::new()) {
            // The note of the key goes back too, as the folder stays plain.
            Ok(()) => {
                key::note_back(db, &noted);
                unmark(db, &file.key_check);
            }
            Err(forgot) => {
                log::warn!("could not forget a key whose key file did not go in: {forgot}");
            }
        }
        return Err(error);
    }
    Ok(NewRecoveryKey {
        key: String::clone(&recovery.display_checked(key::RECOVERY_CHECK_LABEL)),
        check: file.key_check,
    })
}

/// Changes the key of the sync folder, see `key::change`, and returns the
/// new recovery key to show once. With `account` the account's server may
/// keep a copy of it for the account's devices. A PC that is behind changes
/// it only when that change names it, as it did not make it. A store that
/// takes no key leaves the folder as it was. Then `copy` puts this PC's
/// backup in with the new key, whose problem the section says, see
/// `super::first_copy`. It reads the folder once and changes the key of
/// that one only.
pub fn change_key(
    db: &Database,
    account: bool,
    copy: impl FnOnce() -> Result<()>,
) -> Result<NewRecoveryKey> {
    super::one_step(db, || {
        let picked = super::picked(db)
            .ok_or_else(|| VaultimeError::Invalid("No sync folder is set.".into()))?;
        super::answers(&picked)?;
        let recovery = change_at(db, &picked, account)?;
        super::first_copy(&picked, copy);
        Ok(recovery)
    })
}

/// `change_key` of the sync folder as picked at `picked`.
fn change_at(db: &Database, picked: &Path, account: bool) -> Result<NewRecoveryKey> {
    let root = root_in(picked);
    // No copy runs from before the keys are read until the new key and its
    // key file are in or back, as one meanwhile may take a newer key from
    // the account, which a change from the key before would drop, or seal
    // with a key that may go again and let go of what the key before
    // sealed.
    let _publishing = super::publishing_within(picked)?;
    let device = ledger::this_device()?;
    let ring = match key::access_at(db, picked, &root, Reading::Player)? {
        Access::Open(ring) => ring,
        Access::Behind(ring, change)
            if change.by.as_ref().is_some_and(|by| by.device == device) =>
        {
            ring
        }
        _ => {
            return Err(VaultimeError::Invalid(
                concat!(
                    "This ",
                    device!(),
                    " holds no newest key of the sync folder to change."
                )
                .into(),
            ));
        }
    };
    let before = ring.newest().clone();
    let by = key::ChangedBy {
        name: devices::get_device(db, &device)
            .ok()
            .and_then(|device| device.name),
        device,
    };
    let held = match key::held_at(db, picked, Reading::Player)? {
        Held::Keys(keys) => keys,
        _ => vec![before.clone()],
    };
    let (made, recovery, file) = key::next_key(&before, &by, account)?;
    // Marked and kept before the key file goes in, as when a folder is
    // encrypted, and the keys before come back and the new mark goes when
    // the key or its key file does not go in. The mark of the key before
    // stays until the change is done.
    let replaced = before.check_hex();
    shows_recovery(db, &file)?;
    // The keys held stay beside it, so one of the generation before from a
    // change on another PC at the same time stays as long as the other.
    let mut kept = vec![made, before.clone()];
    kept.extend(
        held.iter()
            .filter(|key| key.check() != before.check())
            .cloned(),
    );
    if let Err(error) = key::keep(db, kept) {
        unmark(db, &file.key_check);
        return Err(error);
    }
    swapping(db);
    if let Err(error) = key::write_key_file(&root, &file) {
        match key::keep(db, held) {
            Ok(()) => unmark(db, &file.key_check),
            Err(kept) => log::warn!("could not keep the key before again: {kept}"),
        }
        return Err(error);
    }
    unmark(db, &replaced);
    Ok(NewRecoveryKey {
        key: String::clone(&recovery.display_checked(key::RECOVERY_CHECK_LABEL)),
        check: file.key_check,
    })
}

#[cfg(test)]
thread_local! {
    /// Runs on this thread once a pick, a change of the key or an
    /// encryption kept the new key and before its key file goes in, for
    /// tests of what a copy or a settle does meanwhile.
    static SWAPPING: std::cell::RefCell<Option<key::Taking>> =
        const { std::cell::RefCell::new(None) };
}

/// Runs what a test asked for between the new key and its key file.
fn swapping(db: &Database) {
    #[cfg(test)]
    if let Some(meanwhile) = SWAPPING.with(std::cell::RefCell::take) {
        meanwhile(db);
    }
    #[cfg(not(test))]
    let _ = db;
}

/// Opens the sync folder, which another PC encrypted, with its recovery key
/// as the player typed it, and keeps the key it opens on this PC. The
/// recovery key of a cloud account, or one of an earlier key, says so. A
/// mark of that key's recovery key goes, as the player just typed it. Then
/// `copy` puts a backup of this PC there, whose problem the section says,
/// see `super::first_copy`, as when it waits for another copy, as the key
/// is kept either way. It reads the folder once and keeps the key for that
/// one only.
pub fn open_with_recovery(
    db: &Database,
    typed: &str,
    copy: impl FnOnce() -> Result<()>,
) -> Result<()> {
    super::one_step(db, || open_with_recovery_now(db, typed, copy))
}

/// `open_with_recovery` as the only step, see `super::one_step`.
fn open_with_recovery_now(
    db: &Database,
    typed: &str,
    copy: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let picked =
        super::picked(db).ok_or_else(|| VaultimeError::Invalid("No sync folder is set.".into()))?;
    super::answers(&picked)?;
    let root = root_in(&picked);
    let Some(recovery) = RecoveryKey::parse_checked(typed, key::RECOVERY_CHECK_LABEL) else {
        return Err(VaultimeError::Invalid(
            if RecoveryKey::parse(typed).is_some() {
                "That is the recovery key of your cloud account. Type the recovery key of the sync folder.".into()
            } else {
                "That is not a recovery key of a sync folder. Check it for a typo.".into()
            },
        ));
    };
    let opened = key::key_files(&root)
        .files
        .iter()
        .find_map(|file| key::open_with_recovery(file, &recovery))
        .ok_or_else(|| {
            VaultimeError::Invalid(
                "That recovery key does not open the sync folder. Each change of the key brings a new one.".into(),
            )
        })?;
    let check = opened.check_hex();
    key::take_at(db, opened, &picked, &root, Reading::Player)?;
    unmark(db, &check);
    super::first_copy(&picked, copy);
    Ok(())
}

/// Takes the key of the sync folder from the cloud account this PC is
/// signed in to, while it lacks that key. Whether it took one. Unless the
/// player `asked`, it calls the credential store only without asking and
/// fails as locked where only asking would read it. Once it took one,
/// `copy` puts a backup of this PC in, whose problem the section says, see
/// `super::first_copy`, as the key is kept either way. It fetches the
/// server's copies before it takes the lock of the steps, and inside it
/// only looks at the folder, checks its key files and takes the key. The
/// section sees it from its start, see `super::asking_account`.
pub fn open_with_account(
    db: &Database,
    asked: bool,
    copy: impl FnOnce() -> Result<()>,
) -> Result<bool> {
    super::asking_account(db, || account_way_in(db, asked, copy))
}

/// `open_with_account` as counted for the section.
fn account_way_in(db: &Database, asked: bool, copy: impl FnOnce() -> Result<()>) -> Result<bool> {
    let picked =
        super::picked(db).ok_or_else(|| VaultimeError::Invalid("No sync folder is set.".into()))?;
    // The server's copies come before the lock of the steps, so no step
    // waits for the server.
    super::answers(&picked)?;
    let root = root_in(&picked);
    let copies = if asked {
        super::account::copies(db, &root)
    } else {
        secure_storage::quietly(|| super::account::copies(db, &root))
    }?;
    if copies.is_empty() {
        return Ok(false);
    }
    super::one_step(db, || {
        // The folder as picked now, which only takes a key its key files name.
        let picked = super::picked(db)
            .ok_or_else(|| VaultimeError::Invalid("No sync folder is set.".into()))?;
        super::answers(&picked)?;
        let root = root_in(&picked);
        let opened = if asked {
            super::account::take_copy(db, &picked, &root, copies, Reading::Player)
        } else {
            secure_storage::quietly(|| {
                super::account::take_copy(db, &picked, &root, copies, Reading::Background)
            })
        }?;
        if opened {
            super::first_copy(&picked, copy);
        }
        Ok(opened)
    })
}

/// Leaves the sync folder and forgets its key on this PC, and that of a
/// pick that stopped halfway unless its folder is away, see
/// `key::settle_pick`. The mark of its recovery key goes once its key did.
/// A store that does not answer leaves the folder as it was, unless this PC
/// never kept a key for it, see `key::sealed_here`, which leaves no key to
/// forget.
pub fn leave(db: &Database) -> Result<()> {
    super::one_step(db, || leave_now(db))
}

/// `leave` as the only step, see `super::one_step`.
fn leave_now(db: &Database) -> Result<()> {
    let before = settings::get_setting(db, SYNC_FOLDER_SETTING)?.unwrap_or_default();
    // Under the lock of the keys, as a copy in the background reads the
    // folder with its note under it.
    let set =
        |folder: &str| key::holding_keys(|| settings::set_setting(db, SYNC_FOLDER_SETTING, folder));
    set("")?;
    let forgot = key::settle_pick(db, Reading::Player, key::Wait::Bounded)
        .and_then(|()| key::keep(db, Vec::new()));
    if let Err(error) = forgot {
        let left = Some(before.trim()).filter(|before| !before.is_empty());
        if key::sealed_here(db, left)? {
            set(&before)?;
            return Err(match error {
                VaultimeError::Cloud(_) | VaultimeError::NoStore(_) => key::store_fails(&error),
                _ => error,
            });
        }
        log::info!("this PC kept no key for the sync folder, so none was forgotten: {error}");
    }
    // Every mark goes with every key, under the lock of the mark, see
    // `mark_keys`.
    key::holding_keys(|| settings::set_setting(db, SYNC_RECOVERY_UNCONFIRMED_SETTING, ""))
}

/// Lets go of the key of an earlier pick that stopped halfway and stays, as
/// the player asked, see `key::let_go_of_pick`.
pub fn let_go_of_pick(db: &Database) -> Result<()> {
    super::one_step(db, || key::let_go_of_pick(db))
}

/// Settles a pick that stopped halfway, see `key::settle_pick`, as the app
/// starts, calling the credential store only without asking.
pub fn settle_left_pick(db: &Database) -> Result<()> {
    secure_storage::quietly(|| key::settle_pick(db, Reading::Background, key::Wait::Bounded))
}

/// The checks of the keys whose recovery key the player has not said they
/// keep, as stored, empty without one.
fn mark(db: &Database) -> Result<String> {
    Ok(settings::get_setting(db, SYNC_RECOVERY_UNCONFIRMED_SETTING)?.unwrap_or_default())
}

/// Marks the recovery key of the key file `file` as shown but not yet
/// kept, before its key is kept, so the section offers a new key until the
/// player says they keep it. The marks there stay beside it, so a crash
/// while the key goes in, which may have the keyring ask, keeps the mark of
/// the key that is then still the newest.
fn shows_recovery(db: &Database, file: &key::KeyFile) -> Result<()> {
    mark_keys(db, Some(&file.key_check), &[])
}

/// Takes out the mark of the recovery key of the key whose check is
/// `check`, which the step that calls it owns, see `mark_keys`.
fn unmark(db: &Database, check: &str) {
    if let Err(error) = mark_keys(db, None, &[check]) {
        log::warn!("could not take out the mark of a recovery key: {error}");
    }
}

/// Changes the mark of the recovery keys the player has not said they
/// keep: adds `add`, the check of a key whose recovery key a step shows,
/// and takes out `remove`, checks of keys the step owns, see `marked`.
/// Under the lock of the keys, under which every change of the mark runs,
/// as the player keeps a recovery key also while a step runs, see
/// `confirm_recovery_key`. A step takes out the check of the key it made
/// where it fails, a change of the key that of the key before once it is
/// done, a way in by the recovery key that of the key it opened, and Stop
/// every check with every key. A check of a key that went may stay, as the
/// section asks only about the newest key's.
fn mark_keys(db: &Database, add: Option<&str>, remove: &[&str]) -> Result<()> {
    key::holding_keys(|| {
        let mark = marked(&mark(db)?, add, remove);
        settings::set_setting(db, SYNC_RECOVERY_UNCONFIRMED_SETTING, &mark)
    })
}

/// The mark `current` with the check `add` first and without the checks
/// `remove`.
fn marked(current: &str, add: Option<&str>, remove: &[&str]) -> String {
    let kept = current
        .split_whitespace()
        .filter(|check| !remove.contains(check) && Some(*check) != add);
    add.into_iter().chain(kept).collect::<Vec<_>>().join(" ")
}

/// The checks of the keys whose recovery key showed and the player has not
/// said they keep, see `mark_keys`.
pub(super) fn unconfirmed(db: &Database) -> Vec<String> {
    settings::get_setting(db, SYNC_RECOVERY_UNCONFIRMED_SETTING)
        .ok()
        .flatten()
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

/// Notes that the player keeps the recovery key the section showed, of the
/// key whose check is `check`, see `NewRecoveryKey`, so the mark of a key
/// shown since stays. It is no step, see `super::one_step`, as it only
/// takes that check out of the mark, under the lock of the keys, see
/// `mark_keys`, so a tick while a step runs is never refused.
pub fn confirm_recovery_key(db: &Database, check: &str) -> Result<()> {
    mark_keys(db, None, &[check])
}

/// Whether the folder at `root` holds backups of any PC, plain or sealed.
fn holds_backups(root: &Path) -> bool {
    fs::read_dir(root)
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .any(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            is_plain_name(&name)
                && (!backups_in(&entry.path()).is_empty()
                    || (sealed::is_tag(&name) && sealed::holds_files(&entry.path())))
        })
}

/// Writes the folder's `recovery_key` to `path`, a text file, as a short
/// note that names the folder, for the player to keep. Returns where it
/// went, with the extension a save dialog on Linux leaves off.
pub fn save_recovery_key(db: &Database, path: &Path, recovery_key: &str) -> Result<PathBuf> {
    let path = match path.extension().and_then(|extension| extension.to_str()) {
        None => path.with_extension("txt"),
        Some(extension) if extension.eq_ignore_ascii_case("txt") => path.to_path_buf(),
        Some(_) => {
            return Err(VaultimeError::Invalid(
                "the recovery key can only be saved as a .txt file".into(),
            ));
        }
    };
    let key = RecoveryKey::parse_checked(recovery_key, key::RECOVERY_CHECK_LABEL)
        .ok_or_else(|| VaultimeError::Invalid("this is not a recovery key".into()))?;
    let folder = root(db).map_or_default(|root| format!("Sync folder: {}\n", root.display()));
    let shown = key.display_checked(key::RECOVERY_CHECK_LABEL);
    let parts = [
        "Vaultime sync folder recovery key\n\n",
        &folder,
        "Recovery key: ",
        &shown,
        "\n\nIt opens the backups in the sync folder on a new PC when no PC that uses the folder is at hand.\n\
         Keep it where only you can reach it.\n",
    ];
    // Made in one buffer, so no copy of the key is left behind unwiped.
    let mut note = zeroize::Zeroizing::new(String::with_capacity(
        parts.iter().map(|part| part.len()).sum(),
    ));
    for part in parts {
        note.push_str(part);
    }
    crate::cloud::account::write_private(&path, note.as_bytes()).map_err(|error| {
        VaultimeError::Invalid(format!("could not save the recovery key: {error}"))
    })?;
    Ok(path)
}

#[cfg(test)]
pub(super) mod tests {
    use std::fs::File;
    use std::time::{Duration, SystemTime};

    use super::super::seal;
    use super::super::tests::{back_up, played, sync_folder};
    use super::*;
    use crate::backup::testing::Pc;
    use crate::constants::{SYNC_FOLDER_SETTING, SYNC_KEYS_DIR, SYNC_UNUSED_KEY_FILE};
    use crate::db::repo::settings;
    use crate::secure_storage;

    fn pick(pc: &Pc, picked: &Path) -> Option<String> {
        fs::create_dir_all(picked).unwrap();
        choose(&pc.db, picked, || Ok(()))
            .unwrap()
            .recovery_key
            .map(|shown| shown.key)
    }

    /// `choose` with a copy that puts a backup of `pc` in, as the command's
    /// does.
    fn choose_copying(pc: &Pc, picked: &Path) -> Result<ChosenFolder> {
        fs::create_dir_all(picked).unwrap();
        choose(&pc.db, picked, || {
            super::super::publish(&pc.db, &back_up(pc))
        })
    }

    /// The check of the newest key `pc` holds for its sync folder.
    fn held_check(pc: &Pc) -> Option<String> {
        match key::held(&pc.db, Reading::Player).unwrap() {
            Held::Keys(keys) => Some(keys[0].check_hex()),
            _ => None,
        }
    }

    /// The sealed folders of PCs in the sync folder at `root`.
    fn pc_tags(root: &Path) -> Vec<String> {
        fs::read_dir(root)
            .into_iter()
            .flatten()
            .filter_map(std::result::Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| sealed::is_tag(name))
            .collect()
    }

    fn encryption(pc: &Pc) -> Encryption {
        key_state(&pc.db).unwrap().unwrap().encryption
    }

    fn state(pc: &Pc) -> FolderKeyState {
        pc.act();
        key_state(&pc.db).unwrap().unwrap()
    }

    fn copy(pc: &Pc) -> Result<()> {
        super::super::publish(&pc.db, &back_up(pc))
    }

    /// A sync folder the laptop encrypted and the desktop opened with its
    /// recovery key, with a backup of each, and that recovery key.
    pub(in crate::backup::folder) fn shared(laptop: &Pc, desktop: &Pc) -> (PathBuf, String) {
        let picked = laptop.context.app_dir.join("Dropbox");
        let recovery = pick(laptop, &picked).unwrap();
        played(laptop);
        copy(laptop).unwrap();
        desktop.act();
        pick(desktop, &picked);
        open_with_recovery(&desktop.db, &recovery, || Ok(())).unwrap();
        played(desktop);
        copy(desktop).unwrap();
        (picked, recovery)
    }

    /// The PC folders of the sync folder at `root`.
    fn pc_folders(root: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| sealed::is_tag(name))
            .collect();
        names.sort();
        names
    }

    /// A key file of `generation` that no PC with the key wrote.
    fn forge(root: &Path, generation: u32) -> String {
        let file = key::key_files(root).files.remove(0);
        let mut json = serde_json::to_value(&file).unwrap();
        let check = crate::hex::encode(&[u8::try_from(generation).unwrap(); 16]);
        json["generation"] = generation.into();
        json["key_check"] = check.clone().into();
        json["previous"] = serde_json::json!({"key": "01", "by": "01", "check": "00".repeat(32)});
        let name = format!("{generation:06}-{check}.json");
        fs::write(
            root.join(SYNC_KEYS_DIR).join(&name),
            serde_json::to_vec(&json).unwrap(),
        )
        .unwrap();
        name
    }

    #[test]
    fn behind_a_change_copies_nothing() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let (picked, _) = shared(&laptop, &desktop);
        let root = root_in(&picked);
        let before = pc_folders(&root);
        laptop.act();
        let recovery = change_key(&laptop.db, true, || Ok(())).unwrap();
        copy(&laptop).unwrap();
        let after = pc_folders(&root);
        assert_eq!(after.len(), 2);
        let kept = before.iter().filter(|name| after.contains(name)).count();
        assert_eq!(kept, 1, "the laptop moved, the desktop not yet");
        assert_eq!(state(&laptop).encryption, Encryption::Open);
        let pcs = super::super::list_pcs(&laptop.db).unwrap();
        assert_eq!(pcs.len(), 2, "the desktop's backup still opens");

        let behind = state(&desktop);
        assert_eq!(behind.encryption, Encryption::Behind);
        assert_eq!(behind.changed_by.as_deref(), Some("laptop"));
        assert!(!behind.changed_here && behind.unchecked.is_empty());
        played(&desktop);
        let refused = copy(&desktop).unwrap_err();
        assert!(
            refused.to_string().contains("changed on another"),
            "{refused}"
        );
        assert_eq!(pc_folders(&root), after, "nothing of the desktop went in");
        let pcs = super::super::list_pcs(&desktop.db).unwrap();
        let read: Vec<&str> = pcs.iter().map(|pc| pc.device_id.as_str()).collect();
        assert_eq!(read, ["desktop"], "its key opens only what it wrote");
        assert!(change_key(&desktop.db, true, || Ok(())).is_err());

        open_with_recovery(&desktop.db, &recovery.key, || Ok(())).unwrap();
        assert_eq!(state(&desktop).encryption, Encryption::Open);
        copy(&desktop).unwrap();
        let moved = pc_folders(&root);
        assert!(
            moved.iter().all(|name| !before.contains(name)),
            "both moved"
        );
        laptop.act();
        assert_eq!(super::super::list_pcs(&laptop.db).unwrap().len(), 2);
    }

    #[test]
    fn two_encrypt_at_once() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let picked = laptop.context.app_dir.join("Dropbox");
        let laptops = pick(&laptop, &picked).unwrap();
        let root = root_in(&picked);
        // The desktop picks the folder before the laptop's key file synced.
        let keys = root.join(SYNC_KEYS_DIR);
        let aside = laptop.context.app_dir.join("keys-aside");
        fs::rename(&keys, &aside).unwrap();
        desktop.act();
        assert!(pick(&desktop, &picked).is_some());
        for entry in fs::read_dir(&aside).unwrap() {
            let entry = entry.unwrap();
            fs::rename(entry.path(), keys.join(entry.file_name())).unwrap();
        }
        for pc in [&laptop, &desktop] {
            assert_eq!(state(pc).encryption, Encryption::Open);
            played(pc);
            copy(pc).unwrap();
        }
        assert_eq!(
            state(&laptop).unread,
            1,
            "the desktop's backups use another key"
        );

        // The desktop takes the laptop's key, so both share one folder.
        desktop.act();
        open_with_recovery(&desktop.db, &laptops, || Ok(())).unwrap();
        copy(&desktop).unwrap();
        assert_eq!((state(&laptop).unread, state(&desktop).unread), (0, 0));
        assert_eq!(pc_folders(&root).len(), 2);
        laptop.act();
        assert_eq!(super::super::list_pcs(&laptop.db).unwrap().len(), 2);
    }

    #[test]
    fn failed_change_keeps_old_key() {
        // No key file can be written for the new key.
        let laptop = Pc::new("laptop");
        let picked = laptop.context.app_dir.join("Dropbox");
        pick(&laptop, &picked).unwrap();
        // A file where the folder of key files goes takes no key file.
        let keys = root_in(&picked).join(SYNC_KEYS_DIR);
        let aside = laptop.context.app_dir.join("keys-aside");
        fs::rename(&keys, &aside).unwrap();
        fs::write(&keys, b"not a folder").unwrap();
        assert!(change_key(&laptop.db, true, || Ok(())).is_err());
        let Held::Keys(held) = key::held(&laptop.db, Reading::Player).unwrap() else {
            panic!("no key");
        };
        assert_eq!(held[0].generation(), 1);
        fs::remove_file(&keys).unwrap();
        fs::rename(&aside, &keys).unwrap();
        assert_eq!(encryption(&laptop), Encryption::Open);
        assert_eq!(state(&laptop).recovery_key, RecoveryKeyState::Unconfirmed);
    }

    /// Runs `change` while a copy of `backup` as `pc` starts between the new
    /// key going in and its key file, and gives what it gave once that copy
    /// ended too.
    fn copy_amid_swap<T>(pc: &Pc, backup: &Path, change: impl FnOnce() -> T) -> T {
        let secrets = secure_storage::shared();
        std::thread::scope(|scope| {
            let (start, started) = std::sync::mpsc::channel::<()>();
            let (told, heard) = std::sync::mpsc::channel::<Duration>();
            let waits = told.clone();
            let copy = scope.spawn(move || {
                pc.act();
                secure_storage::share(secrets);
                super::super::WAITS_FOR_PUBLISHING.with(|hook| *hook.borrow_mut() = Some(waits));
                let _ = started.recv();
                let copied = super::super::publish(&pc.db, backup);
                let _ = told.send(Duration::ZERO);
                copied
            });
            SWAPPING.with(|hook| {
                *hook.borrow_mut() = Some(Box::new(move |_: &Database| {
                    start.send(()).unwrap();
                    // The copy ends, or waits for the change.
                    let _ = heard.recv();
                }));
            });
            let changed = change();
            let _ = copy.join().unwrap();
            changed
        })
    }

    #[test]
    fn change_says_copy_problem() {
        let laptop = Pc::new("laptop");
        pick(&laptop, &laptop.context.app_dir.join("Dropbox")).unwrap();
        change_key(&laptop.db, true, || {
            Err(VaultimeError::Backup(
                "the folder of automatic backups is refused".into(),
            ))
        })
        .unwrap();
        let problem = super::super::publish_problem(&laptop.db).unwrap_or_default();
        assert!(problem.contains("is refused"), "{problem}");
    }

    #[test]
    fn copy_waits_for_key_change() {
        let laptop = Pc::new("laptop");
        let picked = laptop.context.app_dir.join("Dropbox");
        pick(&laptop, &picked).unwrap();
        played(&laptop);
        super::super::publish(&laptop.db, &back_up(&laptop)).unwrap();
        let root = root_in(&picked);
        let before = pc_tags(&root);
        // A file where the folder of key files goes takes no key file.
        let keys = root.join(SYNC_KEYS_DIR);
        fs::rename(&keys, laptop.context.app_dir.join("keys-aside")).unwrap();
        fs::write(&keys, b"not a folder").unwrap();
        played(&laptop);
        let backup = back_up(&laptop);
        let changed = copy_amid_swap(&laptop, &backup, || change_key(&laptop.db, true, || Ok(())));
        assert!(changed.is_err());
        // The copy sealed with the key this PC still holds.
        assert_eq!(pc_tags(&root), before);
    }

    #[test]
    fn change_reads_keys_after_copy() {
        let laptop = Pc::new("laptop");
        let picked = laptop.context.app_dir.join("Dropbox");
        pick(&laptop, &picked).unwrap();
        let Held::Keys(keys) = key::held(&laptop.db, Reading::Player).unwrap() else {
            panic!("no key")
        };
        let current = keys[0].clone();
        let secrets = secure_storage::shared();
        let (waits, waiting) = std::sync::mpsc::channel();
        super::super::WAITS_FOR_PUBLISHING.with(|hook| *hook.borrow_mut() = Some(waits));
        std::thread::scope(|scope| {
            let (locked, holds) = std::sync::mpsc::channel();
            let (laptop, picked) = (&laptop, &picked);
            scope.spawn(move || {
                laptop.act();
                secure_storage::share(secrets);
                let copy = super::super::publishing_lock(picked).lock();
                locked.send(()).unwrap();
                // A copy takes a newer key from the account while the change
                // waits for it, or would have.
                let _ = waiting.recv_timeout(STUCK_TIMEOUT);
                let by = key::ChangedBy {
                    device: "desktop".into(),
                    name: None,
                };
                let (newer, _, _) = key::next_key(&current, &by, false).unwrap();
                key::keep(&laptop.db, vec![newer, current]).unwrap();
                drop(copy);
            });
            holds.recv().unwrap();
            change_key(&laptop.db, false, || Ok(())).unwrap();
        });
        super::super::WAITS_FOR_PUBLISHING.with(|hook| hook.borrow_mut().take());
        let Held::Keys(keys) = key::held(&laptop.db, Reading::Player).unwrap() else {
            panic!("no key")
        };
        let generations: Vec<u32> = keys.iter().map(key::FolderKey::generation).collect();
        assert_eq!(generations, [3, 2], "the change came from the newer key");
    }

    #[test]
    fn failed_keep_puts_mark_back() {
        let laptop = Pc::new("laptop");
        pick(&laptop, &laptop.context.app_dir.join("Dropbox")).unwrap();
        let before = mark(&laptop.db).unwrap();
        secure_storage::fail_next(1, false);
        assert!(change_key(&laptop.db, true, || Ok(())).is_err());
        assert_eq!(mark(&laptop.db).unwrap(), before);
    }

    #[test]
    fn crash_mid_change_keeps_mark() {
        let laptop = Pc::new("laptop");
        pick(&laptop, &laptop.context.app_dir.join("Dropbox")).unwrap();
        // Change the key went down once marked, before its key went in.
        let Held::Keys(held) = key::held(&laptop.db, Reading::Player).unwrap() else {
            panic!("no key");
        };
        let by = key::ChangedBy {
            device: ledger::this_device().unwrap(),
            name: None,
        };
        let (_, _, file) = key::next_key(&held[0], &by, true).unwrap();
        shows_recovery(&laptop.db, &file).unwrap();
        key::forget_held(&laptop.db);
        assert_eq!(state(&laptop).recovery_key, RecoveryKeyState::Unconfirmed);
    }

    /// Makes the database of `pc` refuse the mark of a recovery key.
    fn refuse_mark(pc: &Pc) {
        let refuse = |when: &str| {
            format!(
                "CREATE TRIGGER refuse_{when} BEFORE {when} ON settings
                 WHEN NEW.key = '{SYNC_RECOVERY_UNCONFIRMED_SETTING}'
                 BEGIN SELECT RAISE(ABORT, 'no mark'); END;"
            )
        };
        pc.db
            .with_conn(|conn| Ok(conn.execute_batch(&(refuse("INSERT") + &refuse("UPDATE")))?))
            .unwrap();
    }

    #[test]
    fn refused_mark_keeps_old_key() {
        let laptop = Pc::new("laptop");
        pick(&laptop, &laptop.context.app_dir.join("Dropbox")).unwrap();
        let first = held_check(&laptop);
        refuse_mark(&laptop);
        assert!(change_key(&laptop.db, true, || Ok(())).is_err());
        assert_eq!(held_check(&laptop), first);
        assert!(!state(&laptop).key_file_gone);
    }

    #[test]
    fn missing_key_file_stops() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let (picked, _) = shared(&laptop, &desktop);
        let root = root_in(&picked);
        laptop.act();
        change_key(&laptop.db, true, || Ok(())).unwrap();
        copy(&laptop).unwrap();
        // Someone takes the new key file away, so the desktop would keep
        // sealing with the old key.
        let Held::Keys(keys) = key::held(&laptop.db, Reading::Player).unwrap() else {
            panic!("no key");
        };
        fs::remove_file(root.join(SYNC_KEYS_DIR).join(keys[0].file_name())).unwrap();
        let behind = state(&desktop);
        assert_eq!(behind.encryption, Encryption::Behind);
        assert!(behind.key_file_missing && behind.changed_by.is_none());
        played(&desktop);
        assert!(copy(&desktop).is_err());
    }

    #[test]
    fn forged_key_file_ignored() {
        let laptop = Pc::new("laptop");
        let picked = laptop.context.app_dir.join("Dropbox");
        pick(&laptop, &picked).unwrap();
        let root = root_in(&picked);
        let stranger = forge(&root, 2);
        assert_eq!(state(&laptop).encryption, Encryption::Open);
        assert_eq!(state(&laptop).forged, std::slice::from_ref(&stranger));
        played(&laptop);
        copy(&laptop).unwrap();

        // A real change of the same generation stays apart from it.
        let Held::Keys(first) = key::held(&laptop.db, Reading::Player).unwrap() else {
            panic!("no key");
        };
        change_key(&laptop.db, true, || Ok(())).unwrap();
        // A PC that held only the first key writes a change, and one more
        // from there, which the laptop can neither take as a change of its
        // key nor call forged, as it lacks the key between.
        let by = key::ChangedBy {
            device: "laptop".into(),
            name: None,
        };
        let (removed, _) = key::change(&root, &first[0], &by, true).unwrap();
        key::change(&root, &removed, &by, true).unwrap();
        assert_eq!(state(&laptop).forged, std::slice::from_ref(&stranger));
        assert_eq!(state(&laptop).encryption, Encryption::Open);
        copy(&laptop).unwrap();

        // One two generations ahead cannot be checked, so copies stop.
        let ahead = forge(&root, 9);
        let stopped = state(&laptop);
        assert_eq!(stopped.encryption, Encryption::Behind);
        assert_eq!(
            (stopped.changed_by, stopped.unchecked),
            (None, vec![ahead.clone()])
        );
        assert!(copy(&laptop).is_err());
        fs::remove_file(root.join(SYNC_KEYS_DIR).join(ahead)).unwrap();
        assert_eq!(state(&laptop).encryption, Encryption::Open);
    }

    #[test]
    fn old_key_opens_nothing_new() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let (picked, old_recovery) = shared(&laptop, &desktop);
        let root = root_in(&picked);
        laptop.act();
        change_key(&laptop.db, true, || Ok(())).unwrap();
        played(&laptop);
        copy(&laptop).unwrap();
        let Access::Open(ring) = key::access(&laptop.db, &root, Reading::Background).unwrap()
        else {
            panic!("the laptop lost its key");
        };
        let own = root.join(ring.newest().tag("laptop"));

        // The desktop, which the player no longer uses, keeps the old key.
        desktop.act();
        let Access::Behind(old, _) = key::access(&desktop.db, &root, Reading::Background).unwrap()
        else {
            panic!("the desktop is not behind");
        };
        let mut sealed_files = 0;
        for entry in fs::read_dir(&own).unwrap() {
            let (_, check) = seal::key_named(File::open(entry.unwrap().path()).unwrap()).unwrap();
            assert!(!old.holds(&check));
            sealed_files += 1;
        }
        assert!(sealed_files >= 2, "a head and a body at least");

        // The old recovery key opens only the old key, on a new PC too.
        let couch = Pc::new("couch");
        couch.act();
        pick(&couch, &picked);
        open_with_recovery(&couch.db, &old_recovery, || Ok(())).unwrap();
        assert_eq!(encryption(&couch), Encryption::Behind);
        let pcs = super::super::list_pcs(&couch.db).unwrap();
        let read: Vec<&str> = pcs.iter().map(|pc| pc.device_id.as_str()).collect();
        assert_eq!(read, ["desktop"]);
    }

    #[test]
    fn third_change_counts() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let (picked, _) = shared(&laptop, &desktop);
        let keys = root_in(&picked).join(SYNC_KEYS_DIR);
        // Both change the key at once, and the desktop once more.
        laptop.act();
        change_key(&laptop.db, true, || Ok(())).unwrap();
        let Held::Keys(held) = key::held(&laptop.db, Reading::Player).unwrap() else {
            panic!("no key");
        };
        let laptops = held[0].file_name();
        let aside = laptop.context.app_dir.join("aside.json");
        fs::rename(keys.join(&laptops), &aside).unwrap();
        desktop.act();
        change_key(&desktop.db, true, || Ok(())).unwrap();
        change_key(&desktop.db, true, || Ok(())).unwrap();
        fs::rename(&aside, keys.join(&laptops)).unwrap();
        played(&desktop);
        copy(&desktop).unwrap();

        let seen = state(&laptop);
        assert_eq!(seen.encryption, Encryption::Open);
        assert!(seen.forged.is_empty(), "{:?}", seen.forged);
        assert_eq!(seen.unread, 1, "the desktop's backups use a key it lacks");
    }

    #[test]
    fn two_changes_at_once() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let couch = Pc::new("couch");
        let (picked, recovery) = shared(&laptop, &desktop);
        let root = root_in(&picked);
        let keys = root.join(SYNC_KEYS_DIR);
        couch.act();
        pick(&couch, &picked);
        open_with_recovery(&couch.db, &recovery, || Ok(())).unwrap();

        // Each changes the key before the other's key file synced.
        laptop.act();
        change_key(&laptop.db, true, || Ok(())).unwrap();
        let Held::Keys(held) = key::held(&laptop.db, Reading::Player).unwrap() else {
            panic!("no key");
        };
        let laptops = held[0].file_name();
        let aside = laptop.context.app_dir.join("aside.json");
        fs::rename(keys.join(&laptops), &aside).unwrap();
        desktop.act();
        let desktops = change_key(&desktop.db, true, || Ok(())).unwrap();
        fs::rename(&aside, keys.join(&laptops)).unwrap();
        for pc in [&laptop, &desktop] {
            assert_eq!(state(pc).encryption, Encryption::Open);
            played(pc);
            copy(pc).unwrap();
        }
        for pc in [&laptop, &desktop] {
            assert_eq!(
                state(pc).unread,
                1,
                "the other's backups use a key it lacks"
            );
        }
        assert_eq!(state(&couch).encryption, Encryption::Behind);

        // The laptop takes the desktop's key, so both seal with that one.
        laptop.act();
        open_with_recovery(&laptop.db, &desktops.key, || Ok(())).unwrap();
        copy(&laptop).unwrap();
        assert_eq!(state(&laptop).unread, 0);
        assert_eq!(state(&desktop).unread, 0);
        assert_eq!(super::super::list_pcs(&desktop.db).unwrap().len(), 2);

        // The laptop's key file, which no backup uses now, goes once it is
        // old enough for every backup with its key to have synced.
        copy(&desktop).unwrap();
        assert!(keys.join(&laptops).is_file());
        File::options()
            .write(true)
            .open(keys.join(&laptops))
            .unwrap()
            .set_modified(SystemTime::now() - SYNC_UNUSED_KEY_FILE)
            .unwrap();
        copy(&desktop).unwrap();
        assert!(!keys.join(&laptops).exists());
        assert_eq!(state(&laptop).encryption, Encryption::Open);

        couch.act();
        open_with_recovery(&couch.db, &desktops.key, || Ok(())).unwrap();
        assert_eq!(encryption(&couch), Encryption::Open);
    }

    #[test]
    fn empty_folder_encrypted_on_pick() {
        let laptop = Pc::new("laptop");
        let picked = laptop.context.app_dir.join("Dropbox");
        let recovery = pick(&laptop, &picked).unwrap();
        let typed = RecoveryKey::parse_checked(&recovery, key::RECOVERY_CHECK_LABEL);
        assert!(typed.is_some(), "{recovery}");
        assert_eq!(encryption(&laptop), Encryption::Open);
        assert!(!key_state(&laptop.db).unwrap().unwrap().key_file_gone);
        played(&laptop);
        super::super::publish(&laptop.db, &back_up(&laptop)).unwrap();
        assert!(!root_in(&picked).join("laptop").exists());

        // Picked again, it keeps its key and makes no other.
        assert_eq!(pick(&laptop, &picked), None);
        assert_eq!(encryption(&laptop), Encryption::Open);
        assert_eq!(key::key_files(&root_in(&picked)).files.len(), 1);

        // Stop forgets the key, so picking it again needs a way in.
        leave(&laptop.db).unwrap();
        assert_eq!(pick(&laptop, &picked), None);
        assert_eq!(encryption(&laptop), Encryption::Locked);
        let refused = super::super::publish(&laptop.db, &back_up(&laptop)).unwrap_err();
        assert!(refused.to_string().contains("no key for it"), "{refused}");
    }

    #[test]
    fn plain_folder_stays_plain() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let plain = desktop.context.app_dir.join("Nas");
        // The desktop picked it before Vaultime encrypted new folders.
        fs::create_dir_all(&plain).unwrap();
        settings::set_setting(&desktop.db, SYNC_FOLDER_SETTING, &plain.to_string_lossy()).unwrap();
        played(&desktop);
        super::super::publish(&desktop.db, &back_up(&desktop)).unwrap();
        assert!(root_in(&plain).join("desktop").is_dir());

        laptop.act();
        pick(&laptop, &laptop.context.app_dir.join("Dropbox")).unwrap();
        played(&laptop);
        let chosen = choose_copying(&laptop, &plain).unwrap();
        assert_eq!(chosen.recovery_key, None);
        assert!(matches!(
            key::held(&laptop.db, Reading::Player).unwrap(),
            Held::Missing
        ));
        assert_eq!(encryption(&laptop), Encryption::Plain);
        // Its backup went in plain, never sealed with the other folder's key.
        let root = root_in(&plain);
        assert!(root.join("laptop").is_dir());
        assert!(pc_tags(&root).is_empty());
        assert!(key::key_files(&root).files.is_empty());
    }

    #[test]
    fn new_pick_uses_own_key() {
        let laptop = Pc::new("laptop");
        pick(&laptop, &laptop.context.app_dir.join("Dropbox")).unwrap();
        let first = held_check(&laptop);
        played(&laptop);
        let picked = laptop.context.app_dir.join("Empty");
        assert!(
            choose_copying(&laptop, &picked)
                .unwrap()
                .recovery_key
                .is_some()
        );
        assert_eq!(encryption(&laptop), Encryption::Open);
        let root = root_in(&picked);
        let files = key::key_files(&root).files;
        assert_eq!(files.len(), 1);
        assert_ne!(Some(files[0].key_check.clone()), first);
        assert_eq!(held_check(&laptop), Some(files[0].key_check.clone()));
        assert_eq!(pc_tags(&root).len(), 1);
    }

    #[test]
    fn newer_pick_copies_nothing() {
        let laptop = Pc::new("laptop");
        pick(&laptop, &laptop.context.app_dir.join("Dropbox")).unwrap();
        played(&laptop);
        // A newer Vaultime encrypted this one with a folder of its own.
        let picked = laptop.context.app_dir.join("Newer");
        let keys = root_in(&picked).join(SYNC_KEYS_DIR);
        fs::create_dir_all(&keys).unwrap();
        let (_, _, file) = key::first_key().unwrap();
        let mut newer = serde_json::to_value(&file).unwrap();
        newer["vaultime_sync_folder"] = 2.into();
        fs::write(keys.join(file.name()), newer.to_string()).unwrap();
        choose_copying(&laptop, &picked).unwrap();
        assert_eq!(encryption(&laptop), Encryption::Newer);
        assert!(pc_tags(&root_in(&picked)).is_empty());
        assert!(!root_in(&picked).join("laptop").exists());
    }

    #[test]
    fn away_pick_stays() {
        let laptop = Pc::new("laptop");
        pick(&laptop, &laptop.context.app_dir.join("Dropbox")).unwrap();
        let first = held_check(&laptop);
        // The drive of the new folder drops while its first backup goes in.
        let drive = laptop.context.app_dir.join("Drive");
        let away = laptop.context.app_dir.join("Drive away");
        fs::create_dir_all(&drive).unwrap();
        let dropped = choose(&laptop.db, &drive, || {
            fs::rename(&drive, &away).unwrap();
            Err(VaultimeError::Backup("the drive is gone".into()))
        });
        assert!(dropped.is_err());
        assert_eq!(encryption(&laptop), Encryption::Open);
        assert_eq!(held_check(&laptop), first);
        let keys = root_in(&away).join(SYNC_KEYS_DIR);
        assert_eq!(fs::read_dir(&keys).unwrap().count(), 1);

        // The app starts while the drive is away, and again once it is back.
        key::forget_held(&laptop.db);
        settle_left_pick(&laptop.db).unwrap();
        fs::rename(&away, &drive).unwrap();
        key::forget_held(&laptop.db);
        settle_left_pick(&laptop.db).unwrap();
        let keys = root_in(&drive).join(SYNC_KEYS_DIR);
        assert_eq!(
            fs::read_dir(&keys).unwrap().count(),
            0,
            "no key file without its key"
        );
        assert_eq!(held_check(&laptop), first);
    }

    #[test]
    fn unconfirmed_until_kept() {
        let laptop = Pc::new("laptop");
        let recovery = |pc: &Pc| key_state(&pc.db).unwrap().unwrap().recovery_key;
        let dropbox = laptop.context.app_dir.join("Dropbox");
        fs::create_dir_all(&dropbox).unwrap();
        let chosen = choose(&laptop.db, &dropbox, || Ok(())).unwrap();
        // A crash or a quit before the tick leaves the mark.
        key::forget_held(&laptop.db);
        assert_eq!(recovery(&laptop), RecoveryKeyState::Unconfirmed);
        confirm_recovery_key(&laptop.db, &chosen.recovery_key.unwrap().check).unwrap();
        assert_eq!(recovery(&laptop), RecoveryKeyState::Kept);
        change_key(&laptop.db, true, || Ok(())).unwrap();
        assert_eq!(recovery(&laptop), RecoveryKeyState::Unconfirmed);
    }

    #[test]
    fn encrypt_marks_unconfirmed() {
        let laptop = Pc::new("laptop");
        sync_folder(&laptop, &laptop.context.app_dir.join("Dropbox"));
        encrypt(&laptop.db, || Ok(())).unwrap();
        assert_eq!(state(&laptop).recovery_key, RecoveryKeyState::Unconfirmed);
    }

    #[test]
    fn encrypt_says_copy_problem() {
        let laptop = Pc::new("laptop");
        sync_folder(&laptop, &laptop.context.app_dir.join("Dropbox"));
        encrypt(&laptop.db, || {
            Err(VaultimeError::Backup(
                "the folder of automatic backups is refused".into(),
            ))
        })
        .unwrap();
        let problem = super::super::publish_problem(&laptop.db).unwrap_or_default();
        assert!(problem.contains("is refused"), "{problem}");
    }

    #[test]
    fn copy_waits_for_encrypt() {
        let laptop = Pc::new("laptop");
        let root = sync_folder(&laptop, &laptop.context.app_dir.join("Dropbox"));
        played(&laptop);
        super::super::publish(&laptop.db, &back_up(&laptop)).unwrap();
        // A file where the folder of key files goes takes no key file.
        fs::write(root.join(SYNC_KEYS_DIR), b"not a folder").unwrap();
        played(&laptop);
        let backup = back_up(&laptop);
        let encrypted = copy_amid_swap(&laptop, &backup, || encrypt(&laptop.db, || Ok(())));
        assert!(encrypted.is_err());
        // The plain backups stay, and nothing went in sealed.
        assert!(pc_tags(&root).is_empty());
        assert_eq!(backups_in(&root.join("laptop")).len(), 2);
    }

    #[test]
    fn encrypt_over_damaged_entry() {
        let laptop = Pc::new("laptop");
        // A folder this PC never sealed, and an entry that does not read.
        let plain = laptop.context.app_dir.join("Nas");
        fs::create_dir_all(&plain).unwrap();
        settings::set_setting(&laptop.db, SYNC_FOLDER_SETTING, &plain.to_string_lossy()).unwrap();
        key::tests::damage(&laptop.db);
        encrypt(&laptop.db, || Ok(())).unwrap();
        assert_eq!(encryption(&laptop), Encryption::Open);
    }

    #[test]
    fn failed_encrypt_puts_mark_back() {
        let laptop = Pc::new("laptop");
        sync_folder(&laptop, &laptop.context.app_dir.join("Dropbox"));
        let before = mark(&laptop.db).unwrap();
        secure_storage::fail_next(1, false);
        assert!(encrypt(&laptop.db, || Ok(())).is_err());
        assert_eq!(mark(&laptop.db).unwrap(), before);
    }

    #[test]
    fn refused_mark_leaves_plain() {
        let laptop = Pc::new("laptop");
        sync_folder(&laptop, &laptop.context.app_dir.join("Dropbox"));
        refuse_mark(&laptop);
        assert!(encrypt(&laptop.db, || Ok(())).is_err());
        assert_eq!(encryption(&laptop), Encryption::Plain);
    }

    #[test]
    fn refused_store_leaves_folder() {
        let laptop = Pc::new("laptop");
        let picked = laptop.context.app_dir.join("Dropbox");
        fs::create_dir_all(&picked).unwrap();
        secure_storage::fail_next(1, false);
        let refused = prepare(&laptop.db, &picked).unwrap_err();
        assert!(
            refused.to_string().contains("credential store"),
            "{refused}"
        );
        assert!(key::key_files(&root_in(&picked)).files.is_empty());
    }

    #[test]
    fn locked_keyring_waits() {
        let laptop = Pc::new("laptop");
        pick(&laptop, &laptop.context.app_dir.join("Dropbox")).unwrap();
        key::forget_held(&laptop.db);
        secure_storage::lock_quietly(true);
        assert_eq!(encryption(&laptop), Encryption::KeyringLocked);
        played(&laptop);
        let waits = super::super::publish(&laptop.db, &back_up(&laptop)).unwrap_err();
        assert!(waits.to_string().contains("keyring is unlocked"), "{waits}");
        unlock(&laptop.db).unwrap();
        assert_eq!(encryption(&laptop), Encryption::Open);
        secure_storage::lock_quietly(false);
    }

    #[test]
    fn sealed_folder_never_plain() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let picked = laptop.context.app_dir.join("Dropbox");
        pick(&laptop, &picked).unwrap();
        played(&laptop);
        super::super::publish(&laptop.db, &back_up(&laptop)).unwrap();
        // The desktop picks the folder before its key file synced.
        fs::remove_dir_all(root_in(&picked).join(SYNC_KEYS_DIR)).unwrap();
        desktop.act();
        assert_eq!(pick(&desktop, &picked), None);
        assert_eq!(encryption(&desktop), Encryption::Locked);
        played(&desktop);
        assert!(super::super::publish(&desktop.db, &back_up(&desktop)).is_err());
        assert!(!root_in(&picked).join("desktop").exists());
    }

    #[test]
    fn recovery_writes_over_damage() {
        let laptop = Pc::new("laptop");
        let recovery = pick(&laptop, &laptop.context.app_dir.join("Dropbox")).unwrap();
        key::tests::damage(&laptop.db);
        open_with_recovery(&laptop.db, &recovery, || Ok(())).unwrap();
        key::forget_held(&laptop.db);
        let state = key_state(&laptop.db).unwrap().unwrap();
        assert_eq!(
            (state.encryption, state.key_damaged),
            (Encryption::Open, false)
        );
    }

    #[test]
    fn recovery_clears_stale_mark() {
        let laptop = Pc::new("laptop");
        let recovery = pick(&laptop, &laptop.context.app_dir.join("Dropbox")).unwrap();
        // The tick never came, and then the key went.
        key::tests::damage(&laptop.db);
        open_with_recovery(&laptop.db, &recovery, || Ok(())).unwrap();
        let state = key_state(&laptop.db).unwrap().unwrap();
        assert_eq!(state.recovery_key, RecoveryKeyState::Kept);
    }

    #[test]
    fn recovery_key_taken_behind_copy() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let picked = laptop.context.app_dir.join("Dropbox");
        let recovery = pick(&laptop, &picked).unwrap();
        desktop.act();
        pick(&desktop, &picked);
        played(&desktop);
        let backup = back_up(&desktop);
        // A copy into the folder hangs while the desktop opens it, and its
        // own copy waits in vain, which the section says.
        let opened = beside_stuck_copy(&desktop, &picked, || {
            open_with_recovery(&desktop.db, &recovery, || {
                super::super::take_and_publish(&desktop.db, &backup)
            })
        });
        opened.expect("opening waited for good").unwrap();
        desktop.act();
        assert_eq!(encryption(&desktop), Encryption::Open);
        assert!(super::super::publish_problem(&desktop.db).is_some());
    }

    #[test]
    fn recovery_key_opens_folder() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let picked = laptop.context.app_dir.join("Dropbox");
        let recovery = pick(&laptop, &picked).unwrap();
        played(&laptop);
        super::super::publish(&laptop.db, &back_up(&laptop)).unwrap();

        desktop.act();
        assert_eq!(pick(&desktop, &picked), None);
        assert_eq!(encryption(&desktop), Encryption::Locked);
        assert!(super::super::list_pcs(&desktop.db).unwrap().is_empty());
        let refused = |typed: &str| {
            open_with_recovery(&desktop.db, typed, || Ok(()))
                .unwrap_err()
                .to_string()
        };
        let account = key::tests::fixed_recovery();
        assert!(refused(&account.display()).contains("cloud account"));
        assert!(refused("ABCD-EFGH").contains("typo"));
        let other = account.display_checked(key::RECOVERY_CHECK_LABEL);
        assert!(refused(&other).contains("does not open"));
        assert_eq!(encryption(&desktop), Encryption::Locked);

        open_with_recovery(
            &desktop.db,
            &recovery.to_lowercase().replace('-', " "),
            || Ok(()),
        )
        .unwrap();
        assert_eq!(encryption(&desktop), Encryption::Open);
        let pcs = super::super::list_pcs(&desktop.db).unwrap();
        assert_eq!(pcs.len(), 1);
        played(&desktop);
        super::super::publish(&desktop.db, &back_up(&desktop)).unwrap();
        laptop.act();
        assert_eq!(super::super::list_pcs(&laptop.db).unwrap().len(), 2);
    }

    #[test]
    fn failed_pick_keeps_old_key() {
        let laptop = Pc::new("laptop");
        let first = laptop.context.app_dir.join("Dropbox");
        pick(&laptop, &first).unwrap();
        let check = |pc: &Pc| match key::held(&pc.db, Reading::Player).unwrap() {
            Held::Keys(keys) => Some(keys[0].check_hex()),
            _ => None,
        };
        let kept = check(&laptop);
        let recovery = |pc: &Pc| key_state(&pc.db).unwrap().unwrap().recovery_key;
        let stays = |pc: &Pc| {
            assert_eq!(
                settings::get_setting(&pc.db, SYNC_FOLDER_SETTING)
                    .unwrap()
                    .as_deref(),
                Some(first.to_string_lossy().as_ref())
            );
            assert_eq!(encryption(pc), Encryption::Open);
            assert_eq!(check(pc), kept);
            assert_eq!(recovery(pc), RecoveryKeyState::Unconfirmed);
        };

        // A file where the folder goes takes no key file.
        let other = laptop.context.app_dir.join("Other");
        fs::create_dir_all(&other).unwrap();
        fs::write(root_in(&other), b"not a folder").unwrap();
        assert!(choose(&laptop.db, &other, || Ok(())).is_err());
        stays(&laptop);

        // A folder that takes no backup, and its key file goes again.
        let full = laptop.context.app_dir.join("Full");
        fs::create_dir_all(&full).unwrap();
        let refused = choose(&laptop.db, &full, || {
            Err(VaultimeError::Backup("the disk is full".into()))
        });
        assert!(refused.is_err());
        assert!(key::key_files(&root_in(&full)).files.is_empty());
        stays(&laptop);

        // A pick that stops before the folder is set, as in a crash.
        let Prepared::Key(_, file, _) = prepare(&laptop.db, &full).unwrap() else {
            panic!("no key for an empty folder");
        };
        key::forget_held(&laptop.db);
        stays(&laptop);

        // One that stops once it is set leaves the new folder open, its
        // recovery key not kept.
        let full_text = full.to_string_lossy();
        let sealed = key::note_of(&file.folder, &file.key_check, &full_text);
        set_folder(&laptop.db, &full_text, Some(&file.key_check), &sealed).unwrap();
        key::forget_held(&laptop.db);
        assert_eq!(encryption(&laptop), Encryption::Open);
        assert_ne!(check(&laptop), kept);
        assert_eq!(recovery(&laptop), RecoveryKeyState::Unconfirmed);
        // Its note came with the folder, so a keyring that loses the key
        // then never makes that folder plain.
        key::tests::clear_store(&laptop.db);
        assert_eq!(encryption(&laptop), Encryption::Locked);
    }

    #[test]
    fn failed_pick_restores_note() {
        let laptop = Pc::new("laptop");
        let first = laptop.context.app_dir.join("Dropbox");
        pick(&laptop, &first).unwrap();
        let drive = laptop.context.app_dir.join("Drive");
        let away = laptop.context.app_dir.join("Drive away");
        fs::create_dir_all(&drive).unwrap();
        let dropped = choose(&laptop.db, &drive, || {
            fs::rename(&drive, &away).unwrap();
            Err(VaultimeError::Backup("the drive is gone".into()))
        });
        assert!(dropped.is_err());
        // The note names the folder before again, which a keyring that loses
        // its key and an emptied folder never make plain.
        key::tests::clear_store(&laptop.db);
        fs::remove_dir_all(root_in(&first)).unwrap();
        assert_eq!(encryption(&laptop), Encryption::Locked);
    }

    #[test]
    fn failed_copy_leaves_nothing() {
        let laptop = Pc::new("laptop");
        played(&laptop);
        let backup = back_up(&laptop);
        let drive = laptop.context.app_dir.join("Drive");
        fs::create_dir_all(&drive).unwrap();
        // The first backup goes in sealed, then the copy fails.
        let failed = choose(&laptop.db, &drive, || {
            super::super::publish(&laptop.db, &backup)?;
            Err(VaultimeError::Backup("the disk is full".into()))
        });
        assert!(failed.is_err());
        assert!(pc_tags(&root_in(&drive)).is_empty());
        // Picked again, it is a new folder with a key of its own.
        assert!(pick(&laptop, &drive).is_some());
        assert_eq!(encryption(&laptop), Encryption::Open);
    }

    #[test]
    fn same_folder_other_path() {
        let laptop = Pc::new("laptop");
        let dropbox = laptop.context.app_dir.join("Dropbox");
        pick(&laptop, &dropbox).unwrap();
        let first = held_check(&laptop);
        // Picked again as the folder Vaultime made in it, whose copy fails
        // before it reaches the folder.
        let root = root_in(&dropbox);
        let mut copied = false;
        choose(&laptop.db, &root, || {
            copied = true;
            Err(VaultimeError::Backup(
                "the folder of automatic backups is refused".into(),
            ))
        })
        .unwrap();
        assert!(copied, "the pick copies a backup");
        let problem = super::super::publish_problem(&laptop.db).unwrap_or_default();
        assert!(problem.contains("is refused"), "{problem}");
        assert_eq!(held_check(&laptop), first);
        // The key is the folder's at that path, also once its key file went.
        fs::remove_dir_all(root.join(SYNC_KEYS_DIR)).unwrap();
        key::forget_held(&laptop.db);
        assert_eq!(held_check(&laptop), first);
    }

    #[test]
    fn other_path_keeps_note() {
        let laptop = Pc::new("laptop");
        let dropbox = laptop.context.app_dir.join("Dropbox");
        pick(&laptop, &dropbox).unwrap();
        // A pick of the same folder at another path stops once it is set.
        let root = root_in(&dropbox);
        let sealed = key::note_for(&laptop.db, &root).unwrap();
        set_folder(&laptop.db, &root.to_string_lossy(), None, &sealed).unwrap();
        // A keyring that loses the key never makes it plain at that path.
        key::tests::clear_store(&laptop.db);
        fs::remove_dir_all(root.join(SYNC_KEYS_DIR)).unwrap();
        assert_eq!(encryption(&laptop), Encryption::Locked);
    }

    #[test]
    fn guarded_pick_waits() {
        let laptop = Pc::new("laptop");
        pick(&laptop, &laptop.context.app_dir.join("Dropbox")).unwrap();
        // A pick on a drive macOS guards stops while the drive is away.
        let drive = laptop.context.app_dir.join("Volume");
        let away = laptop.context.app_dir.join("Volume away");
        fs::create_dir_all(&drive).unwrap();
        let dropped = choose(&laptop.db, &drive, || {
            fs::rename(&drive, &away).unwrap();
            Err(VaultimeError::Backup("the drive is gone".into()))
        });
        assert!(dropped.is_err());
        fs::rename(&away, &drive).unwrap();
        let keys = root_in(&drive).join(SYNC_KEYS_DIR);

        // The app starts with the drive back, before its window showed.
        crate::backup::guarded::guard_for_test(&drive);
        key::forget_held(&laptop.db);
        settle_left_pick(&laptop.db).unwrap();
        assert_eq!(fs::read_dir(&keys).unwrap().count(), 1, "macOS not asked");
        crate::backup::guarded::note_window_shown();
        settle_left_pick(&laptop.db).unwrap();
        assert_eq!(fs::read_dir(&keys).unwrap().count(), 0);
    }

    #[test]
    fn damaged_key_offers_ways() {
        let laptop = Pc::new("laptop");
        pick(&laptop, &laptop.context.app_dir.join("Dropbox")).unwrap();
        key::tests::damage(&laptop.db);
        let state = key_state(&laptop.db).unwrap().unwrap();
        assert_eq!(
            (state.encryption, state.key_damaged),
            (Encryption::Locked, true)
        );
    }

    #[test]
    fn broken_store_picks_plain() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let plain = desktop.context.app_dir.join("Nas");
        fs::create_dir_all(&plain).unwrap();
        settings::set_setting(&desktop.db, SYNC_FOLDER_SETTING, &plain.to_string_lossy()).unwrap();
        played(&desktop);
        super::super::publish(&desktop.db, &back_up(&desktop)).unwrap();

        // A system without a keyring picks a folder of plain backups.
        laptop.act();
        played(&laptop);
        let backup = back_up(&laptop);
        secure_storage::without_store(true);
        let chosen = choose(&laptop.db, &plain, || {
            super::super::publish(&laptop.db, &backup)
        });
        let state = key_state(&laptop.db);
        secure_storage::without_store(false);
        assert_eq!(chosen.unwrap().recovery_key, None);
        assert_eq!(state.unwrap().unwrap().encryption, Encryption::Plain);
        assert!(root_in(&plain).join("laptop").is_dir());
    }

    #[test]
    fn broken_store_plain_once_unsealed() {
        let laptop = Pc::new("laptop");
        let empty = laptop.context.app_dir.join("Dropbox");
        fs::create_dir_all(&empty).unwrap();
        // A system without a keyring picks an empty folder, which stays plain.
        secure_storage::without_store(true);
        let chosen = choose(&laptop.db, &empty, || Ok(()));
        let state = key_state(&laptop.db);
        secure_storage::without_store(false);
        let chosen = chosen.unwrap();
        assert_eq!((chosen.recovery_key, chosen.no_keyring), (None, true));
        assert_eq!(state.unwrap().unwrap().encryption, Encryption::Plain);
        assert!(key::key_files(&root_in(&empty)).files.is_empty());

        // One that kept a key for a folder waits for its store.
        let sealed = laptop.context.app_dir.join("Drive");
        pick(&laptop, &sealed).unwrap();
        key::forget_held(&laptop.db);
        let other = laptop.context.app_dir.join("Other");
        fs::create_dir_all(&other).unwrap();
        secure_storage::without_store(true);
        let waits = choose(&laptop.db, &other, || Ok(()));
        secure_storage::without_store(false);
        let said = waits.unwrap_err().to_string();
        assert!(said.contains("until the store is back"), "{said}");
        assert_eq!(folder_of(&laptop), sealed.to_string_lossy());
    }

    #[test]
    fn start_settle_without_store() {
        let laptop = Pc::new("laptop");
        // A system without a keyring holds no pick to settle.
        secure_storage::without_store(true);
        let settled = settle_left_pick(&laptop.db);
        secure_storage::without_store(false);
        settled.unwrap();
    }

    #[test]
    fn dismissed_prompt_fails_pick() {
        let laptop = Pc::new("laptop");
        let empty = laptop.context.app_dir.join("Dropbox");
        fs::create_dir_all(&empty).unwrap();
        // A keyring that is there, whose prompt the player dismissed.
        secure_storage::fail_next(usize::MAX, true);
        let chosen = choose(&laptop.db, &empty, || Ok(()));
        secure_storage::fail_next(0, false);
        let said = chosen.unwrap_err().to_string();
        assert!(said.contains("did not answer"), "{said}");
        assert_eq!(folder_of(&laptop), "");
    }

    #[test]
    fn reset_keyring_survives_failed_pick() {
        let laptop = Pc::new("laptop");
        let picked = laptop.context.app_dir.join("Dropbox");
        pick(&laptop, &picked).unwrap();
        played(&laptop);
        // The keyring lost its keys, and the drive went away, where its
        // mount point shows.
        key::tests::clear_store(&laptop.db);
        fs::remove_dir_all(root_in(&picked)).unwrap();
        // A pick of another folder fails, and what it wrote there goes.
        let other = laptop.context.app_dir.join("Other");
        fs::create_dir_all(&other).unwrap();
        let failed = choose(&laptop.db, &other, || {
            Err(VaultimeError::Backup("the disk is full".into()))
        });
        assert!(failed.is_err());
        assert!(key::key_files(&root_in(&other)).files.is_empty());
        assert_eq!(encryption(&laptop), Encryption::Locked);
        assert!(super::super::publish(&laptop.db, &back_up(&laptop)).is_err());
        assert!(!root_in(&picked).join("laptop").exists());
    }

    #[test]
    fn foreign_key_file_not_kept() {
        let laptop = Pc::new("laptop");
        let picked = laptop.context.app_dir.join("Dropbox");
        pick(&laptop, &picked).unwrap();
        // Someone puts the key file of another folder in place of its own.
        fs::remove_dir_all(root_in(&picked).join(SYNC_KEYS_DIR)).unwrap();
        key::make(&root_in(&picked)).unwrap();
        let state = key_state(&laptop.db).unwrap().unwrap();
        assert_eq!(
            (state.encryption, state.kept_key),
            (Encryption::Locked, KeptKey::Never)
        );
    }

    #[test]
    fn moved_folder_keeps_note() {
        let laptop = Pc::new("laptop");
        let dropbox = laptop.context.app_dir.join("Dropbox");
        pick(&laptop, &dropbox).unwrap();
        played(&laptop);
        super::super::publish(&laptop.db, &back_up(&laptop)).unwrap();
        // Its key file went, and the same folder is picked at another path.
        let root = root_in(&dropbox);
        fs::remove_dir_all(root.join(SYNC_KEYS_DIR)).unwrap();
        let sealed = key::note_for(&laptop.db, &root).unwrap();
        set_folder(&laptop.db, &root.to_string_lossy(), None, &sealed).unwrap();
        // A keyring that loses the key never makes it plain at that path.
        key::tests::clear_store(&laptop.db);
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(encryption(&laptop), Encryption::Locked);
    }

    #[test]
    fn folder_waits_for_key_write() {
        let laptop = Pc::new("laptop");
        std::thread::scope(|scope| {
            let (holds, held) = std::sync::mpsc::channel();
            let (set, was_set) = std::sync::mpsc::channel::<()>();
            // A key write in the background holds the lock of the keys.
            let writer = scope.spawn(move || {
                key::holding_keys(|| {
                    holds.send(()).unwrap();
                    was_set.recv_timeout(STUCK_WAIT).is_err()
                })
            });
            held.recv().unwrap();
            set_folder(&laptop.db, "Elsewhere", None, "").unwrap();
            let _ = set.send(());
            assert!(
                writer.join().unwrap(),
                "the folder changed amid a key write"
            );
        });
    }

    #[test]
    fn damage_leaves_unsealed_plain() {
        let laptop = Pc::new("laptop");
        // A folder this PC never sealed, and an entry that does not read.
        let picked = laptop.context.app_dir.join("Nas");
        fs::create_dir_all(&picked).unwrap();
        settings::set_setting(&laptop.db, SYNC_FOLDER_SETTING, &picked.to_string_lossy()).unwrap();
        key::tests::damage(&laptop.db);
        assert_eq!(encryption(&laptop), Encryption::Plain);
    }

    #[test]
    fn reset_keyring_names_kept_key() {
        let laptop = Pc::new("laptop");
        let picked = laptop.context.app_dir.join("Dropbox");
        pick(&laptop, &picked).unwrap();
        let kept = |pc: &Pc| {
            let state = key_state(&pc.db).unwrap().unwrap();
            (state.encryption, state.kept_key)
        };
        // The keyring lost its keys.
        key::tests::clear_store(&laptop.db);
        assert_eq!(kept(&laptop), (Encryption::Locked, KeptKey::Missing));
        // And the drive went away, where its mount point shows.
        fs::remove_dir_all(root_in(&picked)).unwrap();
        assert_eq!(kept(&laptop), (Encryption::Locked, KeptKey::Emptied));
        // Choosing it again encrypts it anew.
        assert!(pick(&laptop, &picked).is_some());
        assert_eq!(kept(&laptop), (Encryption::Open, KeptKey::Never));
    }

    #[test]
    fn damaged_entry_never_plain() {
        let laptop = Pc::new("laptop");
        let picked = laptop.context.app_dir.join("Dropbox");
        pick(&laptop, &picked).unwrap();
        played(&laptop);
        // Someone empties the folder, and the entry of its key gets damaged.
        fs::remove_dir_all(root_in(&picked)).unwrap();
        key::tests::damage(&laptop.db);
        assert_eq!(encryption(&laptop), Encryption::Locked);
        assert!(super::super::publish(&laptop.db, &back_up(&laptop)).is_err());
        assert!(!root_in(&picked).join("laptop").exists());
    }

    /// How long a pick, Stop or a change of the key waits for a copy that
    /// hangs, in the tests of one, with room for its first look at its
    /// folder, which counts toward it, on a busy test machine.
    const STUCK_WAIT: Duration = Duration::from_millis(250);
    /// How long a test holds one side of a race, long enough for the other
    /// side to land where nothing holds it back.
    const MARK_RACE: Duration = Duration::from_millis(200);
    /// How long a test lets work beside a copy that hangs take before it
    /// counts as waiting for good.
    pub(in crate::backup::folder) const STUCK_TIMEOUT: Duration = Duration::from_secs(10);

    /// What `work` gave, run as `pc` on another thread while a copy into a
    /// share at `folder` that stopped answering holds its lock, or None when
    /// it waited for that copy, which goes on after the timeout.
    fn beside_stuck_copy<T: Send>(
        pc: &Pc,
        folder: &Path,
        work: impl FnOnce() -> T + Send,
    ) -> Option<T> {
        let secrets = secure_storage::shared();
        let stuck = super::super::publishing_lock(folder).lock();
        std::thread::scope(|scope| {
            let (done, finished) = std::sync::mpsc::channel();
            scope.spawn(move || {
                pc.act();
                secure_storage::share(secrets);
                super::super::wait_for_copies(STUCK_WAIT);
                let _ = done.send(work());
            });
            let finished = finished.recv_timeout(STUCK_TIMEOUT).ok();
            drop(stuck);
            finished
        })
    }

    #[test]
    fn copy_keeps_its_folder() {
        let laptop = Pc::new("laptop");
        // A folder of plain backups, picked before Vaultime encrypted new ones.
        let plain = laptop.context.app_dir.join("Nas");
        fs::create_dir_all(&plain).unwrap();
        settings::set_setting(&laptop.db, SYNC_FOLDER_SETTING, &plain.to_string_lossy()).unwrap();
        played(&laptop);
        let backup = back_up(&laptop);
        let picked = laptop.context.app_dir.join("Dropbox");
        fs::create_dir_all(&picked).unwrap();
        let secrets = secure_storage::shared();
        std::thread::scope(|scope| {
            let (checking, check) = std::sync::mpsc::channel();
            let (go_on, went_on) = std::sync::mpsc::channel::<()>();
            let (laptop, backup) = (&laptop, &backup);
            let copy = scope.spawn(move || {
                laptop.act();
                secure_storage::share(secrets);
                super::super::CHECKING.with(|hook| {
                    *hook.borrow_mut() = Some(Box::new(move || {
                        checking.send(()).unwrap();
                        let _ = went_on.recv();
                    }));
                });
                super::super::publish(&laptop.db, backup)
            });
            // The player picks a new folder while the copy runs.
            check.recv().unwrap();
            assert!(pick(laptop, &picked).is_some());
            go_on.send(()).unwrap();
            assert!(copy.join().unwrap().is_err());
        });
        // Nothing went in, neither sealed with the new folder's key nor
        // plain, as the folder it read is no longer the one picked.
        let root = root_in(&plain);
        assert!(!root.join("laptop").exists());
        assert!(pc_tags(&root).is_empty());
    }

    #[test]
    fn stale_copy_keeps_new_note() {
        let laptop = Pc::new("laptop");
        pick(&laptop, &laptop.context.app_dir.join("Dropbox")).unwrap();
        played(&laptop);
        let backup = back_up(&laptop);
        let drive = laptop.context.app_dir.join("Drive");
        fs::create_dir_all(&drive).unwrap();
        let secrets = secure_storage::shared();
        let mut noted = String::new();
        std::thread::scope(|scope| {
            let (checking, check) = std::sync::mpsc::channel();
            let (go_on, went_on) = std::sync::mpsc::channel::<()>();
            let (laptop, backup) = (&laptop, &backup);
            let copy = scope.spawn(move || {
                laptop.act();
                secure_storage::share(secrets);
                super::super::CHECKING.with(|hook| {
                    *hook.borrow_mut() = Some(Box::new(move || {
                        checking.send(()).unwrap();
                        let _ = went_on.recv();
                    }));
                });
                super::super::publish(&laptop.db, backup)
            });
            check.recv().unwrap();
            // The copy into the folder before goes on once a new one is set,
            // and finds no note of the folder it read.
            choose(&laptop.db, &drive, || {
                go_on.send(()).unwrap();
                copy.join().unwrap()?;
                noted = key::noted(&laptop.db)?;
                Ok(())
            })
            .unwrap();
        });
        assert!(noted.ends_with(drive.to_string_lossy().as_ref()), "{noted}");
    }

    #[test]
    fn queued_copy_skips_left_folder() {
        let laptop = Pc::new("laptop");
        pick(&laptop, &laptop.context.app_dir.join("Dropbox")).unwrap();
        played(&laptop);
        let backup = back_up(&laptop);
        let drive = laptop.context.app_dir.join("Drive");
        fs::create_dir_all(&drive).unwrap();
        let secrets = secure_storage::shared();
        super::super::wait_for_copies(STUCK_WAIT);
        std::thread::scope(|scope| {
            let mut copying = None;
            let mut queued = None;
            let failed = choose(&laptop.db, &drive, || {
                // The pick's copy holds the drive, and a daily copy waits.
                copying = Some(super::super::publishing_lock(&drive).lock());
                let (waits, waiting) = std::sync::mpsc::channel();
                let (laptop, backup) = (&laptop, &backup);
                queued = Some(scope.spawn(move || {
                    laptop.act();
                    secure_storage::share(secrets);
                    super::super::WAITS_FOR_PUBLISHING
                        .with(|hook| *hook.borrow_mut() = Some(waits));
                    super::super::publish(&laptop.db, backup)
                }));
                waiting.recv_timeout(STUCK_TIMEOUT).unwrap();
                Err(VaultimeError::Backup("the disk is full".into()))
            });
            assert!(failed.is_err());
            drop(copying);
            queued.unwrap().join().unwrap().unwrap();
        });
        assert!(pc_tags(&root_in(&drive)).is_empty());
    }

    #[test]
    fn folder_and_root_share_lock() {
        let laptop = Pc::new("laptop");
        let picked = laptop.context.app_dir.join("Dropbox");
        fs::create_dir_all(&picked).unwrap();
        let lock = |folder: &Path| std::ptr::from_ref(super::super::publishing_lock(folder));
        assert_eq!(lock(&picked), lock(&root_in(&picked)));
    }

    #[test]
    fn lock_stays_with_presence() {
        let laptop = Pc::new("laptop");
        let picked = laptop.context.app_dir.join("Dropbox");
        let lock = |folder: &Path| std::ptr::from_ref(super::super::publishing_lock(folder));
        // Worked out before the folder is there, and the same once it holds
        // the Vaultime folder another PC made with other capitals.
        let before = lock(&picked);
        fs::create_dir_all(picked.join("VAULTIME")).unwrap();
        assert_eq!(lock(&picked), before);
    }

    #[test]
    fn look_that_hangs_counts_away() {
        // A look at a folder that does not answer gives up with the step.
        super::super::wait_for_copies(STUCK_WAIT);
        let (answer, answering) = std::sync::mpsc::channel::<()>();
        let found = super::super::within_wait(|| {
            super::super::answered(move || answering.recv_timeout(STUCK_TIMEOUT).is_ok())
        });
        drop(answer);
        assert_eq!(found, None);
    }

    #[test]
    fn stop_takes_no_copy_lock() {
        let laptop = Pc::new("laptop");
        let picked = laptop.context.app_dir.join("Dropbox");
        pick(&laptop, &picked).unwrap();
        let left = beside_stuck_copy(&laptop, &picked, || leave(&laptop.db));
        assert!(left.expect("Stop waited for the copy").is_ok());
    }

    /// Has `pc` pick the folder at `drive`, whose copy fails as a copy into
    /// it begins and hangs, so the pick keeps its key there.
    fn stuck_pick(pc: &Pc, drive: &Path) {
        fs::create_dir_all(drive).unwrap();
        let mut stuck = None;
        let failed = choose(&pc.db, drive, || {
            stuck = Some(super::super::publishing_lock(drive).lock());
            Err(VaultimeError::Backup("the disk is full".into()))
        });
        drop(stuck);
        assert!(failed.is_err());
        let keys = root_in(drive).join(SYNC_KEYS_DIR);
        assert_eq!(fs::read_dir(&keys).unwrap().count(), 1);
    }

    #[test]
    fn stuck_copy_keeps_pick() {
        let laptop = Pc::new("laptop");
        let drive = laptop.context.app_dir.join("Drive");
        stuck_pick(&laptop, &drive);

        // A pick of a new folder then says which folder waits.
        let next = laptop.context.app_dir.join("Dropbox");
        fs::create_dir_all(&next).unwrap();
        let waits = beside_stuck_copy(&laptop, &drive, || choose(&laptop.db, &next, || Ok(())))
            .expect("the pick waited for good")
            .unwrap_err();
        let named = drive.display().to_string();
        assert!(
            matches!(&waits, VaultimeError::PickLeft(said) if said.contains(&named)),
            "{waits}"
        );
        // So does Stop, which keeps that pick.
        let left = beside_stuck_copy(&laptop, &drive, || leave(&laptop.db));
        left.expect("Stop waited for good").unwrap();
        settle_left_pick(&laptop.db).unwrap();
        let keys = root_in(&drive).join(SYNC_KEYS_DIR);
        assert_eq!(fs::read_dir(&keys).unwrap().count(), 0);
    }

    #[test]
    fn pick_settles_beside_stuck_copy() {
        let laptop = Pc::new("laptop");
        let first = laptop.context.app_dir.join("Dropbox");
        pick(&laptop, &first).unwrap();
        let drive = laptop.context.app_dir.join("Drive");
        stuck_pick(&laptop, &drive);
        // A folder another PC encrypted, picked while a copy into the drive
        // hangs, still lets go of the key of the folder before.
        let other = laptop.context.app_dir.join("Nas");
        key::make(&root_in(&other)).unwrap();
        let chosen = beside_stuck_copy(&laptop, &drive, || pick(&laptop, &other));
        assert_eq!(chosen.expect("the pick waited for good"), None);
        settings::set_setting(&laptop.db, SYNC_FOLDER_SETTING, &first.to_string_lossy()).unwrap();
        key::forget_held(&laptop.db);
        assert_eq!(encryption(&laptop), Encryption::Locked);
    }

    #[test]
    fn stuck_left_pick_refused() {
        let laptop = Pc::new("laptop");
        let drive = laptop.context.app_dir.join("Drive");
        stuck_pick(&laptop, &drive);
        // Its own folder again, while what it wrote there cannot go.
        let again = beside_stuck_copy(&laptop, &drive, || choose(&laptop.db, &drive, || Ok(())));
        let again = again.expect("the pick waited for good");
        assert!(
            matches!(again, Err(VaultimeError::PickLeft(_))),
            "{again:?}"
        );
        assert_eq!(folder_of(&laptop), "");
        // So is that folder picked at another path.
        let root = root_in(&drive);
        let other = beside_stuck_copy(&laptop, &drive, || choose(&laptop.db, &root, || Ok(())));
        let other = other.expect("the pick waited for good");
        assert!(
            matches!(other, Err(VaultimeError::PickLeft(_))),
            "{other:?}"
        );
    }

    #[test]
    fn pick_waits_once_beside_copy() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let plain = desktop.context.app_dir.join("Nas");
        fs::create_dir_all(&plain).unwrap();
        settings::set_setting(&desktop.db, SYNC_FOLDER_SETTING, &plain.to_string_lossy()).unwrap();
        played(&desktop);
        super::super::publish(&desktop.db, &back_up(&desktop)).unwrap();
        laptop.act();
        played(&laptop);
        let backup = back_up(&laptop);
        let drive = laptop.context.app_dir.join("Drive");
        stuck_pick(&laptop, &drive);
        // Copies into the drive and into the folder picked hang. The
        // pick's settle waits for the drive, its own copy for the folder,
        // and both together no longer than one wait.
        let (waits, waited) = std::sync::mpsc::channel();
        let stuck = super::super::publishing_lock(&plain).lock();
        let picked = beside_stuck_copy(&laptop, &drive, || {
            super::super::WAITS_FOR_PUBLISHING.with(|hook| *hook.borrow_mut() = Some(waits));
            choose(&laptop.db, &plain, || {
                super::super::take_and_publish(&laptop.db, &backup)
            })
        });
        drop(stuck);
        assert!(picked.expect("the pick waited for good").is_err());
        let waits: Vec<Duration> = waited.try_iter().collect();
        assert_eq!(waits.len(), 2, "{waits:?}");
        assert!(waits.iter().sum::<Duration>() <= STUCK_WAIT, "{waits:?}");
    }

    #[test]
    fn settle_spares_folder_picked_meanwhile() {
        let laptop = Pc::new("laptop");
        let drive = laptop.context.app_dir.join("Drive");
        // While the pick holds the lock of the drive, with its key kept and
        // not yet committed, a settle on another thread finds that key and
        // waits for the lock to remove it, and the pick then commits it.
        let (go, gone) = std::sync::mpsc::channel();
        let (waits, waiting) = std::sync::mpsc::channel();
        let secrets = secure_storage::shared();
        let recovery = std::thread::scope(|scope| {
            let laptop = &laptop;
            let settle = scope.spawn(move || {
                laptop.act();
                secure_storage::share(secrets);
                super::super::WAITS_FOR_PUBLISHING.with(|hook| *hook.borrow_mut() = Some(waits));
                gone.recv().unwrap();
                settle_left_pick(&laptop.db)
            });
            when_swapping(move |_| {
                go.send(()).unwrap();
                waiting.recv_timeout(STUCK_TIMEOUT).unwrap();
            });
            let recovery = pick(laptop, &drive);
            settle.join().unwrap().unwrap();
            recovery
        });
        assert!(recovery.is_some());
        let keys = root_in(&drive).join(SYNC_KEYS_DIR);
        assert_eq!(fs::read_dir(&keys).unwrap().count(), 1);
        assert_eq!(encryption(&laptop), Encryption::Open);
    }

    /// Has the next pick, change of the key or encryption on this thread
    /// run `meanwhile` once it kept its new key and before its key file goes
    /// in.
    fn when_swapping(meanwhile: impl FnOnce(&Database) + 'static) {
        SWAPPING.with(|hook| *hook.borrow_mut() = Some(Box::new(meanwhile)));
    }

    #[test]
    fn change_keeps_other_marks() {
        let laptop = Pc::new("laptop");
        pick(&laptop, &laptop.context.app_dir.join("Dropbox")).unwrap();
        let other = "cd".repeat(16);
        mark_keys(&laptop.db, Some(&other), &[]).unwrap();
        let changed = change_key(&laptop.db, true, || Ok(())).unwrap();
        // The key before's mark goes with the change, another stays.
        assert_eq!(unconfirmed(&laptop.db), [changed.check, other]);
    }

    #[test]
    fn stop_clears_unread_note() {
        let laptop = Pc::new("laptop");
        sync_folder(&laptop, &laptop.context.app_dir.join("Nas"));
        settings::set_setting(&laptop.db, SYNC_FOLDER_SEALED_SETTING, "not a note").unwrap();
        leave(&laptop.db).unwrap();
        assert_eq!(key::noted(&laptop.db).unwrap(), "");
    }

    #[test]
    fn pick_refuses_spaces() {
        let laptop = Pc::new("laptop");
        let nas = laptop.context.app_dir.join("Nas");
        sync_folder(&laptop, &nas);
        let spaced = laptop.context.app_dir.join("Dropbox ");
        fs::create_dir_all(&spaced).unwrap();
        assert!(choose(&laptop.db, &spaced, || Ok(())).is_err());
        assert_eq!(folder_of(&laptop), nas.to_string_lossy());
    }

    #[test]
    fn twins_outlive_next_change() {
        let (laptop, desktop) = (Pc::new("laptop"), Pc::new("desktop"));
        let (picked, _) = shared(&laptop, &desktop);
        let keys = root_in(&picked).join(SYNC_KEYS_DIR);
        // Both changed the key at once, and the laptop took the desktop's
        // with its recovery key.
        laptop.act();
        let laptops = change_key(&laptop.db, false, || Ok(())).unwrap();
        confirm_recovery_key(&laptop.db, &laptops.check).unwrap();
        let name = key::key_files(&root_in(&picked))
            .files
            .into_iter()
            .find(|file| file.key_check == laptops.check)
            .unwrap()
            .name();
        let aside = laptop.context.app_dir.join("aside.json");
        fs::rename(keys.join(&name), &aside).unwrap();
        desktop.act();
        let desktops = change_key(&desktop.db, false, || Ok(())).unwrap();
        fs::rename(&aside, keys.join(&name)).unwrap();
        laptop.act();
        open_with_recovery(&laptop.db, &desktops.key, || Ok(())).unwrap();
        // The laptop changes the key again while it holds both.
        change_key(&laptop.db, false, || Ok(())).unwrap();
        let Held::Keys(held) = key::held(&laptop.db, Reading::Player).unwrap() else {
            panic!("no keys");
        };
        let checks: Vec<String> = held.iter().map(key::FolderKey::check_hex).collect();
        assert_eq!(checks.len(), 3);
        assert!(checks.contains(&laptops.check), "{checks:?}");
        assert!(checks.contains(&desktops.check), "{checks:?}");
    }

    #[test]
    fn second_step_refused() {
        let laptop = Pc::new("laptop");
        let db = &laptop.db;
        let picked = laptop.context.app_dir.join("Dropbox");
        let other = laptop.context.app_dir.join("Nas");
        fs::create_dir_all(&other).unwrap();
        let mut copied = false;
        // Every other step the player starts while a pick's copy runs.
        choose(db, &picked, || {
            copied = true;
            assert_eq!(
                super::super::step_runs(db),
                Some(super::super::FolderStep::Folder)
            );
            let refused = [
                choose(db, &other, || Ok(())).map(|_| ()),
                leave(db),
                let_go_of_pick(db),
                open_with_recovery(db, "typed", || Ok(())),
                super::super::take_code(db, "typed").map(|_| ()),
                super::super::look_for_answer(db, || Ok(())).map(|_| ()),
                super::super::offer(db).map(|_| ()),
                super::super::let_in(db).map(|_| ()),
                change_key(db, true, || Ok(())).map(|_| ()),
                encrypt(db, || Ok(())).map(|_| ()),
                super::super::delete_plain(db, "desktop"),
            ];
            for result in refused {
                let error = result.unwrap_err().to_string();
                assert!(error.contains("Another sync folder step"), "{error}");
            }
            // The account's way in asks the server before the lock, and
            // without a key from there it takes no lock.
            assert!(!open_with_account(db, true, || Ok(())).unwrap());
            Ok(())
        })
        .unwrap();
        assert!(copied);
        assert!(super::super::step_runs(db).is_none());
        leave(db).unwrap();
    }

    #[test]
    fn asking_counts_each_try() {
        let laptop = Pc::new("laptop");
        // Two tries with the account cross, and the first ends.
        super::super::asking_account(&laptop.db, || {
            super::super::asking_account(&laptop.db, || {});
            assert_eq!(
                super::super::step_runs(&laptop.db),
                Some(super::super::FolderStep::Account)
            );
        });
        assert!(super::super::step_runs(&laptop.db).is_none());
    }

    #[test]
    fn dead_folder_ends_steps() {
        let laptop = Pc::new("laptop");
        let db = &laptop.db;
        let picked = laptop.context.app_dir.join("Dropbox");
        pick(&laptop, &picked).unwrap();
        let _stalled = super::super::tests::stalled(&picked);
        // The folder never answers, so a short look ends each step as a long one does.
        super::super::probe_for(Duration::from_millis(50));
        let ended = [
            choose(db, &picked, || Ok(())).map(|_| ()),
            open_with_recovery(db, "typed", || Ok(())),
            super::super::take_code(db, "typed").map(|_| ()),
            super::super::look_for_answer(db, || Ok(())).map(|_| ()),
            super::super::offer(db).map(|_| ()),
            super::super::let_in(db).map(|_| ()),
            change_key(db, true, || Ok(())).map(|_| ()),
            encrypt(db, || Ok(())).map(|_| ()),
            super::super::delete_plain(db, "desktop"),
            open_with_account(db, true, || Ok(())).map(|_| ()),
        ];
        for result in ended {
            let error = result.unwrap_err().to_string();
            assert!(error.contains("does not answer"), "{error}");
        }
        assert!(super::super::step_runs(db).is_none());
    }

    #[test]
    fn confirm_lands_during_step() {
        let laptop = Pc::new("laptop");
        let db = &laptop.db;
        let picked = laptop.context.app_dir.join("Dropbox");
        // The player keeps the recovery key while the pick's copy runs.
        let chosen = choose(db, &picked, || {
            let check = mark(db)?;
            confirm_recovery_key(db, &check)
        })
        .unwrap();
        assert!(chosen.recovery_key.is_some());
        assert_eq!(mark(db).unwrap(), "");
    }

    #[test]
    fn confirm_waits_for_mark_change() {
        let laptop = Pc::new("laptop");
        let db = &laptop.db;
        let (shown, made) = ("ab".repeat(16), "cd".repeat(16));
        settings::set_setting(db, SYNC_RECOVERY_UNCONFIRMED_SETTING, &shown).unwrap();
        // A step marks the key it made while the player keeps the one shown
        // on another thread.
        std::thread::scope(|scope| {
            let confirming = key::holding_keys(|| {
                let before = mark(db).unwrap();
                let confirming = scope.spawn(|| {
                    laptop.act();
                    confirm_recovery_key(db, &shown)
                });
                std::thread::sleep(MARK_RACE);
                let after = marked(&before, Some(&made), &[]);
                settings::set_setting(db, SYNC_RECOVERY_UNCONFIRMED_SETTING, &after).unwrap();
                confirming
            });
            confirming.join().unwrap().unwrap();
        });
        assert_eq!(mark(db).unwrap(), made);
    }

    #[test]
    fn late_folder_holds_step() {
        let laptop = Pc::new("laptop");
        let db = &laptop.db;
        let picked = laptop.context.app_dir.join("Dropbox");
        fs::create_dir_all(&picked).unwrap();
        let root = root_in(&picked);
        // The folder answers the pick's first look and stops answering for a
        // while before its key file goes in.
        let (stall, stalls) = std::sync::mpsc::channel();
        let stalling = root.clone();
        SWAPPING.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move |_| {
                stall.send(super::super::tests::stalled(&stalling)).unwrap();
            }));
        });
        let started = std::time::Instant::now();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                let away = stalls.recv().unwrap();
                std::thread::sleep(MARK_RACE);
                assert!(super::super::step_runs(db).is_some());
                drop(away);
            });
            let chosen = choose(db, &picked, || Ok(())).unwrap();
            assert!(chosen.recovery_key.is_some());
        });
        assert!(started.elapsed() >= MARK_RACE);
        assert!(!key::key_files(&root).files.is_empty());
        assert!(super::super::step_runs(db).is_none());
    }

    #[test]
    fn undo_keeps_taken_key() {
        let laptop = Pc::new("laptop");
        // A folder of plain backups, which a pick leaves plain.
        let picked = laptop.context.app_dir.join("Drive");
        let root = sync_folder(&laptop, &picked);
        played(&laptop);
        super::super::publish(&laptop.db, &back_up(&laptop)).unwrap();
        sync_folder(&laptop, &laptop.context.app_dir.join("Nas"));
        // While the pick's own copy runs, another PC encrypts the folder, a
        // copy takes its key from the account, and then the copy fails.
        let failed = choose(&laptop.db, &picked, || {
            let (made, _) = key::make(&root).unwrap();
            key::take_at(&laptop.db, made, &picked, &root, Reading::Background).unwrap();
            Err(VaultimeError::Backup("the disk is full".into()))
        });
        assert!(failed.is_err());
        assert_eq!(folder_of(&laptop), picked.to_string_lossy());
        assert_eq!(encryption(&laptop), Encryption::Open);
    }

    #[test]
    fn take_keeps_to_its_folder() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let picked = laptop.context.app_dir.join("Dropbox");
        let recovery = pick(&laptop, &picked).unwrap();
        desktop.act();
        pick(&desktop, &picked);
        // A copy read the folder before another one was picked, and takes
        // the key of the one it read from the account.
        let root = root_in(&picked);
        let typed = RecoveryKey::parse_checked(&recovery, key::RECOVERY_CHECK_LABEL).unwrap();
        let opened = key::key_files(&root)
            .files
            .iter()
            .find_map(|file| key::open_with_recovery(file, &typed))
            .unwrap();
        let nas = desktop.context.app_dir.join("Nas");
        fs::create_dir_all(&nas).unwrap();
        settings::set_setting(&desktop.db, SYNC_FOLDER_SETTING, &nas.to_string_lossy()).unwrap();
        assert!(key::take_at(&desktop.db, opened, &picked, &root, Reading::Background).is_err());
        assert!(matches!(
            key::held(&desktop.db, Reading::Player).unwrap(),
            Held::Missing
        ));
    }

    #[test]
    fn copy_lands_while_pick_waits() {
        let laptop = Pc::new("laptop");
        let picked = laptop.context.app_dir.join("Dropbox");
        let root = sync_folder(&laptop, &picked);
        played(&laptop);
        let backup = back_up(&laptop);
        // A pick of the same folder waits for the lock while a plain copy
        // into it puts its backup in.
        let (go, gone) = std::sync::mpsc::channel();
        let (waits, waiting) = std::sync::mpsc::channel();
        let secrets = secure_storage::shared();
        let chosen = std::thread::scope(|scope| {
            let laptop = &laptop;
            let picked = &picked;
            let chooser = scope.spawn(move || {
                laptop.act();
                secure_storage::share(secrets);
                super::super::WAITS_FOR_PUBLISHING.with(|hook| *hook.borrow_mut() = Some(waits));
                gone.recv().unwrap();
                choose(&laptop.db, picked, || Ok(()))
            });
            super::super::PLAIN_COPYING.with(|hook| {
                *hook.borrow_mut() = Some(Box::new(move |_: &Database| {
                    go.send(()).unwrap();
                    waiting.recv_timeout(STUCK_TIMEOUT).unwrap();
                }));
            });
            super::super::publish(&laptop.db, &backup).unwrap();
            chooser.join().unwrap().unwrap()
        });
        assert_eq!(chosen.recovery_key, None);
        assert_eq!(super::super::backups_in(&root.join("laptop")).len(), 1);
        assert!(key::key_files(&root).files.is_empty());
        assert_eq!(encryption(&laptop), Encryption::Plain);
    }

    #[test]
    fn left_pick_folder_starts_anew() {
        let laptop = Pc::new("laptop");
        let drive = laptop.context.app_dir.join("Drive");
        let away = laptop.context.app_dir.join("Drive away");
        fs::create_dir_all(&drive).unwrap();
        let dropped = choose(&laptop.db, &drive, || {
            fs::rename(&drive, &away).unwrap();
            Err(VaultimeError::Backup("the drive is gone".into()))
        });
        assert!(dropped.is_err());
        // Back and chosen again, it gets a key whose recovery key shows.
        fs::rename(&away, &drive).unwrap();
        assert!(pick(&laptop, &drive).is_some());
        let keys = root_in(&drive).join(SYNC_KEYS_DIR);
        assert_eq!(fs::read_dir(&keys).unwrap().count(), 1);
        let state = key_state(&laptop.db).unwrap().unwrap();
        assert_eq!(state.recovery_key, RecoveryKeyState::Unconfirmed);
    }

    #[test]
    fn let_go_leaves_folder_alone() {
        let laptop = Pc::new("laptop");
        let drive = laptop.context.app_dir.join("Drive");
        let away = laptop.context.app_dir.join("Drive away");
        fs::create_dir_all(&drive).unwrap();
        let dropped = choose(&laptop.db, &drive, || {
            fs::rename(&drive, &away).unwrap();
            Err(VaultimeError::Backup("the drive is gone".into()))
        });
        assert!(dropped.is_err());
        fs::rename(&away, &drive).unwrap();
        // Let go of without a look at the drive, which may not answer, what
        // the pick wrote there stays for the player to delete.
        let_go_of_pick(&laptop.db).unwrap();
        let keys = root_in(&drive).join(SYNC_KEYS_DIR);
        assert_eq!(fs::read_dir(&keys).unwrap().count(), 1);
        let next = laptop.context.app_dir.join("Dropbox");
        assert!(pick(&laptop, &next).is_some());
    }

    #[test]
    fn new_folder_beside_stuck_copy() {
        let laptop = Pc::new("laptop");
        let first = laptop.context.app_dir.join("Dropbox");
        pick(&laptop, &first).unwrap();
        played(&laptop);
        // A copy into the folder before hangs, and the pick of a new one
        // copies into that one all the same.
        let next = laptop.context.app_dir.join("Drive");
        let chosen = beside_stuck_copy(&laptop, &first, || choose_copying(&laptop, &next));
        assert!(chosen.expect("the pick waited for good").is_ok());
        assert_eq!(pc_tags(&root_in(&next)).len(), 1);
    }

    #[test]
    fn waiting_take_says_problem() {
        let laptop = Pc::new("laptop");
        let picked = laptop.context.app_dir.join("Dropbox");
        pick(&laptop, &picked).unwrap();
        // A take back while the folder of automatic backups is away, behind
        // a copy that hangs, says why it did not go in.
        let taken = beside_stuck_copy(&laptop, &picked, || {
            super::super::take_while_waiting(&laptop.db, "it waits for the drive")
        });
        assert!(taken.expect("the take waited for good").is_err());
        let problem = super::super::publish_problem(&laptop.db).unwrap_or_default();
        assert!(problem.contains("still on its way"), "{problem}");
    }

    #[test]
    fn player_copy_waits_bounded() {
        let laptop = Pc::new("laptop");
        let picked = laptop.context.app_dir.join("Dropbox");
        pick(&laptop, &picked).unwrap();
        played(&laptop);
        let backup = back_up(&laptop);
        // A copy the player started behind one that hangs fails in time.
        let copied = beside_stuck_copy(&laptop, &picked, || {
            super::super::take_and_publish(&laptop.db, &backup)
        });
        let copied = copied.expect("the copy waited for good");
        let problem = super::super::publish_problem(&laptop.db).unwrap_or_default();
        assert!(problem.contains("still on its way"), "{problem}");
        assert!(
            copied
                .unwrap_err()
                .to_string()
                .contains(&picked.display().to_string())
        );
    }

    #[cfg(unix)]
    #[test]
    fn refused_removal_keeps_pick() {
        use std::os::unix::fs::PermissionsExt;

        let laptop = Pc::new("laptop");
        let drive = laptop.context.app_dir.join("Drive");
        let away = laptop.context.app_dir.join("Drive away");
        fs::create_dir_all(&drive).unwrap();
        let dropped = choose(&laptop.db, &drive, || {
            fs::rename(&drive, &away).unwrap();
            Err(VaultimeError::Backup("the drive is gone".into()))
        });
        assert!(dropped.is_err());
        fs::rename(&away, &drive).unwrap();
        // Back, but Vaultime may not look into its folder.
        let root = root_in(&drive);
        let open = |mode| fs::set_permissions(&root, fs::Permissions::from_mode(mode)).unwrap();
        open(0);
        // Root opens every folder, so nothing refuses it.
        if fs::symlink_metadata(root.join(SYNC_KEYS_DIR)).is_ok() {
            open(0o755);
            return;
        }
        settle_left_pick(&laptop.db).unwrap();
        open(0o755);
        settle_left_pick(&laptop.db).unwrap();
        let keys = root.join(SYNC_KEYS_DIR);
        assert_eq!(
            fs::read_dir(&keys).unwrap().count(),
            0,
            "no key file without its key"
        );
    }

    #[test]
    fn away_pick_blocks_new_key() {
        let laptop = Pc::new("laptop");
        let drive = laptop.context.app_dir.join("Drive");
        let away = laptop.context.app_dir.join("Drive away");
        fs::create_dir_all(&drive).unwrap();
        let dropped = choose(&laptop.db, &drive, || {
            fs::rename(&drive, &away).unwrap();
            Err(VaultimeError::Backup("the drive is gone".into()))
        });
        assert!(dropped.is_err());
        // A new folder that needs a key waits until the player lets go.
        let next = laptop.context.app_dir.join("Dropbox");
        fs::create_dir_all(&next).unwrap();
        let waits = choose(&laptop.db, &next, || Ok(())).unwrap_err();
        let named = drive.display().to_string();
        assert!(
            matches!(&waits, VaultimeError::PickLeft(said) if said.contains(&named)),
            "{waits}"
        );
        assert!(key::key_files(&root_in(&next)).files.is_empty());
        let_go_of_pick(&laptop.db).unwrap();
        assert!(pick(&laptop, &next).is_some());
        assert_eq!(encryption(&laptop), Encryption::Open);
    }

    /// The sync folder of `pc` as stored.
    fn folder_of(pc: &Pc) -> String {
        settings::get_setting(&pc.db, SYNC_FOLDER_SETTING)
            .unwrap()
            .unwrap_or_default()
    }

    #[test]
    fn stop_without_store() {
        let laptop = Pc::new("laptop");
        // A system without a keyring stops using a plain folder.
        let plain = laptop.context.app_dir.join("Nas");
        fs::create_dir_all(&plain).unwrap();
        settings::set_setting(&laptop.db, SYNC_FOLDER_SETTING, &plain.to_string_lossy()).unwrap();
        secure_storage::without_store(true);
        let left = leave(&laptop.db);
        secure_storage::without_store(false);
        left.unwrap();
        assert_eq!(folder_of(&laptop), "");
    }

    #[test]
    fn failed_stop_keeps_folder() {
        let laptop = Pc::new("laptop");
        let picked = laptop.context.app_dir.join("Dropbox");
        pick(&laptop, &picked).unwrap();
        // A store that stops answering forgets no key, so the folder stays,
        // also in a new run, which reads the key from the store.
        key::forget_held(&laptop.db);
        secure_storage::fail_next(usize::MAX, true);
        let left = leave(&laptop.db);
        secure_storage::fail_next(0, false);
        let said = left.unwrap_err().to_string();
        assert!(said.contains("until the store answers"), "{said}");
        assert_eq!(folder_of(&laptop), picked.to_string_lossy());
        assert_eq!(encryption(&laptop), Encryption::Open);
    }

    #[test]
    fn repick_keeps_folder_behind_copy() {
        let laptop = Pc::new("laptop");
        let picked = laptop.context.app_dir.join("Dropbox");
        pick(&laptop, &picked).unwrap();
        played(&laptop);
        let backup = back_up(&laptop);
        // Chosen again as the folder Vaultime made in it while a copy into
        // it hangs, it is the same folder by its key file and stays.
        let root = root_in(&picked);
        let chosen = beside_stuck_copy(&laptop, &picked, || {
            choose(&laptop.db, &root, || {
                super::super::take_and_publish(&laptop.db, &backup)
            })
        });
        assert!(chosen.expect("the pick waited for good").is_ok());
        assert_eq!(folder_of(&laptop), root.to_string_lossy());
        assert_eq!(encryption(&laptop), Encryption::Open);
        assert!(super::super::publish_problem(&laptop.db).is_some());
        // Emptied, with the keyring's keys lost, it tells nothing, and the
        // pick waits for the copy before it makes a key.
        key::tests::clear_store(&laptop.db);
        fs::remove_dir_all(&root).unwrap();
        let again = beside_stuck_copy(&laptop, &picked, || choose(&laptop.db, &root, || Ok(())));
        let said = again
            .expect("the pick waited for good")
            .unwrap_err()
            .to_string();
        assert!(said.contains("leaves"), "{said}");
        assert_eq!(folder_of(&laptop), root.to_string_lossy());
        assert!(key::key_files(&root).files.is_empty());
    }

    #[test]
    fn repick_never_offers_unseen_key() {
        let laptop = Pc::new("laptop");
        let empty = laptop.context.app_dir.join("Dropbox");
        let root = sync_folder(&laptop, &empty);
        // The sync folder, empty and plain, chosen again, and the pick
        // stops once it kept its key, before it is committed.
        let Prepared::Key(..) = prepare(&laptop.db, &empty).unwrap() else {
            panic!("no key for an empty folder");
        };
        key::forget_held(&laptop.db);
        assert_eq!(encryption(&laptop), Encryption::Plain);
        // The next settle lets go of that key, and a pick shows a new one.
        settle_left_pick(&laptop.db).unwrap();
        assert!(pick(&laptop, &empty).is_some());
        assert_eq!(key::key_files(&root).files.len(), 1);
    }

    #[test]
    fn repick_keeps_held_key() {
        let laptop = Pc::new("laptop");
        let picked = laptop.context.app_dir.join("Dropbox");
        pick(&laptop, &picked).unwrap();
        let kept = held_check(&laptop);
        // Its key file went and it holds nothing sealed, and chosen again
        // it keeps the key the store gives for it.
        fs::remove_dir_all(root_in(&picked)).unwrap();
        assert_eq!(pick(&laptop, &picked), None);
        assert_eq!(held_check(&laptop), kept);
        assert!(state(&laptop).key_file_gone);
    }

    #[test]
    fn undone_repick_drops_its_key() {
        let laptop = Pc::new("laptop");
        let empty = laptop.context.app_dir.join("Dropbox");
        let root = sync_folder(&laptop, &empty);
        // The sync folder, empty and plain, chosen again, and its copy fails.
        let failed = choose(&laptop.db, &empty, || {
            Err(VaultimeError::Backup("the disk is full".into()))
        });
        assert!(failed.is_err());
        // The key it made never becomes the folder's, which stays plain.
        assert_eq!(folder_of(&laptop), empty.to_string_lossy());
        assert!(key::key_files(&root).files.is_empty());
        assert_eq!(held_check(&laptop), None);
        assert_eq!(encryption(&laptop), Encryption::Plain);
    }

    #[test]
    fn moved_left_pick_refused() {
        let laptop = Pc::new("laptop");
        let drive = laptop.context.app_dir.join("Drive");
        stuck_pick(&laptop, &drive);
        // Its drive comes back at another path, where its key file tells it.
        let moved = laptop.context.app_dir.join("Drive at another letter");
        fs::rename(&drive, &moved).unwrap();
        let again = choose(&laptop.db, &moved, || Ok(()));
        assert!(
            matches!(again, Err(VaultimeError::PickLeft(_))),
            "{again:?}"
        );
        assert_eq!(folder_of(&laptop), "");
    }

    #[test]
    fn split_store_never_plain() {
        let laptop = Pc::new("laptop");
        let picked = laptop.context.app_dir.join("Dropbox");
        pick(&laptop, &picked).unwrap();
        // Older settings without the note come back, and a new run finds
        // the key only quietly, while calls that may ask find no store.
        settings::set_setting(&laptop.db, SYNC_FOLDER_SEALED_SETTING, "").unwrap();
        key::forget_held(&laptop.db);
        assert_eq!(encryption(&laptop), Encryption::Open);
        let empty = laptop.context.app_dir.join("Other");
        fs::create_dir_all(&empty).unwrap();
        secure_storage::without_store_for_player(true);
        let chosen = choose(&laptop.db, &empty, || Ok(()));
        let left = leave(&laptop.db);
        secure_storage::without_store_for_player(false);
        assert!(chosen.is_err(), "{chosen:?}");
        assert!(left.is_err());
        assert_eq!(folder_of(&laptop), picked.to_string_lossy());
    }

    #[test]
    fn recovery_copy_problem_shown() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let picked = laptop.context.app_dir.join("Dropbox");
        let recovery = pick(&laptop, &picked).unwrap();
        desktop.act();
        sync_folder(&desktop, &picked);
        // The key opens, and the copy after it fails before it reaches the
        // folder, as where the folder of automatic backups is refused.
        open_with_recovery(&desktop.db, &recovery, || {
            Err(VaultimeError::Backup(
                "Vaultime may not open the folder for automatic backups".into(),
            ))
        })
        .unwrap();
        let problem = super::super::publish_problem(&desktop.db).unwrap_or_default();
        assert!(problem.contains("may not open"), "{problem}");
    }

    #[test]
    fn failing_store_picks_keyed_folder() {
        let laptop = Pc::new("laptop");
        let encrypted = laptop.context.app_dir.join("Nas");
        key::make(&root_in(&encrypted)).unwrap();
        // A store that does not answer, while no note names a key, still
        // picks a folder that needs none.
        secure_storage::fail_next(usize::MAX, true);
        let chosen = choose(&laptop.db, &encrypted, || Ok(()));
        secure_storage::fail_next(0, false);
        assert_eq!(chosen.unwrap().recovery_key, None);
        assert_eq!(folder_of(&laptop), encrypted.to_string_lossy());
        assert_eq!(encryption(&laptop), Encryption::Locked);
    }

    #[test]
    fn left_pick_blocks_ways_in() {
        let laptop = Pc::new("laptop");
        let drive = laptop.context.app_dir.join("Drive");
        stuck_pick(&laptop, &drive);
        // Chosen in a new run while the store is not there, which hides
        // that pick.
        key::forget_held(&laptop.db);
        secure_storage::without_store(true);
        let chosen = choose(&laptop.db, &drive, || Ok(()));
        secure_storage::without_store(false);
        chosen.unwrap();
        let state = state(&laptop);
        assert_eq!(
            (state.encryption, state.kept_key),
            (Encryption::Locked, KeptKey::LeftPick)
        );
        // The next settle removes it, also from the folder picked now.
        settle_left_pick(&laptop.db).unwrap();
        assert!(key::key_files(&root_in(&drive)).files.is_empty());
        assert_eq!(encryption(&laptop), Encryption::Plain);
    }

    #[test]
    fn recovery_note_names_folder() {
        let laptop = Pc::new("laptop");
        let picked = laptop.context.app_dir.join("Dropbox");
        let recovery = pick(&laptop, &picked).unwrap();
        let saved =
            save_recovery_key(&laptop.db, &laptop.context.app_dir.join("key"), &recovery).unwrap();
        let note = fs::read_to_string(&saved).unwrap();
        assert!(
            saved
                .extension()
                .is_some_and(|extension| extension == "txt")
        );
        assert!(note.contains(&recovery) && note.contains(&root_in(&picked).display().to_string()));
        assert!(
            save_recovery_key(
                &laptop.db,
                &laptop.context.app_dir.join("key.exe"),
                &recovery
            )
            .is_err()
        );
        let account = key::tests::fixed_recovery().display();
        assert!(
            save_recovery_key(&laptop.db, &laptop.context.app_dir.join("other"), &account).is_err()
        );
    }
}
