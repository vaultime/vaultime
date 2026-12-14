// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! A phone joins the account of a PC by the QR code the PC shows. The PC
//! opens the link and lets the phone in, the phone reads the code, joins and
//! claims its sign-in. The core keeps the link's keys, the page only shows
//! the code and the digits.

use std::collections::HashSet;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use tauri::{AppHandle, Manager};

use super::on_blocking_pool;
use crate::cloud::link::{self, ClaimStatus, LinkPreview, LinkStatus, OpenedLink, OwnLedger};
use crate::cloud::session::Online;
use crate::constants::CLOUD_LINK_TRUST_SETTING;
use crate::db::connection::Database;
use crate::db::repo::{devices, settings};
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
            &mut |noted| note_trust(&db, noted),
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

/// The keys of the PC that let this phone in, as a claim notes them.
#[derive(Serialize, Deserialize)]
struct NotedTrust {
    device_id: String,
    keys: HashSet<String>,
}

/// Notes the keys of the PC that let this phone in, or lets go of them.
fn note_trust(db: &Database, noted: Option<(&str, &HashSet<String>)>) -> Result<(), VaultimeError> {
    let value = match noted {
        Some((device_id, keys)) => serde_json::to_string(&NotedTrust {
            device_id: device_id.to_owned(),
            keys: keys.clone(),
        })
        .map_err(|error| VaultimeError::Cloud(format!("failed to note the keys: {error}")))?,
        None => String::new(),
    };
    settings::set_setting(db, CLOUD_LINK_TRUST_SETTING, &value)
}

/// Records the keys of the PC that let this phone in, which a claim noted
/// but did not record, at a start, see `link::trust_left_over`.
pub(crate) fn trust_noted(db: &Database) -> Result<(), VaultimeError> {
    let Some(value) =
        settings::get_setting(db, CLOUD_LINK_TRUST_SETTING)?.filter(|value| !value.is_empty())
    else {
        return Ok(());
    };
    // A note that does not read vouches for nothing.
    if let Ok(noted) = serde_json::from_str::<NotedTrust>(&value) {
        link::trust_left_over(&noted.device_id, &noted.keys, &mut |device, keys| {
            trust_keys(db, device, keys)
        })?;
    }
    note_trust(db, None)
}

fn own_ledger() -> Result<OwnLedger, VaultimeError> {
    Ok(OwnLedger {
        device_id: ledger::this_device()?,
        current: ledger::key_id()?,
        keys: ledger::own_keys()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::keys::AccountKey;

    /// A database with a ledger begun, as this device's.
    fn database() -> Database {
        let db = Database::open_in_memory().unwrap();
        let device = ledger::this_device().unwrap();
        devices::ensure_device(&db, &device, "android", "0.0.0").unwrap();
        db.with_transaction(|conn| ledger::begin_if_empty(conn, "first_start"))
            .unwrap();
        db
    }

    fn trusted(db: &Database) -> Option<HashSet<String>> {
        db.with_conn(|conn| ledger::known_keys(conn, "pc-1"))
            .unwrap()
    }

    #[test]
    fn noted_keys_trusted_at_start() {
        let db = database();
        let keys = HashSet::from(["ab".repeat(32)]);
        note_trust(&db, Some(("pc-1", &keys))).unwrap();
        crate::cloud::fake::signed_in(
            "http://127.0.0.1:9",
            "account-1",
            &AccountKey::new().unwrap(),
        );
        trust_noted(&db).unwrap();
        assert_eq!(trusted(&db), Some(keys));
        assert_eq!(
            settings::get_setting(&db, CLOUD_LINK_TRUST_SETTING)
                .unwrap()
                .as_deref(),
            Some("")
        );
    }

    #[test]
    fn signed_out_note_trusts_nothing() {
        let db = database();
        note_trust(&db, Some(("pc-1", &HashSet::from(["ab".repeat(32)])))).unwrap();
        trust_noted(&db).unwrap();
        assert_eq!(trusted(&db), Some(HashSet::new()));
        assert_eq!(
            settings::get_setting(&db, CLOUD_LINK_TRUST_SETTING)
                .unwrap()
                .as_deref(),
            Some("")
        );
    }
}
