// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Local backups and restores.

use std::path::Path;
use std::sync::Arc;

use log::warn;
use tauri::{AppHandle, Manager, State};

use super::on_blocking_pool;
use crate::AppContext;
use crate::assets::AssetManager;
use crate::backup::{self, LocalBackupSummary};
use crate::constants::BACKUP_HISTORY_LIMIT;
use crate::db::connection::Database;
use crate::db::models::BackupSnapshot;
use crate::db::repo::backup_snapshots;
use crate::error::VaultimeError;
use crate::tracking::engine::TrackingEngine;

/// The folder automatic backups go to right now.
#[tauri::command]
pub async fn get_auto_backup_folder(app: AppHandle) -> Result<String, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let app_context = app.state::<AppContext>();
        backup::auto::folder(&db, &app_context.app_dir)
            .map(|folder| folder.to_string_lossy().into_owned())
    })
    .await
}

/// Where macOS's settings let the player allow Vaultime the folders macOS
/// asks about, see `backup::guarded`.
#[cfg(target_os = "macos")]
const MACOS_FILES_PRIVACY_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_FilesAndFolders";

/// Opens the pane of macOS's settings where the player allows Vaultime a
/// folder macOS asks about.
#[cfg(target_os = "macos")]
#[tauri::command]
pub async fn open_privacy_settings(app: tauri::AppHandle) -> Result<(), VaultimeError> {
    on_blocking_pool(move || {
        use tauri_plugin_opener::OpenerExt;

        app.opener()
            .open_url(MACOS_FILES_PRIVACY_URL, None::<&str>)
            .map_err(|error| {
                VaultimeError::Invalid(format!(
                    "could not open the privacy settings of macOS: {error}"
                ))
            })
    })
    .await
}

/// The backup history, newest first, and while automatic backups fail why
/// first.
#[tauri::command]
pub async fn list_backup_snapshots(app: AppHandle) -> Result<Vec<BackupSnapshot>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let app_context = app.state::<AppContext>();
        let mut snapshots = backup_snapshots::list_snapshots(&db, BACKUP_HISTORY_LIMIT)?;
        if let Some(failed) = backup::auto::failed_check(&db, &app_context.app_dir) {
            snapshots.insert(0, failed);
        }
        Ok(snapshots)
    })
    .await
}

/// Saves a backup the player asked for into the folder `destination_dir`.
#[tauri::command]
pub async fn export_local_backup(
    app: AppHandle,
    destination_dir: String,
) -> Result<LocalBackupSummary, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let asset_manager = app.state::<AssetManager>();
        let app_context = app.state::<AppContext>();
        let summary = backup::export_local_backup(
            &db,
            &asset_manager,
            &app_context,
            Path::new(&destination_dir),
        )?;

        record_snapshot(
            &db,
            &summary.source_device_id,
            &summary.overall_checksum,
            &summary.backup_path,
            "Saved backup",
        );

        Ok(summary)
    })
    .await
}

/// Saves a backup of everything as one file at `destination`. The history
/// lists it only once `record_saved_backup` says it reached its place, as a
/// phone copies the file there afterwards.
#[tauri::command]
pub async fn export_backup_file(
    app: AppHandle,
    destination: String,
) -> Result<LocalBackupSummary, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let asset_manager = app.state::<AssetManager>();
        let app_context = app.state::<AppContext>();
        backup::packed::export_backup_file(
            &db,
            &asset_manager,
            &app_context,
            Path::new(&destination),
        )
    })
    .await
}

/// Lists a backup file in the history once it reached the place the player
/// picked, under the name it got there.
#[tauri::command]
pub fn record_saved_backup(db: State<'_, Arc<Database>>, checksum: String, name: String) {
    match crate::integrity::ledger::this_device() {
        Ok(device_id) => record_snapshot(&db, &device_id, &checksum, &name, "Saved backup"),
        Err(error) => warn!("failed to record backup snapshot: {error}"),
    }
}

/// What the backup folder or backup file at `path` holds.
#[tauri::command]
pub async fn inspect_local_backup(
    app: AppHandle,
    path: String,
) -> Result<LocalBackupSummary, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let app_context = app.state::<AppContext>();
        backup::packed::unpacked(&app_context.app_dir, Path::new(&path), |backup| {
            backup::inspect_local_backup(&db, backup)
        })
    })
    .await
}

#[tauri::command]
pub async fn import_local_backup(
    app: AppHandle,
    path: String,
    take_over: bool,
) -> Result<LocalBackupSummary, VaultimeError> {
    on_blocking_pool(move || import(&app, &path, take_over)).await
}

/// `import_local_backup` on the blocking pool.
fn import(
    app: &AppHandle,
    path: &str,
    take_over: bool,
) -> Result<LocalBackupSummary, VaultimeError> {
    let db = app.state::<Arc<Database>>();
    let (asset_manager, app_context) = (app.state::<AssetManager>(), app.state::<AppContext>());
    crate::integrity::ledger::read_key_for_player(&db)?;
    let recorded = TrackingEngine::may_restore(&db)?;
    let engine = app.state::<TrackingEngine>();
    let summary = backup::packed::restore(
        &db,
        &asset_manager,
        &app_context,
        Path::new(path),
        take_over,
        |import| {
            engine.while_paused(&db, || {
                recorded.check(&db)?;
                import()
            })
        },
    )?;

    record_snapshot(
        &db,
        &summary.source_device_id,
        &summary.overall_checksum,
        &backup::packed::history_location(Path::new(path), &summary),
        "Local restore",
    );

    Ok(summary)
}

/// Records a backup in the local history. A failure here must not fail the backup.
pub(super) fn record_snapshot(
    db: &Database,
    device_id: &str,
    checksum: &str,
    location: &str,
    label: &str,
) {
    if let Err(error) = backup_snapshots::create_snapshot(
        db,
        Some(device_id),
        checksum,
        Some(location),
        Some(label),
    ) {
        warn!("failed to record backup snapshot: {error}");
    }
}
