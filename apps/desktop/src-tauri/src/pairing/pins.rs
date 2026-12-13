// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The devices this one paired with, kept in a file next to the database,
//! like `device-keys`, so no backup carries them and a restore keeps them.
//! The other side's ledger keys are not kept here but trusted in the
//! ledger, which follows a handover after its restore.

use std::fs;
use std::io::Write;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};

use super::answer::from_home;
use super::net::HomeNet;
use super::wire::Key;
#[cfg(unix)]
use crate::constants::PRIVATE_FILE_MODE;
use crate::constants::{PAIRING_CODE_ADDRESSES, PAIRING_KNOWN_NETWORKS, PAIRING_REMOVAL_KEEP_SECS};
use crate::error::{Result, VaultimeError};

/// The file of the pins. A development build pairs with a key of its own,
/// so it keeps pins of its own too, never the installed app's.
pub const PINS_FILE: &str = if cfg!(debug_assertions) {
    "paired-devices-dev.json"
} else {
    "paired-devices.json"
};

/// Held while the file is read and written again.
static WRITING: Mutex<()> = Mutex::new(());

/// Moves with every write of the pins in this run. Only the app writes
/// them, so a reader reads them again once it moved.
static REVISION: AtomicU64 = AtomicU64::new(0);

pub fn revision() -> u64 {
    REVISION.load(Ordering::Acquire)
}

/// What the other device is to this one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, rename = "PairedRole"))]
pub enum Role {
    /// It dials this device, which listens.
    Guest,
    /// This device dials it.
    Host,
}

/// Where a pairing ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, rename = "PairedRemoved"))]
pub enum Removed {
    /// The player removed the other device here, which has yet to hear it.
    Here,
    /// The other device removed this one and said so.
    There,
}

/// A pairing that ended, which its pin keeps until the other side heard it
/// or the player forgets it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Removal {
    pub side: Removed,
    /// When, as RFC 3339.
    pub at: String,
}

impl Removal {
    /// When the pin lets go of it by itself, none for a time that does not
    /// read.
    pub fn ends(&self) -> Option<DateTime<Utc>> {
        let at = DateTime::parse_from_rfc3339(&self.at).ok()?;
        Some(at.with_timezone(&Utc) + TimeDelta::seconds(PAIRING_REMOVAL_KEEP_SECS))
    }

    /// Whether it still waits at `now`, for less than
    /// `PAIRING_REMOVAL_KEEP_SECS`. A clock that runs behind, as before a
    /// computer set it, never ends one early, so one dated ahead waits
    /// until Forget.
    pub fn waits(&self, now: DateTime<Utc>) -> bool {
        self.ends().is_some_and(|ends| now < ends)
    }
}

/// One paired device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pin {
    pub role: Role,
    pub device_id: String,
    pub name: String,
    pub platform: String,
    /// Its static key, base64url.
    pub key: String,
    /// A host's addresses, where it answered last first, without a port.
    #[serde(default)]
    pub addresses: Vec<String>,
    /// The networks at home where this device met its host, newest first,
    /// the only ones it looks for the host in.
    #[serde(default)]
    pub networks: Vec<KnownNet>,
    pub paired_at: String,
    #[serde(default)]
    pub last_sync: Option<String>,
    /// Why the last sync failed, cleared by one that worked.
    #[serde(default)]
    pub last_error: Option<String>,
    /// Why the backup it handed over waits for the player, `new_key` or
    /// `failing`, as an automatic merge says.
    #[serde(default)]
    pub waiting: Option<String>,
    /// Whether the last sync failed as the credential store would not give
    /// this device's pairing key without asking, which Unlock answers.
    #[serde(default)]
    pub locked: bool,
    /// How the pairing ended, none while it holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removal: Option<Removal>,
}

impl Pin {
    pub fn key(&self) -> Option<Key> {
        key_of(&self.key)
    }

    /// Where the pairing ended, none while it holds.
    pub fn removed(&self) -> Option<Removed> {
        self.removal.as_ref().map(|removal| removal.side)
    }

    /// Whether the pin counts at `now`: its pairing holds, or its removal
    /// still waits.
    pub fn lingers(&self, now: DateTime<Utc>) -> bool {
        self.removal
            .as_ref()
            .is_none_or(|removal| removal.waits(now))
    }

