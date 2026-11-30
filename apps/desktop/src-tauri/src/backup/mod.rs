// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Local backup export, inspection and restore.

pub mod auto;
pub mod cloud_merge;
pub(crate) mod crypto;
pub(crate) mod fingerprint;
pub mod folder;
pub mod merge;
pub mod remote;
pub mod server;
#[cfg(test)]
pub(crate) mod testing;

use std::fs::{self};
use std::io::ErrorKind;
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;

use log::warn;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::AppContext;
use crate::assets::AssetManager;
use crate::constants::{
    APPEARANCE_ACCENT_SETTING, APPEARANCE_GAME_SETTING, APPEARANCE_GROUND_SETTING,
    APPEARANCE_MODE_SETTING, ASSET_CACHE_DIR, AUTO_BACKUP_FOLDER_SETTING, AWAY_TIMER_SETTING,
    BACKGROUND_BLUR_SETTING, BACKGROUND_DIM_SETTING, BACKGROUND_SOURCE_SETTING, BACKUP_VERSION,
    CLOUD_BACKUP_SETTING, CLOUD_SERVER_SETTING, DATABASE_FILE, SYNC_FOLDER_SETTING,
    WHATS_NEW_SEEN_SETTING, WINDOW_LOOK_SETTING, WINDOW_SIZE_SETTING,
};
use crate::db::connection::Database;
use crate::error::{Result, VaultimeError};
use crate::integrity;

mod checks;
mod files;
mod manifest;
mod restore;
mod snapshot;

use checks::check_plain_schema;
use checks::ensure_schema_supported;
pub(crate) use checks::open_staged_database;
use files::collect_backup_files;
use files::compact_timestamp;
use files::compute_overall_checksum;
use files::copy_directory_contents;
use files::hash_file;
use files::is_artwork_path;
use files::resolve_backup_dir;
use files::resolve_manifest_file_path;
use files::summary_from_manifest;
use manifest::load_and_validate_manifest;
use manifest::read_manifest;
use manifest::write_manifest;
use restore::create_dir;
use restore::restore_from_staging;
use snapshot::export_database_snapshot;
use snapshot::list_applied_migrations;
#[cfg(test)]
use snapshot::restore_database_snapshot;
use snapshot::summarize_database;
use snapshot::table_columns;

