// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! A backup taken while the ledger lock is held and written after it, so a
//! folder that is slow or away holds up no merge, restore or upload.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use log::warn;
use walkdir::WalkDir;

use super::{
    Described, Images, LocalBackupManifest, LocalBackupSummary, copy_artwork, copy_hashed,
    create_dir, export_database_snapshot, put_manifest_in_place, remove_backup_dir,
    summary_from_manifest, write_passing_manifest,
};
use crate::AppContext;
use crate::assets::AssetManager;
use crate::constants::{ASSET_CACHE_DIR, BACKUP_SNAPSHOT_DIR, DATABASE_FILE};
use crate::db::connection::Database;
use crate::error::{Result, VaultimeError};
use crate::integrity;

/// What a backup holds, taken while the ledger lock is held: a copy of the
/// database, and the artwork as hard links, or as copies where links do not
/// work, in a folder of its own beside the artwork, with what its manifest
/// says. The links keep each image as it was, as an image only ever moves
/// into the artwork whole. A link is opened only while the artwork cannot
/// swap, to be read or deleted, see `files::LinkedRead`, as an image open
/// through it may count as open in the artwork, which a restore that swaps
/// the artwork trips over on Windows. The folder goes when this drops.
pub(crate) struct Taken {
    folder: PathBuf,
    described: Described,
    /// The key this PC signed with, which every restore replaces.
    key_id: Option<String>,
}

impl Taken {
    /// Takes what a backup of `db` and the artwork of `asset_manager` holds
    /// now, which `fingerprint` describes, read under the same lock, as the
    /// automatic backup at `sequence` in line. The caller holds the ledger
    /// lock, as a restore moves the ledger and swaps the artwork, and the
    /// artwork is linked while no image moves in.
    pub(crate) fn take(
        db: &Database,
        asset_manager: &AssetManager,
        app_context: &AppContext,
        fingerprint: String,
        sequence: u64,
    ) -> Result<Self> {
        let cache_dir = asset_manager.cache_dir();
        let described = Described::of(db, app_context, fingerprint, Some(sequence))?;
        let folder = snapshots(&app_context.app_dir).join(&described.backup_id);
        create_dir(&folder)?;
        let taken = Self {
            folder,
            described,
            key_id: integrity::ledger::key_id().ok(),
        };
        export_database_snapshot(db, &taken.folder.join(DATABASE_FILE))?;
        let _swap = crate::assets::swapping_cache();
        link_artwork(cache_dir, &taken.folder.join(ASSET_CACHE_DIR))?;
        Ok(taken)
    }

    /// The PC the backup names.
    pub(crate) fn device_id(&self) -> &str {
        &self.described.device_id
    }

    /// Whether this PC is still the PC this was taken as: no restore came
    /// between, which starts a new key and may make this PC continue as
    /// another one. The caller holds the ledger lock.
    pub(crate) fn still_this_pc(&self) -> bool {
        integrity::ledger::this_device().is_ok_and(|device| device == self.described.device_id)
            && integrity::ledger::key_id().ok() == self.key_id
    }

    /// Writes the backup into `destination_dir` as `<prefix>-<timestamp>`,
    /// by when it was taken, and links artwork that `previous_backup` holds
    /// unchanged from there, all but putting its manifest in place, which
    /// `Written::finish` does. Once, as the database moves into it. A backup
    /// that could not be written goes again.
    pub(crate) fn write(
        &self,
        destination_dir: &Path,
        prefix: &str,
        previous_backup: Option<&Path>,
    ) -> Result<Written> {
        let (backup_dir, manifest) =
            self.described
                .write_dir(destination_dir, prefix, |backup_dir| {
                    let staged = self.folder.join(DATABASE_FILE);
                    let database = backup_dir.join(DATABASE_FILE);
                    // A folder on another volume, like one the player picked, gets a copy.
                    if fs::rename(&staged, &database).is_err() {
                        copy_hashed(&staged, &database)?;
                    }
                    let artwork = copy_artwork(
                        &self.folder.join(ASSET_CACHE_DIR),
                        Images::Linked,
                        backup_dir,
                        previous_backup,
                    )?;
                    let manifest = self.described.manifest(backup_dir, artwork)?;
                    write_passing_manifest(backup_dir, &manifest)?;
                    Ok(manifest)
                })?;
        Ok(Written {
            backup_dir,
            manifest,
        })
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        let _swap = crate::assets::swapping_cache();
        if let Err(error) = fs::remove_dir_all(&self.folder)
            && error.kind() != ErrorKind::NotFound
        {
            warn!("could not clear {}: {error}", self.folder.display());
        }
    }
}

