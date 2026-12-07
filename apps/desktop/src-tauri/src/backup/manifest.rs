// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::files::{
    compute_overall_checksum, hash_file, is_artwork_path, resolve_manifest_file_path, sync_dir,
    sync_written,
};
use super::{BACKUP_MANIFEST_FILE, BackupFileEntry, LocalBackupManifest, PARTIAL};
use crate::constants::{BACKUP_VERSION, DATABASE_FILE};
use crate::error::{Result, VaultimeError};
use log::{info, warn};
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

/// Writes the manifest, which makes the backup count as whole, so it goes
/// last and through a passing file that reached the disk first: a power cut
/// leaves the whole manifest or none, and never one ahead of the files it
/// lists, which `copy_hashed` and the snapshot wrote to the disk already.
/// The folder that holds the backup's own goes to the disk too, so a power
/// cut never takes the backup's name.
pub(super) fn write_manifest(backup_dir: &Path, manifest: &LocalBackupManifest) -> Result<()> {
    write_passing_manifest(backup_dir, manifest)?;
    put_manifest_in_place(backup_dir)
}

/// The first half of `write_manifest`: the manifest under its passing name,
/// on the disk with the names of the files it lists.
pub(super) fn write_passing_manifest(
    backup_dir: &Path,
    manifest: &LocalBackupManifest,
) -> Result<()> {
    let manifest_json = serde_json::to_string_pretty(manifest).map_err(|error| {
        VaultimeError::Backup(format!("failed to serialize backup manifest: {error}"))
    })?;
    let passing = passing_manifest(backup_dir);
    let written = sync_dir(backup_dir)
        .and_then(|()| File::create(&passing))
        .and_then(|mut file| {
            file.write_all(manifest_json.as_bytes())?;
            sync_written(&file)
        });
    if written.is_err() {
        let _ = fs::remove_file(&passing);
    }
    written.map_err(|error| manifest_failed(backup_dir, &error))
}

/// The second half of `write_manifest`: the manifest under its name, which
/// makes the backup whole, and the name of the backup's own folder in the
/// folder that holds it, both on the disk.
pub(super) fn put_manifest_in_place(backup_dir: &Path) -> Result<()> {
    fs::rename(
        passing_manifest(backup_dir),
        backup_dir.join(BACKUP_MANIFEST_FILE),
    )
    .and_then(|()| sync_dir(backup_dir))
    .and_then(|()| backup_dir.parent().map_or(Ok(()), sync_dir))
    .map_err(|error| manifest_failed(backup_dir, &error))
}

fn passing_manifest(backup_dir: &Path) -> std::path::PathBuf {
    backup_dir.join(format!("{BACKUP_MANIFEST_FILE}{PARTIAL}"))
}

fn manifest_failed(backup_dir: &Path, error: &std::io::Error) -> VaultimeError {
    VaultimeError::Backup(format!(
        "failed to write backup manifest {}: {error}",
        backup_dir.join(BACKUP_MANIFEST_FILE).display()
    ))
}

/// Whether the backup in `backup_dir` would restore, as far as its manifest
/// and its database tell: a manifest of a version this one reads, whose
/// checksum matches the files it lists, and the database it lists intact.
/// Its images are checked by the restore, which leaves out a damaged one.
pub(super) fn checks_out(backup_dir: &Path) -> bool {
    let Ok(manifest) = read_manifest(backup_dir) else {
        return false;
    };
    let database_intact = manifest
        .files
        .iter()
        .find(|file| file.path == DATABASE_FILE)
        .is_some_and(|database| {
            resolve_manifest_file_path(backup_dir, &database.path)
                .is_ok_and(|path| is_intact(&path, database))
        });
    (1..=BACKUP_VERSION).contains(&manifest.backup_version)
        && database_intact
        && manifest.overall_checksum
            == compute_overall_checksum(
                &manifest.backup_id,
                &manifest.created_at,
                &manifest.app_version,
                &manifest.source_device_id,
                &manifest.schema_migrations,
                &manifest.files,
            )
}

