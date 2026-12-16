// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The sync folder: where it is, the PCs in it and their backups.

use std::path::Path;
use std::sync::Arc;

use tauri::{AppHandle, Emitter, Manager, State};

use super::backups::record_snapshot;
use super::on_blocking_pool;
use crate::AppContext;
use crate::assets::AssetManager;
use crate::backup::cloud_merge::AutoMerge;
use crate::backup::folder::{
    self, ChosenFolder, FolderKeyState, FolderPc, JoinOffer, JoinStep, NewRecoveryKey,
};
use crate::backup::merge::{GameChoice, MergePreview, MergeSummary};
use crate::backup::{LocalBackupSummary, auto};
use crate::constants::LIBRARY_CHANGED_EVENT;
use crate::db::connection::Database;
use crate::error::VaultimeError;
use crate::tracking::engine::TrackingEngine;

/// Label of a restore from the sync folder in the backup history.
const RESTORE_LABEL: &str = "Sync folder restore";

/// Where backups sync, if anywhere.
#[tauri::command]
pub async fn get_sync_folder(app: AppHandle) -> Result<Option<String>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        Ok(folder::root(&db).map(|root| root.to_string_lossy().into_owned()))
    })
    .await
}

/// Keeps backups in sync in `path`, or stops with none, which forgets the
/// folder's key on this PC. A folder with no key file, no backups and no
/// key this PC kept for it is encrypted, and its recovery key comes back to
/// show once. A new folder gets a backup of this PC right away, so the
/// other PCs find it, unless this PC holds no key for it yet. Either waits
/// for copies and for folders a pick left at most `SYNC_FOLDER_WAIT_SECS`
/// in all.
#[tauri::command]
pub async fn set_sync_folder(
    app: AppHandle,
    path: Option<String>,
) -> Result<ChosenFolder, VaultimeError> {
    on_blocking_pool(move || {
        pick(&app.state::<Arc<Database>>(), path.as_deref(), || {
            copy_into_folder(&app)
        })
    })
    .await
}

/// `set_sync_folder` with `copy` for the backup a new folder gets.
fn pick(
    db: &Database,
    path: Option<&str>,
    copy: impl FnOnce() -> Result<(), VaultimeError>,
) -> Result<ChosenFolder, VaultimeError> {
    // Only for none, as `folder::choose` refuses a path with spaces around
    // it instead of picking another folder than the one named.
    let Some(path) = path.filter(|path| !path.trim().is_empty()) else {
        folder::leave(db)?;
        return Ok(ChosenFolder {
            folder: None,
            recovery_key: None,
            no_keyring: false,
        });
    };
    if !Path::new(path).is_dir() {
        return Err(VaultimeError::Invalid("That folder is not there.".into()));
    }
    folder::choose(db, Path::new(path), copy)
}

/// How the sync folder is encrypted, as this PC sees it, read without
/// asking the player.
#[tauri::command]
pub async fn sync_folder_key_state(
    app: AppHandle,
) -> Result<Option<FolderKeyState>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        folder::key_state(&db)
    })
    .await
}

/// What a step of the player on the sync folder that still runs waits for,
/// as one started before the section was shown again, none while none runs.
#[tauri::command]
pub fn sync_folder_step_runs(db: State<'_, Arc<Database>>) -> Option<folder::FolderStep> {
    folder::step_runs(&db)
}

/// Reads the sync folder's key as the player asked, which may have the
/// system ask to unlock its keyring.
#[tauri::command]
pub async fn unlock_sync_folder_key(app: AppHandle) -> Result<(), VaultimeError> {
    on_blocking_pool(move || folder::unlock(&app.state::<Arc<Database>>())).await
}

/// Lets go of the key of an earlier pick of the sync folder that stopped
/// halfway and stays until it can remove what it wrote, so the player can
/// choose again. What that pick wrote there stays unreadable, for the
/// player to delete.
#[tauri::command]
pub async fn let_go_of_sync_folder_pick(app: AppHandle) -> Result<(), VaultimeError> {
    on_blocking_pool(move || folder::let_go_of_pick(&app.state::<Arc<Database>>())).await
}

/// Opens the sync folder another PC encrypted with its recovery key, and
/// copies a backup of this PC there right away, so the others find it. One
/// that does not get there, or waits for another copy, says why in the
/// section, as the key is kept either way.
#[tauri::command]
pub async fn open_sync_folder_with_recovery_key(
    app: AppHandle,
    recovery_key: String,
) -> Result<(), VaultimeError> {
    on_blocking_pool(move || {
        folder::open_with_recovery(&app.state::<Arc<Database>>(), &recovery_key, || {
            copy_into_folder(&app)
        })
    })
    .await
}

/// Encrypts a sync folder of plain backups and returns its recovery key to
/// show once. A backup of this PC goes in sealed right away and takes its
/// plain ones away, and one that does not get there says why in the
/// section.
#[tauri::command]
pub async fn encrypt_sync_folder(app: AppHandle) -> Result<NewRecoveryKey, VaultimeError> {
    on_blocking_pool(move || {
        folder::encrypt(&app.state::<Arc<Database>>(), || copy_into_folder(&app))
    })
    .await
}

