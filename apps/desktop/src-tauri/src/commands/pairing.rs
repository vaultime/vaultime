// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Pairing over the network at home. A PC opens a code and lets a device in,
//! a phone or another PC takes the code and pairs, and the guest syncs with
//! its hosts. The core keeps the keys and talks to the other device, the
//! page shows the code and the paired devices.

use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::{DateTime, Utc};
use serde::Serialize;
use tauri::State;

use super::on_blocking_pool;

use crate::AppContext;
use crate::backup::merge::{GameChoice, MergePreview, MergeSummary};
use crate::backup::paired;
use crate::constants::{PAIRING_APPROVE_SECS, PAIRING_IDLE_SECS};
use crate::db::connection::Database;
use crate::error::VaultimeError;
use crate::pairing::code::{self, ScanCode, TypedCode};
use crate::pairing::device::{self, Local, PairedDevice, Synced};
use crate::pairing::net;
use crate::pairing::pins::{self, Role};
use crate::pairing::wire::{self, Key, Pattern};
use crate::pairing::{Reading, own_key_noted, pair};

/// The code a PC opened, as the page shows it.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct OpenedPairing {
    /// The text of the QR code, for a phone.
    pub text: String,
    /// The modules of its QR code, a row each, `1` for a dark one.
    pub rows: Vec<String>,
    /// Where a device that types the code dials.
    pub address: String,
    /// The code to type, in groups.
    pub typed: String,
    #[cfg_attr(test, ts(type = "string"))]
    pub expires_at: DateTime<Utc>,
}

/// Reads this device's pairing key, which may ask the player to unlock the
/// credential store, so syncs in the background work again.
#[tauri::command(async)]
pub fn pairing_unlock(app_context: State<'_, AppContext>) -> Result<(), VaultimeError> {
    crate::pairing::unlock(&app_context.app_dir)
}

/// The devices this one paired with.
#[tauri::command(async)]
pub fn pairing_devices(
    db: State<'_, Arc<Database>>,
    app_context: State<'_, AppContext>,
) -> Result<Vec<PairedDevice>, VaultimeError> {
    device::list(&db, &app_context)
}

/// Opens a code for a device to pair with this PC, in place of any open one.
#[cfg(desktop)]
#[tauri::command]
pub async fn pairing_open(local: State<'_, Arc<Local>>) -> Result<OpenedPairing, VaultimeError> {
    let local = Arc::clone(&local);
    on_blocking_pool(move || open(&local)).await
}

#[cfg(desktop)]
fn open(local: &Arc<Local>) -> Result<OpenedPairing, VaultimeError> {
    use crate::pairing::listener;

    let address = crate::pairing::net::home_address().ok_or_else(|| {
        VaultimeError::Offline(
            concat!(
                "This ",
                device!(),
                " is not in a network at home, so no device can reach it."
            )
            .into(),
        )
    })?;
    let public = wire::public_of(&own_key_noted(&local.app.app_dir, Reading::Pairing)?);
    let socket = listener::bind_for_code(address)?;
    let address = socket
        .local_addr()
        .map_err(|error| VaultimeError::Offline(error.to_string()))?;
    let shown =
        local
            .pairing
            .codes
            .open(vec![address], public, device::introduction(&local.db)?)?;
    listener::hand_over(local, socket);
    let text = shown.scan.text();
    Ok(OpenedPairing {
        rows: crate::cloud::link::qr_rows(&text)?,
        text,
        address: address.to_string(),
        typed: shown.typed.shown(),
        expires_at: shown.expires_at,
    })
}

/// How the code this PC opened is going, none when none is open.
#[cfg(desktop)]
#[tauri::command(async)]
pub fn pairing_status(local: State<'_, Arc<Local>>) -> Option<pair::Status> {
    local.pairing.codes.status()
}

/// The player's answer to the device that asks to pair.
#[cfg(desktop)]
#[tauri::command(async)]
pub fn pairing_answer(local: State<'_, Arc<Local>>, allow: bool) -> Result<(), VaultimeError> {
    local.pairing.codes.answer(allow)
}

/// Ends the code this PC opened.
#[cfg(desktop)]
#[tauri::command(async)]
pub fn pairing_close(local: State<'_, Arc<Local>>) {
    local.pairing.codes.close();
}

/// Reads a pairing code in a frame of the camera, grey bytes a row after
/// another, `width` a row, as base64. `None` while it shows none.
#[tauri::command]
pub async fn pairing_scan_code(
    luma: String,
    width: usize,
) -> Result<Option<String>, VaultimeError> {
    on_blocking_pool(move || {
        let luma = STANDARD
            .decode(luma)
            .map_err(|_| VaultimeError::Invalid("The camera sent no picture.".into()))?;
        code::read_frame(width, &luma)
    })
    .await
}

