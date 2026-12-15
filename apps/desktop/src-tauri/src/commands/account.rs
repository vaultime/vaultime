// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The cloud account, signed up, in and out by the core, which keeps the
//! sign-in and the account key in the OS credential store. The page only
//! passes what the player typed and never holds a token or a key.

use std::path::Path;
use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, Manager};
use zeroize::Zeroizing;

use super::on_blocking_pool;

use crate::cloud::{account, session};
use crate::db::connection::Database;
use crate::db::repo::devices;
use crate::error::VaultimeError;
use crate::integrity::ledger;
use crate::secure_storage;

/// The account this device is signed in to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct CloudAccount {
    pub server: String,
    pub username: String,
    pub account_id: String,
}

/// The account this device is signed in to, if any. Read as the app starts
/// without asking, so a locked store fails as locked, and with `unlock` as
/// the player asked, which may have the store ask.
#[tauri::command]
pub async fn cloud_account(unlock: bool) -> Result<Option<CloudAccount>, VaultimeError> {
    on_blocking_pool(move || {
        let read = || -> Result<_, VaultimeError> {
            Ok(session::kept()?.map(|kept| CloudAccount {
                server: kept.server,
                username: kept.username,
                account_id: kept.account_id,
            }))
        };
        if unlock {
            session::unlock()?;
            read()
        } else {
            secure_storage::quietly(read)
        }
    })
    .await
}

/// Makes an account on `server` and signs this device in. Returns the
/// recovery key, which the page shows once.
#[tauri::command]
pub async fn cloud_sign_up(
    app: AppHandle,
    server: String,
    username: String,
    password: String,
    signup_code: Option<String>,
) -> Result<account::ShownKey, VaultimeError> {
    on_blocking_pool(move || {
        account::sign_up(
            &server,
            &username,
            &password,
            signup_code.as_deref(),
            &this_device(&app)?,
        )
    })
    .await
}

#[tauri::command]
pub async fn cloud_sign_in(
    app: AppHandle,
    server: String,
    username: String,
    password: String,
) -> Result<(), VaultimeError> {
    on_blocking_pool(move || account::sign_in(&server, &username, &password, &this_device(&app)?))
        .await
}

/// Sets a new password with the recovery key and signs this device in.
#[tauri::command]
pub async fn cloud_recover(
    app: AppHandle,
    server: String,
    username: String,
    recovery_key: String,
    new_password: String,
) -> Result<(), VaultimeError> {
    on_blocking_pool(move || {
        let recovery_key = Zeroizing::new(recovery_key);
        account::recover(
            &server,
            &username,
            &recovery_key,
            &new_password,
            &this_device(&app)?,
        )
    })
    .await
}

#[tauri::command]
pub async fn cloud_change_password(
    current: String,
    new: String,
    sign_out_others: bool,
) -> Result<(), VaultimeError> {
    on_blocking_pool(move || account::change_password(&current, &new, sign_out_others)).await
}

/// Replaces the recovery key, with the current password. Returns the new
/// one, which the page shows once.
#[tauri::command]
pub async fn cloud_new_recovery_key(password: String) -> Result<account::ShownKey, VaultimeError> {
    on_blocking_pool(move || account::new_recovery_key(&password)).await
}

/// Deletes the account on the server, with the current password, and
/// forgets this device's sign-in.
#[tauri::command]
pub async fn cloud_delete_account(password: String) -> Result<(), VaultimeError> {
    on_blocking_pool(move || account::delete_account(&password)).await
}

/// The step of the sign-in that is not finished yet, if any, read like
/// `cloud_account`.
#[tauri::command]
pub async fn cloud_pending(unlock: bool) -> Result<Option<account::PendingStep>, VaultimeError> {
    on_blocking_pool(move || {
        if unlock {
            account::pending()
        } else {
            secure_storage::quietly(account::pending)
        }
    })
    .await
}

/// Finishes the step of the sign-in that is not finished yet. Returns the
/// recovery key it made, which the page shows once.
#[tauri::command]
pub async fn cloud_finish(app: AppHandle) -> Result<Option<account::ShownKey>, VaultimeError> {
    on_blocking_pool(move || account::finish(&this_device(&app)?)).await
}

/// Finishes by itself the step of the sign-in that is not finished yet when
/// it shows nothing once done. Returns what it finished. It runs in the
/// background, so it reads the credential store without asking.
#[tauri::command]
pub async fn cloud_finish_quietly(
    app: AppHandle,
) -> Result<Option<account::PendingKind>, VaultimeError> {
    on_blocking_pool(move || finish_quietly(&app.state::<Arc<Database>>())).await
}

/// The quiet finish of `cloud_finish_quietly`, which the core also runs
/// before its own upload after play where no pages run, see
/// `game_mode::runner`.
pub(crate) fn finish_quietly(db: &Database) -> Result<Option<account::PendingKind>, VaultimeError> {
    secure_storage::quietly(|| account::finish_quietly(&this_device_of(db)?))
}

/// Saves the recovery key the page shows to a text file the player picked.
/// Returns where it went.
#[tauri::command]
pub async fn cloud_save_recovery_key(
    path: String,
    recovery_key: String,
) -> Result<String, VaultimeError> {
    let recovery_key = Zeroizing::new(recovery_key);
    on_blocking_pool(move || {
        account::save_recovery_key(Path::new(&path), &recovery_key)
            .map(|path| path.display().to_string())
    })
    .await
}

/// Tells the server this device's name and version again, as after a rename.
#[tauri::command]
pub async fn cloud_describe_device(app: AppHandle) -> Result<(), VaultimeError> {
    on_blocking_pool(move || account::describe(&this_device(&app)?)).await
}

/// The account of an older Vaultime this install is still signed in to,
/// which can move to the sign-in of this version, read without asking.
#[tauri::command]
pub async fn cloud_old_account() -> Result<Option<account::OldAccount>, VaultimeError> {
    on_blocking_pool(|| secure_storage::quietly(account::old_account)).await
}

/// Moves that account with its password of 0.7 and a new one, with the
/// backup passphrase of 0.7 where this install lacks its key. Returns the
/// recovery key, which the page shows once, also while the move is not
/// finished.
#[tauri::command]
pub async fn cloud_move_old_account(
    app: AppHandle,
    old_password: String,
    new_password: String,
    old_passphrase: Option<String>,
) -> Result<account::ShownKey, VaultimeError> {
    on_blocking_pool(move || {
        account::move_old_account(
            &old_password,
            &new_password,
            old_passphrase.as_deref(),
            &this_device(&app)?,
        )
    })
    .await
}

#[tauri::command]
pub async fn cloud_sign_out() -> Result<(), VaultimeError> {
    on_blocking_pool(account::sign_out).await
}

/// This device as it names itself to the server: the PC its backups name,
/// with the name the player gave it.
fn this_device(app: &AppHandle) -> Result<account::ThisDevice, VaultimeError> {
    this_device_of(&app.state::<Arc<Database>>())
}

/// This device as the account knows it, by its name in `db`.
fn this_device_of(db: &Database) -> Result<account::ThisDevice, VaultimeError> {
    let id = ledger::this_device()?;
    let name = devices::get_device(db, &id)
        .ok()
        .and_then(|device| device.name);
    Ok(account::ThisDevice {
        client_device_id: id,
        name,
    })
}
