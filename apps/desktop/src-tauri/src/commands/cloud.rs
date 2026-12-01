// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Cloud backup: the sign-in in the OS credential store and backups on the server.

use std::sync::Arc;

use tauri::{AppHandle, Emitter, Manager};

use super::backups::record_snapshot;
use crate::AppContext;
use crate::assets::AssetManager;
use crate::backup::cloud_merge::{AutoMerge, CloudPc};
use crate::backup::merge::{GameChoice, MergePreview, MergeSummary};
use crate::backup::remote::{
    Cloud, CloudStorage, RemoteBackupRecord, RemoteBackupRestoreResult, RemoteBackupUploadResult,
};
use crate::backup::server::ServerInfo;
use crate::backup::{self};
use crate::cloud::devices::CloudDevice;
use crate::cloud::session::Online;
use crate::cloud::{self};
use crate::constants::LIBRARY_CHANGED_EVENT;
use crate::db::connection::Database;
use crate::error::VaultimeError;
use crate::tracking::engine::TrackingEngine;

/// Checks that a Vaultime server answers at the address the player typed.
#[tauri::command]
pub async fn check_cloud_server(address: String) -> Result<ServerInfo, VaultimeError> {
    on_blocking_pool(move || backup::server::check(&address)).await
}

/// Trusts the server's own certificate with `fingerprint` for the address
/// the player typed, once they compared it with the one the server shows.
#[tauri::command]
pub async fn trust_server_certificate(
    address: String,
    fingerprint: String,
) -> Result<(), VaultimeError> {
    on_blocking_pool(move || crate::cloud::certificate::trust(&address, &fingerprint)).await
}

/// Lets go of a cloud backup downloaded for a merge that did not happen. It
/// waits for a merge that holds the downloaded copies.
#[tauri::command]
pub async fn discard_cloud_merge(app: AppHandle, backup_id: String) -> Result<(), VaultimeError> {
    on_blocking_pool(move || {
        backup::cloud_merge::discard_cloud_merge(&app.state::<AppContext>(), &backup_id);
        Ok(())
    })
    .await
}

/// Runs cloud work and the OS credential store on the blocking pool.
/// reqwest's blocking client must not run on the async runtime, where debug
/// builds panic and release builds hold up a worker for the whole transfer.
/// The credential store may wait for the desktop's keyring service.
pub(super) async fn on_blocking_pool<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, VaultimeError> + Send + 'static,
) -> Result<T, VaultimeError> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| VaultimeError::Cloud(format!("the cloud task stopped: {error}")))?
}

/// The account's backups, through this device's sign-in.
#[tauri::command]
pub async fn cloud_backups() -> Result<Vec<RemoteBackupRecord>, VaultimeError> {
    on_blocking_pool(|| signed_in(backup::remote::list_backups)).await
}

#[tauri::command]
pub async fn cloud_delete_backup(backup_id: String) -> Result<(), VaultimeError> {
    on_blocking_pool(move || backup::remote::delete_backup(&Online::open()?, &backup_id)).await
}

#[tauri::command]
pub async fn cloud_devices() -> Result<Vec<CloudDevice>, VaultimeError> {
    on_blocking_pool(|| cloud::devices::list(&Online::open()?)).await
}

/// Signs another device of the account out.
#[tauri::command]
pub async fn cloud_remove_device(device_id: String) -> Result<(), VaultimeError> {
    on_blocking_pool(move || cloud::devices::remove(&Online::open()?, &device_id)).await
}

#[tauri::command]
pub async fn cloud_storage() -> Result<CloudStorage, VaultimeError> {
    on_blocking_pool(|| backup::remote::storage(&Online::open()?)).await
}

#[tauri::command]
pub async fn cloud_upload(
    app: AppHandle,
    label: Option<String>,
) -> Result<RemoteBackupUploadResult, VaultimeError> {
    on_blocking_pool(move || signed_in(|cloud| upload(&app, cloud, label.as_deref()))).await
}

#[tauri::command]
pub async fn cloud_restore(
    app: AppHandle,
    backup_id: String,
    take_over: bool,
) -> Result<RemoteBackupRestoreResult, VaultimeError> {
    on_blocking_pool(move || signed_in(|cloud| restore(&app, cloud, &backup_id, take_over))).await
}

/// The newest cloud backup of every other PC of the account.
#[tauri::command]
pub async fn cloud_pcs(app: AppHandle) -> Result<Vec<CloudPc>, VaultimeError> {
    on_blocking_pool(move || signed_in(|cloud| pcs(&app, cloud))).await
}

/// What merging another PC's cloud backup would bring in.
#[tauri::command]
pub async fn cloud_preview_merge(
    app: AppHandle,
    backup_id: String,
    trust_new_keys: bool,
) -> Result<MergePreview, VaultimeError> {
    on_blocking_pool(move || signed_in(|cloud| preview(&app, cloud, &backup_id, trust_new_keys)))
        .await
}

