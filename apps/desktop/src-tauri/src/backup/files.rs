// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::{BACKUP_MANIFEST_FILE, BackupFileEntry, LocalBackupManifest, LocalBackupSummary};
use crate::assets::is_plain_name;
use crate::constants::{ASSET_CACHE_DIR, HASH_BUFFER_BYTES};
use crate::error::{Result, VaultimeError};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

/// `asset-cache/<game id>/<file>`, the only shape cached artwork has. A
/// thumbnail or colors made from an image never count, even in a backup that
/// lists them, as the app makes them again from the image.
pub(super) fn is_artwork_path(relative_path: &str) -> bool {
    let mut parts = relative_path.split('/');
    matches!(
        (parts.next(), parts.next(), parts.next(), parts.next()),
        (Some(ASSET_CACHE_DIR), Some(game_id), Some(name), None)
            if is_plain_name(game_id)
                && is_plain_name(name)
                && !crate::assets::art::is_derived(Path::new(name))
    )
}

pub(super) fn collect_backup_files(backup_dir: &Path) -> Result<Vec<BackupFileEntry>> {
    let mut files = Vec::new();

    for entry in WalkDir::new(backup_dir).min_depth(1) {
        let entry = entry.map_err(|error| {
            VaultimeError::Backup(format!(
                "failed to walk backup directory {}: {error}",
                backup_dir.display()
            ))
        })?;

        if !entry.file_type().is_file() {
            continue;
        }

        let relative_path = entry
            .path()
            .strip_prefix(backup_dir)
            .map_err(|error| {
                VaultimeError::Backup(format!(
                    "failed to normalize backup path {}: {error}",
                    entry.path().display()
                ))
            })?
            .to_string_lossy()
            .replace('\\', "/");

        let (bytes, sha256) = hash_file(entry.path())?;
        files.push(BackupFileEntry {
            path: relative_path,
            bytes,
            sha256,
        });
    }

    files.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(files)
}

/// Copies the artwork cache, without the files made from its images, which
/// the app makes again. A file that `link_from` holds at the same place with
/// the same content is hard linked from there instead. Where links do not
/// work, for example across drives or on FAT, the file is copied.
pub(super) fn copy_directory_contents(
    source_dir: &Path,
    destination_dir: &Path,
    link_from: Option<&Path>,
) -> Result<()> {
    fs::create_dir_all(destination_dir).map_err(|error| {
        VaultimeError::Backup(format!(
            "failed to create directory {}: {error}",
            destination_dir.display()
        ))
    })?;

    if !source_dir.exists() {
        return Ok(());
    }

    for entry in WalkDir::new(source_dir).min_depth(1) {
        let entry = entry.map_err(|error| {
            VaultimeError::Backup(format!(
                "failed to walk source directory {}: {error}",
                source_dir.display()
            ))
        })?;

        let relative_path = entry.path().strip_prefix(source_dir).map_err(|error| {
            VaultimeError::Backup(format!(
                "failed to normalize source path {}: {error}",
                entry.path().display()
            ))
        })?;
        let target_path = destination_dir.join(relative_path);

        if entry.file_type().is_dir() {
            fs::create_dir_all(&target_path).map_err(|error| {
                VaultimeError::Backup(format!(
                    "failed to create directory {}: {error}",
                    target_path.display()
                ))
            })?;
            continue;
        }
        if crate::assets::art::is_derived(entry.path()) {
            continue;
        }

        if let Some(parent) = target_path.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                VaultimeError::Backup(format!(
                    "failed to create directory {}: {error}",
                    parent.display()
                ))
            })?;
        }

        if let Some(earlier) = link_from.map(|dir| dir.join(relative_path))
            && same_content(entry.path(), &earlier)
            && fs::hard_link(&earlier, &target_path).is_ok()
        {
            continue;
        }

        fs::copy(entry.path(), &target_path).map_err(|error| {
            VaultimeError::Backup(format!(
                "failed to copy {} to {}: {error}",
                entry.path().display(),
                target_path.display()
            ))
        })?;
    }

    Ok(())
}

