// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Cloud backup: the server, its certificate, and the backups, devices and
//! PCs of the account this device is signed in to.

use std::sync::Arc;

use tauri::{AppHandle, Emitter, Manager};

use super::backups::record_snapshot;
use super::{on_blocking_pool, on_blocking_pool_unwaited};
use crate::AppContext;
use crate::assets::AssetManager;
use crate::backup::after_play::{AfterPlay, CloudCheck};
use crate::backup::cloud_merge::{AutoMerge, CloudPc};
use crate::backup::merge::{GameChoice, MergePreview, MergeSummary};
use crate::backup::remote::{
    Checked, Cloud, CloudStorage, Floor, RemoteBackupRecord, RemoteBackupRestoreResult,
    RemoteBackupUploadResult,
};
use crate::backup::server::ServerInfo;
use crate::backup::{self};
use crate::cloud::devices::CloudDevice;
use crate::cloud::session::Online;
use crate::cloud::{self};
use crate::constants::LIBRARY_CHANGED_EVENT;
use crate::db::connection::Database;
use crate::error::VaultimeError;
use crate::secure_storage;
use crate::tracking::engine::TrackingEngine;

/// Checks that a Vaultime server answers at the address the player typed,
/// and tells servers of sign-outs kept for later meanwhile.
#[tauri::command]
pub async fn check_cloud_server(address: String) -> Result<ServerInfo, VaultimeError> {
    on_blocking_pool_unwaited(move || {
        crate::cloud::session::end_pending_sign_outs();
        backup::server::check(&address)
    })
    .await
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
        backup::cloud_merge::discard_cloud_merge(&app.state::<AppContext>(), &backup_id)
    })
    .await
}

/// The account's backups, through this device's sign-in.
#[tauri::command]
pub async fn cloud_backups(app: AppHandle) -> Result<Vec<RemoteBackupRecord>, VaultimeError> {
    on_blocking_pool_unwaited(move || {
        signed_in(|cloud| backup::remote::shown_backups(&app.state::<Arc<Database>>(), cloud))
    })
    .await
}

#[tauri::command]
pub async fn cloud_delete_backup(backup_id: String) -> Result<(), VaultimeError> {
    on_blocking_pool(move || backup::remote::delete_backup(&Online::open()?, &backup_id)).await
}

#[tauri::command]
pub async fn cloud_devices() -> Result<Vec<CloudDevice>, VaultimeError> {
    on_blocking_pool_unwaited(|| cloud::devices::list(&Online::open()?)).await
}

/// Signs another device of the account out.
#[tauri::command]
pub async fn cloud_remove_device(device_id: String) -> Result<(), VaultimeError> {
    on_blocking_pool(move || cloud::devices::remove(&Online::open()?, &device_id)).await
}

#[tauri::command]
pub async fn cloud_storage() -> Result<CloudStorage, VaultimeError> {
    on_blocking_pool_unwaited(|| backup::remote::storage(&Online::open()?)).await
}

#[tauri::command]
pub async fn cloud_upload(app: AppHandle) -> Result<RemoteBackupUploadResult, VaultimeError> {
    on_blocking_pool(move || {
        crate::integrity::ledger::share_as_player(&app.state::<Arc<Database>>())?;
        signed_in(|cloud| upload(&app, cloud))
    })
    .await
}

#[tauri::command]
pub async fn cloud_restore(
    app: AppHandle,
    backup_id: String,
    take_over: bool,
) -> Result<RemoteBackupRestoreResult, VaultimeError> {
    on_blocking_pool(move || {
        crate::integrity::ledger::read_key_for_player(&app.state::<Arc<Database>>())?;
        signed_in(|cloud| restore(&app, cloud, &backup_id, take_over))
    })
    .await
}

/// The newest cloud backup of every other PC of the account.
#[tauri::command]
pub async fn cloud_pcs(app: AppHandle) -> Result<Vec<CloudPc>, VaultimeError> {
    on_blocking_pool_unwaited(move || signed_in(|cloud| pcs(&app, cloud))).await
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
        crate::integrity::ledger::read_key_for_player(&app.state::<Arc<Database>>())?;
        signed_in(|cloud| merge(&app, cloud, &backup_id, &choices, trust_new_keys))
    })
    .await
}

/// Merges the newer backups of the PCs merged here before, as far as they
/// need no choice of the player. It runs in the background, so it reads the
/// credential store without asking.
#[tauri::command]
pub async fn cloud_merge_due(app: AppHandle) -> Result<Vec<AutoMerge>, VaultimeError> {
    on_blocking_pool(move || secure_storage::quietly(|| signed_in(|cloud| merge_due(&app, cloud))))
        .await
}

/// Uploads this device's automatic cloud backup when it is on, something
/// changed since the last upload and the newest one is a day old on a PC, an
/// hour once play ended there, see `backup::after_play`, or past the
/// server's floor between two backups on a phone. It runs in the
/// background, so it reads the credential store without asking.
#[tauri::command]
pub async fn cloud_back_up_if_due(
    app: AppHandle,
) -> Result<Option<RemoteBackupUploadResult>, VaultimeError> {
    on_blocking_pool(move || {
        // A phone hands nothing over after play.
        let after_play = app.try_state::<Arc<AfterPlay>>();
        back_up_if_due(
            &app.state::<Arc<Database>>(),
            &app.state::<AssetManager>(),
            &app.state::<AppContext>(),
            after_play.as_deref().map(Arc::as_ref),
        )
    })
    .await
}

