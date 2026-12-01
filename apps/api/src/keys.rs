// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! What the server knows of an account's keys from Vaultime 0.8 on: how the
//! app stretches the password, never the password itself.

use hmac::{Hmac, KeyInit, Mac};
use serde::Serialize;
use sha2::Sha256;
use sqlx::FromRow;

use crate::constants::{
    DEFAULT_KDF_LANES, DEFAULT_KDF_MEMORY_KIB, DEFAULT_KDF_PASSES, KDF_SALT_BYTES,
    SIGN_IN_NAME_MAX_CHARS,
};
use crate::error::{AppError, AppResult};

/// How the app stretches a password with Argon2id, which it needs before it
/// can sign in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, FromRow)]
pub struct KdfSettings {
    #[sqlx(rename = "kdf_salt")]
    pub salt: String,
    #[sqlx(rename = "kdf_memory_kib")]
    pub memory_kib: i32,
    #[sqlx(rename = "kdf_passes")]
    pub passes: i32,
    #[sqlx(rename = "kdf_lanes")]
    pub lanes: i32,
}

impl KdfSettings {
    /// The settings a name of no account gets, the same each time, so
    /// asking tells nobody whether the account exists.
    pub fn made_up(name: &str, secret: &str) -> Self {
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(secret.as_bytes())
            .expect("HMAC takes keys of any length");
        mac.update(b"vaultime fake salt v1\n");
        mac.update(name.as_bytes());
        let digest = mac.finalize().into_bytes();
        Self {
            salt: hex::encode(&digest[..KDF_SALT_BYTES]),
            memory_kib: DEFAULT_KDF_MEMORY_KIB,
            passes: DEFAULT_KDF_PASSES,
            lanes: DEFAULT_KDF_LANES,
        }
    }
}

/// A name typed to sign in, as accounts are looked up. Names of 0.7 were
/// email addresses, so sign-in takes any characters a name ever had.
pub fn sign_in_name(raw: &str) -> AppResult<String> {
    let name = raw.trim().to_lowercase();
    if name.is_empty() || name.chars().count() > SIGN_IN_NAME_MAX_CHARS {
        return Err(AppError::bad_request("a username is required"));
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn made_up_settings_stay_the_same_for_a_name() {
        let first = KdfSettings::made_up("anna", "server-secret");
        assert_eq!(first, KdfSettings::made_up("anna", "server-secret"));
        assert_eq!(first.salt.len(), KDF_SALT_BYTES * 2);
        assert_eq!(first.memory_kib, DEFAULT_KDF_MEMORY_KIB);
        assert_ne!(
            first.salt,
            KdfSettings::made_up("ben", "server-secret").salt
        );
        assert_ne!(
            first.salt,
            KdfSettings::made_up("anna", "other-secret").salt
        );
    }

    #[test]
    fn sign_in_names_are_trimmed_and_lowercase() {
        assert_eq!(sign_in_name("  Anna ").unwrap(), "anna");
        assert_eq!(
            sign_in_name("Player@Example.com").unwrap(),
            "player@example.com"
        );
        assert!(sign_in_name("   ").is_err());
        assert!(sign_in_name(&"a".repeat(SIGN_IN_NAME_MAX_CHARS + 1)).is_err());
    }
}