pub(super) fn resolve_backup_dir(backup_path: &Path) -> Result<PathBuf> {
    if backup_path.is_dir() {
        return Ok(backup_path.to_path_buf());
    }

    if backup_path
        .file_name()
        .and_then(|file_name| file_name.to_str())
        == Some(BACKUP_MANIFEST_FILE)
    {
        return backup_path.parent().map(Path::to_path_buf).ok_or_else(|| {
            VaultimeError::Backup("backup manifest path has no parent directory".into())
        });
    }

    Err(VaultimeError::Backup(
        "backup import expects a backup directory or manifest.json file".into(),
    ))
}

pub(super) fn resolve_manifest_file_path(
    backup_dir: &Path,
    relative_path: &str,
) -> Result<PathBuf> {
    let relative = Path::new(relative_path);
    // Plain names only: no root, no drive like `C:` and no way up. Backups
    // write `/` between names on every system, so `\` and `:` never belong.
    if relative_path.is_empty()
        || relative_path.contains(['\\', ':'])
        || relative
            .components()
            .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return Err(VaultimeError::Backup(format!(
            "backup manifest contains an unsafe path: {relative_path}"
        )));
    }

    Ok(backup_dir.join(relative))
}

pub(super) fn compute_overall_checksum(
    backup_id: &str,
    created_at: &str,
    app_version: &str,
    source_device_id: &str,
    schema_migrations: &[String],
    files: &[BackupFileEntry],
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(backup_id.as_bytes());
    hasher.update(created_at.as_bytes());
    hasher.update(app_version.as_bytes());
    hasher.update(source_device_id.as_bytes());

    for migration in schema_migrations {
        hasher.update(migration.as_bytes());
        hasher.update(b"\n");
    }

    for file in files {
        hasher.update(file.path.as_bytes());
        hasher.update(b"\n");
        hasher.update(file.bytes.to_string().as_bytes());
        hasher.update(b"\n");
        hasher.update(file.sha256.as_bytes());
        hasher.update(b"\n");
    }

    crate::hex::encode(&hasher.finalize())
}

/// Whether two files hold the same bytes. Sizes are compared first, so most
/// changed files are told apart without reading them.
fn same_content(left: &Path, right: &Path) -> bool {
    let size = |path: &Path| fs::metadata(path).map(|metadata| metadata.len()).ok();
    size(left).is_some_and(|bytes| size(right) == Some(bytes))
        && matches!((hash_file(left), hash_file(right)), (Ok(a), Ok(b)) if a == b)
}

/// Size and SHA-256 hex digest of a file, read in chunks.
pub(super) fn hash_file(path: &Path) -> Result<(u64, String)> {
    let read_error = |error: std::io::Error| {
        VaultimeError::Backup(format!("failed to read {}: {error}", path.display()))
    };
    let mut file = File::open(path).map_err(read_error)?;
    let mut hasher = Sha256::new();
    let mut bytes = 0_u64;
    let mut buffer = vec![0_u8; HASH_BUFFER_BYTES];

    loop {
        let read = file.read(&mut buffer).map_err(read_error)?;
        if read == 0 {
            break;
        }

        bytes += u64::try_from(read)
            .map_err(|_| VaultimeError::Backup("backup file length overflow".into()))?;
        hasher.update(&buffer[..read]);
    }

    Ok((bytes, crate::hex::encode(&hasher.finalize())))
}

pub(super) fn summary_from_manifest(
    manifest: &LocalBackupManifest,
    backup_dir: &Path,
    restart_required: bool,
) -> LocalBackupSummary {
    let asset_file_count = manifest
        .files
        .iter()
        .filter(|file| file.path.starts_with(&format!("{ASSET_CACHE_DIR}/")))
        .count();

    LocalBackupSummary {
        backup_id: manifest.backup_id.clone(),
        backup_version: manifest.backup_version,
        created_at: manifest.created_at.clone(),
        app_version: manifest.app_version.clone(),
        source_device_id: manifest.source_device_id.clone(),
        overall_checksum: manifest.overall_checksum.clone(),
        games_count: manifest.games_count,
        sessions_count: manifest.sessions_count,
        assets_count: manifest.assets_count,
        asset_file_count,
        backup_path: backup_dir.to_string_lossy().to_string(),
        restart_required,
        continues_as: None,
    }
}

pub(super) fn compact_timestamp(value: &str) -> String {
    value.chars().filter(char::is_ascii_alphanumeric).collect()
}

pub(super) fn sqlite_string_literal(value: &str) -> String {
    value.replace('\'', "''")
}