    /// Notes that the pairing ended on `side` now. What its syncs noted
    /// no longer matters, and nothing it handed over waits any longer.
    pub fn note_removed(&mut self, side: Removed) {
        self.removal = Some(Removal {
            side,
            at: Utc::now().to_rfc3339(),
        });
        self.last_error = None;
        self.waiting = None;
        self.locked = false;
    }
}

/// A network at home where this device met its host: its range and the
/// hardware address of its router, where the system told it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownNet {
    pub network: Ipv4Addr,
    pub prefix: u8,
    #[serde(default)]
    pub router: Option<[u8; 6]>,
}

impl KnownNet {
    pub fn of(net: &HomeNet) -> Self {
        Self {
            network: net.network(),
            prefix: net.prefix,
            router: net.router,
        }
    }

    /// Whether `net` is this network: the same range, and the same router
    /// where this one knows its router. Android tells no router without a
    /// permission, so a phone knows a network by its range alone.
    pub fn matches(&self, net: &HomeNet) -> bool {
        self.network == net.network()
            && self.prefix == net.prefix
            && self.router.is_none_or(|router| net.router == Some(router))
    }

    /// Whether `net` has this network's range while the system does not
    /// know its router now, as right after waking, which may well be this
    /// network's.
    pub fn waits_for_router(&self, net: &HomeNet) -> bool {
        self.network == net.network()
            && self.prefix == net.prefix
            && self.router.is_some()
            && net.router.is_none()
    }
}

/// Puts `net` first among the `networks` a pin knows, in place of one of the
/// same range, keeping at most `PAIRING_KNOWN_NETWORKS`.
pub fn remember(networks: &mut Vec<KnownNet>, net: KnownNet) {
    networks.retain(|known| (known.network, known.prefix) != (net.network, net.prefix));
    networks.insert(0, net);
    networks.truncate(PAIRING_KNOWN_NETWORKS);
}

/// The addresses a pin keeps of a host, in the order of `addresses`: each
/// one a device at home may have once, without its port, at most
/// `PAIRING_CODE_ADDRESSES`. The host names its port in each answer, and
/// the other side's word never sends a probe anywhere else.
pub fn host_addresses<'a>(addresses: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut kept: Vec<Ipv4Addr> = Vec::new();
    for address in addresses
        .into_iter()
        .filter_map(|address| address.parse::<Ipv4Addr>().ok())
        .filter(|address| from_home((*address).into()))
    {
        if !kept.contains(&address) && kept.len() < PAIRING_CODE_ADDRESSES {
            kept.push(address);
        }
    }
    kept.iter().map(ToString::to_string).collect()
}

fn key_of(text: &str) -> Option<Key> {
    URL_SAFE_NO_PAD.decode(text).ok()?.try_into().ok()
}

pub fn key_text(key: &Key) -> String {
    URL_SAFE_NO_PAD.encode(key)
}

/// The whole file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pins {
    /// This device's own static public key, base64url, so its listener works
    /// out the find keys of its guests without the credential store.
    #[serde(default)]
    pub own: Option<String>,
    #[serde(default)]
    pub devices: Vec<Pin>,
}

impl Pins {
    /// This device's own static public key, as noted.
    pub fn own_key(&self) -> Option<Key> {
        self.own.as_deref().and_then(key_of)
    }

    pub fn guests(&self) -> impl Iterator<Item = &Pin> {
        self.devices.iter().filter(|pin| pin.role == Role::Guest)
    }

    pub fn hosts(&self) -> impl Iterator<Item = &Pin> {
        self.devices.iter().filter(|pin| pin.role == Role::Host)
    }

    /// Whether a pairing with `device_id` holds, in either role.
    pub fn holds(&self, device_id: &str) -> bool {
        self.devices
            .iter()
            .any(|pin| pin.device_id == device_id && pin.removal.is_none())
    }

    /// Takes away the pins whose removal no longer waits at `now`, and
    /// returns their device ids.
    pub fn sweep(&mut self, now: DateTime<Utc>) -> Vec<String> {
        let (kept, gone) = std::mem::take(&mut self.devices)
            .into_iter()
            .partition(|pin| pin.lingers(now));
        self.devices = kept;
        gone.into_iter().map(|pin: Pin| pin.device_id).collect()
    }

