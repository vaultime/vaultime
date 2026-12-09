// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The signpost for Vaultime 0.7, which reads only plain backups and skips
//! every other folder, so a PC that moved to sealed backups would vanish
//! from it without a word. While the sync folder holds plain backups of
//! another PC, a PC that seals keeps in its old plain folder a backup of a
//! version no Vaultime takes, with an empty database: 0.7 lists it and
//! refuses to merge it with its message to update, and later versions skip
//! it. It names only the PC's id, which the other PC's plain backups hold
//! already, and goes once no plain backup of another PC is left.

use std::fs;
use std::io::Write;
use std::path::Path;

use log::{info, warn};

use super::{backups_in, is_link, newest_plain, pc_folder, put_file, remove, sync_folder};
use crate::assets::is_plain_name;
use crate::backup::{
    BACKUP_MANIFEST_FILE, LocalBackupManifest, compact_timestamp, create_dir, read_manifest,
};
use crate::constants::{AUTO_BACKUP_PREFIX, DATABASE_FILE, SYNC_SIGNPOST_BACKUP_VERSION};
use crate::error::{Result, VaultimeError};

/// Whether `manifest` is that of a signpost.
pub(super) fn is_signpost(manifest: &LocalBackupManifest) -> bool {
    manifest.backup_version == SYNC_SIGNPOST_BACKUP_VERSION
}

/// Settles the plain folder of `device_id` in the sync folder at `root`
/// once its backup went in sealed: its plain backups go, and a signpost
/// takes their place while plain backups of another PC remain.
pub(super) fn settle(root: &Path, device_id: &str, app_version: &str) {
    let Ok(own) = pc_folder(root, device_id) else {
        return;
    };
    if is_link(&own) || !own.is_dir() {
        return;
    }
    if !plain_backups_of_others(root, device_id) {
        info!("the plain backups of this PC go from the sync folder");
        remove(&own);
    } else if !holds_only_a_signpost(&own) {
        info!("the plain backups of this PC give way to a signpost for Vaultime 0.7");
        if let Err(error) = write(&own, device_id, app_version) {
            warn!("could not leave a signpost in the sync folder: {error}");
        }
    }
}

/// Whether the sync folder at `root` holds plain backups of a PC other than
/// `device_id`.
pub(super) fn plain_backups_of_others(root: &Path, device_id: &str) -> bool {
    fs::read_dir(root)
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .any(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            name != device_id
                && is_plain_name(&name)
                && newest_plain(&entry.path(), &name).is_some()
        })
}

fn holds_only_a_signpost(own: &Path) -> bool {
    let backups = backups_in(own);
    fs::read_dir(own).map_or(0, Iterator::count) == 1
        && backups.len() == 1
        && read_manifest(&backups[0]).is_ok_and(|manifest| is_signpost(&manifest))
}

