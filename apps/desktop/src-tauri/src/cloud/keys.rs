// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The keys of a cloud account. The account key is random and every key
//! that encrypts, names, seals or signs for the account is made from it.

use ed25519_dalek::SigningKey;
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use sha2::Sha256;

use crate::constants::{ACCOUNT_KEY_BYTES, KEY_ID_BYTES};
use crate::error::{Result, VaultimeError};
use crate::hex;

const KEY_ID_LABEL: &[u8] = b"vaultime key id v1";
const SIGNING_INFO: &[u8] = b"vaultime account signing v1";
const BACKUP_INFO: &[u8] = b"vaultime backup encryption v1";
const ARTWORK_INFO: &[u8] = b"vaultime artwork id v1";
const NAMES_INFO: &[u8] = b"vaultime sealed names v1";

/// The random key of an account and, for an account that began in 0.7, the
/// backup key of its passphrase, which opens the backups made before.
#[derive(Clone, PartialEq, Eq)]
pub struct AccountKey {
    key: [u8; ACCOUNT_KEY_BYTES],
    legacy: Option<[u8; ACCOUNT_KEY_BYTES]>,
}

impl AccountKey {
    pub fn new() -> Result<Self> {
        Ok(Self {
            key: random()?,
            legacy: None,
        })
    }

    /// A new account key for an account of 0.7 that keeps `legacy`, the key
    /// its passphrase gave, for the backups made with it.
    pub fn keeping(legacy: [u8; ACCOUNT_KEY_BYTES]) -> Result<Self> {
        Ok(Self {
            key: random()?,
            legacy: Some(legacy),
        })
    }

    /// Names the key without telling anything about it, so a device can see
    /// that a wrap opened to the key the server expects.
    pub fn key_id(&self) -> String {
        let mut mac = <Hmac<Sha256> as hmac::KeyInit>::new_from_slice(&self.key)
            .expect("HMAC takes keys of any length");
        mac.update(KEY_ID_LABEL);
        hex::encode(&mac.finalize().into_bytes()[..KEY_ID_BYTES])
    }

    /// Signs every change to the account. The server keeps its public half.
    pub fn signing_key(&self) -> SigningKey {
        SigningKey::from_bytes(&expand(&self.key, SIGNING_INFO))
    }

    /// Encrypts backups and artwork.
    pub fn backup_key(&self) -> [u8; ACCOUNT_KEY_BYTES] {
        expand(&self.key, BACKUP_INFO)
    }

    /// Names artwork by its content.
    pub fn artwork_key(&self) -> [u8; ACCOUNT_KEY_BYTES] {
        expand(&self.key, ARTWORK_INFO)
    }

    /// Seals device names.
    pub fn names_key(&self) -> [u8; ACCOUNT_KEY_BYTES] {
        expand(&self.key, NAMES_INFO)
    }

    /// The backup key of 0.7, for the backups made before the switch.
    pub fn legacy(&self) -> Option<&[u8; ACCOUNT_KEY_BYTES]> {
        self.legacy.as_ref()
    }

    /// The key as the credential store keeps it.
    pub fn stored(&self) -> String {
        hex::encode(&self.plain())
    }

    pub fn from_stored(text: &str) -> Option<Self> {
        Self::from_plain(&hex::decode(text.trim())?)
    }

    fn plain(&self) -> Vec<u8> {
        let mut plain = self.key.to_vec();
        if let Some(legacy) = &self.legacy {
            plain.extend_from_slice(legacy);
        }
        plain
    }

    fn from_plain(plain: &[u8]) -> Option<Self> {
        let (key, legacy) = plain.split_at_checked(ACCOUNT_KEY_BYTES)?;
        Some(Self {
            key: key.try_into().ok()?,
            legacy: match legacy.len() {
                0 => None,
                ACCOUNT_KEY_BYTES => Some(legacy.try_into().ok()?),
                _ => return None,
            },
        })
    }
}

/// HKDF-SHA256 of `key` under `info`, without a salt, as every input is a
/// random or stretched key already.
fn expand<const N: usize>(key: &[u8], info: &[u8]) -> [u8; N] {
    let mut out = [0_u8; N];
    Hkdf::<Sha256>::new(None, key)
        .expand(info, &mut out)
        .expect("HKDF gives up to 8160 bytes");
    out
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0_u8; N];
    getrandom::fill(&mut bytes)
        .map_err(|error| VaultimeError::Cloud(format!("no randomness for a key: {error}")))?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Accounts made today must open with every later version. The HKDF and
    // HMAC values were checked against Python's standard library.
    #[test]
    fn an_account_key_gives_the_same_keys_in_every_version() {
        let account = AccountKey {
            key: [9; ACCOUNT_KEY_BYTES],
            legacy: None,
        };
        assert_eq!(account.key_id(), "ec017df37237d65555bf7e3bf119805e");
        assert_eq!(
            hex::encode(account.signing_key().verifying_key().as_bytes()),
            "5f4c272707d5484e89ea700f535092c5f11e94ed79b8a963eec925bf5e8820e3"
        );
        assert_eq!(
            hex::encode(&account.backup_key()),
            "4356dc3617c929805b894f20ae30b6e0004d08651188759e8849a797f7ced5aa"
        );
    }

    #[test]
    fn the_stored_key_carries_the_key_of_0_7_along() {
        let account = AccountKey::keeping([5; ACCOUNT_KEY_BYTES]).unwrap();
        let stored = AccountKey::from_stored(&account.stored()).unwrap();
        assert_eq!(stored.legacy(), Some(&[5; ACCOUNT_KEY_BYTES]));
        assert!(stored == account);
        let new = AccountKey::new().unwrap();
        assert!(AccountKey::from_stored(&new.stored()) == Some(new));
        assert!(AccountKey::from_stored("00ff").is_none());
        assert!(AccountKey::from_stored(&"00".repeat(ACCOUNT_KEY_BYTES + 1)).is_none());
    }

    #[test]
    fn subkeys_differ_from_each_other_and_the_key() {
        let account = AccountKey::new().unwrap();
        let keys = [
            account.backup_key(),
            account.artwork_key(),
            account.names_key(),
            account.key,
        ];
        for (index, key) in keys.iter().enumerate() {
            assert!(!keys[index + 1..].contains(key));
        }
    }
}