    /// The guest that holds `key`.
    pub fn guest_with(&self, key: &Key) -> Option<&Pin> {
        let key = key_text(key);
        self.guests().find(|pin| pin.key == key)
    }

    pub fn guest_with_mut(&mut self, key: &Key) -> Option<&mut Pin> {
        let key = key_text(key);
        self.devices
            .iter_mut()
            .find(|pin| pin.role == Role::Guest && pin.key == key)
    }

    /// Pins `pin`, in place of any pin of the same role with its device id
    /// or key, so a pairing whose answer got lost can be repeated. Returns
    /// the pins it replaced.
    pub fn pin(&mut self, pin: Pin) -> Vec<Pin> {
        let (replaced, kept) = std::mem::take(&mut self.devices)
            .into_iter()
            .partition(|known| {
                known.role == pin.role && (known.device_id == pin.device_id || known.key == pin.key)
            });
        self.devices = kept;
        self.devices.push(pin);
        replaced
    }

    /// Takes `pin` away again and puts back the pins it `replaced` that are
    /// not there, as for a pairing the other side never confirmed or whose
    /// write failed, which may have left the pins as they were.
    pub fn unpin(&mut self, pin: &Pin, replaced: Vec<Pin>) {
        self.devices
            .retain(|known| known.role != pin.role || known.key != pin.key);
        for back in replaced {
            if !self.devices.contains(&back) {
                self.devices.push(back);
            }
        }
    }
}

/// Pins `pin` and returns the pins it replaced. A write that fails takes
/// the pin away again by the pins read before, as it may have moved the
/// file in place before it failed.
pub fn pin_anew(app_dir: &Path, pin: &Pin) -> Result<Vec<Pin>> {
    let replaced = load(app_dir)?.pin(pin.clone());
    update(app_dir, |pins| pins.pin(pin.clone())).inspect_err(|_| {
        if let Err(error) = update(app_dir, |pins| pins.unpin(pin, replaced)) {
            log::warn!("could not take back a pin whose write failed: {error}");
        }
    })
}

fn path(app_dir: &Path) -> PathBuf {
    app_dir.join(PINS_FILE)
}

fn failed(path: &Path, error: impl std::fmt::Display) -> VaultimeError {
    VaultimeError::Invalid(format!(
        "Could not keep the paired devices in {}: {error}",
        path.display()
    ))
}

/// The pins, none when the file is not there.
pub fn load(app_dir: &Path) -> Result<Pins> {
    let path = path(app_dir);
    match fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).map_err(|error| failed(&path, error)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Pins::default()),
        Err(error) => Err(failed(&path, error)),
    }
}

