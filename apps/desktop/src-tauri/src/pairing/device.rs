// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! This device's side of pairing: who it says it is, the ledger it trusts
//! paired devices in, and a sync with a host it paired with as a guest.

use std::collections::HashSet;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use chrono::Utc;
use log::{info, warn};
use serde::Serialize;

use super::find::FindKey;
use super::host::{note_failed_half, note_merged};
use super::look::{Found, Looked, look};
use super::net::HomeNet;
use super::pair::{Introduction, Ledger};
use super::pins::{self, KnownNet, Pin, Removed, Role};
use super::sync;
use super::turns::Turn;
use super::wire::{self, Limits, Opening, Timed};
use super::{KeyTrouble, Reading};
use crate::AppContext;
use crate::assets::AssetManager;
use crate::backup::cloud_merge::AutoMerge;
use crate::backup::paired;
use crate::constants::{
    PAIRING_BUSY_RETRY_SECS, PAIRING_BUSY_TRIES, PAIRING_CONNECTION_SECS, PAIRING_GUEST_SYNC_SECS,
    PAIRING_HANDSHAKE_SECS, PAIRING_IDLE_SECS,
};
use crate::db::connection::Database;
use crate::db::repo::devices;
use crate::error::{Result, VaultimeError};
use crate::integrity::ledger::{self, Proof, Side};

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
    /// Whether a sync failed as the credential store would not give the
    /// pairing key without asking, which Unlock answers.
    pub locked: bool,
    /// Where the pairing ended, none while it holds.
    pub removed: Option<Removed>,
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
            locked: pin.locked,
            removed: pin.removed(),
        }
    }
}

/// Only Android asks the player for the network at home, which a phone's
/// pairing asks it through `phone::side`.
#[cfg(desktop)]
#[expect(
    clippy::unnecessary_wraps,
    reason = "Android's answer may fail, which a sync says"
)]
fn home_allowed() -> Result<bool> {
    Ok(true)
}

/// The devices this one paired with, once it let go of the removals no
/// one heard in time. A backup that waited for the player shows as
/// waiting only while nothing as new of its device came in another way
/// since, and play this device kept back for its ledger's key shows as kept
/// back only while it may not share, as only the next sync with that
/// device writes its pin again.
pub fn list(db: &Database, app: &AppContext) -> Result<Vec<PairedDevice>> {
    if let Err(error) = sweep(app) {
        warn!("could not let go of the removed pairings: {error}");
    }
    let app_dir = &app.app_dir;
    let shares = ledger::may_share().unwrap_or(false);
    Ok(pins::load(app_dir)?
        .devices
        .iter()
        .map(|pin| {
            let mut device = PairedDevice::from(pin);
            if device.waiting.is_some() && !paired::still_waits(db, app_dir, &pin.device_id) {
                device.waiting = None;
            }
            if shares {
                device.last_error = device.last_error.as_deref().and_then(shared_again);
            }
            device
        })
        .collect())
}

/// `note` without what a sync said of play this device kept back for its
/// ledger's key or the stand-ins it owes, which a sync adds last, none when
/// nothing else is left.
fn shared_again(note: &str) -> Option<String> {
    let left = [ledger::KEY_WAITS, ledger::KEY_UNKEPT, ledger::REPAIR_OWED]
        .into_iter()
        .find_map(|kept| note.strip_suffix(kept))
        .unwrap_or(note)
        .trim_end();
    (!left.is_empty()).then(|| left.to_owned())
}

/// Lets go of what `device_id` handed over unless a pairing with it still
/// `holds`.
pub(super) fn let_go_unless(app: &AppContext, holds: bool, device_id: &str) {
    if !holds {
        paired::forget(app, device_id);
    }
}

/// Lets go of the pin of `device_id` in `role` that `which` picks, and of
/// what that device handed over once no pairing with it holds. True when
/// such a pin was there.
pub fn forget(
    app: &AppContext,
    role: Role,
    device_id: &str,
    which: impl Fn(&Pin) -> bool,
) -> Result<bool> {
    let (dropped, holds) = pins::update(&app.app_dir, |pins| {
        let before = pins.devices.len();
        pins.devices
            .retain(|pin| pin.role != role || pin.device_id != device_id || !which(pin));
        (pins.devices.len() < before, pins.holds(device_id))
    })?;
    if dropped {
        let_go_unless(app, holds, device_id);
    }
    Ok(dropped)
}