/// What a device says whose code the computer did not take.
const NOT_TAKEN: &str = "The computer did not take the code. Check that it still shows the code and that you scanned or typed that one, then try again.";

/// Pairs over a stream to the host with the handshake `pattern`, waiting
/// for the player on the host to let this device in.
fn join(
    local: &Local,
    addresses: &[String],
    pattern: Pattern,
    host: Option<&Key>,
    (psk, id): (&Key, u64),
) -> Result<PairedDevice, VaultimeError> {
    // The network it reaches the host from is the first one it looks for
    // the host in, known by its router where the system tells it.
    net::resolve_routers();
    let reachable =
        device::reachable_from_home(addresses, &(local.networks)(), net::source_toward)?;
    // Before the dial, as the host gives the first frame only seconds.
    let own = own_key_noted(&local.app.app_dir, Reading::Pairing)?;
    let me = device::introduction(&local.db)?;
    let dialable: Vec<_> = reachable.iter().map(|(address, _)| *address).collect();
    // The host's answer waits for the player.
    let (stream, dialed) = device::dial_any(
        &dialable,
        Duration::from_secs(PAIRING_APPROVE_SECS + PAIRING_IDLE_SECS),
    )?;
    note_stream(id, &stream)?;
    let met = reachable
        .iter()
        .find(|(address, _)| *address == dialed)
        .map(|(_, net)| *net);
    let opening = wire::Opening::pairing(pattern);
    // The host ends a handshake with a wrong code, or from an address that
    // tried too many, without a word to a device that may not know it.
    let channel = wire::dial(stream, &opening, &own, host, Some(psk))
        .map_err(|_| VaultimeError::Invalid(NOT_TAKEN.into()))?;
    let pin = pair::ask(
        channel,
        &me,
        (dialed, met),
        &local.app.app_dir,
        &*local.db,
        || accept(id),
    )?;
    Ok(PairedDevice::from(&pin))
}

/// The join that runs on this device, until it accepted the computer.
struct Joining {
    /// Which join it is, so one that ends never frees the place of another.
    id: u64,
    /// A copy of the connection, which Cancel shuts.
    stream: Option<TcpStream>,
    cancelled: bool,
    accepted: bool,
}

static JOINING: Mutex<Option<Joining>> = Mutex::new(None);
static NEXT_JOIN: AtomicU64 = AtomicU64::new(1);

fn joining() -> MutexGuard<'static, Option<Joining>> {
    JOINING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a device says when the player cancelled the pairing.
const CANCELLED: &str = "You cancelled the pairing.";

/// The join `id` while it was not cancelled.
fn live(joining: &mut Option<Joining>, id: u64) -> Result<&mut Joining, VaultimeError> {
    joining
        .as_mut()
        .filter(|joining| joining.id == id && !joining.cancelled)
        .ok_or_else(|| VaultimeError::Invalid(CANCELLED.into()))
}

/// Keeps a copy of the connection of the join `id`, unless it was cancelled.
fn note_stream(id: u64, stream: &wire::Timed) -> Result<(), VaultimeError> {
    live(&mut joining(), id)?.stream = stream.try_clone().ok();
    Ok(())
}

/// Lets the join `id` accept the computer, unless it was cancelled, after
/// which Cancel no longer stops it.
fn accept(id: u64) -> Result<(), VaultimeError> {
    live(&mut joining(), id)?.accepted = true;
    Ok(())
}

/// Ends the join of this device while it has not accepted the computer.
/// False when it accepted already, so it pairs as the computer let it.
#[tauri::command]
pub fn pairing_cancel_join() -> bool {
    let mut joining = joining();
    let Some(join) = joining.as_mut() else {
        return true;
    };
    if join.accepted {
        return false;
    }
    join.cancelled = true;
    if let Some(stream) = &join.stream {
        let _ = stream.shutdown(Shutdown::Both);
    }
    true
}

/// Runs a join from its start to its end, one at a time, and frees its
/// place after.
fn joined(
    work: impl FnOnce(u64) -> Result<PairedDevice, VaultimeError>,
) -> Result<PairedDevice, VaultimeError> {
    let id = NEXT_JOIN.fetch_add(1, Ordering::Relaxed);
    {
        let mut joining = joining();
        if joining.as_ref().is_some_and(|joining| !joining.cancelled) {
            return Err(VaultimeError::Invalid(
                "This device pairs already. Wait for it or cancel it first.".into(),
            ));
        }
        *joining = Some(Joining {
            id,
            stream: None,
            cancelled: false,
            accepted: false,
        });
    }
    let result = work(id);
    let mut joining = joining();
    if joining.as_ref().is_some_and(|joining| joining.id == id) {
        *joining = None;
    }
    result
}