/// Reads and checks the manifest. Returns it with the artwork files that
/// passed their check.
pub(super) fn load_and_validate_manifest(
    backup_dir: &Path,
) -> Result<(LocalBackupManifest, Vec<String>)> {
    let manifest = read_manifest(backup_dir)?;

    if manifest.backup_version > BACKUP_VERSION {
        return Err(VaultimeError::Refused(format!(
            "this backup was made by a newer Vaultime version (backup version {}). Update Vaultime and try again.",
            manifest.backup_version
        )));
    }
    if manifest.backup_version == 0 {
        return Err(VaultimeError::Refused(
            "unsupported backup version 0".into(),
        ));
    }
    if uuid::Uuid::parse_str(&manifest.backup_id).is_err() {
        return Err(VaultimeError::Refused(
            "backup manifest has an invalid backup id".into(),
        ));
    }

    let artwork = validate_manifest_files(backup_dir, &manifest)?;
    let expected_checksum = compute_overall_checksum(
        &manifest.backup_id,
        &manifest.created_at,
        &manifest.app_version,
        &manifest.source_device_id,
        &manifest.schema_migrations,
        &manifest.files,
    );

    if manifest.overall_checksum != expected_checksum {
        return Err(VaultimeError::Refused(
            "backup manifest checksum does not match the file inventory".into(),
        ));
    }

    Ok((manifest, artwork))
}

/// What a restore says of a folder or a file that holds no backup.
pub(super) fn not_a_backup() -> VaultimeError {
    VaultimeError::Refused("This is not a Vaultime backup.".into())
}

/// Reads the manifest in `backup_dir` without checking the files it lists.
pub(super) fn read_manifest(backup_dir: &Path) -> Result<LocalBackupManifest> {
    let manifest_path = backup_dir.join(BACKUP_MANIFEST_FILE);
    let manifest_json = fs::read_to_string(&manifest_path).map_err(|error| {
        warn!("no backup manifest at {}: {error}", manifest_path.display());
        not_a_backup()
    })?;
    serde_json::from_str(&manifest_json).map_err(|error| {
        VaultimeError::Refused(format!(
            "failed to parse backup manifest {}: {error}",
            manifest_path.display()
        ))
    })
}

/// Checks the listed files. The database must be listed and intact. Artwork
/// that fails its check is left out with a warning, so one damaged cover
/// does not block a restore, and artwork that is missing is left out, as a
/// backup from the cloud is merged without its images. Only regular files
/// count, never links, and anything the manifest does not list is ignored.
fn validate_manifest_files(
    backup_dir: &Path,
    manifest: &LocalBackupManifest,
) -> Result<Vec<String>> {
    if !manifest.files.iter().any(|file| file.path == DATABASE_FILE) {
        return Err(VaultimeError::Refused(
            "backup manifest does not list the database".into(),
        ));
    }
    let mut artwork = Vec::new();
    let mut missing = 0;
    for file in &manifest.files {
        let resolved_path = resolve_manifest_file_path(backup_dir, &file.path)?;
        let intact = is_intact(&resolved_path, file);
        if file.path == DATABASE_FILE {
            if !intact {
                return Err(VaultimeError::Refused(
                    "the backup database does not match its checksum".into(),
                ));
            }
        } else if !intact && fs::symlink_metadata(&resolved_path).is_err() {
            missing += 1;
        } else if !intact {
            warn!("left out backup file {} that failed its check", file.path);
        } else if is_artwork_path(&file.path) {
            artwork.push(file.path.clone());
        }
    }
    if missing > 0 {
        info!(
            "{missing} files of the backup in {} are not there",
            backup_dir.display()
        );
    }
    Ok(artwork)
}

/// Whether the file at `path` is a regular file that matches `file`.
pub(super) fn is_intact(path: &Path, file: &BackupFileEntry) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file())
        && hash_file(path).is_ok_and(|(bytes, sha256)| bytes == file.bytes && sha256 == file.sha256)
}

/// The artwork among `paths` that the manifest lists and that is in place
/// and intact now, as after it was fetched on its own.
pub(super) fn intact_artwork(
    backup_dir: &Path,
    manifest: &LocalBackupManifest,
    paths: &[String],
) -> Vec<String> {
    manifest
        .files
        .iter()
        .filter(|file| is_artwork_path(&file.path) && paths.contains(&file.path))
        .filter(|file| {
            resolve_manifest_file_path(backup_dir, &file.path)
                .is_ok_and(|path| is_intact(&path, file))
        })
        .map(|file| file.path.clone())
        .collect()
}