/// Lets go of the pins whose removal is `PAIRING_REMOVAL_KEEP_SECS` old,
/// heard or not, and of what those devices handed over.
pub fn sweep(app: &AppContext) -> Result<()> {
    let now = Utc::now();
    // Written only when one is over, as the pages and the listener ask often.
    if pins::load(&app.app_dir)?
        .devices
        .iter()
        .all(|pin| pin.lingers(now))
    {
        return Ok(());
    }
    let gone = pins::update(&app.app_dir, |pins| {
        let gone = pins.sweep(now);
        gone.into_iter()
            .map(|device_id| {
                let holds = pins.holds(&device_id);
                (device_id, holds)
            })
            .collect::<Vec<_>>()
    })?;
    for (device_id, holds) in gone {
        info!(
            "let go of the removed pairing with the paired {}",
            super::log_name(&device_id)
        );
        let_go_unless(app, holds, &device_id);
    }
    Ok(())
}

/// Ends the pairing with `device_id` in `role` on this side. One the other
/// side ended goes at once. Else its pin keeps the removal until the other
/// side heard it: a guest on its next sync, a host this device dials at
/// once where it answers. Either way nothing it handed over stays. True
/// when nothing of the pairing is left.
pub fn remove(local: &Local, device_id: &str, role: Role) -> Result<bool> {
    // A sync with it that runs merges and notes first, so nothing of it
    // comes in after.
    let _syncing = (role == Role::Host)
        .then(|| turn_with(local, device_id))
        .transpose()?;
    let guest_key = pins::load(&local.app.app_dir)?
        .devices
        .iter()
        .find(|pin| role == Role::Guest && pin.role == role && pin.device_id == device_id)
        .and_then(Pin::key);
    let _serving = guest_key
        .map(|key| super::host::turn_of(local, key))
        .transpose()?;
    let (removed, holds) = pins::update(&local.app.app_dir, |pins| {
        let removed = pins
            .devices
            .iter_mut()
            .find(|pin| pin.role == role && pin.device_id == device_id)
            .and_then(|pin| {
                if pin.removal.is_none() {
                    pin.note_removed(Removed::Here);
                }
                pin.removed()
            });
        (removed, pins.holds(device_id))
    })?;
    let_go_unless(&local.app, holds, device_id);
    match removed {
        None => Ok(true),
        Some(Removed::There) => forget(&local.app, role, device_id, |_| true).map(|_| true),
        Some(Removed::Here) if role == Role::Host => {
            match leave_now(local, device_id, Reading::Player) {
                // Or the player forgot it meanwhile.
                Ok(()) | Err(VaultimeError::NotFound(_)) => Ok(true),
                Err(error) => {
                    warn!(
                        "could not tell the paired {} yet that this device removed it: {error}",
                        super::log_name(device_id)
                    );
                    Ok(false)
                }
            }
        }
        Some(Removed::Here) => Ok(false),
    }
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
    /// 17 and later ask the player for, or why Android did not say.
    pub home: Box<dyn Fn() -> Result<bool> + Send + Sync>,
    /// The networks at home this device is in now.
    pub networks: Box<dyn Fn() -> Vec<HomeNet> + Send + Sync>,
    /// The turns, tickets and places of this app's pairing.
    pub pairing: std::sync::Arc<super::Pairing>,
}

#[cfg(desktop)]
impl Local {
    /// The pairing of the app, `pairing`, which tells the pages when a
    /// merge brought play in and when a sync was noted.
    pub fn new<R: tauri::Runtime>(
        app: &tauri::AppHandle<R>,
        db: std::sync::Arc<Database>,
        assets: AssetManager,
        context: AppContext,
        pairing: std::sync::Arc<super::Pairing>,
    ) -> std::sync::Arc<Self> {
        let (merged, noted) = (app.clone(), app.clone());
        std::sync::Arc::new(Self {
            db,
            assets,
            app: context,
            merged: Box::new(move || {
                let _ = tauri::Emitter::emit(&merged, crate::constants::LIBRARY_CHANGED_EVENT, ());
            }),
            noted: Box::new(move || {
                let _ = tauri::Emitter::emit(&noted, crate::constants::PAIRING_CHANGED_EVENT, ());
            }),
            home: Box::new(home_allowed),
            networks: Box::new(super::net::home_networks),
            pairing,
        })
    }

