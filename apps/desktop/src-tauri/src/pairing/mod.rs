// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Pairing over the network at home: a PC shows a code, a phone or another
//! PC takes it, and from then on the two sync their newest backups directly,
//! each pinning the other's key. Every backup that comes in goes through the
//! merge checks like one from the sync folder.

use std::sync::{Mutex, PoisonError};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use crate::error::{Result, VaultimeError};
use crate::secure_storage;

// Only its tests run until the host hears for its guests.
#[cfg(test)]
pub mod answer;
pub mod code;
pub mod device;
pub mod find;
pub mod host;
pub mod listener;
pub mod net;
pub mod pair;
pub mod pins;
pub mod sync;
mod turns;
pub mod wire;

#[cfg(test)]
mod sync_tests;
#[cfg(test)]
mod tests;

/// This install's static key for pairings, made on first use and kept in
/// the credential store, so no backup carries it.
pub fn own_key() -> Result<wire::Key> {
    static KEY: Mutex<Option<wire::Key>> = Mutex::new(None);
    #[cfg(test)]
    if let Some(key) = tests::TEST_KEY.get() {
        return Ok(key);
    }
    let mut held = KEY.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(key) = *held {
        return Ok(key);
    }
    let key = if let Some(stored) = secure_storage::load_pairing_key()? {
        URL_SAFE_NO_PAD
            .decode(stored)
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or_else(|| VaultimeError::Invalid("The stored pairing key is damaged.".into()))?
    } else {
        let mut key = [0; wire::KEY_BYTES];
        getrandom::fill(&mut key)
            .map_err(|error| VaultimeError::Invalid(format!("no randomness for a key: {error}")))?;
        secure_storage::store_pairing_key(&URL_SAFE_NO_PAD.encode(key))?;
        key
    };
    *held = Some(key);
    Ok(key)
}
