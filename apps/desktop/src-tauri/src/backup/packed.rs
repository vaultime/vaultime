// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! A backup as one file: the folder of a local backup in a zip archive, for
//! a device that saves and opens single files only, like a phone through its
//! file picker.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use log::warn;

use super::files::{
    create_archive, extract_archive, hash_file, holds_archive, resolve_backup_dir,
    resolve_manifest_file_path,
};
use super::manifest::{not_a_backup, read_manifest};
use super::{
    BACKUP_MANIFEST_FILE, LocalBackupSummary, cleanup_staging_dir, export_local_backup,
    import_local_backup,
};
use crate::AppContext;
use crate::assets::AssetManager;
use crate::constants::{BACKUP_FILE_STAGING_DIR, DATABASE_FILE};
use crate::db::connection::Database;
use crate::error::{Result, VaultimeError};

/// Writes a backup of everything into the archive `destination`.
pub fn export_backup_file(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    destination: &Path,
) -> Result<LocalBackupSummary> {
    let staging_dir = staging_dir(&app_context.app_dir)?;
    let packed =
        export_local_backup(db, asset_manager, app_context, &staging_dir).and_then(|summary| {
            create_archive(Path::new(&summary.backup_path), destination, |_| true).inspect_err(
                |_| {
                    let _ = fs::remove_file(destination);
                },
            )?;
            Ok(LocalBackupSummary {
                backup_path: destination.to_string_lossy().into_owned(),
                ..summary
            })
        });
    cleanup_staging_dir(&staging_dir);
    packed
}

/// Whether `path` is a backup file, not a backup folder or its manifest.
pub fn is_backup_file(path: &Path) -> bool {
    path.is_file() && path.file_name() != Some(OsStr::new(BACKUP_MANIFEST_FILE))
}

/// Where the history of backups says a restored backup came from: a backup
/// file by its name, as a phone reads a copy of its own, and a folder by
/// its path.
pub fn history_location(path: &Path, summary: &LocalBackupSummary) -> String {
    match path.file_name() {
        Some(name) if is_backup_file(path) => name.to_string_lossy().into_owned(),
        _ => summary.backup_path.clone(),
    }
}

/// Runs `read` on the backup at `path`, which is a backup folder, its
/// manifest or a backup file. A file is unpacked into a staging folder
/// first, which goes afterwards, and the summary names the file again.
pub fn unpacked(
    app_dir: &Path,
    path: &Path,
    read: impl FnOnce(&Path) -> Result<LocalBackupSummary>,
) -> Result<LocalBackupSummary> {
    if !is_backup_file(path) {
        return read(path);
    }
    if !holds_archive(path)? {
        return Err(not_a_backup());
    }
    let staging_dir = staging_dir(app_dir)?;
    let result =
        extract_archive(path, &staging_dir).and_then(|()| read(&backup_root(&staging_dir)));
    cleanup_staging_dir(&staging_dir);
    Ok(LocalBackupSummary {
        backup_path: path.to_string_lossy().into_owned(),
        ..result?
    })
}

/// Restores the backup at `path`, a backup folder, its manifest or a backup
/// file, `take_over` as in `import_local_backup`. Only the import runs
/// inside `importing`, as one that pauses tracking, while the backup, which
/// may lie on a slow drive or share, is unpacked or copied into staging
/// before.
pub fn restore(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    path: &Path,
    take_over: bool,
    importing: impl FnOnce(&dyn Fn() -> Result<LocalBackupSummary>) -> Result<LocalBackupSummary>,
) -> Result<LocalBackupSummary> {
    let import = |staged: &Path| {
        importing(&|| import_local_backup(db, asset_manager, app_context, staged, take_over))
    };
    if is_backup_file(path) {
        return unpacked(&app_context.app_dir, path, import);
    }
    let folder = resolve_backup_dir(path)?;
    let staging_dir = staging_dir(&app_context.app_dir)?;
    let result = copy_listed(&folder, &staging_dir).and_then(|()| import(&staging_dir));
    cleanup_staging_dir(&staging_dir);
    Ok(LocalBackupSummary {
        backup_path: folder.to_string_lossy().into_owned(),
        ..result?
    })
}