    /// The pairing of a run without pages, as in the Steam Deck's Game
    /// Mode, which tells nobody, with the networks at home as every
    /// desktop has them, see `home_allowed`.
    #[cfg(target_os = "linux")]
    pub fn without_pages(
        db: std::sync::Arc<Database>,
        assets: AssetManager,
        context: AppContext,
    ) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            db,
            assets,
            app: context,
            merged: Box::new(|| {}),
            noted: Box::new(|| {}),
            home: Box::new(home_allowed),
            networks: Box::new(super::net::home_networks),
            pairing: std::sync::Arc::default(),
        })
    }
}

impl Ledger for Database {
    fn known(&self, device_id: &str) -> Result<Option<HashSet<String>>> {
        self.with_conn(|conn| ledger::known_keys(conn, device_id))
    }

    fn trust(&self, device_id: &str, keys: &HashSet<String>, until: Instant) -> Result<()> {
        // Signed with this device's key, which a restore swaps.
        let _ledger = crate::backup::ledger_moves_until(self, until).ok_or_else(|| {
            VaultimeError::Busy(
                "A backup kept the ledger busy longer than the other device would wait.".into(),
            )
        })?;
        self.with_conn(|conn| ledger::trust_keys(conn, device_id, keys))?;
        // Which copy of phone play counts may follow the keys trusted now.
        self.ask_look();
        Ok(())
    }

    fn prove(&self, side: Side, me: &Introduction, transcript: &[u8]) -> Result<Vec<Proof>> {
        let mut proofs = ledger::prove(side, &me.device_id, &me.ledger_keys, transcript)?;
        // Only by the keys it claims, as an introduction holds no more.
        proofs.retain(|proof| me.ledger_keys.contains(&proof.key));
        Ok(proofs)
    }
}

/// How this device introduces itself to one it pairs with, with the keys
/// and the name it fits.
pub fn introduction(db: &Database) -> Result<Introduction> {
    let device_id = ledger::this_device()?;
    // As many as fit `PAIRING_INTRODUCTION_BYTES`.
    let ledger_keys = ledger::named_keys(&ledger::key_id()?, ledger::own_keys()?);
    // A device without a name shows as what it is, while a database that
    // fails stops the pairing rather than leave it nameless.
    let name = match devices::get_device(db, &device_id) {
        Ok(device) => devices::clean_name(&device.name.unwrap_or_default()),
        Err(VaultimeError::NotFound(_)) => String::new(),
        Err(error) => return Err(error),
    };
    Ok(Introduction {
        name,
        device_id,
        platform: std::env::consts::OS.into(),
        ledger_keys,
        addresses: Vec::new(),
        proofs: Vec::new(),
    })
}

/// What a guest says when it is in no network at home, as on mobile data.
const NO_HOME: &str = concat!(
    "This ",
    device!(),
    " is in no network at home now, so it does not look for the computer. Connect it to the network at home, then sync again."
);

/// What a guest says when the networks it is in are none where it met its
/// host.
const NOT_KNOWN: &str = concat!(
    "This ",
    device!(),
    " is in no network where it reached the computer before, so it does not look for it here. Sync in the network you paired in, or pair again in this one."
);

/// What a guest says when its routes leave the network at home.
const ELSEWHERE: &str = concat!(
    "This ",
    device!(),
    " sends what is meant for the network at home elsewhere, as through a VPN, so it does not look for the computer. Let the VPN leave the local network alone, then sync again."
);

/// What a guest says when its computer did not answer a look for it. A
/// computer no longer hears a guest it removed, so that one hears nothing
/// either, and neither does one whose clock is more than an epoch off.
const NOT_HERE: &str = concat!(
    "Vaultime did not find the computer in this network. Check that it is on and Vaultime runs there, that no firewall keeps Vaultime out and that the clocks of both devices show the right time. If the computer no longer lists this ",
    device!(),
    " under Devices at home, remove it here and pair again."
);