/// A backup written but for its manifest, which waits beside it under a
/// passing name, so the backup counts as unfinished until `finish`.
pub(crate) struct Written {
    backup_dir: PathBuf,
    manifest: LocalBackupManifest,
}

#[cfg(test)]
thread_local! {
    /// Runs on this thread as a backup is about to put its manifest in
    /// place, for tests of the locks it holds.
    pub(crate) static FINISHING: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

impl Written {
    /// Puts the manifest in place, which makes the backup whole, or deletes
    /// the backup when that fails.
    pub(crate) fn finish(self) -> Result<LocalBackupSummary> {
        #[cfg(test)]
        if let Some(meanwhile) = FINISHING.with(std::cell::RefCell::take) {
            meanwhile();
        }
        if let Err(error) = put_manifest_in_place(&self.backup_dir) {
            self.discard();
            return Err(error);
        }
        Ok(summary_from_manifest(&self.manifest, &self.backup_dir))
    }

    /// Deletes the backup, which no longer counts.
    pub(crate) fn discard(self) {
        remove_backup_dir(&self.backup_dir);
    }
}

/// Links every image of the artwork at `cache_dir` into `folder`, or copies
/// it where links do not work, as on FAT, never a thumbnail or colors, which
/// no backup holds. An image deleted meanwhile is left out.
fn link_artwork(cache_dir: &Path, folder: &Path) -> Result<()> {
    if !cache_dir.exists() {
        return Ok(());
    }
    let failed = |error: &dyn std::fmt::Display| {
        VaultimeError::Backup(format!(
            "failed to take the artwork {} for a backup: {error}",
            cache_dir.display()
        ))
    };
    for entry in WalkDir::new(cache_dir).min_depth(1) {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error)
                if error.io_error().map(std::io::Error::kind) == Some(ErrorKind::NotFound) =>
            {
                continue;
            }
            Err(error) => return Err(failed(&error)),
        };
        let relative = entry
            .path()
            .strip_prefix(cache_dir)
            .map_err(|error| failed(&error))?;
        let target = folder.join(relative);
        if entry.file_type().is_dir() {
            create_dir(&target)?;
            continue;
        }
        if crate::assets::art::is_derived(entry.path()) {
            continue;
        }
        if let Some(parent) = target.parent() {
            create_dir(parent)?;
        }
        let linked = fs::hard_link(entry.path(), &target).or_else(|refused| {
            if refused.kind() != ErrorKind::NotFound {
                note_links_refused(&refused);
            }
            fs::copy(entry.path(), &target).map(|_| ())
        });
        match linked {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(failed(&error)),
            _ => {}
        }
    }
    Ok(())
}

/// Whether the artwork took no hard link in this run.
static LINKS_REFUSED: AtomicBool = AtomicBool::new(false);

/// Says once per run that the artwork takes no hard links, as Android's
/// rules for app data may refuse them, so backups copy it while the ledger
/// lock is held.
fn note_links_refused(error: &std::io::Error) {
    if !LINKS_REFUSED.swap(true, Ordering::Relaxed) {
        warn!("the artwork takes no hard links, so backups copy it: {error}");
    }
}

/// Where backups take what they hold beside the artwork in the data folder
/// at `app_dir`, each in a folder of its own.
fn snapshots(app_dir: &Path) -> PathBuf {
    app_dir.join(BACKUP_SNAPSHOT_DIR)
}