/// Merges another PC's cloud backup with the player's choice for each game.
#[tauri::command]
pub async fn cloud_merge(
    app: AppHandle,
    backup_id: String,
    choices: Vec<GameChoice>,
    trust_new_keys: bool,
) -> Result<MergeSummary, VaultimeError> {
    on_blocking_pool(move || {
        signed_in(|cloud| merge(&app, cloud, &backup_id, &choices, trust_new_keys))
    })
    .await
}

/// Merges the newer backups of the PCs merged here before, as far as they
/// need no choice of the player.
#[tauri::command]
pub async fn cloud_merge_due(app: AppHandle) -> Result<Vec<AutoMerge>, VaultimeError> {
    on_blocking_pool(move || signed_in(|cloud| merge_due(&app, cloud))).await
}

/// Uploads this PC's automatic cloud backup when it is on, the newest one is
/// a day old and something changed since the last upload.
#[tauri::command]
pub async fn cloud_back_up_if_due(
    app: AppHandle,
) -> Result<Option<RemoteBackupUploadResult>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let result = backup::remote::back_up_if_due(
            &db,
            &app.state::<AssetManager>(),
            &app.state::<AppContext>(),
            &Online::open()?,
        )?;
        if let Some(result) = &result {
            note_upload(&db, result);
        }
        Ok(result)
    })
    .await
}

/// Takes this PC's place back on the server from another install that now
/// backs up as it, once the player says this is the one they use.
#[tauri::command]
pub async fn cloud_reclaim_pc(app: AppHandle) -> Result<(), VaultimeError> {
    on_blocking_pool(move || {
        backup::remote::reclaim_pc(&app.state::<Arc<Database>>(), &Online::open()?)
    })
    .await
}

/// Runs `work` through this device's sign-in.
fn signed_in<T>(work: impl FnOnce(&Cloud) -> Result<T, VaultimeError>) -> Result<T, VaultimeError> {
    work(&Cloud::Device(&Online::open()?))
}

fn pcs(app: &AppHandle, cloud: &Cloud) -> Result<Vec<CloudPc>, VaultimeError> {
    backup::cloud_merge::list_cloud_pcs(&app.state::<Arc<Database>>(), cloud)
}

fn preview(
    app: &AppHandle,
    cloud: &Cloud,
    backup_id: &str,
    trust_new_keys: bool,
) -> Result<MergePreview, VaultimeError> {
    backup::cloud_merge::preview_cloud_merge(
        &app.state::<Arc<Database>>(),
        &app.state::<AppContext>(),
        cloud,
        backup_id,
        trust_new_keys,
    )
}

fn merge(
    app: &AppHandle,
    cloud: &Cloud,
    backup_id: &str,
    choices: &[GameChoice],
    trust_new_keys: bool,
) -> Result<MergeSummary, VaultimeError> {
    backup::cloud_merge::merge_cloud_backup(
        &app.state::<Arc<Database>>(),
        &app.state::<AssetManager>(),
        &app.state::<AppContext>(),
        cloud,
        backup_id,
        choices,
        trust_new_keys,
    )
}

fn merge_due(app: &AppHandle, cloud: &Cloud) -> Result<Vec<AutoMerge>, VaultimeError> {
    let done = backup::cloud_merge::merge_due_cloud_backups(
        &app.state::<Arc<Database>>(),
        &app.state::<AssetManager>(),
        &app.state::<AppContext>(),
        cloud,
    )?;
    if done
        .iter()
        .any(|merge| merge.sessions_added + merge.sessions_grown > 0)
    {
        let _ = app.emit(LIBRARY_CHANGED_EVENT, ());
    }
    Ok(done)
}

fn upload(
    app: &AppHandle,
    cloud: &Cloud,
    label: Option<&str>,
) -> Result<RemoteBackupUploadResult, VaultimeError> {
    let db = app.state::<Arc<Database>>();
    let result = backup::remote::upload_remote_backup(
        &db,
        &app.state::<AssetManager>(),
        &app.state::<AppContext>(),
        cloud,
        None,
        label,
    )?;
    note_upload(&db, &result);
    Ok(result)
}

/// Adds an upload to the history of backups.
fn note_upload(db: &Database, result: &RemoteBackupUploadResult) {
    record_snapshot(
        db,
        &result.payload_summary.source_device_id,
        &result.payload_summary.overall_checksum,
        &result.backup.storage_key,
        "Cloud backup",
    );
}

fn restore(
    app: &AppHandle,
    cloud: &Cloud,
    backup_id: &str,
    take_over: bool,
) -> Result<RemoteBackupRestoreResult, VaultimeError> {
    let db = app.state::<Arc<Database>>();
    let device_id = app.state::<AppContext>().device_id.clone();
    let result = app
        .state::<TrackingEngine>()
        .while_paused(&db, &device_id, || {
            backup::remote::restore_remote_backup(
                &db,
                &app.state::<AssetManager>(),
                &app.state::<AppContext>(),
                cloud,
                backup_id,
                take_over,
            )
        })?;
    record_snapshot(
        &db,
        &result.restored_summary.source_device_id,
        &result.restored_summary.overall_checksum,
        &result.backup.storage_key,
        "Cloud restore",
    );
    Ok(result)
}