/// What a guest says when its computer answered a look for it but took no
/// connection where it said.
pub(super) const FOUND_CLOSED: &str = "The computer answered in this network but did not take the connection. Check that its firewall lets Vaultime take connections, then sync again.";

/// What a guest adds when the computer it finds no way into runs Windows,
/// whose firewall keeps an app out from a first prompt answered no on.
const WINDOWS_FIREWALL: &str = "On the computer, open Windows Security, Firewall and network protection, Allow an app through firewall, and tick Private for Vaultime.";

/// What a guest says of a look or a dial to the host of `pin` that failed
/// with `message`, with the steps of Windows' firewall for a computer that
/// runs it.
fn way_in(message: &str, pin: &Pin) -> VaultimeError {
    if pin.platform == "windows" && matches!(message, NOT_HERE | FOUND_CLOSED) {
        return VaultimeError::Offline(format!("{message} {WINDOWS_FIREWALL}"));
    }
    VaultimeError::Offline(message.into())
}

/// A stream to `address`, each read and write waiting at most `idle` and
/// the whole connection lasting `PAIRING_CONNECTION_SECS`.
fn dial(address: SocketAddr, idle: Duration) -> std::io::Result<Timed> {
    let stream = TcpStream::connect_timeout(&address, Duration::from_secs(PAIRING_HANDSHAKE_SECS))?;
    let deadline = Instant::now() + Duration::from_secs(PAIRING_CONNECTION_SECS);
    Timed::new(stream, Limits::new(idle, deadline)).map_err(std::io::Error::other)
}

/// What a device says that would pair while it is in no network at home.
const NO_HOME_TO_PAIR: &str = concat!(
    "This ",
    device!(),
    " is in no network at home now. Connect it to the network at home the computer is in, then pair again."
);

/// What a device says that would reach the computer to pair with only from
/// outside its networks at home.
const OUTSIDE_TO_PAIR: &str = concat!(
    "This ",
    device!(),
    " would reach the computer from outside its networks at home, as through a VPN, and could not find it there again to sync. Let the VPN leave the local network alone, then pair again."
);

/// The `addresses` of a code that this device reaches from one of its
/// networks at home `nets`, each with that network, as `toward` gives the
/// address it sends from toward one. A pairing made from elsewhere, as
/// through a VPN, could never find the computer again, so it dials none of
/// those.
pub fn reachable_from_home(
    addresses: &[String],
    nets: &[HomeNet],
    toward: impl Fn(SocketAddr) -> Option<Ipv4Addr>,
) -> Result<Vec<(SocketAddr, KnownNet)>> {
    if nets.is_empty() {
        return Err(VaultimeError::Offline(NO_HOME_TO_PAIR.into()));
    }
    let reachable: Vec<(SocketAddr, KnownNet)> = addresses
        .iter()
        .filter_map(|address| address.parse().ok())
        .filter_map(|address: SocketAddr| {
            let from = toward(address)?;
            let net = nets.iter().find(|net| net.address == from)?;
            Some((address, KnownNet::of(net)))
        })
        .collect();
    if reachable.is_empty() {
        return Err(VaultimeError::Offline(OUTSIDE_TO_PAIR.into()));
    }
    Ok(reachable)
}

/// A stream to the first of the `addresses` of a computer to pair with that
/// answers, as its code names them.
pub fn dial_any(addresses: &[SocketAddr], idle: Duration) -> Result<(Timed, SocketAddr)> {
    for &address in addresses {
        match dial(address, idle) {
            Ok(stream) => return Ok((stream, address)),
            Err(error) => {
                warn!("the computer did not take a connection at one of its addresses: {error}");
            }
        }
    }
    Err(VaultimeError::Offline(
        "The computer did not answer. Check that both are in the same network and that the computer lets Vaultime take connections.".into(),
    ))
}

