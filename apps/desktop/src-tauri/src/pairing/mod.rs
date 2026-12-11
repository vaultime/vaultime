// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Pairing over the network at home: a PC shows a code, a phone or another
//! PC takes it, and from then on the two sync their newest backups directly,
//! each pinning the other's key. Every backup that comes in goes through the
//! merge checks like one from the sync folder.

use std::sync::OnceLock;
#[cfg(not(test))]
use std::sync::{Mutex, PoisonError};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::error::{Result, VaultimeError};
use crate::secure_storage;

pub mod answer;
pub mod code;
pub mod device;
pub mod find;
pub mod host;
pub mod joins;
pub mod listener;
pub mod look;
pub mod net;
pub mod pair;
pub mod pins;
mod state;
pub mod sync;
pub mod tickets;
mod turns;
pub mod wire;

pub use state::Pairing;
use state::Step;

#[cfg(test)]
mod sync_tests;
#[cfg(test)]
mod tests;

/// The bytes of a log name, four, so a log tells a few devices apart.
const LOG_NAME_BYTES: usize = 4;

/// What a log line calls the paired device `device_id`: a short name the
/// same for the whole run, keyed by a secret of this run alone, so a log
/// tells devices apart without naming them, also to someone who would guess
/// names like the host names device ids often are.
pub fn log_name(device_id: &str) -> String {
    static RUN: OnceLock<[u8; 32]> = OnceLock::new();
    let key = RUN.get_or_init(|| {
        let mut key = [0; 32];
        // Without randomness each line names only "a paired device".
        if getrandom::fill(&mut key).is_err() {
            return [0; 32];
        }
        key
    });
    if key == &[0; 32] {
        return "a paired device".into();
    }
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("any key length");
    mac.update(device_id.as_bytes());
    let tag = mac.finalize().into_bytes();
    format!("device {}", crate::hex::encode(&tag[..LOG_NAME_BYTES]))
}

/// Who reads this install's pairing key, which decides whether the
/// credential store may ask the player to unlock it and whether a key may
/// be made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reading {
    /// Work of its own, like a sync in the background, which never asks
    /// and never makes a key.
    Background,
    /// An action of the player's, like Sync now, which may ask.
    Player,
    /// The player pairs, which makes a key where none is.
    Pairing,
}

/// Why the pairing key could not be read.
#[derive(Debug)]
pub enum KeyTrouble {
    /// The credential store would have asked the player to unlock it.
    Locked,
    /// The store lost it, as when it was reset, so no pairing works.
    Missing,
    Failed(VaultimeError),
}

/// What the page says of a pairing key the store keeps locked.
pub const KEY_LOCKED: &str = concat!(
    "Vaultime could not read this ",
    device!(),
    "'s pairing key without asking, as the system keeps its credential store locked. Pick Unlock, which asks for it."
);

/// What the page says of a pairing key the store lost. The other device
/// keeps this one as removed until this one heard so, which it never can
/// under a new key, and turns a new pairing of it away meanwhile, so the
/// player forgets it there.
pub const KEY_MISSING: &str = concat!(
    "This ",
    device!(),
    " no longer has the key it paired with, as its credential store lost it. Remove the device here, then remove this ",
    device!(),
    " there and pick Forget now on its row, as the two no longer reach each other. Then pair again."
);

impl From<KeyTrouble> for VaultimeError {
    fn from(trouble: KeyTrouble) -> Self {
        match trouble {
            KeyTrouble::Locked => Self::Invalid(KEY_LOCKED.into()),
            KeyTrouble::Missing => Self::Invalid(KEY_MISSING.into()),
            KeyTrouble::Failed(error) => error,
        }
    }
}

impl From<VaultimeError> for KeyTrouble {
    fn from(error: VaultimeError) -> Self {
        Self::Failed(error)
    }
}

fn decoded(stored: &str) -> std::result::Result<wire::Key, KeyTrouble> {
    URL_SAFE_NO_PAD
        .decode(stored)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| {
            KeyTrouble::Failed(VaultimeError::Invalid(
                "The stored pairing key is damaged.".into(),
            ))
        })
}