/// Pairs with the PC whose QR code the camera read.
#[tauri::command]
pub async fn pairing_join_scanned(
    local: State<'_, Arc<Local>>,
    text: String,
) -> Result<PairedDevice, VaultimeError> {
    let code = ScanCode::parse(&text)
        .ok_or_else(|| VaultimeError::Invalid("That is no pairing code of Vaultime.".into()))?;
    let addresses: Vec<String> = code.addresses.iter().map(ToString::to_string).collect();
    let local = Arc::clone(&local);
    on_blocking_pool(move || {
        joined(|id| {
            join(
                &local,
                &addresses,
                Pattern::Scanned,
                Some(&code.host),
                (&code.secret, id),
            )
        })
    })
    .await
}

/// Pairs with the PC at `address` by the code the player typed.
#[tauri::command]
pub async fn pairing_join_typed(
    local: State<'_, Arc<Local>>,
    address: String,
    typed: String,
) -> Result<PairedDevice, VaultimeError> {
    let address = code::typed_address(&address).ok_or_else(|| {
        VaultimeError::Invalid("Type the address as the computer shows it, with its port.".into())
    })?;
    let typed = TypedCode::parse(&typed).ok_or_else(|| {
        VaultimeError::Invalid("That code has a typo. Check it and try again.".into())
    })?;
    let local = Arc::clone(&local);
    on_blocking_pool(move || {
        joined(|id| {
            join(
                &local,
                &[address.to_string()],
                Pattern::Typed,
                None,
                (&typed.psk(), id),
            )
        })
    })
    .await
}

/// Syncs with a PC this device paired with.
#[tauri::command]
pub async fn pairing_sync(
    local: State<'_, Arc<Local>>,
    device_id: String,
) -> Result<Synced, VaultimeError> {
    let local = Arc::clone(&local);
    on_blocking_pool(move || {
        crate::integrity::ledger::read_key_for_player(&local.db)?;
        device::sync_with(&local, &device_id, Reading::Player)
    })
    .await
}

/// Syncs with every PC this device paired with.
#[tauri::command]
pub async fn pairing_sync_all(local: State<'_, Arc<Local>>) -> Result<Vec<Synced>, VaultimeError> {
    let local = Arc::clone(&local);
    on_blocking_pool(move || device::sync_all(&local)).await
}

/// Ends the pairing with a device on this side, which keeps it until the
/// other side heard it. True when it heard at once and nothing of the
/// pairing is left.
#[tauri::command]
pub async fn pairing_remove(
    local: State<'_, Arc<Local>>,
    device_id: String,
    role: Role,
) -> Result<bool, VaultimeError> {
    let local = Arc::clone(&local);
    on_blocking_pool(move || device::remove(&local, &device_id, role)).await
}

/// Lets go of a pairing that ended at once, whether or not the other side
/// heard it, and of what that device handed over once no pairing with it
/// holds.
#[tauri::command(async)]
pub fn pairing_forget(
    app_context: State<'_, AppContext>,
    device_id: String,
    role: Role,
) -> Result<(), VaultimeError> {
    device::forget(&app_context, role, &device_id, |pin| pin.removal.is_some()).map(drop)
}

/// What merging the backup a paired device handed over would bring in.
#[tauri::command(async)]
pub fn pairing_preview_merge(
    db: State<'_, Arc<Database>>,
    app_context: State<'_, AppContext>,
    device_id: String,
    trust_new_keys: bool,
) -> Result<MergePreview, VaultimeError> {
    paired::preview_merge(&db, &app_context, &device_id, trust_new_keys)
}

/// Merges the backup the preview showed, with the player's choice for each
/// game, and notes that nothing of that device waits any longer.
#[tauri::command(async)]
pub fn pairing_merge(
    local: State<'_, Arc<Local>>,
    device_id: String,
    choices: Vec<GameChoice>,
    trust_new_keys: bool,
) -> Result<MergeSummary, VaultimeError> {
    crate::integrity::ledger::read_key_for_player(&local.db)?;
    let summary = paired::merge_backup(
        &local.db,
        &local.assets,
        &local.app,
        &device_id,
        &choices,
        trust_new_keys,
    )?;
    pins::update(&local.app.app_dir, |pins| {
        for pin in pins
            .devices
            .iter_mut()
            .filter(|pin| pin.device_id == device_id)
        {
            pin.waiting = None;
        }
    })?;
    if summary.sessions_added + summary.sessions_grown > 0 {
        (local.merged)();
    }
    Ok(summary)
}

/// Lets go of a backup a preview put together, and says why when it could
/// not.
#[tauri::command(async)]
pub fn pairing_discard_merge(
    app_context: State<'_, AppContext>,
    device_id: String,
) -> Result<(), VaultimeError> {
    paired::discard(&app_context, &device_id)
}
