// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! This device's side of pairing: who it says it is, the ledger it trusts
//! paired devices in, and a sync with a host it paired with as a guest.

use std::collections::HashSet;
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use chrono::Utc;
use log::{info, warn};
use serde::Serialize;

use super::Reading;
use super::host::{note_failed_half, note_merged};
use super::net::HomeNet;
use super::pair::{Introduction, Ledger};
use super::pins::{self, Pin, Role};
use super::sync;
use super::turns::Turns;
use super::wire::{self, Limits, Pattern, Timed};
use crate::AppContext;
use crate::assets::AssetManager;
use crate::backup::cloud_merge::AutoMerge;
use crate::backup::paired;
use crate::constants::{
    LIBRARY_CHANGED_EVENT, PAIRING_CHANGED_EVENT, PAIRING_CONNECTION_SECS, PAIRING_GUEST_SYNC_SECS,
    PAIRING_HANDSHAKE_SECS, PAIRING_IDLE_SECS,
};
use crate::db::connection::Database;
use crate::db::repo::devices;
use crate::error::{Result, VaultimeError};
use crate::integrity::ledger;

/// A paired device as the pages show it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct PairedDevice {
    pub device_id: String,
    pub name: String,
    pub platform: String,
    pub role: Role,
    pub paired_at: String,
    pub last_sync: Option<String>,
    pub last_error: Option<String>,
    /// Why the backup it handed over waits for the player.
    #[cfg_attr(test, ts(type = r#""new_key" | "failing" | null"#))]
    pub waiting: Option<String>,
}

impl From<&Pin> for PairedDevice {
    fn from(pin: &Pin) -> Self {
        Self {
            device_id: pin.device_id.clone(),
            name: pin.name.clone(),
            platform: pin.platform.clone(),
            role: pin.role,
            paired_at: pin.paired_at.clone(),
            last_sync: pin.last_sync.clone(),
            last_error: pin.last_error.clone(),
            waiting: pin.waiting.clone(),
        }
    }
}

#[cfg(target_os = "android")]
fn home_allowed<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> bool {
    crate::phone::network::home_allowed(app)
}

/// Only Android asks the player for the network at home.
#[cfg(not(target_os = "android"))]
fn home_allowed<R: tauri::Runtime>(_: &tauri::AppHandle<R>) -> bool {
    true
}

#[cfg(target_os = "android")]
fn networks<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Vec<HomeNet> {
    crate::phone::network::home_networks(app)
}

#[cfg(not(target_os = "android"))]
fn networks<R: tauri::Runtime>(_: &tauri::AppHandle<R>) -> Vec<HomeNet> {
    super::net::home_networks()
}

/// The devices this one paired with. A backup that waited for the player
/// shows as waiting only while nothing as new of its device came in
/// another way since.
pub fn list(db: &Database, app_dir: &std::path::Path) -> Result<Vec<PairedDevice>> {
    Ok(pins::load(app_dir)?
        .devices
        .iter()
        .map(|pin| {
            let mut device = PairedDevice::from(pin);
            if device.waiting.is_some() && !paired::still_waits(db, app_dir, &pin.device_id) {
                device.waiting = None;
            }
            device
        })
        .collect())
}

/// What a pairing reads and writes on this device.
pub struct Local {
    pub db: std::sync::Arc<Database>,
    pub assets: AssetManager,
    pub app: AppContext,
    /// Tells the pages that a merge brought play in.
    pub merged: Box<dyn Fn() + Send + Sync>,
    /// Tells the pages that a sync's outcome was noted on its pin.
    pub noted: Box<dyn Fn() + Send + Sync>,
    /// Whether this device may reach devices at home now, which Android
    /// 17 and later ask the player for.
    pub home: Box<dyn Fn() -> bool + Send + Sync>,
    /// The networks at home this device is in now.
    pub networks: Box<dyn Fn() -> Vec<HomeNet> + Send + Sync>,
}

impl Local {
    /// The pairing of the app, which tells the pages when a merge brought
    /// play in and when a sync was noted.
    pub fn new<R: tauri::Runtime>(
        app: &tauri::AppHandle<R>,
        db: std::sync::Arc<Database>,
        assets: AssetManager,
        context: AppContext,
    ) -> std::sync::Arc<Self> {
        let (merged, noted, home, networks) = (app.clone(), app.clone(), app.clone(), app.clone());
        std::sync::Arc::new(Self {
            db,
            assets,
            app: context,
            merged: Box::new(move || {
                let _ = tauri::Emitter::emit(&merged, LIBRARY_CHANGED_EVENT, ());
            }),
            noted: Box::new(move || {
                let _ = tauri::Emitter::emit(&noted, PAIRING_CHANGED_EVENT, ());
            }),
            home: Box::new(move || home_allowed(&home)),
            networks: Box::new(move || self::networks(&networks)),
        })
    }
}