/// Deletes the plain backups of another PC from the encrypted sync folder.
#[tauri::command]
pub async fn delete_sync_folder_plain_backups(
    app: AppHandle,
    device_id: String,
) -> Result<(), VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        folder::delete_plain(&db, &device_id)
    })
    .await
}

/// Changes the key of the sync folder and returns the new recovery key to
/// show once. With `account` the cloud account's other devices take it by
/// themselves. A backup of this PC goes in with the new key right away and
/// takes the ones with the old key away, and one that does not get there
/// says why in the section.
#[tauri::command]
pub async fn change_sync_folder_key(
    app: AppHandle,
    account: bool,
) -> Result<NewRecoveryKey, VaultimeError> {
    on_blocking_pool(move || {
        folder::change_key(&app.state::<Arc<Database>>(), account, || {
            copy_into_folder(&app)
        })
    })
    .await
}

/// Takes the sync folder's key from the cloud account this PC is signed in
/// to, and once it came, copies a backup of this PC in right away, one that
/// does not get there saying why in the section. Whether it opened the
/// folder. Unless the player `asked`, the credential store never asks, and
/// a store that would ask fails as locked.
#[tauri::command]
pub async fn open_sync_folder_with_account(
    app: AppHandle,
    asked: bool,
) -> Result<bool, VaultimeError> {
    on_blocking_pool(move || {
        folder::open_with_account(&app.state::<Arc<Database>>(), asked, || {
            copy_into_folder(&app)
        })
    })
    .await
}

/// The backup of this PC a step puts into the sync folder.
fn copy_into_folder(app: &AppHandle) -> Result<(), VaultimeError> {
    auto::back_up_to_sync_folder(
        &app.state::<Arc<Database>>(),
        &app.state::<AssetManager>(),
        &app.state::<AppContext>(),
    )
    .map(|_| ())
}

/// Shows a new code that lets one PC into the sync folder.
#[tauri::command]
pub async fn offer_sync_folder_code(app: AppHandle) -> Result<JoinOffer, VaultimeError> {
    on_blocking_pool(move || folder::offer(&app.state::<Arc<Database>>())).await
}

/// What came of the code this PC shows, looked at every few seconds.
#[tauri::command]
pub async fn look_at_sync_folder_code(app: AppHandle) -> Result<Option<JoinOffer>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        folder::look_at_offer(&db)
    })
    .await
}

/// Lets in the PC that typed the code this PC shows.
#[tauri::command]
pub async fn let_in_sync_folder_pc(app: AppHandle) -> Result<JoinOffer, VaultimeError> {
    on_blocking_pool(move || folder::let_in(&app.state::<Arc<Database>>())).await
}

/// Ends the code this PC shows.
#[tauri::command]
pub async fn end_sync_folder_code(app: AppHandle) -> Result<(), VaultimeError> {
    on_blocking_pool(move || {
        folder::cancel_offer(&app.state::<Arc<Database>>());
        Ok(())
    })
    .await
}

/// Takes a code another PC shows, on a PC without the folder's key.
#[tauri::command]
pub async fn take_sync_folder_code(
    app: AppHandle,
    code: String,
) -> Result<JoinStep, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        folder::take_code(&db, &code)
    })
    .await
}

/// Looks for the answer to the code this PC took, every few seconds. Once
/// the key is kept, a backup of this PC goes into the folder right away, and
/// one that does not get there says why in the section.
#[tauri::command]
pub async fn wait_for_sync_folder_key(app: AppHandle) -> Result<JoinStep, VaultimeError> {
    on_blocking_pool(move || {
        folder::look_for_answer(&app.state::<Arc<Database>>(), || copy_into_folder(&app))
    })
    .await
}

/// Stops waiting for the answer to a code.
#[tauri::command]
pub async fn stop_waiting_for_sync_folder_key(app: AppHandle) -> Result<(), VaultimeError> {
    on_blocking_pool(move || {
        folder::cancel_code(&app.state::<Arc<Database>>());
        Ok(())
    })
    .await
}

/// Notes that the player keeps the recovery key of the sync folder the
/// page showed, of the key whose check is `check`, so the section stops
/// offering a new key.
#[tauri::command]
pub async fn confirm_sync_folder_recovery_key(
    app: AppHandle,
    check: String,
) -> Result<(), VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        folder::confirm_recovery_key(&db, &check)
    })
    .await
}

/// Saves the recovery key of the sync folder to a text file the player
/// picked, and returns where it went.
#[tauri::command]
pub async fn save_sync_folder_recovery_key(
    app: AppHandle,
    path: String,
    recovery_key: String,
) -> Result<String, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        folder::save_recovery_key(&db, Path::new(&path), &recovery_key)
            .map(|path| path.display().to_string())
    })
    .await
}

