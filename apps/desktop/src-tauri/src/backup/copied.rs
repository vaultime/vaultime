// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! A data folder copied from another machine, which the binding's marker
//! tells. Its key stayed in that machine's credential store, so it goes on
//! as a new device that holds the old PC's history as that PC's: its
//! database is saved as a backup, and a fresh one restores that backup with
//! the takeover off. Pairings belong to the install and stay behind, and
//! the old PC's key files go, as no other device may sign with its key.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use log::{info, warn};

use super::manifest::{checks_out, read_manifest};
use crate::AppContext;
use crate::assets::AssetManager;
use crate::constants::{
    AUTO_BACKUP_DIR, COPIED_BACKUP_PREFIX, DATABASE_FILE, DEVICE_ID_FILE, DEVICE_KEY_FILE,
    DEVICE_KEY_PASSING_FILE, DEVICE_KEY_PREVIOUS_FILE, DEVICE_KEYS_FILE, PAIRING_DIR,
    SYNC_PUBLISHED_FILE,
};
use crate::db::connection::Database;
use crate::error::{Result, VaultimeError};
use crate::integrity::ledger::{self, CopiedFrom};
use crate::pairing::pins::PINS_FILE;

/// What a copy keeps of the install it came from beside its name, set aside
/// with `.copied` added, as pairings, the list of keys and the record of the
/// backups it put into the sync folder belong to that install.
const SET_ASIDE: [&str; 4] = [
    DEVICE_KEYS_FILE,
    PINS_FILE,
    PAIRING_DIR,
    SYNC_PUBLISHED_FILE,
];

/// The key files of an older Vaultime or of a machine without a store,
/// which hold the old PC's private keys, each also as a write that went
/// down before its move left it staged, see `ledger::staged_path`, and the
/// key of a first start whose removal after its move into the store failed.
/// They go before the binding names the new key, as a key file the binding
/// does not name would read as an older Vaultime's key after a downgrade.
const KEY_FILES: [&str; 3] = [
    DEVICE_KEY_FILE,
    DEVICE_KEY_PREVIOUS_FILE,
    DEVICE_KEY_PASSING_FILE,
];

/// Turns the copied data folder at `app_dir`, whose device id file names
/// `device_id`, into a new device, before its database opens. Saves the
/// copied database as a backup, notes that in the binding, removes the
/// database and sets aside what belongs to the old install, then gives the
/// PC a new id and key. Each step goes on where a start that went down left
/// it. Returns the new id. The backup comes in once the database opened,
/// see `restore_copy`.
pub fn convert(app_dir: &Path, device_id: &str, assets: &AssetManager) -> Result<String> {
    let from = if let Some(from) = ledger::copied_from()? {
        from
    } else {
        let from = save_copy(app_dir, device_id, assets)?;
        ledger::note_copying(app_dir, &from)?;
        from
    };
    let db_path = app_dir.join(DATABASE_FILE);
    for path in [
        db_path.clone(),
        db_path.with_extension("db-wal"),
        db_path.with_extension("db-shm"),
    ] {
        remove(&path)?;
    }
    for name in SET_ASIDE {
        set_aside(&app_dir.join(name))?;
    }
    for name in KEY_FILES {
        let path = app_dir.join(name);
        ledger::remove_durably(&ledger::staged_path(&path))?;
        ledger::remove_durably(&path)?;
    }
    // A start that went down after the new id kept it.
    let id = if device_id == from.device_id {
        uuid::Uuid::new_v4().to_string()
    } else {
        device_id.to_owned()
    };
    ledger::replace_file(&app_dir.join(DEVICE_ID_FILE), &id).map_err(|error| {
        VaultimeError::Integrity(format!("failed to write the new device id: {error}"))
    })?;
    ledger::begin_as_copy(app_dir, &id, from)?;
    info!("this copied data folder goes on as the new device {id}");
    Ok(id)
}

