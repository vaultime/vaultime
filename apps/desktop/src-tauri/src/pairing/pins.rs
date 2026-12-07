// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The devices this one paired with, kept in a file next to the database,
//! like `device-keys`, so no backup carries them and a restore keeps them.
//! The other side's ledger keys are not kept here but trusted in the
//! ledger, which follows a handover after its restore.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};

use super::wire::Key;
#[cfg(unix)]
use crate::constants::PRIVATE_FILE_MODE;
use crate::error::{Result, VaultimeError};

pub const PINS_FILE: &str = "paired-devices.json";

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

/// One paired device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pin {
    pub role: Role,
    pub device_id: String,
    pub name: String,
    pub platform: String,
    /// Its static key, base64url.
    pub key: String,
    /// Where a host listens, newest first.
    #[serde(default)]
    pub addresses: Vec<String>,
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
}

impl Pin {
    pub fn key(&self) -> Option<Key> {
        key_of(&self.key)
    }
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
    /// The port this device listens on as a host, picked once.
    #[serde(default)]
    pub port: Option<u16>,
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

    /// The guest that holds `key`.
    pub fn guest_with(&self, key: &Key) -> Option<&Pin> {
        let key = key_text(key);
        self.guests().find(|pin| pin.key == key)
    }

    /// Pins `pin`, in place of any pin of the same role with its device id
    /// or key, so a pairing whose answer got lost can be repeated.
    pub fn pin(&mut self, pin: Pin) {
        self.devices.retain(|known| {
            known.role != pin.role || (known.device_id != pin.device_id && known.key != pin.key)
        });
        self.devices.push(pin);
    }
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

/// Changes the pins with `change` and writes them, so a crash leaves either
/// the old file or the new one.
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
            file.sync_all()
        })
        .and_then(|()| fs::rename(&staged, &path))
        .map_err(|error| failed(&path, error))?;
    REVISION.fetch_add(1, Ordering::AcqRel);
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
        }
    }

    #[test]
    fn pins_keep_one_device_per_role_and_survive_a_reload() {
        let dir = crate::test_support::scratch("pins");
        fs::create_dir_all(&*dir).unwrap();
        assert_eq!(load(&dir).unwrap(), Pins::default());
        update(&dir, |pins| {
            pins.port = Some(45_123);
            pins.pin(pin(Role::Guest, "phone", 1));
            pins.pin(pin(Role::Host, "phone", 1));
            pins.pin(pin(Role::Guest, "tablet", 2));
            // The phone paired again with a new key, the tablet's key moved.
            pins.pin(pin(Role::Guest, "phone", 3));
            pins.pin(pin(Role::Guest, "other", 2));
        })
        .unwrap();
        let pins = load(&dir).unwrap();
        assert_eq!(pins.port, Some(45_123));
        let guests: Vec<_> = pins.guests().map(|pin| pin.device_id.as_str()).collect();
        assert_eq!(guests, ["phone", "other"]);
        assert_eq!(pins.hosts().count(), 1);
        assert_eq!(pins.guest_with(&[3; 32]).unwrap().device_id, "phone");
        assert!(pins.guest_with(&[1; 32]).is_none());
        assert_eq!(pins.guest_with(&[2; 32]).unwrap().key(), Some([2; 32]));
    }

    #[test]
    fn a_damaged_file_is_an_error_never_an_empty_list() {
        let dir = crate::test_support::scratch("pins-damaged");
        fs::create_dir_all(&*dir).unwrap();
        fs::write(dir.join(PINS_FILE), "{ not json").unwrap();
        assert!(load(&dir).is_err());
        assert!(update(&dir, |pins| pins.port = Some(1)).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn pins_written_over_a_leftover_staged_file_stay_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::test_support::scratch("pins-mode");
        fs::create_dir_all(&*dir).unwrap();
        let staged = dir.join(format!("{PINS_FILE}.new"));
        fs::write(&staged, "").unwrap();
        fs::set_permissions(&staged, fs::Permissions::from_mode(0o644)).unwrap();
        update(&dir, |pins| pins.port = Some(1)).unwrap();
        let mode = fs::metadata(dir.join(PINS_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, PRIVATE_FILE_MODE);
    }
}