/// Changes the pins with `change` and writes them, so a crash or a power cut
/// leaves either the old file or the new one, never a pairing undone after
/// this returned.
pub fn update<T>(app_dir: &Path, change: impl FnOnce(&mut Pins) -> T) -> Result<T> {
    let _writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    let mut pins = load(app_dir)?;
    let changed = change(&mut pins);
    let path = path(app_dir);
    let text = serde_json::to_string_pretty(&pins).map_err(|error| failed(&path, error))?;
    let mut staged = path.as_os_str().to_owned();
    staged.push(".new");
    let staged = PathBuf::from(staged);
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, PRIVATE_FILE_MODE);
    options
        .open(&staged)
        .and_then(|mut file| {
            // The mode above is only for a file it makes.
            #[cfg(unix)]
            file.set_permissions(
                <fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(
                    PRIVATE_FILE_MODE,
                ),
            )?;
            file.write_all(text.as_bytes())?;
            crate::backup::sync_written(&file)
        })
        .map_err(|error| failed(&path, error))?;
    let moved = crate::backup::move_durably(&staged, &path);
    // A move that reached its place and failed only to reach the disk
    // changed the pins all the same, so readers read them again.
    if moved.is_ok() || !staged.exists() {
        REVISION.fetch_add(1, Ordering::AcqRel);
    }
    moved.map_err(|error| failed(&path, error))?;
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pin(role: Role, device_id: &str, key: u8) -> Pin {
        Pin {
            role,
            device_id: device_id.into(),
            name: format!("{device_id} name"),
            platform: "android".into(),
            key: key_text(&[key; 32]),
            addresses: Vec::new(),
            paired_at: "2026-12-03T01:00:00Z".into(),
            last_sync: None,
            last_error: None,
            waiting: None,
            networks: Vec::new(),
            locked: false,
            removal: None,
        }
    }

    #[test]
    fn one_device_per_role() {
        // Pins survive a reload, and a key belongs to the newest pin that holds it.
        let dir = crate::test_support::scratch("pins");
        fs::create_dir_all(&*dir).unwrap();
        assert_eq!(load(&dir).unwrap(), Pins::default());
        update(&dir, |pins| {
            pins.own = Some(key_text(&[9; 32]));
            pins.pin(pin(Role::Guest, "phone", 1));
            pins.pin(pin(Role::Host, "phone", 1));
            pins.pin(pin(Role::Guest, "tablet", 2));
            // The phone paired again with a new key, the tablet's key moved.
            pins.pin(pin(Role::Guest, "phone", 3));
            pins.pin(pin(Role::Guest, "other", 2));
        })
        .unwrap();
        let pins = load(&dir).unwrap();
        assert_eq!(pins.own_key(), Some([9; 32]));
        let guests: Vec<_> = pins.guests().map(|pin| pin.device_id.as_str()).collect();
        assert_eq!(guests, ["phone", "other"]);
        assert_eq!(pins.hosts().count(), 1);
        assert_eq!(pins.guest_with(&[3; 32]).unwrap().device_id, "phone");
        assert!(pins.guest_with(&[1; 32]).is_none());
        assert_eq!(pins.guest_with(&[2; 32]).unwrap().key(), Some([2; 32]));
    }

    #[test]
    fn undo_unwritten_pin_keeps_pins() {
        let dir = crate::test_support::scratch("pins-undo");
        fs::create_dir_all(&*dir).unwrap();
        let first = pin(Role::Guest, "phone", 1);
        update(&dir, |pins| pins.pin(first.clone())).unwrap();
        // The phone pairs again with a new key, and its write fails before
        // the file moved.
        let again = pin(Role::Guest, "phone", 2);
        let replaced = load(&dir).unwrap().pin(again.clone());
        update(&dir, |pins| pins.unpin(&again, replaced)).unwrap();
        assert_eq!(load(&dir).unwrap().devices, [first]);
    }

    #[test]
    fn removed_pin_no_longer_holds() {
        let mut pins = Pins::default();
        pins.pin(pin(Role::Guest, "phone", 1));
        pins.pin(pin(Role::Host, "phone", 2));
        pins.devices[0].last_error = Some("The last sync failed.".into());
        pins.devices[0].waiting = Some("new_key".into());
        pins.devices[0].note_removed(Removed::Here);
        let removed = &pins.devices[0];
        assert_eq!(removed.removed(), Some(Removed::Here));
        assert_eq!((&removed.last_error, &removed.waiting), (&None, &None));
        // Its other pairing still holds.
        assert!(pins.holds("phone"));
        pins.devices[1].note_removed(Removed::There);
        assert!(!pins.holds("phone"));
    }

    #[test]
    fn old_removal_ends() {
        let now = Utc::now();
        let keep = TimeDelta::seconds(PAIRING_REMOVAL_KEEP_SECS);
        let removed = |id: &str, at: DateTime<Utc>| {
            let mut pin = pin(Role::Guest, id, 1);
            pin.removal = Some(Removal {
                side: Removed::Here,
                at: at.to_rfc3339(),
            });
            pin
        };
        let mut pins = Pins {
            own: None,
            devices: vec![
                pin(Role::Host, "paired", 1),
                removed("lately", now - keep + TimeDelta::hours(1)),
                removed("long ago", now - keep - TimeDelta::hours(1)),
                // As after a clock that runs far behind now.
                removed("ahead", now + keep + TimeDelta::hours(1)),
            ],
        };
        pins.devices.push(Pin {
            removal: Some(Removal {
                side: Removed::There,
                at: "not a time".into(),
            }),
            ..pin(Role::Guest, "unread", 1)
        });
        assert_eq!(pins.sweep(now), ["long ago", "unread"]);
        let kept: Vec<_> = pins
            .devices
            .iter()
            .map(|pin| pin.device_id.as_str())
            .collect();
        assert_eq!(kept, ["paired", "lately", "ahead"]);
        assert_eq!(pins.sweep(now + TimeDelta::hours(2)), ["lately"]);
    }

    #[test]
    fn keeps_host_home_addresses_once() {
        // Kept without a port, never names, public or IPv6 addresses.
        let kept = host_addresses([
            "192.168.1.20",
            "192.168.1.20",
            "192.168.1.21:45123",
            "203.0.113.9",
            "nas.local",
            "fd00::1",
            "10.0.0.5",
            "169.254.1.2",
            "172.16.0.3",
            "172.16.0.4",
        ]);
        assert_eq!(
            kept,
            ["192.168.1.20", "10.0.0.5", "169.254.1.2", "172.16.0.3"]
        );
    }

    #[test]
    fn pin_knows_newest_networks() {
        // Known by range and router, or by range alone where no router was known.
        let net = |third: u8, router: Option<[u8; 6]>| HomeNet {
            address: Ipv4Addr::new(192, 168, third, 30),
            prefix: 24,
            router,
        };
        let mut networks = Vec::new();
        for third in 0..=u8::try_from(PAIRING_KNOWN_NETWORKS).unwrap() {
            remember(&mut networks, KnownNet::of(&net(third, None)));
        }
        assert_eq!(networks.len(), PAIRING_KNOWN_NETWORKS);
        // The oldest goes, and a range met again moves first with what it
        // tells now, as its router.
        assert!(!networks.iter().any(|known| known.matches(&net(0, None))));
        remember(&mut networks, KnownNet::of(&net(2, Some([4; 6]))));
        assert_eq!(networks.len(), PAIRING_KNOWN_NETWORKS);
        assert_eq!(networks[0].router, Some([4; 6]));
        // Known with its router, it is that network only with that router.
        assert!(networks[0].matches(&net(2, Some([4; 6]))));
        assert!(!networks[0].matches(&net(2, Some([5; 6]))));
        assert!(!networks[0].matches(&net(2, None)));
        // Known without, as a phone knows it, by its range alone.
        assert!(networks[1].matches(&net(PAIRING_KNOWN_NETWORKS as u8, Some([5; 6]))));
        // A router not known now is asked for before the look, never one
        // of another range or one that differs.
        assert!(networks[0].waits_for_router(&net(2, None)));
        assert!(!networks[0].waits_for_router(&net(3, None)));
        assert!(!networks[0].waits_for_router(&net(2, Some([5; 6]))));
        assert!(!networks[1].waits_for_router(&net(PAIRING_KNOWN_NETWORKS as u8, None)));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn dev_builds_pair_apart() {
        use crate::constants::{PAIRING_DIR, PAIRING_STAGING_DIR};
        assert_eq!(PINS_FILE, "paired-devices-dev.json");
        assert_eq!(
            (PAIRING_DIR, PAIRING_STAGING_DIR),
            ("paired-backups-dev", ".paired-staging-dev")
        );
    }

    #[test]
    fn damaged_file_is_an_error() {
        // Never read as an empty list of pins.
        let dir = crate::test_support::scratch("pins-damaged");
        fs::create_dir_all(&*dir).unwrap();
        fs::write(dir.join(PINS_FILE), "{ not json").unwrap();
        assert!(load(&dir).is_err());
        assert!(update(&dir, |pins| pins.own = None).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn pins_stay_private() {
        // Written over a staged file left over with wider permissions.
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::test_support::scratch("pins-mode");
        fs::create_dir_all(&*dir).unwrap();
        let staged = dir.join(format!("{PINS_FILE}.new"));
        fs::write(&staged, "").unwrap();
        fs::set_permissions(&staged, fs::Permissions::from_mode(0o644)).unwrap();
        update(&dir, |pins| pins.own = None).unwrap();
        let mode = fs::metadata(dir.join(PINS_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, PRIVATE_FILE_MODE);
    }
}