/// Saves the copied database of `device_id` as a backup in the data
/// folder's own folder for automatic backups, which no other machine
/// shares, with where that PC's own ledger stood.
fn save_copy(app_dir: &Path, device_id: &str, assets: &AssetManager) -> Result<CopiedFrom> {
    let db_path = app_dir.join(DATABASE_FILE);
    if !db_path.try_exists().unwrap_or(true) {
        return Ok(CopiedFrom {
            device_id: device_id.to_owned(),
            head: None,
            backup: None,
            restored: false,
        });
    }
    let db = Database::open(&db_path)?;
    let context = AppContext {
        app_dir: app_dir.to_owned(),
        device_id: device_id.to_owned(),
        app_version: env!("CARGO_PKG_VERSION").to_owned(),
    };
    let folder = app_dir.join(AUTO_BACKUP_DIR);
    fs::create_dir_all(&folder).map_err(|error| {
        VaultimeError::Backup(format!("could not make {}: {error}", folder.display()))
    })?;
    let head = db.with_conn(|conn| ledger::backup_head(conn, device_id))?;
    let saved = super::export_backup_to(
        &db,
        assets,
        &context,
        &folder,
        COPIED_BACKUP_PREFIX,
        None,
        None,
    )?;
    let backup = PathBuf::from(&saved.backup_path);
    if !checks_out(&backup) {
        return Err(VaultimeError::Backup(
            "the backup of the copied data folder does not read back whole".into(),
        ));
    }
    Ok(CopiedFrom {
        device_id: device_id.to_owned(),
        head,
        backup: Some(saved.backup_path),
        restored: false,
    })
}

/// Restores the backup of the copied data folder this PC came from with the
/// takeover off, once its new database opened, unless its ledger notes
/// that restore already. The start waits for it, so no play recorded here
/// meanwhile goes with the database it replaces. A backup the player moved
/// away, as the start's message offers when the restore keeps failing,
/// leaves the PC without that play, which a restore or merge brings later.
pub fn restore_copy(db: &Database, assets: &AssetManager, context: &AppContext) -> Result<()> {
    let Some(from) = ledger::copied_from()?.filter(|from| !from.restored) else {
        return Ok(());
    };
    if let Some(backup) = &from.backup {
        let path = Path::new(backup);
        if path.try_exists().map_err(|error| {
            VaultimeError::Backup(format!("could not read {}: {error}", path.display()))
        })? {
            let backup_id = read_manifest(path)?.backup_id;
            if !db.with_conn(|conn| ledger::notes_restore_of(conn, &backup_id))? {
                super::import_local_backup(db, assets, context, path, false)?;
                info!(
                    "restored the play of the copied data folder of {}",
                    from.device_id
                );
            }
        } else {
            warn!(
                "the backup of the copied data folder of {} is gone, so this PC goes on without its play",
                from.device_id
            );
        }
    }
    ledger::note_copy_restored()
}

/// Where the backup of the copied data folder waits to come in, for the
/// start, which reads the key first, and its message when that restore
/// fails.
pub fn waiting_copy() -> Option<String> {
    ledger::copied_from()
        .ok()
        .flatten()
        .filter(|from| !from.restored)
        .and_then(|from| from.backup)
}

fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(VaultimeError::Backup(format!(
            "could not remove {}: {error}",
            path.display()
        ))),
    }
}

/// Moves the file or folder at `path` aside with `.copied` added, over one
/// an earlier copy left there.
fn set_aside(path: &Path) -> Result<()> {
    if !path.try_exists().unwrap_or(true) {
        return Ok(());
    }
    let mut aside = path.as_os_str().to_owned();
    aside.push(".copied");
    let aside = PathBuf::from(aside);
    let cleared = if aside.is_dir() {
        fs::remove_dir_all(&aside)
    } else {
        fs::remove_file(&aside)
    };
    if let Err(error) = cleared
        && error.kind() != ErrorKind::NotFound
    {
        warn!("{} stays: {error}", aside.display());
    }
    fs::rename(path, &aside).map_err(|error| {
        VaultimeError::Backup(format!("could not set {} aside: {error}", path.display()))
    })
}
