// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where this PC's ledger keys are kept. The credential store holds each
//! key's seed in an entry named by its public half, and `device-key-binding`
//! next to the database names the current key, the earlier ones and the
//! machine the folder belongs to. Neither goes into a backup. A machine
//! whose store takes nothing keeps the key in `device-key`, bound the same
//! way, until one answers.

use std::path::Path;

use log::warn;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::constants::DEVICE_KEY_BINDING_FILE;
use crate::error::{Result, VaultimeError};
use crate::hex;

/// Where the seed of the current key is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Kept {
    /// In the credential store.
    Store,
    /// In the key file, as the store took no write yet.
    File,
    /// In memory alone, by a device nobody knows yet, until the store takes
    /// it. A start that finds it so begins with a new key.
    Memory,
}

/// The PC whose data folder this one was copied from, see
/// `backup::copied`. In the binding of the copy it says the conversion is
/// under way, in the binding of the new PC that it came from the copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CopiedFrom {
    pub(crate) device_id: String,
    /// Where that PC's own ledger stood in the copy.
    pub(crate) head: Option<super::lifecycle::Head>,
    /// The backup of the copied database, which the new PC restores.
    pub(crate) backup: Option<String>,
    /// Whether that restore went through.
    #[serde(default)]
    pub(crate) restored: bool,
}

/// What `device-key-binding` says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Binding {
    /// The public key this PC signs with, in hex.
    pub(super) current: String,
    /// The keys a restore replaced, oldest first, whose seeds stay in the
    /// store for a handover.
    #[serde(default)]
    pub(super) earlier: Vec<String>,
    /// The marker of the machine and the current key, see `marker`. None
    /// where the machine has no id to read.
    pub(super) marker: Option<String>,
    pub(super) kept: Kept,
    /// A new key a step began to keep and may have left in the store when
    /// it went down, which a start removes unless it became the current one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) pending: Option<String>,
    /// Whether the current key's ledger has not begun yet, so a start that
    /// goes on with it begins it as on a first start.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) unbegun: bool,
    /// Whether a run waited for the key and may have left sessions whose
    /// pins it owed, which the first run that holds the key signs late, or
    /// the stand-ins of rows that point at nothing failed to go in, which
    /// every read of the key and the next start try again, see
    /// `waiting::fill_owed`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) owes: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) copied_from: Option<CopiedFrom>,
}

impl Binding {
    /// Whether the binding names the key `public`: as the current key, as
    /// an earlier one or as one a step began to keep.
    pub(super) fn names(&self, public: &str) -> bool {
        self.current == public
            || self.earlier.iter().any(|key| key == public)
            || self.pending.as_deref() == Some(public)
    }

    /// Whether the folder was copied from another machine: its marker names
    /// another machine than this one, which has an id to tell.
    pub(super) fn copied(&self) -> bool {
        matches!((&self.marker, marker(&self.current)), (Some(marked), Some(here)) if *marked != here)
    }
}

/// The binding in `app_dir`. None when there is none, or when it does not
/// read, as only something outside Vaultime changes a file it replaces whole.
pub(super) fn read(app_dir: &Path) -> Result<Option<Binding>> {
    let path = app_dir.join(DEVICE_KEY_BINDING_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(VaultimeError::Integrity(format!(
                "failed to read {}: {error}",
                path.display()
            )));
        }
    };
    match serde_json::from_str(&text) {
        Ok(binding) => Ok(Some(binding)),
        Err(error) => {
            warn!(
                "{} does not read, so it is written again: {error}",
                path.display()
            );
            Ok(None)
        }
    }
}

/// Writes the binding in `app_dir` whole, so a crash or a power cut leaves
/// the old one or the new one, both on the disk.
pub(super) fn write(app_dir: &Path, binding: &Binding) -> Result<()> {
    let path = app_dir.join(DEVICE_KEY_BINDING_FILE);
    let text = serde_json::to_string_pretty(binding)
        .map_err(|error| VaultimeError::Integrity(format!("key binding: {error}")))?;
    super::lifecycle::replace_file(&path, &text).map_err(|error| {
        VaultimeError::Integrity(format!("failed to write {}: {error}", path.display()))
    })
}

/// The public keys the binding in `app_dir` names: the earlier ones and the
/// current one, which with `unbegun` false only once its ledger began, as
/// a key whose ledger never began may have signed nothing.
pub(crate) fn bound_keys(app_dir: &Path, unbegun: bool) -> Result<Vec<String>> {
    Ok(read(app_dir)?.map_or_else(Vec::new, |found| {
        let current = (unbegun || !found.unbegun).then_some(found.current);
        found.earlier.into_iter().chain(current).collect()
    }))
}