/// Copies the backup folder `from` with the files its manifest lists into
/// `to`. An image that is no regular file or does not read stays out, as a
/// restore goes on without one the backup lost, while one that reads and
/// does not get there, as on a full disk, stops the restore.
fn copy_listed(from: &Path, to: &Path) -> Result<()> {
    let manifest = read_manifest(from)?;
    let failed = |path: &Path, error: &std::io::Error| {
        VaultimeError::Backup(format!("could not copy {}: {error}", path.display()))
    };
    let listed = from.join(BACKUP_MANIFEST_FILE);
    fs::copy(&listed, to.join(BACKUP_MANIFEST_FILE)).map_err(|error| failed(&listed, &error))?;
    for file in &manifest.files {
        let source = resolve_manifest_file_path(from, &file.path)?;
        if !fs::symlink_metadata(&source).is_ok_and(|found| found.is_file()) {
            continue;
        }
        let target = resolve_manifest_file_path(to, &file.path)?;
        let copied = target
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| fs::copy(&source, &target));
        if let Err(error) = copied {
            if file.path == DATABASE_FILE || hash_file(&source).is_ok() {
                return Err(failed(&source, &error));
            }
            warn!("left out {}: {error}", source.display());
        }
    }
    Ok(())
}

/// Where an unpacked backup starts: the folder itself, or the one folder in
/// it, as a system zips a backup folder with its name.
fn backup_root(unpacked: &Path) -> PathBuf {
    if unpacked.join(BACKUP_MANIFEST_FILE).is_file() {
        return unpacked.to_path_buf();
    }
    let entries: Vec<_> = fs::read_dir(unpacked)
        .into_iter()
        .flatten()
        .flatten()
        .collect();
    match entries.as_slice() {
        [only] if only.path().is_dir() => only.path(),
        _ => unpacked.to_path_buf(),
    }
}

/// Clears what an earlier run left in the staging folder.
pub fn sweep(app_dir: &Path) {
    cleanup_staging_dir(&app_dir.join(BACKUP_FILE_STAGING_DIR));
}

