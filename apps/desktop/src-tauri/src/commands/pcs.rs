// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! This PC, the other PCs whose sessions are here and merging their backups.

use std::path::Path;
use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, Manager, State};

use super::on_blocking_pool;
use crate::AppContext;
use crate::assets::AssetManager;
use crate::backup::merge::{GameChoice, MergePreview, MergeSummary, SharedPlay};
use crate::backup::{self};
use crate::db::connection::Database;
use crate::db::models::Device;
use crate::db::repo::devices;
use crate::error::VaultimeError;
use crate::integrity::ledger::{self, LedgerReport};

/// Every PC this database knows, this one included.
#[tauri::command]
pub async fn list_devices(app: AppHandle) -> Result<Vec<Device>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        devices::list_devices(&db)
    })
    .await
}

/// Up to when the play of each other device whose backups came in is here,
/// by when the newest one merged was made, for Home.
#[tauri::command]
pub async fn list_shared_play(app: AppHandle) -> Result<Vec<SharedPlay>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        backup::merge::shared_play(&db, &ledger::this_device()?)
    })
    .await
}

/// What merging another PC's backup would bring in.
#[tauri::command]
pub async fn preview_merge(
    app: AppHandle,
    path: String,
    trust_new_keys: bool,
) -> Result<MergePreview, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        let app_context = app.state::<AppContext>();
        backup::merge::preview(&db, &app_context, Path::new(&path), trust_new_keys)
    })
    .await
}

/// Merges another PC's backup, with the player's choice for each game.
#[tauri::command]
pub async fn merge_backup(
    app: AppHandle,
    path: String,
    choices: Vec<GameChoice>,
    trust_new_keys: bool,
) -> Result<MergeSummary, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        crate::integrity::ledger::read_key_for_player(&db)?;
        backup::merge::apply(
            &db,
            &app.state::<AssetManager>(),
            &app.state::<AppContext>(),
            Path::new(&path),
            &choices,
            trust_new_keys,
        )
    })
    .await
}

/// This PC: its name and what the ledgers say about the history.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct ThisPc {
    pub device_id: String,
    pub name: String,
    pub ledger: LedgerReport,
    /// Whether this PC has no history of its own yet, so restoring a backup
    /// of another PC can make it continue as that PC. Never on a phone.
    pub fresh: bool,
    /// Where the key its ledger signs with stands.
    pub key: ledger::KeyState,
    /// The name of the PC whose copied data folder this PC started from.
    pub copied_from: Option<String>,
    /// The backup of that copied data folder while this PC may still
    /// continue as the PC it came from by restoring it, see
    /// `ledger::continues_copy`.
    pub copy_backup: Option<String>,
}

fn this_pc(db: &Database, device_id: &str) -> Result<ThisPc, VaultimeError> {
    let device = devices::get_device(db, device_id)?;
    let copy = ledger::copied_from()?;
    let mut copy_backup = None;
    if let Some(from) = &copy
        && let Some(backup) = &from.backup
        && Path::new(backup).is_dir()
        && db.with_conn(|conn| ledger::continues_copy(conn, &from.device_id))?
    {
        copy_backup = Some(backup.clone());
    }
    Ok(ThisPc {
        name: device.name.unwrap_or_else(|| device.id.clone()),
        device_id: device.id,
        ledger: db.with_conn(ledger::report)?,
        fresh: db.with_conn(ledger::may_take_over)?,
        key: ledger::key_state()?,
        copy_backup,
        copied_from: copy
            .map(|from| {
                db.with_conn(|conn| devices::name_of(conn, &from.device_id))
                    .map(|name| name.unwrap_or(from.device_id))
            })
            .transpose()?,
    })
}

#[tauri::command]
pub async fn get_this_pc(app: AppHandle) -> Result<ThisPc, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        this_pc(&db, &ledger::this_device()?)
    })
    .await
}

/// Reads this PC's key from the credential store as the player asked, which
/// may let the store ask to be unlocked, and signs the play it waited for.
#[tauri::command]
pub async fn unlock_ledger_key(db: State<'_, Arc<Database>>) -> Result<ThisPc, VaultimeError> {
    let db = Arc::clone(&db);
    on_blocking_pool(move || {
        ledger::read_key(&db, true)?;
        this_pc(&db, &ledger::this_device()?)
    })
    .await
}

/// Lets this PC's ledger go on under a new key while the old one waits for
/// a credential store that lost it or no longer opens.
#[tauri::command]
pub async fn sign_with_new_key(db: State<'_, Arc<Database>>) -> Result<ThisPc, VaultimeError> {
    let db = Arc::clone(&db);
    on_blocking_pool(move || {
        ledger::begin_anew(&db, true)?;
        this_pc(&db, &ledger::this_device()?)
    })
    .await
}

#[tauri::command]
pub fn rename_this_pc(db: State<'_, Arc<Database>>, name: String) -> Result<ThisPc, VaultimeError> {
    let this = ledger::this_device()?;
    devices::rename_device(&db, &this, &name)?;
    this_pc(&db, &this)
}