/// Removes the binding in `app_dir`, if there is one.
pub(super) fn remove(app_dir: &Path) -> Result<()> {
    let path = app_dir.join(DEVICE_KEY_BINDING_FILE);
    match std::fs::remove_file(&path) {
        Ok(()) => crate::backup::sync_dir(app_dir).map_err(|error| {
            VaultimeError::Integrity(format!("failed to remove {}: {error}", path.display()))
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(VaultimeError::Integrity(format!(
            "failed to remove {}: {error}",
            path.display()
        ))),
    }
}

/// What ties a folder to this machine and its current key `public`: a hash
/// of a fixed label, the machine's id and the key, so the id never leaves
/// the machine. None where the machine has no id to read.
pub(super) fn marker(public: &str) -> Option<String> {
    let machine = machine_id()?;
    let mut hasher = Sha256::new();
    hasher.update(format!("vaultime machine marker v1\n{machine}\n{public}").as_bytes());
    Some(hex::encode(&hasher.finalize()))
}

#[cfg(test)]
thread_local! {
    /// The id of the machine a test thread plays.
    static TEST_MACHINE: std::cell::RefCell<Option<String>> =
        std::cell::RefCell::new(Some("test-machine".into()));
}

/// Makes this test thread play the machine `id`, or one without an id.
#[cfg(test)]
pub(crate) fn act_on_machine(id: Option<&str>) {
    TEST_MACHINE.set(id.map(str::to_owned));
}

#[cfg(test)]
pub(crate) fn machine_id() -> Option<String> {
    TEST_MACHINE.with_borrow(Clone::clone)
}

/// The id the system gives this machine at its install: systemd's or
/// D-Bus's machine id.
#[cfg(all(not(test), target_os = "linux"))]
pub(crate) fn machine_id() -> Option<String> {
    ["/etc/machine-id", "/var/lib/dbus/machine-id"]
        .iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .map(|id| id.trim().to_owned())
        .find(|id| !id.is_empty())
}

/// The id Windows gives this machine at its install.
#[cfg(all(not(test), windows))]
pub(crate) fn machine_id() -> Option<String> {
    windows_registry::LOCAL_MACHINE
        .open(r"SOFTWARE\Microsoft\Cryptography")
        .and_then(|key| key.get_string("MachineGuid"))
        .ok()
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty())
}

/// The hardware UUID of this Mac.
#[cfg(all(not(test), target_os = "macos"))]
pub(crate) fn machine_id() -> Option<String> {
    let mut id = [0_u8; 16];
    let wait = libc::timespec {
        tv_sec: crate::constants::MACHINE_ID_WAIT_SECS,
        tv_nsec: 0,
    };
    // SAFETY: `id` holds the 16 bytes the call writes, and `wait` lives
    // through the call.
    let read = unsafe { libc::gethostuuid(id.as_mut_ptr(), &raw const wait) };
    (read == 0 && id != [0; 16]).then(|| hex::encode(&id))
}

/// A phone keeps its data out of Android's backups and transfers, so its
/// folder never comes from another phone and needs no id to tell.
#[cfg(all(not(test), not(any(target_os = "linux", windows, target_os = "macos"))))]
pub(crate) fn machine_id() -> Option<String> {
    Some(String::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_ties_machine_and_key() {
        let here = marker("key-a").unwrap();
        assert_eq!(marker("key-a").unwrap(), here);
        assert_ne!(marker("key-b").unwrap(), here);
        act_on_machine(Some("other-machine"));
        assert_ne!(marker("key-a").unwrap(), here);
        act_on_machine(None);
        assert_eq!(marker("key-a"), None);
        act_on_machine(Some("test-machine"));
    }

    #[test]
    fn damaged_binding_reads_as_none() {
        let dir = crate::test_support::scratch("binding");
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(read(&dir).unwrap(), None);
        let binding = Binding {
            current: "aa".into(),
            earlier: vec!["bb".into()],
            marker: marker("aa"),
            kept: Kept::Store,
            pending: None,
            unbegun: true,
            owes: false,
            copied_from: None,
        };
        write(&dir, &binding).unwrap();
        assert_eq!(read(&dir).unwrap(), Some(binding));
        std::fs::write(dir.join(DEVICE_KEY_BINDING_FILE), "{").unwrap();
        assert_eq!(read(&dir).unwrap(), None);
        remove(&dir).unwrap();
        remove(&dir).unwrap();
        assert!(!dir.join(DEVICE_KEY_BINDING_FILE).exists());
        std::fs::remove_dir_all(&dir).ok();
    }
}