impl Ledger for Database {
    fn known(&self, device_id: &str) -> Result<Option<HashSet<String>>> {
        self.with_conn(|conn| ledger::known_keys(conn, device_id))
    }

    fn trust(&self, device_id: &str, keys: &HashSet<String>) -> Result<()> {
        self.with_conn(|conn| ledger::trust_keys(conn, device_id, keys))
    }
}

/// How this device introduces itself to one it pairs with.
pub fn introduction(db: &Database) -> Result<Introduction> {
    let device_id = ledger::this_device()?;
    let mut ledger_keys: Vec<String> = ledger::own_keys()?.into_iter().collect();
    ledger_keys.sort();
    Ok(Introduction {
        name: devices::get_device(db, &device_id)
            .ok()
            .and_then(|device| device.name)
            .unwrap_or_default(),
        device_id,
        platform: std::env::consts::OS.into(),
        app_version: env!("CARGO_PKG_VERSION").into(),
        ledger_keys,
        addresses: Vec::new(),
    })
}

/// A stream to the first of `addresses` that answers, each read and write
/// waiting at most `idle` and the whole connection lasting
/// `PAIRING_CONNECTION_SECS`.
pub fn dial_any(addresses: &[String], idle: Duration) -> Result<(Timed, SocketAddr)> {
    let mut answered = false;
    for address in addresses {
        let Ok(address) = address.parse::<SocketAddr>() else {
            continue;
        };
        match TcpStream::connect_timeout(&address, Duration::from_secs(PAIRING_HANDSHAKE_SECS)) {
            Ok(stream) => {
                let deadline = Instant::now() + Duration::from_secs(PAIRING_CONNECTION_SECS);
                return Ok((Timed::new(stream, Limits::new(idle, deadline))?, address));
            }
            Err(error) => {
                answered = true;
                warn!("the paired computer did not answer at {address}: {error}");
            }
        }
    }
    // Its address in the network at home may have changed, which only a
    // new pairing tells this device.
    Err(VaultimeError::Offline(if answered {
        "The computer did not answer. If it is on and in this network, it may have a new address there: remove it under Devices at home and pair again.".into()
    } else {
        "No address of the computer is known. Remove it under Devices at home and pair again."
            .into()
    }))
}

/// How the sync with a paired device went.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, rename = "PairedSync"))]
pub struct Synced {
    pub device_id: String,
    /// What came of the backup it handed over, none when it had nothing newer.
    pub merged: Option<AutoMerge>,
}

/// The hosts this device syncs with now, by id.
static SYNCING: Turns<String> = Turns::new();

/// Syncs with the host `device_id` this device paired with as a guest, and
/// notes how it went on its pin, reading the pairing key by `reading`. A
/// host that is busy is no failure, as the next sync gets its turn.
pub fn sync_with(local: &Local, device_id: &str, reading: Reading) -> Result<Synced> {
    // A sync asked for while another with this host runs, like Sync now
    // during the hourly one, follows it and reads what it noted.
    let _turn = SYNCING
        .take(
            device_id.to_owned(),
            Duration::from_secs(PAIRING_CONNECTION_SECS),
        )
        .ok_or_else(|| VaultimeError::Busy("A sync with that computer still runs.".into()))?;
    let pin = pins::load(&local.app.app_dir)?
        .hosts()
        .find(|pin| pin.device_id == device_id)
        .cloned()
        .ok_or_else(|| VaultimeError::NotFound("That device is not paired.".into()))?;
    let result = sync_once(local, &pin, reading);
    // Play that came in reaches the pages even when the pins fail to write.
    if let Ok((synced, ..)) = &result
        && synced
            .merged
            .as_ref()
            .is_some_and(|merged| merged.sessions_added + merged.sessions_grown > 0)
    {
        (local.merged)();
    }
    let now = Utc::now().to_rfc3339();
    pins::update(&local.app.app_dir, |pins| {
        let Some(kept) = pins
            .devices
            .iter_mut()
            .find(|kept| kept.role == pin.role && kept.device_id == pin.device_id)
        else {
            return;
        };
        match &result {
            Ok((synced, addresses, went)) => {
                note_merged(kept, synced.merged.as_ref(), now);
                if !addresses.is_empty() {
                    kept.addresses.clone_from(addresses);
                }
                if let Err(error) = went {
                    note_failed_half(kept, error);
                }
            }
            Err(VaultimeError::Busy(_)) => {}
            Err(error) => kept.last_error = Some(error.user_message()),
        }
    })?;
    (local.noted)();
    let (synced, _, went) = result?;
    went.map(|()| synced)
}