/// A new folder of its own in the staging folder.
fn staging_dir(app_dir: &Path) -> Result<PathBuf> {
    let staging_dir = app_dir
        .join(BACKUP_FILE_STAGING_DIR)
        .join(uuid::Uuid::new_v4().to_string());
    fs::create_dir_all(&staging_dir).map_err(|error| {
        VaultimeError::Backup(format!(
            "failed to create {}: {error}",
            staging_dir.display()
        ))
    })?;
    Ok(staging_dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::inspect_local_backup;
    use crate::backup::testing::Pc;
    use crate::constants::{ASSET_CACHE_DIR, BACKUP_VERSION};
    use crate::db::repo::{games, sessions};

    /// A PC with one game, a session of it and its cover.
    fn played() -> Pc {
        let pc = Pc::new("file-pc");
        let game = pc.game("Velvet Static", None);
        pc.play(&game, 30);
        let covers = pc.context.app_dir.join(ASSET_CACHE_DIR).join(&game);
        fs::create_dir_all(&covers).unwrap();
        fs::write(covers.join("cover.png"), b"not really a png").unwrap();
        pc
    }

    fn inspect(pc: &Pc, file: &Path) -> Result<LocalBackupSummary> {
        pc.act();
        unpacked(&pc.context.app_dir, file, |dir| {
            inspect_local_backup(&pc.db, dir)
        })
    }

    /// Whether the staging folder holds nothing, or is gone.
    fn staging_is_empty(pc: &Pc) -> bool {
        fs::read_dir(pc.context.app_dir.join(BACKUP_FILE_STAGING_DIR))
            .map_or(true, |mut entries| entries.next().is_none())
    }

    #[test]
    fn backup_file_restores_its_contents() {
        let pc = played();
        let file = pc.context.app_dir.join("vaultime-backup.zip");
        let saved = export_backup_file(&pc.db, &pc.assets, &pc.context, &file).unwrap();
        assert_eq!(saved.backup_path, file.to_string_lossy());
        assert_eq!(history_location(&file, &saved), "vaultime-backup.zip");
        assert_eq!((saved.sessions_count, saved.asset_file_count), (1, 1));
        assert!(staging_is_empty(&pc));

        let seen = inspect(&pc, &file).unwrap();
        assert_eq!(seen.backup_id, saved.backup_id);
        assert_eq!(
            seen.backup_path, saved.backup_path,
            "the file, not its staging folder"
        );

        let game = games::list_all_games(&pc.db).unwrap().remove(0);
        games::delete_game(&pc.db, &game.id).unwrap();
        let restored = unpacked(&pc.context.app_dir, &file, |dir| {
            import_local_backup(&pc.db, &pc.assets, &pc.context, dir, false)
        })
        .unwrap();
        assert_eq!(restored.backup_path, saved.backup_path);
        assert_eq!(games::list_all_games(&pc.db).unwrap().len(), 1);
        assert_eq!(sessions::list_all_sessions(&pc.db).unwrap().len(), 1);
        assert!(staging_is_empty(&pc));
    }

    #[test]
    fn restore_reads_backup_first() {
        // A folder or a file on a slow share is read before the import,
        // which alone pauses tracking.
        let pc = played();
        let folder = pc.back_up();
        let file = pc.context.app_dir.join("vaultime-backup.zip");
        export_backup_file(&pc.db, &pc.assets, &pc.context, &file).unwrap();
        for path in [folder.join(BACKUP_MANIFEST_FILE), file] {
            let game = games::list_all_games(&pc.db).unwrap().remove(0);
            games::delete_game(&pc.db, &game.id).unwrap();
            let summary = restore(&pc.db, &pc.assets, &pc.context, &path, false, |import| {
                if is_backup_file(&path) {
                    fs::remove_file(&path).unwrap();
                } else {
                    fs::remove_dir_all(&folder).unwrap();
                }
                import()
            })
            .unwrap();
            assert_eq!(summary.asset_file_count, 1);
            // Where it was picked, not its copy.
            assert!(path.starts_with(&summary.backup_path), "{summary:?}");
            assert_eq!(sessions::list_all_sessions(&pc.db).unwrap().len(), 1);
            assert!(staging_is_empty(&pc));
        }
    }

    #[test]
    fn restore_leaves_out_lost_image() {
        // A backup folder that lost its image restores without it, and one
        // without its database says so.
        let pc = played();
        let folder = pc.back_up();
        let put_back = || {
            restore(&pc.db, &pc.assets, &pc.context, &folder, false, |import| {
                import()
            })
        };
        fs::remove_dir_all(folder.join(ASSET_CACHE_DIR)).unwrap();
        assert_eq!(put_back().unwrap().sessions_count, 1);
        fs::remove_file(folder.join(DATABASE_FILE)).unwrap();
        assert!(refusal(put_back()).contains("does not match its checksum"));
        assert!(staging_is_empty(&pc));
    }

    #[test]
    fn unwritten_image_stops_copy() {
        // The image reads and its copy fails, as on a full disk, here as a
        // folder takes its name.
        let pc = played();
        let folder = pc.back_up();
        let image = read_manifest(&folder)
            .unwrap()
            .files
            .into_iter()
            .find(|file| file.path != DATABASE_FILE)
            .unwrap();
        let staged = staging_dir(&pc.context.app_dir).unwrap();
        fs::create_dir_all(staged.join(&image.path)).unwrap();
        let failed = copy_listed(&folder, &staged).unwrap_err().to_string();
        assert!(failed.contains("could not copy"), "{failed}");
    }

    #[test]
    fn folder_read_in_place() {
        // A backup folder or its manifest file, picked by the player.
        let pc = played();
        let folder = pc.back_up();
        for path in [folder.clone(), folder.join(BACKUP_MANIFEST_FILE)] {
            let summary = inspect(&pc, &path).unwrap();
            assert_eq!(summary.backup_path, folder.to_string_lossy());
            assert_eq!(history_location(&path, &summary), summary.backup_path);
        }
    }

    #[test]
    fn zipped_named_folder_reads() {
        // A backup folder zipped with its own name as the top folder.
        let pc = played();
        let folder = pc.back_up();
        let file = pc.context.app_dir.join("zipped.zip");
        create_archive(folder.parent().unwrap(), &file, |_| true).unwrap();
        let summary = inspect(&pc, &file).unwrap();
        assert_eq!(summary.sessions_count, 1);
        assert!(staging_is_empty(&pc));
    }

    /// Zips the backup `folder` with its name as another tool does, with
    /// `separator` between names and the empty files and folders `extra`.
    fn zip_as_a_tool(folder: &Path, file: &Path, separator: &str, extra: &[String]) {
        use std::io::Write;
        let top = folder.file_name().unwrap().to_string_lossy().into_owned();
        let options = zip::write::SimpleFileOptions::default();
        let mut archive = zip::ZipWriter::new(fs::File::create(file).unwrap());
        for entry in walkdir::WalkDir::new(folder).min_depth(1) {
            let entry = entry.unwrap();
            if entry.file_type().is_file() {
                let relative = super::super::files::relative_path(folder, entry.path()).unwrap();
                let name = format!("{top}/{relative}").replace('/', separator);
                archive.start_file(name, options).unwrap();
                archive.write_all(&fs::read(entry.path()).unwrap()).unwrap();
            }
        }
        for name in extra {
            if name.ends_with(['/', '\\']) {
                archive.add_directory(name.as_str(), options).unwrap();
            } else {
                archive.start_file(name.as_str(), options).unwrap();
            }
        }
        archive.finish().unwrap();
    }

    #[test]
    fn tool_zipped_folder_reads() {
        // A backup folder zipped by PowerShell or the Finder.
        let pc = played();
        let folder = pc.back_up();
        let top = folder.file_name().unwrap().to_string_lossy().into_owned();
        let file = pc.context.app_dir.join("tool.zip");
        // PowerShell 5.1 writes `\` between names.
        zip_as_a_tool(&folder, &file, "\\", &[format!("{top}\\asset-cache\\")]);
        assert_eq!(inspect(&pc, &file).unwrap().asset_file_count, 1);
        assert!(staging_is_empty(&pc));
        // The Finder adds its metadata in a folder beside the backup.
        let metadata = [
            "__MACOSX/".to_owned(),
            format!("__MACOSX/{top}/._{BACKUP_MANIFEST_FILE}"),
        ];
        zip_as_a_tool(&folder, &file, "/", &metadata);
        assert_eq!(inspect(&pc, &file).unwrap().asset_file_count, 1);
        assert!(staging_is_empty(&pc));
    }

    /// What the page says of a file that holds no backup.
    const NOT_A_BACKUP: &str = "This is not a Vaultime backup.";

    /// What the page says of a refusal.
    fn refusal(result: Result<LocalBackupSummary>) -> String {
        result.err().unwrap().user_message()
    }

    #[test]
    fn non_backup_file_refused_cleanly() {
        // A file that is no zip or a zip that holds no backup.
        let pc = played();
        let photo = pc.context.app_dir.join("photo.jpg");
        let empty = pc.context.app_dir.join("empty.zip");
        fs::write(&photo, b"not a zip at all").unwrap();
        fs::write(&empty, b"").unwrap();
        for file in [&photo, &empty] {
            assert_eq!(refusal(inspect(&pc, file)), NOT_A_BACKUP);
            let restored = unpacked(&pc.context.app_dir, file, |dir| {
                import_local_backup(&pc.db, &pc.assets, &pc.context, dir, false)
            });
            assert_eq!(refusal(restored), NOT_A_BACKUP);
        }
        assert!(staging_is_empty(&pc));

        let notes = pc.context.app_dir.join("notes.zip");
        let folder = pc.context.app_dir.join("notes");
        fs::create_dir_all(folder.join("photos")).unwrap();
        fs::write(folder.join("photos").join("a.jpg"), b"a").unwrap();
        fs::write(folder.join("todo.txt"), b"b").unwrap();
        create_archive(&folder, &notes, |_| true).unwrap();
        assert_eq!(refusal(inspect(&pc, &notes)), NOT_A_BACKUP);
        assert!(staging_is_empty(&pc));
    }

    #[test]
    fn cut_backup_file_refused_cleanly() {
        let pc = played();
        let file = pc.context.app_dir.join("cut.zip");
        export_backup_file(&pc.db, &pc.assets, &pc.context, &file).unwrap();
        let bytes = fs::read(&file).unwrap();
        fs::write(&file, &bytes[..bytes.len() / 2]).unwrap();
        assert_eq!(refusal(inspect(&pc, &file)), NOT_A_BACKUP);
        assert!(staging_is_empty(&pc));
    }

    #[test]
    fn newer_backup_version_refused() {
        // The refusal names the backup as from a newer Vaultime.
        let pc = played();
        let folder = pc.back_up();
        let manifest = folder.join(BACKUP_MANIFEST_FILE);
        let current = format!("\"backup_version\": {BACKUP_VERSION}");
        let higher = format!("\"backup_version\": {}", BACKUP_VERSION + 1);
        let text = fs::read_to_string(&manifest).unwrap();
        assert!(text.contains(&current));
        fs::write(&manifest, text.replace(&current, &higher)).unwrap();
        let file = pc.context.app_dir.join("newer.zip");
        create_archive(&folder, &file, |_| true).unwrap();

        let refused = inspect(&pc, &file).err().unwrap().to_string();
        assert!(refused.contains("newer Vaultime"), "{refused}");
        assert!(staging_is_empty(&pc));
    }
}