/// The pairing key once read, held for the run.
#[cfg(not(test))]
static HELD: Mutex<Option<wire::Key>> = Mutex::new(None);

#[cfg(test)]
thread_local! {
    /// The pairing key a test thread read, as each thread plays a device
    /// of its own.
    static HELD: std::cell::Cell<Option<wire::Key>> = const { std::cell::Cell::new(None) };
}

/// Lets go of the key the test thread read, as a new run of the app would.
#[cfg(test)]
pub(crate) fn forget_key() {
    HELD.set(None);
}

/// Whether this run holds the pairing key already.
pub fn key_held() -> bool {
    #[cfg(test)]
    return tests::TEST_KEY.get().is_some() || HELD.get().is_some();
    #[cfg(not(test))]
    HELD.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_some()
}

/// This install's static key for pairings, kept in the credential store,
/// so no backup carries it, and held for the run once read. Only `Pairing`
/// makes one, as a new key ends every pairing made before.
pub fn own_key(reading: Reading) -> std::result::Result<wire::Key, KeyTrouble> {
    #[cfg(test)]
    if let Some(key) = tests::TEST_KEY.get() {
        return Ok(key);
    }
    #[cfg(test)]
    if let Some(key) = HELD.get() {
        return Ok(key);
    }
    // Held while the store answers, so two reads never both ask.
    #[cfg(not(test))]
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    #[cfg(not(test))]
    if let Some(key) = *held {
        return Ok(key);
    }
    let stored = match reading {
        Reading::Background => match secure_storage::load_pairing_key_quietly()? {
            secure_storage::Quiet::Found(stored) => Some(stored),
            secure_storage::Quiet::Missing => None,
            secure_storage::Quiet::Locked => return Err(KeyTrouble::Locked),
        },
        Reading::Player | Reading::Pairing => secure_storage::load_pairing_key()?,
    };
    let key = match (stored, reading) {
        (Some(stored), _) => decoded(&stored)?,
        (None, Reading::Pairing) => {
            let mut key = [0; wire::KEY_BYTES];
            getrandom::fill(&mut key).map_err(|error| {
                VaultimeError::Invalid(format!("no randomness for a key: {error}"))
            })?;
            secure_storage::store_pairing_key(&Zeroizing::new(URL_SAFE_NO_PAD.encode(key)))?;
            key
        }
        (None, _) => return Err(KeyTrouble::Missing),
    };
    #[cfg(not(test))]
    {
        *held = Some(key);
    }
    #[cfg(test)]
    HELD.set(Some(key));
    Ok(key)
}

/// This install's pairing key read by `reading`, its public half noted with
/// the pins, from which the listener works out the find keys of its guests
/// without the credential store. A key made while devices are paired cannot
/// be theirs, which their pins then say.
pub fn own_key_noted(app_dir: &std::path::Path, reading: Reading) -> Result<wire::Key> {
    let own = own_key(reading)?;
    let public = wire::public_of(&own);
    // Written only when it changes, as every code reads it.
    let noted = pins::load(app_dir).and_then(|pins| {
        if pins.own_key() == Some(public) {
            return Ok(());
        }
        pins::update(app_dir, |pins| {
            let before = pins.own_key();
            pins.own = Some(pins::key_text(&public));
            if before.is_some() {
                for pin in &mut pins.devices {
                    pin.last_error = Some(KEY_MISSING.into());
                }
            }
        })
    });
    if let Err(error) = noted {
        log::warn!("could not note the public key of this device with its pairings: {error}");
    }
    Ok(own)
}

/// Reads this install's pairing key as the player asked, which may have
/// the credential store ask to unlock, and holds it for the run, so syncs
/// in the background find it again. The pins no longer say it was locked.
pub fn unlock(app_dir: &std::path::Path) -> Result<()> {
    own_key_noted(app_dir, Reading::Player)?;
    pins::update(app_dir, |pins| {
        for pin in pins.devices.iter_mut().filter(|pin| pin.locked) {
            pin.locked = false;
            pin.last_error = None;
        }
    })
}
