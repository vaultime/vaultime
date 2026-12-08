// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The id of a phone that every install of Vaultime on it shares, so the
//! play of one phone counts once when Vaultime is set up on it again.

use hmac::{Hmac, Mac};
use sha2::Sha256;

use crate::constants::{PHONE_ID_BYTES, PHONE_ID_KEY};

/// The phone's id from `android_id`, the id Android gives every app of one
/// signer for one user on one phone, which stays when the app is installed
/// again and changes when the phone is reset. A keyed hash of it, so the
/// value Android gave never leaves the phone and no other app can match it
/// to its own. None for an empty one.
pub fn phone_id(android_id: &str) -> Option<String> {
    let android_id = android_id.trim();
    if android_id.is_empty() {
        return None;
    }
    let mut mac = <Hmac<Sha256> as hmac::KeyInit>::new_from_slice(PHONE_ID_KEY).ok()?;
    mac.update(android_id.as_bytes());
    let digest = mac.finalize().into_bytes();
    Some(crate::hex::encode(&digest[..PHONE_ID_BYTES]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::Digest;

    #[test]
    fn phone_id_is_keyed_hash() {
        let id = phone_id("9f2c41d07ab35e18").unwrap();
        assert_eq!(id.len(), 2 * PHONE_ID_BYTES);
        assert_eq!(phone_id(" 9f2c41d07ab35e18 ").as_deref(), Some(id.as_str()));
        assert!(!id.contains("9f2c41d07ab35e18"));
        assert_ne!(phone_id("9f2c41d07ab35e19").unwrap(), id);
        assert_eq!(phone_id(""), None);
        assert_eq!(phone_id("  "), None);
        // Not the plain hash, which anyone could work out from the value.
        let plain = crate::hex::encode(&Sha256::digest(b"9f2c41d07ab35e18")[..PHONE_ID_BYTES]);
        assert_ne!(plain, id);
    }
}
