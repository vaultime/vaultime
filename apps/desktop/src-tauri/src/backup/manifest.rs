// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::files::{
    compute_overall_checksum, hash_file, is_artwork_path, resolve_manifest_file_path,
};
use super::{BACKUP_MANIFEST_FILE, LocalBackupManifest};
use crate::constants::{BACKUP_VERSION, DATABASE_FILE};
use crate::error::{Result, VaultimeError};
use log::warn;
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
        return Err(VaultimeError::Backup(format!(
            "this backup was made by a newer Vaultime version (backup version {}). Update Vaultime and try again.",
            manifest.backup_version
        )));
    }
    if manifest.backup_version == 0 {
        return Err(VaultimeError::Backup("unsupported backup version 0".into()));
    }
    if uuid::Uuid::parse_str(&manifest.backup_id).is_err() {
        return Err(VaultimeError::Backup(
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
        return Err(VaultimeError::Backup(
            "backup manifest checksum does not match the file inventory".into(),
        ));
    }

    Ok((manifest, artwork))
}

/// Reads the manifest in `backup_dir` without checking the files it lists.
pub(super) fn read_manifest(backup_dir: &Path) -> Result<LocalBackupManifest> {
    let manifest_path = backup_dir.join(BACKUP_MANIFEST_FILE);
    let manifest_json = fs::read_to_string(&manifest_path).map_err(|error| {
        warn!("no backup manifest at {}: {error}", manifest_path.display());
        VaultimeError::Invalid("This folder is not a Vaultime backup.".into())
    })?;
    serde_json::from_str(&manifest_json).map_err(|error| {
        VaultimeError::Backup(format!(
            "failed to parse backup manifest {}: {error}",
            manifest_path.display()
        ))
    })
}

/// Checks the listed files. The database must be listed and intact. Artwork
/// that fails its check is left out with a warning, so one damaged cover
/// does not block a restore. Only regular files count, never links, and
/// anything the manifest does not list is ignored.
fn validate_manifest_files(
    backup_dir: &Path,
    manifest: &LocalBackupManifest,
) -> Result<Vec<String>> {
    if !manifest.files.iter().any(|file| file.path == DATABASE_FILE) {
        return Err(VaultimeError::Backup(
            "backup manifest does not list the database".into(),
        ));
    }
    let mut artwork = Vec::new();
    for file in &manifest.files {
        let resolved_path = resolve_manifest_file_path(backup_dir, &file.path)?;
        let intact = fs::symlink_metadata(&resolved_path).is_ok_and(|meta| meta.is_file())
            && hash_file(&resolved_path)
                .is_ok_and(|(bytes, sha256)| bytes == file.bytes && sha256 == file.sha256);
        if file.path == DATABASE_FILE {
            if !intact {
                return Err(VaultimeError::Backup(
                    "the backup database does not match its checksum".into(),
                ));
            }
        } else if !intact {
            warn!("left out backup file {} that failed its check", file.path);
        } else if is_artwork_path(&file.path) {
            artwork.push(file.path.clone());
        }
    }
    Ok(artwork)
}