/// The look of `cloud_back_up_if_due`, quietly, with the play `after_play`
/// says this PC owes the cloud, which the core also runs after play where
/// no pages run, see `after_play::CloudHand`.
pub(crate) fn back_up_if_due(
    db: &Database,
    assets: &AssetManager,
    context: &AppContext,
    after_play: Option<&AfterPlay>,
) -> Result<Option<RemoteBackupUploadResult>, VaultimeError> {
    secure_storage::quietly(|| {
        let owed = after_play.map(AfterPlay::cloud_owed);
        let floor = if owed.is_some_and(|owed| owed.due) {
            Floor::AfterPlay
        } else {
            Floor::Usual
        };
        let checked = Online::open()
            .and_then(|online| backup::remote::back_up_if_due(db, assets, context, &online, floor));
        if let (Some(after_play), Some(owed)) = (after_play, owed) {
            after_play.cloud_checked(owed, cloud_check(&checked));
        }
        match checked? {
            Checked::Uploaded(result) => {
                backup::remote::note_upload(db, &result);
                Ok(Some(*result))
            }
            Checked::Unneeded | Checked::Later(_) => Ok(None),
        }
    })
}

/// What a look at the automatic cloud backup came to for the play this PC
/// owes the cloud: carried by an upload or by none being needed, held for a
/// wait it names, or left to the next check. Play after signing out stays
/// owed, so the next sign-in uploads it after play.
fn cloud_check(checked: &Result<Checked, VaultimeError>) -> CloudCheck {
    match checked {
        Ok(Checked::Uploaded(_) | Checked::Unneeded) => CloudCheck::Carried,
        Ok(Checked::Later(Some(wait))) => CloudCheck::Later(*wait),
        Ok(Checked::Later(None)) | Err(_) => CloudCheck::Failed,
    }
}

/// Takes this PC's place back on the server from another install that now
/// backs up as it, once the player says this is the one they use.
#[tauri::command]
pub async fn cloud_reclaim_pc(app: AppHandle) -> Result<(), VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        crate::integrity::ledger::share_as_player(&db)?;
        backup::remote::reclaim_pc(&db, &Online::open()?)
    })
    .await
}

/// Runs `work` through this device's sign-in.
fn signed_in<T>(work: impl FnOnce(&Cloud) -> Result<T, VaultimeError>) -> Result<T, VaultimeError> {
    work(&Cloud(&Online::open()?))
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
    let (db, assets) = (app.state::<Arc<Database>>(), app.state::<AssetManager>());
    let context = app.state::<AppContext>();
    let done =
        backup::cloud_merge::merge_due_cloud_backups(&db, &assets, &context, cloud, &|| true)?;
    // After the merges, so images that fail again never hold them up.
    let filled = backup::remote::fill_in_artwork(&db, &assets, &context.app_dir, cloud);
    if filled > 0
        || done
            .iter()
            .any(|merge| merge.sessions_added + merge.sessions_grown > 0)
    {
        let _ = app.emit(LIBRARY_CHANGED_EVENT, ());
    }
    Ok(done)
}

fn upload(app: &AppHandle, cloud: &Cloud) -> Result<RemoteBackupUploadResult, VaultimeError> {
    let db = app.state::<Arc<Database>>();
    let result = backup::remote::upload_remote_backup(
        &db,
        &app.state::<AssetManager>(),
        &app.state::<AppContext>(),
        cloud,
    )?;
    backup::remote::note_upload(&db, &result);
    Ok(result)
}

fn restore(
    app: &AppHandle,
    cloud: &Cloud,
    backup_id: &str,
    take_over: bool,
) -> Result<RemoteBackupRestoreResult, VaultimeError> {
    let db = app.state::<Arc<Database>>();
    let result = app.state::<TrackingEngine>().while_paused(&db, || {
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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::*;

    /// An upload's result, as only its kind counts here.
    fn uploaded() -> Checked {
        let at = "2026-12-11T16:00:00Z";
        Checked::Uploaded(Box::new(RemoteBackupUploadResult {
            backup: serde_json::from_value(json!({
                "id": "b1", "label": null, "storage_key": "k", "checksum": "c",
                "size_bytes": 1, "backup_created_at": at, "uploaded_at": at,
                "status": "complete", "client_device_id": null, "metadata_json": null,
            }))
            .unwrap(),
            payload_summary: serde_json::from_value(json!({
                "local_backup_id": "l1", "backup_version": 1, "created_at": at,
                "app_version": "0.8.0", "source_device_id": "desktop",
                "overall_checksum": "c", "games_count": 1, "sessions_count": 1,
                "assets_count": 0, "asset_file_count": 0, "archive_format": "zip",
                "encryption": "account", "archive_checksum": "a",
                "archive_size_bytes": 1,
            }))
            .unwrap(),
            artwork_uploaded: 0,
        }))
    }

    #[test]
    fn checked_maps_to_cloud_check() {
        let wait = Duration::from_mins(20);
        let cases = [
            (Ok(uploaded()), CloudCheck::Carried),
            (Ok(Checked::Unneeded), CloudCheck::Carried),
            (Ok(Checked::Later(Some(wait))), CloudCheck::Later(wait)),
            (Ok(Checked::Later(None)), CloudCheck::Failed),
            (
                Err(VaultimeError::Backup("unreachable".into())),
                CloudCheck::Failed,
            ),
            (
                Err(VaultimeError::SignedOut("no sign-in".into())),
                CloudCheck::Failed,
            ),
        ];
        for (checked, check) in cases {
            assert_eq!(cloud_check(&checked), check, "{checked:?}");
        }
    }
}