/// A stream to the host of `pin`, whose pairing finds with `key`, where it
/// answered when this device looked for it, and how it was found. Without
/// an answer it dials nothing.
fn dial_host(local: &Local, pin: &Pin, key: &FindKey) -> Result<(Timed, Found)> {
    let hosts: Vec<Ipv4Addr> = pin
        .addresses
        .iter()
        .filter_map(|address| address.parse().ok())
        .collect();
    let mut current = (local.networks)();
    // A router the system forgot, as after waking, reads as another network.
    let waits = |net: &HomeNet| pin.networks.iter().any(|known| known.waits_for_router(net));
    if current.iter().any(waits) {
        super::net::resolve_routers();
        current = (local.networks)();
    }
    let message = match look(key, &hosts, &pin.networks, &current) {
        Looked::Found(found) => {
            return dial(
                found.answered.at.into(),
                Duration::from_secs(PAIRING_IDLE_SECS),
            )
            .map(|stream| (stream, found))
            .map_err(|error| {
                warn!("the computer did not take a connection: {error}");
                way_in(FOUND_CLOSED, pin)
            });
        }
        Looked::NoHome => NO_HOME,
        Looked::NotKnown => NOT_KNOWN,
        Looked::Elsewhere => ELSEWHERE,
        Looked::NoAnswer => NOT_HERE,
    };
    Err(way_in(message, pin))
}

/// What a guest says once its host removed it.
pub(super) const REMOVED_THERE: &str = concat!(
    "The computer removed this ",
    device!(),
    ", so the pairing ended here too."
);

/// How the sync with a paired device went.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, rename = "PairedSync"))]
pub struct Synced {
    pub device_id: String,
    /// What came of the backup it handed over, none when it had nothing newer.
    pub merged: Option<AutoMerge>,
}

/// The turn of syncs with the host `device_id`. One asked for while
/// another runs, like Sync now during the hourly one, follows it and reads
/// what it noted.
fn turn_with(local: &Local, device_id: &str) -> Result<Turn<String>> {
    local
        .pairing
        .with_hosts
        .take(
            device_id.to_owned(),
            Duration::from_secs(PAIRING_CONNECTION_SECS),
        )
        .ok_or_else(|| VaultimeError::Busy("A sync with that computer still runs.".into()))
}

#[cfg(test)]
thread_local! {
    /// How often a test's guest tries a busy host and how long it waits
    /// between.
    pub(super) static TEST_BUSY: std::cell::Cell<Option<(u32, Duration)>> = const { std::cell::Cell::new(None) };
}

/// How often a guest tries a busy host and how long it waits between.
fn busy_tries() -> (u32, Duration) {
    #[cfg(test)]
    if let Some(tries) = TEST_BUSY.get() {
        return tries;
    }
    (
        PAIRING_BUSY_TRIES,
        Duration::from_secs(PAIRING_BUSY_RETRY_SECS),
    )
}

/// Runs `sync` again after a wait while the host turns it away as busy, up
/// to a few times, as a host busy with other syncs is free soon.
fn while_busy<T>(mut sync: impl FnMut() -> Result<T>) -> Result<T> {
    let (tries, wait) = busy_tries();
    for _ in 1..tries {
        match sync() {
            Err(VaultimeError::Busy(_)) => std::thread::sleep(wait),
            done => return done,
        }
    }
    sync()
}

/// Syncs with the host `device_id` this device paired with as a guest, and
/// notes how it went on its pin, reading the pairing key by `reading`. A
/// host that is busy is no failure, as the next sync gets its turn.
pub fn sync_with(local: &Local, device_id: &str, reading: Reading) -> Result<Synced> {
    let _turn = turn_with(local, device_id)?;
    let pin = pins::load(&local.app.app_dir)?
        .hosts()
        .find(|pin| pin.device_id == device_id && pin.removal.is_none())
        .cloned()
        .ok_or_else(|| VaultimeError::NotFound("That device is not paired.".into()))?;
    // Before the dial, as the host gives the first frame only seconds and
    // the credential store may make this device wait.
    let own = super::own_key(reading);
    let locked = matches!(own, Err(KeyTrouble::Locked));
    let result = match own
        .map_err(VaultimeError::from)
        .and_then(|own| while_busy(|| sync_once(local, &pin, &own)))
    {
        Ok(Once::Synced(done)) => Ok(done),
        // Its pin says so already.
        Ok(Once::Removed) => {
            (local.noted)();
            return Err(VaultimeError::Invalid(REMOVED_THERE.into()));
        }
        Err(error) => Err(error),
    };
    // Play that came in reaches the pages even when the pins fail to write.
    if let Ok(Done { synced, .. }) = &result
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
        kept.locked = locked;
        match &result {
            Ok(done) => {
                note_merged(kept, done.synced.merged.as_ref(), now);
                if !done.addresses.is_empty() {
                    kept.addresses.clone_from(&done.addresses);
                }
                pins::remember(&mut kept.networks, done.met);
                if let Err(error) = &done.went {
                    note_failed_half(kept, error);
                }
            }
            Err(VaultimeError::Busy(_)) => {}
            Err(error) => kept.last_error = Some(error.user_message()),
        }
    })?;
    (local.noted)();
    let done = result?;
    done.went.map(|()| done.synced)
}