/// Syncs with every host this device paired with as a guest, one after
/// another. A host that does not answer is noted on its pin.
pub fn sync_all(local: &Local) -> Result<Vec<Synced>> {
    let hosts: Vec<String> = pins::load(&local.app.app_dir)?
        .hosts()
        .map(|pin| pin.device_id.clone())
        .collect();
    let mut synced = Vec::new();
    for host in hosts {
        match sync_with(local, &host, Reading::Background) {
            Ok(done) => synced.push(done),
            Err(error) => warn!("could not sync with the paired device {host}: {error}"),
        }
    }
    Ok(synced)
}

/// Syncs a PC with the hosts it paired with as a guest at start and every
/// `PAIRING_GUEST_SYNC_SECS`.
pub fn start_guest_syncs(local: std::sync::Arc<Local>) {
    let spawned = std::thread::Builder::new()
        .name("vaultime-paired-sync".into())
        .spawn(move || {
            loop {
                if let Err(error) = sync_all(&local) {
                    warn!("could not sync with the paired devices: {error}");
                }
                std::thread::sleep(Duration::from_secs(PAIRING_GUEST_SYNC_SECS));
            }
        });
    if let Err(error) = spawned {
        warn!("could not start syncing with the paired devices: {error}");
    }
}

/// One sync with the host `pin` names: what came in, where the host
/// listens and how the sync went once both got past the greeting.
fn sync_once(
    local: &Local,
    pin: &Pin,
    reading: Reading,
) -> Result<(Synced, Vec<String>, Result<()>)> {
    let host_key = pin
        .key()
        .ok_or_else(|| VaultimeError::Invalid("The pin of that device is damaged.".into()))?;
    // Before the dial, as the host gives the first frame only seconds and
    // the database or the credential store may make this device wait.
    let own = super::own_key(reading)?;
    let since = paired::since(&local.db, &local.app.app_dir, &pin.device_id);
    // Android lets a dial without it only time out, which reads like a
    // computer that is away.
    if !(local.home)() {
        return Err(VaultimeError::Offline(
            "Android keeps Vaultime from your computer at home. Allow Nearby devices for Vaultime in its settings.".into(),
        ));
    }
    let (stream, dialed) = dial_any(&pin.addresses, Duration::from_secs(PAIRING_IDLE_SECS))?;
    let mut channel = wire::dial(stream, Pattern::Sync, &own, Some(&host_key), None)?;
    let (hello, asked) = sync::ask(
        &mut channel,
        // The guest syncs when it wants its play to go, so it always hands
        // over what it holds now.
        || paired::outgoing(&local.db, &local.assets, &local.app, Duration::ZERO),
        &local.app.app_dir,
        &pin.device_id,
        since,
    )?;
    drop(channel);
    let (took, went) = asked.split();
    match &went {
        Ok(()) => info!(
            "synced with the paired device {} at {dialed}",
            pin.device_id
        ),
        Err(error) => warn!(
            "synced only in part with the paired device {} at {dialed}: {error}",
            pin.device_id
        ),
    }
    let merged = took.and_then(|_| {
        paired::merge_received(
            &local.db,
            &local.assets,
            &local.app,
            &pin.device_id,
            Some(pin.name.clone()),
        )
    });
    if let Some(merged) = merged.as_ref().filter(|merged| merged.outcome == "error") {
        warn!("the backup of {} did not merge here", merged.device_id);
    }
    // The address that answered first, as it likely answers next time.
    let mut addresses = hello.addresses;
    let dialed = dialed.to_string();
    addresses.retain(|address| *address != dialed);
    addresses.insert(0, dialed);
    Ok((
        Synced {
            device_id: pin.device_id.clone(),
            merged,
        },
        addresses,
        went,
    ))
}
