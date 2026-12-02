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

use super::host::note_merged;
use super::pair::{Introduction, Ledger};
use super::pins::{self, Pin};
use super::sync;
use super::wire::{self, Limits, Pattern, Timed};
use crate::AppContext;
use crate::assets::AssetManager;
use crate::backup::cloud_merge::AutoMerge;
use crate::backup::paired;
use crate::constants::{PAIRING_CONNECTION_SECS, PAIRING_HANDSHAKE_SECS, PAIRING_IDLE_SECS};
use crate::db::connection::Database;
use crate::db::repo::devices;
use crate::error::{Result, VaultimeError};
use crate::integrity::ledger;

/// What a pairing reads and writes on this device.
pub struct Local {
    pub db: std::sync::Arc<Database>,
    pub assets: AssetManager,
    pub app: AppContext,
    /// Tells the pages that a merge brought play in.
    pub merged: Box<dyn Fn() + Send + Sync>,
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
    let mut last = None;
    for address in addresses {
        let Ok(address) = address.parse::<SocketAddr>() else {
            continue;
        };
        match TcpStream::connect_timeout(&address, Duration::from_secs(PAIRING_HANDSHAKE_SECS)) {
            Ok(stream) => {
                let deadline = Instant::now() + Duration::from_secs(PAIRING_CONNECTION_SECS);
                return Ok((Timed::new(stream, Limits::new(idle, deadline))?, address));
            }
            Err(error) => last = Some(error),
        }
    }
    Err(VaultimeError::Offline(match last {
        Some(error) => format!("The computer did not answer: {error}"),
        None => "No address of the computer is known.".into(),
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

/// Syncs with the host `device_id` this device paired with as a guest, and
/// notes how it went on its pin.
pub fn sync_with(local: &Local, device_id: &str) -> Result<Synced> {
    let pin = pins::load(&local.app.app_dir)?
        .hosts()
        .find(|pin| pin.device_id == device_id)
        .cloned()
        .ok_or_else(|| VaultimeError::NotFound("That device is not paired.".into()))?;
    let result = sync_once(local, &pin);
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
            Ok((synced, addresses)) => {
                note_merged(kept, synced.merged.as_ref(), now);
                if !addresses.is_empty() {
                    kept.addresses.clone_from(addresses);
                }
            }
            Err(error) => kept.last_error = Some(error.to_string()),
        }
    })?;
    let synced = result.map(|(synced, _)| synced)?;
    if synced
        .merged
        .as_ref()
        .is_some_and(|merged| merged.sessions_added + merged.sessions_grown > 0)
    {
        (local.merged)();
    }
    Ok(synced)
}

fn sync_once(local: &Local, pin: &Pin) -> Result<(Synced, Vec<String>)> {
    let host_key = pin
        .key()
        .ok_or_else(|| VaultimeError::Invalid("The pin of that device is damaged.".into()))?;
    let (stream, dialed) = dial_any(&pin.addresses, Duration::from_secs(PAIRING_IDLE_SECS))?;
    let mut channel = wire::dial(
        stream,
        Pattern::Sync,
        &super::own_key()?,
        Some(&host_key),
        None,
    )?;
    let since = paired::since(
        &local.db,
        &local.app.app_dir,
        &pin.device_id,
        pin.waiting.is_some(),
    );
    let (hello, took) = sync::ask(
        &mut channel,
        // The guest syncs when it wants its play to go, so it always hands
        // over what it holds now.
        || paired::outgoing(&local.db, &local.assets, &local.app, Duration::ZERO),
        &local.app.app_dir,
        &pin.device_id,
        since,
    )?;
    drop(channel);
    info!(
        "synced with the paired device {} at {dialed}",
        pin.device_id
    );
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
    ))
}