/// Syncs with every host this device paired with as a guest, one after
/// another, and tells those the player removed here. A host that does not
/// answer is noted on its pin.
pub fn sync_all(local: &Local) -> Result<Vec<Synced>> {
    // Nothing the merges of a sync in the background do may ask the store.
    crate::secure_storage::quietly(|| sync_hosts(local))
}

fn sync_hosts(local: &Local) -> Result<Vec<Synced>> {
    if let Err(error) = sweep(&local.app) {
        warn!("could not let go of the removed pairings: {error}");
    }
    let hosts: Vec<(String, Option<Removed>)> = pins::load(&local.app.app_dir)?
        .hosts()
        .map(|pin| (pin.device_id.clone(), pin.removed()))
        .collect();
    let mut synced = Vec::new();
    for (host, removed) in hosts {
        let named = super::log_name(&host);
        match removed {
            None => match sync_with(local, &host, Reading::Background) {
                Ok(done) => synced.push(done),
                Err(error) => warn!("could not sync with the paired {named}: {error}"),
            },
            Some(Removed::Here) => {
                if let Err(error) = leave(local, &host, Reading::Background) {
                    warn!("could not tell the paired {named} that this device removed it: {error}");
                }
            }
            // It removed this device and has nothing more to hear.
            Some(Removed::There) => {}
        }
    }
    Ok(synced)
}

/// Tells the host `device_id`, which the player removed here, that the
/// pairing ended, reading the pairing key by `reading`, and lets go of its
/// pin once the host heard it. Until then the pin says why it did not.
pub fn leave(local: &Local, device_id: &str, reading: Reading) -> Result<()> {
    let _turn = turn_with(local, device_id)?;
    leave_now(local, device_id, reading)
}