/// Clears what a backup that was cut short took beside the artwork in the
/// data folder at `app_dir`, at a start, before any backup runs.
pub(super) fn sweep(app_dir: &Path) {
    let folder = snapshots(app_dir);
    let _swap = crate::assets::swapping_cache();
    if let Err(error) = fs::remove_dir_all(&folder)
        && error.kind() != ErrorKind::NotFound
    {
        warn!("could not clear {}: {error}", folder.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::testing::Pc;

    #[test]
    fn start_clears_cut_short_take() {
        let pc = Pc::new("desktop");
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let taken = {
            let _ledger = crate::backup::ledger_moves(&pc.db);
            let fingerprint =
                crate::backup::fingerprint::of_backup(&pc.db, pc.assets.cache_dir()).unwrap();
            Taken::take(&pc.db, &pc.assets, &pc.context, fingerprint, 1).unwrap()
        };
        let folder = taken.folder.clone();
        // Vaultime ends while the backup writes, so nothing clears it.
        std::mem::forget(taken);
        assert!(folder.join(DATABASE_FILE).is_file());
        sweep(&pc.context.app_dir);
        assert!(!folder.exists());
    }

    #[test]
    fn swap_goes_on_beside_backup() {
        // What was taken stays as it was while a restore swaps the artwork.
        let pc = Pc::new("desktop");
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let art = pc.assets.cache_dir().join(&game);
        fs::create_dir_all(&art).unwrap();
        fs::write(art.join("cover.jpg"), b"cover").unwrap();
        fs::write(art.join("cover.thumb.jpg"), b"thumbnail").unwrap();
        let taken = take(&pc);
        let linked = taken.folder.join(ASSET_CACHE_DIR).join(&game);
        assert!(!linked.join("cover.thumb.jpg").exists());

        let folder = pc.context.app_dir.join("nas");
        fs::create_dir_all(&folder).unwrap();
        let written = std::thread::scope(|scope| {
            // A restore swaps the artwork while the backup is written.
            let swapping = crate::assets::swapping_cache();
            let (events, event) = std::sync::mpsc::channel();
            let (taken, folder) = (&taken, &folder);
            let writing = scope.spawn(move || {
                let waits = events.clone();
                crate::assets::SWAP_WAITING.with(|hook| {
                    *hook.borrow_mut() = Some(Box::new(move || {
                        let _ = waits.send(false);
                    }));
                });
                let written = taken.write(folder, "vaultime-auto", None);
                let _ = events.send(true);
                written
            });
            // No image is open by any link while it swaps, which a file
            // system that counts one open through a link in every folder
            // that links it would refuse.
            let read_first = event.recv().unwrap();
            assert!(
                !read_first,
                "the backup read an image while the artwork swapped"
            );
            let aside = pc.context.app_dir.join("previous-artwork");
            fs::rename(pc.assets.cache_dir(), &aside).unwrap();
            fs::create_dir_all(pc.assets.cache_dir()).unwrap();
            fs::remove_dir_all(&aside).unwrap();
            drop(swapping);
            writing.join().unwrap().unwrap()
        });
        let backup = written.backup_dir.clone();
        assert!(!backup.join(crate::backup::BACKUP_MANIFEST_FILE).exists());
        let summary = written.finish().unwrap();
        assert_eq!(summary.sessions_count, 1);
        assert_eq!(summary.asset_file_count, 1);
        let staging = taken.folder.clone();
        drop(taken);
        assert!(!staging.exists());
        crate::backup::import_local_backup(&pc.db, &pc.assets, &pc.context, &backup, false)
            .unwrap();
        assert_eq!(fs::read(art.join("cover.jpg")).unwrap(), b"cover");
    }

    fn take(pc: &Pc) -> Taken {
        let _ledger = crate::backup::ledger_moves(&pc.db);
        let fingerprint =
            crate::backup::fingerprint::of_backup(&pc.db, pc.assets.cache_dir()).unwrap();
        Taken::take(&pc.db, &pc.assets, &pc.context, fingerprint, 1).unwrap()
    }

    fn names_in(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn failed_backup_leaves_nothing_behind() {
        // A backup that could not be written and one that could not be finished.
        let pc = Pc::new("desktop");
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let folder = pc.context.app_dir.join("nas");
        fs::create_dir_all(&folder).unwrap();

        let lost_its_database = take(&pc);
        fs::remove_file(lost_its_database.folder.join(DATABASE_FILE)).unwrap();
        assert!(
            lost_its_database
                .write(&folder, "vaultime-auto", None)
                .is_err()
        );
        assert!(names_in(&folder).is_empty());

        let written = take(&pc).write(&folder, "vaultime-auto", None).unwrap();
        let mut passing = written.backup_dir.join(crate::backup::BACKUP_MANIFEST_FILE);
        passing.as_mut_os_string().push(crate::backup::PARTIAL);
        fs::remove_file(passing).unwrap();
        assert!(written.finish().is_err());
        assert!(names_in(&folder).is_empty());
    }

    #[test]
    fn never_writes_into_existing_folder() {
        // A folder of the backup's own name is there already.
        let pc = Pc::new("desktop");
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let folder = pc.context.app_dir.join("nas");
        let taken = take(&pc);
        let name = format!(
            "vaultime-auto-{}",
            crate::backup::compact_timestamp(&taken.described.created_at)
        );
        // Another PC that shares the folder started its own at that moment.
        let theirs = folder.join(&name);
        fs::create_dir_all(&theirs).unwrap();
        fs::write(theirs.join(DATABASE_FILE), b"theirs").unwrap();

        assert!(taken.write(&folder, "vaultime-auto", None).is_err());
        assert_eq!(names_in(&folder), [name]);
        assert_eq!(names_in(&theirs), [DATABASE_FILE]);
        assert_eq!(fs::read(theirs.join(DATABASE_FILE)).unwrap(), b"theirs");
    }
}