/// Empties `own` and writes the signpost of `device_id` into it, dated now,
/// when the PC moved, with the manifest last as every backup.
fn write(own: &Path, device_id: &str, app_version: &str) -> Result<()> {
    for entry in fs::read_dir(own).into_iter().flatten().flatten() {
        remove(&entry.path());
    }
    let created_at = crate::integrity::now_timestamp();
    let dir = own.join(format!(
        "{AUTO_BACKUP_PREFIX}-{}",
        compact_timestamp(&created_at)
    ));
    create_dir(&dir)?;
    put_file(&dir, DATABASE_FILE, |_| Ok(()))?;
    let manifest = LocalBackupManifest {
        backup_id: uuid::Uuid::new_v4().to_string(),
        backup_version: SYNC_SIGNPOST_BACKUP_VERSION,
        created_at,
        app_version: app_version.to_owned(),
        source_device_id: device_id.to_owned(),
        schema_migrations: Vec::new(),
        overall_checksum: String::new(),
        games_count: 0,
        sessions_count: 0,
        assets_count: 0,
        files: Vec::new(),
        fingerprint: None,
        ledger_heads: None,
        sequence: None,
    };
    let json = serde_json::to_vec_pretty(&manifest)
        .map_err(|error| VaultimeError::Backup(error.to_string()))?;
    put_file(&dir, BACKUP_MANIFEST_FILE, |out| {
        out.write_all(&json).map_err(|error| {
            VaultimeError::Backup(format!("could not write the signpost: {error}"))
        })
    })?;
    sync_folder(own)
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::super::FolderStorage;
    use super::super::picking::{self, Encryption};
    use super::super::tests::{back_up, played, sync_folder};
    use super::*;
    use crate::backup::testing::Pc;

    /// The backup version Vaultime 0.7.0 and 0.7.1 take, and nothing else.
    const VERSION_OF_0_7: u32 = 1;

    /// The manifest as Vaultime 0.7 reads it, every field of which it needs.
    #[derive(Deserialize)]
    #[expect(dead_code, reason = "only that it reads matters")]
    struct ManifestOf07 {
        backup_id: String,
        backup_version: u32,
        created_at: String,
        app_version: String,
        source_device_id: String,
        schema_migrations: Vec<String>,
        overall_checksum: String,
        games_count: i64,
        sessions_count: i64,
        assets_count: i64,
        files: Vec<serde_json::Value>,
    }

    fn copy(pc: &Pc) {
        super::super::publish(&pc.db, &back_up(pc)).unwrap();
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// A folder of plain backups of the laptop and the desktop, as Vaultime
    /// 0.7 wrote them.
    fn plain_folder(laptop: &Pc, desktop: &Pc) -> std::path::PathBuf {
        let picked = laptop.context.app_dir.join("Dropbox");
        let root = sync_folder(laptop, &picked);
        sync_folder(desktop, &picked);
        for pc in [laptop, desktop] {
            played(pc);
            copy(pc);
        }
        assert_eq!(backups_in(&root.join("laptop")).len(), 1);
        root
    }

    #[test]
    fn signpost_for_0_7() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let root = plain_folder(&laptop, &desktop);
        laptop.act();
        picking::encrypt(&laptop.db, || Ok(())).unwrap();
        copy(&laptop);

        // What 0.7 reads of the laptop now: one backup it lists and refuses.
        let own = root.join("laptop");
        let [signpost] = names(&own).try_into().unwrap();
        assert!(signpost.starts_with(&format!("{AUTO_BACKUP_PREFIX}-")));
        let backup = own.join(&signpost);
        assert_eq!(names(&backup), [BACKUP_MANIFEST_FILE, DATABASE_FILE]);
        assert_eq!(fs::metadata(backup.join(DATABASE_FILE)).unwrap().len(), 0);
        let text = fs::read_to_string(backup.join(BACKUP_MANIFEST_FILE)).unwrap();
        let read: ManifestOf07 = serde_json::from_str(&text).unwrap();
        assert_eq!(read.source_device_id, "laptop");
        assert_ne!(read.backup_version, VERSION_OF_0_7);
        assert!(uuid::Uuid::parse_str(&read.backup_id).is_ok());

        // It stays as it is while the desktop's plain backups do.
        copy(&laptop);
        assert_eq!(names(&own), std::slice::from_ref(&signpost));
        // This version skips it.
        desktop.act();
        assert_eq!(
            picking::key_state(&desktop.db).unwrap().unwrap().encryption,
            Encryption::Locked
        );
        let pcs = super::super::list_pcs(&desktop.db).unwrap();
        let read: Vec<&str> = pcs.iter().map(|pc| pc.device_id.as_str()).collect();
        assert_eq!(read, ["desktop"]);

        // Once the desktop seals too, no plain backup is left, nor a signpost.
        let laptop_keys = super::super::key::held(&laptop.db, super::super::key::Reading::Player);
        let Ok(super::super::key::Held::Keys(keys)) = laptop_keys else {
            panic!("no key");
        };
        super::super::key::keep(&desktop.db, keys).unwrap();
        copy(&desktop);
        assert!(!root.join("desktop").exists());
        laptop.act();
        copy(&laptop);
        assert!(!own.exists());
        assert_eq!(super::super::list_pcs(&laptop.db).unwrap().len(), 2);
    }

    #[test]
    fn own_plain_backups_go() {
        let laptop = Pc::new("laptop");
        let root = sync_folder(&laptop, &laptop.context.app_dir.join("Dropbox"));
        played(&laptop);
        copy(&laptop);
        assert!(root.join("laptop").is_dir());
        picking::encrypt(&laptop.db, || Ok(())).unwrap();
        assert!(
            picking::encrypt(&laptop.db, || Ok(())).is_err(),
            "encrypted already"
        );
        copy(&laptop);
        assert!(!root.join("laptop").exists());
        assert_eq!(super::super::list_pcs(&laptop.db).unwrap().len(), 1);
    }

    #[test]
    fn delete_plain_of_another_pc() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let root = plain_folder(&laptop, &desktop);
        laptop.act();
        let refused = super::super::delete_plain(&laptop.db, "desktop").unwrap_err();
        assert!(refused.to_string().contains("not encrypted"), "{refused}");
        picking::encrypt(&laptop.db, || Ok(())).unwrap();
        copy(&laptop);
        let pcs = super::super::list_pcs(&laptop.db).unwrap();
        let storage: Vec<(&str, FolderStorage)> = pcs
            .iter()
            .map(|pc| (pc.device_id.as_str(), pc.storage))
            .collect();
        assert_eq!(
            storage,
            [
                ("desktop", FolderStorage::Plain),
                ("laptop", FolderStorage::Sealed)
            ]
        );

        assert!(super::super::delete_plain(&laptop.db, "laptop").is_err());
        super::super::delete_plain(&laptop.db, "desktop").unwrap();
        assert!(!root.join("desktop").exists());
        assert!(super::super::delete_plain(&laptop.db, "desktop").is_err());
        copy(&laptop);
        assert!(
            !root.join("laptop").exists(),
            "its signpost went with the last plain backup"
        );
    }
}
