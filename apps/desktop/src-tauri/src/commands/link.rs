// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! A phone joins the account of a PC by the QR code the PC shows. The PC
//! opens the link and lets the phone in, the phone reads the code, joins and
//! claims its sign-in. The core keeps the link's keys, the page only shows
//! the code and the digits.

use std::collections::HashSet;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use tauri::{AppHandle, Manager};

use super::on_blocking_pool;
use crate::cloud::link::{self, ClaimStatus, LinkPreview, LinkStatus, OpenedLink, OwnLedger};
use crate::cloud::session::Online;
use crate::db::connection::Database;
use crate::db::repo::devices;
use crate::error::VaultimeError;
use crate::integrity::ledger;

/// Opens a link for a phone to join this PC's account and returns the text
/// of its QR code.
#[tauri::command]
pub async fn cloud_open_link() -> Result<OpenedLink, VaultimeError> {
    on_blocking_pool(|| link::open(&Online::open()?)).await
}

/// How the link this PC opened is going. Once the phone has its sign-in,
/// this PC trusts its ledger keys.
#[tauri::command]
pub async fn cloud_link_status(app: AppHandle) -> Result<LinkStatus, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        link::status(
            &Online::open()?,
            &own_ledger()?,
            &|device| db.with_conn(|conn| ledger::known_keys(conn, device)),
            &mut |device, keys| trust_keys(&db, device, keys),
        )
    })
    .await
}

/// Lets in the phone that asks, once the player saw the same digits on both.
#[tauri::command]
pub async fn cloud_approve_link() -> Result<(), VaultimeError> {
    on_blocking_pool(|| link::approve(&Online::open()?, &own_ledger()?)).await
}

/// Ends the link this PC opened.
#[tauri::command]
pub async fn cloud_close_link() -> Result<(), VaultimeError> {
    on_blocking_pool(|| {
        link::close(&Online::open()?);
        Ok(())
    })
    .await
}

/// Reads a code in a frame of the camera, grey bytes a row after another,
/// `width` a row, as base64, which Android's IPC carries as text alone.
/// `None` while it shows none.
#[tauri::command]
pub async fn cloud_scan_code(
    luma: String,
    width: usize,
) -> Result<Option<LinkPreview>, VaultimeError> {
    on_blocking_pool(move || {
        let luma = STANDARD
            .decode(luma)
            .map_err(|_| VaultimeError::Invalid("The camera sent no picture.".into()))?;
        link::read_frame(width, &luma)
    })
    .await
}

/// Joins with the code read last and returns the digits the PC shows too.
#[tauri::command]
pub async fn cloud_join_link(app: AppHandle) -> Result<String, VaultimeError> {
    on_blocking_pool(move || {
        let me = own_ledger()?;
        let name = devices::get_device(&app.state::<Arc<Database>>(), &me.device_id)
            .ok()
            .and_then(|device| device.name)
            .unwrap_or_default();
        link::join(&me, &name)
    })
    .await
}

/// Asks for the sign-in the PC let this phone in with. Once it comes, this
/// phone trusts the ledger keys of that PC, unless it knows that PC by
/// other keys.
#[tauri::command]
pub async fn cloud_claim_link(app: AppHandle) -> Result<ClaimStatus, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        link::claim(
            &own_ledger()?,
            &|device| db.with_conn(|conn| ledger::known_keys(conn, device)),
            &mut |device, keys| trust_keys(&db, device, keys),
        )
    })
    .await
}

/// Notes in this device's ledger that it trusts `keys` for `device`,
/// signed with its key, which a restore swaps, and asks the upkeep to look
/// at the choice of copies of phone play, which may follow them.
fn trust_keys(db: &Database, device: &str, keys: &HashSet<String>) -> Result<(), VaultimeError> {
    let _ledger = crate::backup::ledger_moves(db);
    db.with_conn(|conn| ledger::trust_keys(conn, device, keys))?;
    db.ask_look();
    Ok(())
}

fn own_ledger() -> Result<OwnLedger, VaultimeError> {
    Ok(OwnLedger {
        device_id: ledger::this_device()?,
        current: ledger::key_id()?,
        keys: ledger::own_keys()?,
    })
}