const BACKUP_DIR_PREFIX: &str = "vaultime-backup";
pub(crate) const BACKUP_MANIFEST_FILE: &str = "manifest.json";
/// Settings that belong to this PC. A restore keeps the local values, so a
/// backup cannot send the daily backups or their copies to a folder of its
/// choosing, the
/// look stays with the background picture, which backups leave out, the
/// window keeps a size made for this screen, and cloud backup and its server
/// stay as this PC's sign in has them.
const DEVICE_SETTINGS: &[&str] = &[
    AUTO_BACKUP_FOLDER_SETTING,
    SYNC_FOLDER_SETTING,
    CLOUD_BACKUP_SETTING,
    CLOUD_SERVER_SETTING,
    APPEARANCE_MODE_SETTING,
    APPEARANCE_GROUND_SETTING,
    APPEARANCE_ACCENT_SETTING,
    BACKGROUND_DIM_SETTING,
    BACKGROUND_BLUR_SETTING,
    BACKGROUND_SOURCE_SETTING,
    APPEARANCE_GAME_SETTING,
    WINDOW_SIZE_SETTING,
    WINDOW_LOOK_SETTING,
    WHATS_NEW_SEEN_SETTING,
    AWAY_TIMER_SETTING,
];
/// The settings of the look among them. A PC that never chose a look takes
/// the backup's, so a new PC looks like the one it came from. The window
/// colors follow from these once the page loads.
const LOOK_SETTINGS: &[&str] = &[
    APPEARANCE_MODE_SETTING,
    APPEARANCE_GROUND_SETTING,
    APPEARANCE_ACCENT_SETTING,
    BACKGROUND_DIM_SETTING,
    BACKGROUND_BLUR_SETTING,
    BACKGROUND_SOURCE_SETTING,
    APPEARANCE_GAME_SETTING,
];
/// Where a restore keeps the current artwork until the new one is in place.
const PREVIOUS_CACHE_DIR: &str = "previous-asset-cache";
/// Why sessions that a backup caught while they ran are closed after a restore.
const RESTORED_OPEN_SESSION_REASON: &str = "restored_while_running";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalBackupSummary {
    pub backup_id: String,
    pub backup_version: u32,
    pub created_at: String,
    pub app_version: String,
    pub source_device_id: String,
    pub overall_checksum: String,
    pub games_count: i64,
    pub sessions_count: i64,
    pub assets_count: i64,
    pub asset_file_count: usize,
    pub backup_path: String,
    pub restart_required: bool,
    /// The PC this one continues as, after restoring this backup or when it
    /// would restore it, see `ledger::Takeover`.
    #[serde(default)]
    pub continues_as: Option<integrity::ledger::Takeover>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LocalBackupManifest {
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
    files: Vec<BackupFileEntry>,
    /// What the backup holds, as `fingerprint::fingerprint` reads it before
    /// the copy. Older versions wrote none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fingerprint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BackupFileEntry {
    path: String,
    bytes: u64,
    sha256: String,
}

pub fn export_local_backup(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    destination_dir: &Path,
) -> Result<LocalBackupSummary> {
    export_backup_to(
        db,
        asset_manager,
        app_context,
        destination_dir,
        BACKUP_DIR_PREFIX,
        None,
    )
}

/// Clears the staging folders an earlier run of the cloud and the sync folder left.
pub fn sweep(app_dir: &Path) {
    cloud_merge::sweep(app_dir);
    folder::sweep(app_dir);
}

/// Writes a backup folder named `<prefix>-<timestamp>` into `destination_dir`.
/// Artwork that `previous_backup` holds unchanged is hard linked from there,
/// so it is stored once however many backups share it.
pub(crate) fn export_backup_to(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    destination_dir: &Path,
    prefix: &str,
    previous_backup: Option<&Path>,
) -> Result<LocalBackupSummary> {
    if !destination_dir.exists() || !destination_dir.is_dir() {
        return Err(VaultimeError::Backup(
            "backup destination must be an existing directory".into(),
        ));
    }
    // The PC the ledger names, which a restore that made this PC continue as
    // another one changes before the app restarts with it.
    let device_id =
        integrity::ledger::this_device().unwrap_or_else(|_| app_context.device_id.clone());

    let backup_id = uuid::Uuid::new_v4().to_string();
    let created_at = integrity::now_timestamp();
    let backup_dir = destination_dir.join(format!("{prefix}-{}", compact_timestamp(&created_at)));

    fs::create_dir_all(&backup_dir).map_err(|error| {
        VaultimeError::Backup(format!(
            "failed to create backup directory {}: {error}",
            backup_dir.display()
        ))
    })?;

    let fingerprint = fingerprint::fingerprint(db, asset_manager.cache_dir())?;
    let backup_db_path = backup_dir.join(DATABASE_FILE);
    export_database_snapshot(db, &backup_db_path)?;
    copy_directory_contents(
        asset_manager.cache_dir(),
        &backup_dir.join(ASSET_CACHE_DIR),
        previous_backup
            .map(|previous| previous.join(ASSET_CACHE_DIR))
            .as_deref(),
    )?;

    let schema_migrations = list_applied_migrations(db)?;
    let (games_count, sessions_count, assets_count) = summarize_database(&backup_db_path)?;
    let files = collect_backup_files(&backup_dir)?;
    let overall_checksum = compute_overall_checksum(
        &backup_id,
        &created_at,
        &app_context.app_version,
        &device_id,
        &schema_migrations,
        &files,
    );

    let manifest = LocalBackupManifest {
        backup_id: backup_id.clone(),
        backup_version: BACKUP_VERSION,
        created_at: created_at.clone(),
        app_version: app_context.app_version.clone(),
        source_device_id: device_id,
        schema_migrations,
        overall_checksum,
        games_count,
        sessions_count,
        assets_count,
        files,
        fingerprint: Some(fingerprint),
    };

    write_manifest(&backup_dir, &manifest)?;
    Ok(summary_from_manifest(&manifest, &backup_dir, false))
}

/// What a backup holds, and the PC this one would continue as when it
/// restored it, see `ledger::Takeover`.
pub fn inspect_local_backup(db: &Database, backup_path: &Path) -> Result<LocalBackupSummary> {
    let backup_dir = resolve_backup_dir(backup_path)?;
    let (manifest, _) = load_and_validate_manifest(&backup_dir)?;
    let mut summary = summary_from_manifest(&manifest, &backup_dir, false);
    summary.continues_as = preview_takeover(
        db,
        &backup_dir.join(DATABASE_FILE),
        &manifest.source_device_id,
    );
    Ok(summary)
}

/// The takeover a restore of the backup database at `database_path` would
/// bring, read without changing it. A backup the restore would refuse, or
/// one that cannot be read here, brings none.
fn preview_takeover(
    db: &Database,
    database_path: &Path,
    source: &str,
) -> Option<integrity::ledger::Takeover> {
    check_plain_schema(database_path).ok()?;
    let conn =
        Connection::open_with_flags(database_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .ok()?;
    db.with_conn(|local| integrity::ledger::plan_takeover(local, &conn, source))
        .ok()
        .flatten()
}

/// Restores the backup at `backup_path`. With `take_over`, a fresh install
/// continues as the PC that made it, see `ledger::Takeover`. Without, it
/// stays the PC it is and the backup's history comes in as another PC's.
pub fn import_local_backup(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    backup_path: &Path,
    take_over: bool,
) -> Result<LocalBackupSummary> {
    let backup_dir = resolve_backup_dir(backup_path)?;
    let (manifest, artwork) = load_and_validate_manifest(&backup_dir)?;
    ensure_schema_supported(&manifest.schema_migrations)?;

    // A fresh name, never one from the backup, so the folder that is cleared
    // afterwards is always our own.
    let staging_dir = app_context
        .app_dir
        .join(format!(".restore-{}", uuid::Uuid::new_v4()));

    let result = restore_from_staging(
        db,
        asset_manager,
        app_context,
        &manifest,
        &backup_dir,
        &staging_dir,
        &artwork,
        take_over,
    );
    // When putting the old artwork back failed, it is still in the staging
    // folder, which then stays so nothing is lost.
    if result.is_err() && staging_dir.join(PREVIOUS_CACHE_DIR).exists() {
        warn!(
            "the earlier artwork stays in {} after a failed restore",
            staging_dir.display()
        );
    } else {
        cleanup_staging_dir(&staging_dir);
    }
    let mut summary = summary_from_manifest(&manifest, &backup_dir, true);
    summary.continues_as = result?;
    Ok(summary)
}

/// Writes the settings that stay with a PC from a backup into `db`, as a
/// restore keeps them from the database it replaces. For a backup of this PC
/// restored into a new database, which has none of its own.
pub(crate) fn take_device_settings(db: &Database, backup_path: &Path) -> Result<()> {
    use rusqlite::OptionalExtension;
    let backup_dir = resolve_backup_dir(backup_path)?;
    let conn = Connection::open_with_flags(
        backup_dir.join(DATABASE_FILE),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(|error| VaultimeError::Backup(format!("failed to open the backup: {error}")))?;
    for key in DEVICE_SETTINGS {
        let value: Option<String> = conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()?;
        if let Some(value) = value {
            crate::db::repo::settings::set_setting(db, key, &value)?;
        }
    }
    Ok(())
}

/// Removes a staging folder. It can hold a decrypted backup, so a failure is logged.
fn cleanup_staging_dir(staging_dir: &Path) {
    match fs::remove_dir_all(staging_dir) {
        Err(error) if error.kind() != ErrorKind::NotFound => warn!(
            "failed to remove staging directory {}: {error}",
            staging_dir.display()
        ),
        _ => {}
    }
}

#[cfg(test)]
mod tests;
