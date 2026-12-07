// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::files::{
    compute_overall_checksum, hash_file, is_artwork_path, resolve_manifest_file_path,
};
use super::{BACKUP_MANIFEST_FILE, BackupFileEntry, LocalBackupManifest};
use crate::constants::{BACKUP_VERSION, DATABASE_FILE};
use crate::error::{Result, VaultimeError};
use log::{info, warn};
use std::fs::{self};
use std::path::Path;

pub(super) fn write_manifest(backup_dir: &Path, manifest: &LocalBackupManifest) -> Result<()> {
    let manifest_path = backup_dir.join(BACKUP_MANIFEST_FILE);
    let manifest_json = serde_json::to_string_pretty(manifest).map_err(|error| {
        VaultimeError::Backup(format!("failed to serialize backup manifest: {error}"))
    })?;

    fs::write(&manifest_path, manifest_json).map_err(|error| {
        VaultimeError::Backup(format!(
            "failed to write backup manifest {}: {error}",
            manifest_path.display()
        ))
    })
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
