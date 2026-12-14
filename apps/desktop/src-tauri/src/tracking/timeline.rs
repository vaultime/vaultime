// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where a moment lies on a PC's own timeline: the start of the PC it lies
//! in, the machine that start ran on and how long after that start, sleep
//! included, which no change of the clock moves. A PC session pins where it
//! began, and its checkpoints, the steps of its clock and the pauses it
//! leaves out say where they lie, so the stretches of two sessions of one
//! start compare by when they really ran.

use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::constants::{BOOT_KEY_BYTES, BOOT_KEY_KEY, MACHINE_KEY_KEY};
use crate::platform::clock;

/// The field of a PC session's start, of its checkpoints, of a step of its
/// clock and of a pause it left out with where that lies on the PC's
/// timeline, see `Place`. Older versions skip it, and an event without it,
/// as where the clock does not read, tells no place.
pub const PLACE_FIELD: &str = "place";

/// Where a moment lies on a PC's own timeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    /// The start of the PC it lies in, see `boot_key`.
    pub boot: String,
    /// The machine that start ran on, see `machine_key`.
    pub machine: String,
    /// Milliseconds since that start, sleep included.
    pub ms: i64,
}

/// The keys of a start of a PC and of the machine it ran on, see
/// `boot_key` and `machine_key`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keys {
    pub boot: String,
    pub machine: String,
}

/// The key of the start of the PC the system calls `boot`, on the PC
/// `device_id`: a keyed hash of both and of the id the system gave the
/// machine at its install, cut to `BOOT_KEY_BYTES`. The name never leaves
/// the PC, two PCs never share a key, and as the id of the machine never
/// leaves it either, no one can work the key back to a name that only
/// counts the starts, as Windows' does. So a backup tells only which
/// sessions of a PC began in one start of it. None where the id of the
/// machine does not read, as without it the key could be worked back.
pub fn boot_key(boot: &str, device_id: &str) -> Option<String> {
    boot_key_on(&crate::integrity::ledger::machine_id()?, boot, device_id)
}

/// `boot_key` on the machine whose id is `machine`.
fn boot_key_on(machine: &str, boot: &str, device_id: &str) -> Option<String> {
    keyed(BOOT_KEY_KEY, machine, &[device_id, boot])
}

/// The key of the machine whose id, which the system gave it at its
/// install, is `machine`, that the PC `device_id` runs on: a keyed hash of
/// both, cut to `BOOT_KEY_BYTES`, so the id never leaves the machine and a
/// backup tells only which sessions of a PC ran on one machine, as a PC
/// that took another over runs on two.
pub fn machine_key(machine: &str, device_id: &str) -> Option<String> {
    keyed(MACHINE_KEY_KEY, machine, &[device_id])
}

/// A hash keyed with `key` of the id of the machine, `machine`, and
/// `parts`, cut to `BOOT_KEY_BYTES`.
fn keyed(key: &[u8], machine: &str, parts: &[&str]) -> Option<String> {
    let mut mac = <Hmac<Sha256> as hmac::KeyInit>::new_from_slice(key).ok()?;
    // Each ends in a zero byte, so no two run into each other.
    for part in std::iter::once(machine).chain(parts.iter().copied()) {
        mac.update(part.as_bytes());
        mac.update(&[0]);
    }
    let digest = mac.finalize().into_bytes();
    Some(crate::hex::encode(&digest[..BOOT_KEY_BYTES]))
}

/// The keys of this start of the PC `device_id` and of its machine, see
/// `Keys`, None where the system does not name its start or the id of the
/// machine does not read.
pub fn keys_now(device_id: &str) -> Option<Keys> {
    // The id of the machine read once, as a Mac may wait for it.
    let machine = crate::integrity::ledger::machine_id()?;
    Some(Keys {
        boot: boot_key_on(&machine, &clock::boot_id()?, device_id)?,
        machine: machine_key(&machine, device_id)?,
    })
}

/// The start of a PC that a stretch of a session of `device_id` lay in, as
/// the stats keep it, see `playtime::slices::SpanPlace`: the key `boot`
/// its place names, as a number, bound to the session's PC by a hash of
/// both, so a session of another PC that names a key of this one never
/// lies in its starts.
pub fn start_of(boot: i64, device_id: &str) -> i64 {
    let mut hasher = Sha256::new();
    hasher.update(format!("vaultime start\n{device_id}\n{boot}").as_bytes());
    let digest = hasher.finalize();
    let mut start = [0_u8; size_of::<i64>()];
    start.copy_from_slice(&digest[..size_of::<i64>()]);
    i64::from_be_bytes(start)
}