/// The newest backup of every PC in the sync folder, or why the folder
/// cannot be read now, which the page shows in their place. Why the last
/// backup of this PC did not get there goes on its row, on the first row
/// while it has none there, or in their place when there are none.
#[tauri::command]
pub async fn list_sync_folder_pcs(app: AppHandle) -> Result<Vec<FolderPc>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        if let Some(problem) = folder::reading_problem(&db) {
            return Err(VaultimeError::Invalid(problem));
        }
        let mut pcs = folder::list_pcs(&db)?;
        if let Some(problem) = folder::publish_problem(&db) {
            // The others stay, to merge and restore.
            let row = pcs.iter().position(|pc| pc.this_pc).unwrap_or(0);
            match pcs.get_mut(row) {
                Some(row) => row.problem = Some(problem),
                None => return Err(VaultimeError::Invalid(problem)),
            }
        }
        Ok(pcs)
    })
    .await
}

/// What merging the newest sync folder backup of a PC would bring in.
#[tauri::command]
pub async fn preview_sync_merge(
    app: AppHandle,
    device_id: String,
    trust_new_keys: bool,
) -> Result<MergePreview, VaultimeError> {
    on_blocking_pool(move || {
        folder::preview_merge(
            &app.state::<Arc<Database>>(),
            &app.state::<AppContext>(),
            &device_id,
            trust_new_keys,
        )
    })
    .await
}

/// Merges the sync folder backup the preview showed, with the player's
/// choice for each game.
#[tauri::command]
pub async fn merge_sync_backup(
    app: AppHandle,
    device_id: String,
    choices: Vec<GameChoice>,
    trust_new_keys: bool,
) -> Result<MergeSummary, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        crate::integrity::ledger::read_key_for_player(&db)?;
        folder::merge_backup(
            &db,
            &app.state::<AssetManager>(),
            &app.state::<AppContext>(),
            &device_id,
            &choices,
            trust_new_keys,
        )
    })
    .await
}

/// Lets go of a sync folder backup a preview put together, and says why
/// when it could not.
#[tauri::command]
pub async fn discard_sync_merge(app: AppHandle, device_id: String) -> Result<(), VaultimeError> {
    on_blocking_pool(move || {
        let app_context = app.state::<AppContext>();
        folder::discard(&app_context, &device_id)
    })
    .await
}

/// Merges the newer sync folder backups of the PCs merged here before, as
/// far as they need no choice of the player, and fills in the images that
/// came after the merge that wanted them.
#[tauri::command]
pub async fn merge_due_sync_backups(app: AppHandle) -> Result<Vec<AutoMerge>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let asset_manager = app.state::<AssetManager>();
        let app_context = app.state::<AppContext>();
        // The page asks for these by itself, so they never ask the store.
        let done = crate::secure_storage::quietly(|| {
            folder::merge_due(&db, &asset_manager, &app_context)
        })?;
        let filled = folder::fill_in_images(&db, &asset_manager);
        if filled > 0
            || done
                .iter()
                .any(|merge| merge.sessions_added + merge.sessions_grown > 0)
        {
            let _ = app.emit(LIBRARY_CHANGED_EVENT, ());
        }
        Ok(done)
    })
    .await
}

/// The newest sync folder backup of a PC as a restore would see it.
#[tauri::command]
pub async fn inspect_sync_backup(
    app: AppHandle,
    device_id: String,
) -> Result<LocalBackupSummary, VaultimeError> {
    on_blocking_pool(move || {
        folder::inspect(
            &app.state::<Arc<Database>>(),
            &app.state::<AppContext>(),
            &device_id,
        )
    })
    .await
}

/// Restores the sync folder backup of a PC that the inspection showed.
#[tauri::command]
pub async fn restore_sync_backup(
    app: AppHandle,
    device_id: String,
    take_over: bool,
) -> Result<LocalBackupSummary, VaultimeError> {
    on_blocking_pool(move || restore(&app, &device_id, take_over)).await
}

/// `restore_sync_backup` on the blocking pool.
fn restore(
    app: &AppHandle,
    device_id: &str,
    take_over: bool,
) -> Result<LocalBackupSummary, VaultimeError> {
    let db = app.state::<Arc<Database>>();
    crate::integrity::ledger::read_key_for_player(&db)?;
    let recorded = TrackingEngine::may_restore(&db)?;
    let engine = app.state::<TrackingEngine>();
    let summary = folder::restore(
        &db,
        &app.state::<AssetManager>(),
        &app.state::<AppContext>(),
        device_id,
        take_over,
        |import| {
            engine.while_paused(&db, || {
                recorded.check(&db)?;
                import()
            })
        },
    )?;
    let location = folder::root(&db)
        .map_or_default(|root| root.join(device_id).to_string_lossy().into_owned());
    record_snapshot(
        &db,
        &summary.source_device_id,
        &summary.overall_checksum,
        &location,
        RESTORE_LABEL,
    );
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::testing::Pc;

    #[test]
    fn spaced_path_not_picked() {
        // Its folder is there under the name without the space.
        let laptop = Pc::new("laptop");
        let named = laptop.context.app_dir.join("Dropbox");
        std::fs::create_dir_all(&named).unwrap();
        let spaced = format!("{} ", named.display());
        assert!(pick(&laptop.db, Some(&spaced), || Ok(())).is_err());
        assert_eq!(folder::root(&laptop.db), None);
    }
}