/// The same while this device holds the turn of syncs with that host.
fn leave_now(local: &Local, device_id: &str, reading: Reading) -> Result<()> {
    let pin = pins::load(&local.app.app_dir)?
        .hosts()
        .find(|pin| pin.device_id == device_id && pin.removed() == Some(Removed::Here))
        .cloned()
        .ok_or_else(|| VaultimeError::NotFound("That device is not being removed.".into()))?;
    let own = super::own_key(reading);
    let locked = matches!(own, Err(KeyTrouble::Locked));
    let result = own.map_err(VaultimeError::from).and_then(|own| {
        while_busy(|| {
            let (mut channel, _, _) = reach(local, &pin, &own)?;
            sync::leave(&mut channel)
        })
    });
    let same = |kept: &Pin| {
        kept.role == Role::Host && kept.key == pin.key && kept.removed() == Some(Removed::Here)
    };
    match &result {
        Ok(()) => {
            forget(&local.app, Role::Host, device_id, same)?;
            info!(
                "the paired {} heard that this device removed it",
                super::log_name(device_id)
            );
        }
        Err(error) => pins::update(&local.app.app_dir, |pins| {
            if let Some(kept) = pins
                .devices
                .iter_mut()
                .find(|kept| kept.device_id == device_id && same(kept))
            {
                kept.locked = locked;
                if !matches!(error, VaultimeError::Busy(_)) {
                    kept.last_error = Some(error.user_message());
                }
            }
        })?,
    }
    (local.noted)();
    result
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

/// What one sync with a host came to.
enum Once {
    Synced(Done),
    /// The host removed this device, which its pin now keeps.
    Removed,
}

/// What one sync with a host came to once both got past the greeting.
struct Done {
    synced: Synced,
    /// The host's addresses now.
    addresses: Vec<String>,
    /// The network at home this device met it in.
    met: KnownNet,
    went: Result<()>,
}

/// A channel to the host `pin` names, as this device with the key `own`,
/// how it was found and the limits of the connection.
fn reach(
    local: &Local,
    pin: &Pin,
    own: &wire::Key,
) -> Result<(wire::Channel<Timed>, Found, Limits)> {
    let host_key = pin
        .key()
        .ok_or_else(|| VaultimeError::Invalid("The pin of that device is damaged.".into()))?;
    // Android lets a dial without it only time out, which reads like a
    // computer that is away.
    match (local.home)() {
        Ok(true) => {}
        Ok(false) => {
            return Err(VaultimeError::Offline(
                "Android keeps Vaultime from your computer at home. Allow Nearby devices for Vaultime in its settings.".into(),
            ));
        }
        Err(error) => {
            return Err(VaultimeError::Offline(format!(
                "Android did not say whether Vaultime may reach your computer at home, so it does not look for it. Sync again in a moment. ({})",
                error.user_message()
            )));
        }
    }
    let key = FindKey::new(&host_key, &wire::public_of(own));
    let (stream, found) = dial_host(local, pin, &key)?;
    let opening = Opening::sync(key.gate(&found.answered));
    let limits = stream.limits();
    let channel = wire::dial(stream, &opening, own, Some(&host_key), None)?;
    Ok((channel, found, limits))
}

/// Keeps on the pin that its host removed this device, then confirms it,
/// so the host lets go only of a pairing that ended here too.
fn heard_removed(local: &Local, pin: &Pin, channel: &mut wire::Channel<Timed>) -> Result<()> {
    let holds = pins::update(&local.app.app_dir, |pins| {
        if let Some(kept) = pins.devices.iter_mut().find(|kept| {
            kept.role == Role::Host && kept.device_id == pin.device_id && kept.key == pin.key
        }) {
            kept.note_removed(Removed::There);
        }
        pins.holds(&pin.device_id)
    })?;
    let named = super::log_name(&pin.device_id);
    info!("the paired {named} removed this device");
    // Before letting go, which may wait for a merge, as the host waits only
    // so long. One that gets lost leaves the host's record until its time
    // is up.
    if let Err(error) = sync::farewell(channel) {
        warn!("could not confirm to the paired {named} that the pairing ended: {error}");
    }
    let_go_unless(&local.app, holds, &pin.device_id);
    Ok(())
}

/// One sync with the host `pin` names, as this device with the key `own`.
fn sync_once(local: &Local, pin: &Pin, own: &wire::Key) -> Result<Once> {
    // Before the dial, as the database may make this device wait.
    local.pairing.reached(super::Step::ReadsBeforeDial);
    let since = paired::since(&local.db, &local.app.app_dir, &pin.device_id);
    let (mut channel, found, limits) = reach(local, pin, own)?;
    let dialed = found.answered.at;
    let asked = sync::ask(
        &mut channel,
        // The guest syncs when it wants its play to go, so it always hands
        // over what it holds now.
        || paired::outgoing(&local.db, &local.assets, &local.app, Duration::ZERO),
        &local.app.app_dir,
        &pin.device_id,
        since,
        || limits.renew(Duration::from_secs(PAIRING_CONNECTION_SECS)),
    )?;
    let sync::Asked::Exchanged(hello, asked) = asked else {
        heard_removed(local, pin, &mut channel)?;
        return Ok(Once::Removed);
    };
    drop(channel);
    let (took, went) = asked.split();
    let named = super::log_name(&pin.device_id);
    match &went {
        Ok(()) => info!("synced with the paired {named}"),
        Err(error) => warn!("synced only in part with the paired {named}: {error}"),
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
    if merged
        .as_ref()
        .is_some_and(|merged| merged.outcome == "error")
    {
        warn!("the backup of the paired {named} did not merge here");
    }
    // The address that answered first, as it likely answers next time.
    let first = dialed.ip().to_string();
    Ok(Once::Synced(Done {
        synced: Synced {
            device_id: pin.device_id.clone(),
            merged,
        },
        addresses: pins::host_addresses(
            std::iter::once(first.as_str()).chain(hello.addresses.iter().map(String::as_str)),
        ),
        met: KnownNet::of(&found.net),
        went,
    }))
}