/// The machine that a stretch of a session of `device_id` ran on, as the
/// stats keep it, see `start_of`: the key `machine` its place names, as a
/// number, bound to the session's PC, so two stretches with one machine are
/// of one PC and one machine, whose starts never ran at once.
pub fn machine_of(machine: i64, device_id: &str) -> i64 {
    let mut hasher = Sha256::new();
    hasher.update(format!("vaultime machine\n{device_id}\n{machine}").as_bytes());
    let digest = hasher.finalize();
    let mut bound = [0_u8; size_of::<i64>()];
    bound.copy_from_slice(&digest[..size_of::<i64>()]);
    i64::from_be_bytes(bound)
}

/// The place `since_boot_ms` after the start `keys` names, None where
/// either does not read.
pub fn place(keys: Option<Keys>, since_boot_ms: Option<i64>) -> Option<Place> {
    let Keys { boot, machine } = keys?;
    Some(Place {
        boot,
        machine,
        ms: since_boot_ms?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::integrity::ledger::act_on_machine;

    #[test]
    fn boot_key_is_keyed_hash() {
        let key = boot_key("57", "device").unwrap();
        assert_eq!(key.len(), 2 * BOOT_KEY_BYTES);
        assert!(key.chars().all(|c| c.is_ascii_hexdigit()));
        // Another start, and the same start number on another PC.
        assert_ne!(boot_key("58", "device").unwrap(), key);
        assert_ne!(boot_key("57", "laptop").unwrap(), key);
        // Not the plain hash, which anyone could work out from the name.
        let plain = crate::hex::encode(&Sha256::digest("device 57".as_bytes())[..BOOT_KEY_BYTES]);
        assert_ne!(plain, key);
        // Nor one without the id of the machine, which stays on it.
        act_on_machine(Some("other-machine"));
        assert_ne!(boot_key("57", "device").unwrap(), key);
        act_on_machine(None);
        assert_eq!(boot_key("57", "device"), None);
        act_on_machine(Some("test-machine"));
        assert_eq!(boot_key("57", "device").unwrap(), key);
    }

    #[test]
    fn machine_key_is_keyed_hash() {
        let key = machine_key("test-machine", "device").unwrap();
        assert_eq!(key.len(), 2 * BOOT_KEY_BYTES);
        // Another PC on the machine, and another machine.
        assert_ne!(machine_key("test-machine", "laptop").unwrap(), key);
        assert_ne!(machine_key("other-machine", "device").unwrap(), key);
        // Not the plain hash, which anyone could work out from the id.
        let plain = Sha256::digest("test-machine device".as_bytes());
        assert_ne!(crate::hex::encode(&plain[..BOOT_KEY_BYTES]), key);
        act_on_machine(None);
        assert_eq!(keys_now("device"), None);
        act_on_machine(Some("test-machine"));
        // The keys of now are those two.
        if let Some(keys) = keys_now("device") {
            assert_eq!(keys.machine, key);
            assert_eq!(
                Some(keys.boot),
                boot_key(&clock::boot_id().unwrap(), "device")
            );
        }
    }

    #[test]
    fn start_binds_key_to_pc() {
        let start = start_of(7, "device");
        assert_eq!(start_of(7, "device"), start);
        assert_ne!(start_of(8, "device"), start);
        assert_ne!(start_of(7, "laptop"), start);
        // A machine binds apart from a start of the same number.
        let machine = machine_of(7, "device");
        assert_ne!(machine, start);
        assert_ne!(machine_of(7, "laptop"), machine);
    }

    #[test]
    fn place_needs_both_readings() {
        let keys = Some(Keys {
            boot: "00ff".into(),
            machine: "11ee".into(),
        });
        assert_eq!(
            place(keys.clone(), Some(5)),
            Some(Place {
                boot: "00ff".into(),
                machine: "11ee".into(),
                ms: 5
            })
        );
        assert_eq!(place(None, Some(5)), None);
        assert_eq!(place(keys, None), None);
    }
}
