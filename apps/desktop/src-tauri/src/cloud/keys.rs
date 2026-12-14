// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The keys of a cloud account. This device stretches the password and
//! splits the result into a login key, which the server keeps a hash of,
//! and a key that opens the account key. The account key is random and is
//! stored on the server only wrapped, once by the password and once by the
//! recovery key, so nothing the server holds opens a backup.

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use ed25519_dalek::SigningKey;
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use serde::Serializer;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::check_symbols::{self, ALPHABET, FIELD_ORDER, SYMBOL_BITS};
use crate::constants::{
    ACCOUNT_KEY_BYTES, DEFAULT_KDF_LANES, DEFAULT_KDF_MEMORY_KIB, DEFAULT_KDF_PASSES,
    KDF_OUTPUT_BYTES, KDF_SALT_BYTES, KEY_ID_BYTES, LOGIN_KEY_BYTES, MAX_KDF_LANES,
    MAX_KDF_MEMORY_KIB, MAX_KDF_PASSES, RECOVERY_GROUP_CHARS, RECOVERY_KEY_BYTES,
};
use crate::error::{Result, VaultimeError};
use crate::hex;

const LOGIN_KEY_INFO: &[u8] = b"vaultime login key v1";
const KEY_ENCRYPTION_INFO: &[u8] = b"vaultime key encryption v1";
const RECOVERY_LOGIN_INFO: &[u8] = b"vaultime recovery login v1";
const RECOVERY_KEY_ENCRYPTION_INFO: &[u8] = b"vaultime recovery key encryption v1";
const KEY_ID_LABEL: &[u8] = b"vaultime key id v1";
const SIGNING_INFO: &[u8] = b"vaultime account signing v1";
const BACKUP_INFO: &[u8] = b"vaultime backup encryption v1";
const ARTWORK_INFO: &[u8] = b"vaultime artwork id v1";
const NAMES_INFO: &[u8] = b"vaultime sealed names v1";
const FOLDER_WRAP_INFO: &[u8] = b"vaultime sync folder wrap v1";
const DEVICE_TAG_INFO: &[u8] = b"vaultime device tag v1";
const RECOVERY_CHECK_LABEL: &[u8] = b"vaultime recovery check v2";
/// The check characters of a sync folder's recovery key, which a new
/// recovery key keeps apart from those of an account's, see
/// `RecoveryKey::new`.
pub const SYNC_FOLDER_RECOVERY_CHECK_LABEL: &[u8] = b"vaultime sync recovery check v2";
/// First byte of a wrapped account key, for the format of what follows.
const WRAP_VERSION: u8 = 1;
const WRAP_NONCE_BYTES: usize = 24;
/// Characters of a recovery key's 128 bits, the first of which holds three.
const RECOVERY_DATA_CHARS: usize = 26;
/// Characters of the checks that catch a typo before the server is asked.
const RECOVERY_CHECK_CHARS: usize = 2;
// The data and the checks all weigh differently.
const _: () = assert!(RECOVERY_DATA_CHARS + RECOVERY_CHECK_CHARS <= FIELD_ORDER);

/// How a password is stretched with Argon2id. The server hands out the
/// settings of an account before sign-in, so they are checked here: weaker
/// ones would make the password cheap to guess, much larger ones would stall
/// a phone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KdfSettings {
    pub salt: [u8; KDF_SALT_BYTES],
    pub memory_kib: u32,
    pub passes: u32,
    pub lanes: u32,
}

/// The settings as the server sends and keeps them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdfWire {
    pub salt: String,
    pub memory_kib: u32,
    pub passes: u32,
    pub lanes: u32,
}

impl KdfSettings {
    /// The settings of a new password, with a new salt.
    pub fn new() -> Result<Self> {
        Ok(Self {
            salt: random()?,
            memory_kib: DEFAULT_KDF_MEMORY_KIB,
            passes: DEFAULT_KDF_PASSES,
            lanes: DEFAULT_KDF_LANES,
        })
    }

    pub fn from_wire(wire: &KdfWire) -> Result<Self> {
        let refused = || {
            VaultimeError::Cloud(
                "the server asks to stretch the password in a way Vaultime does not take".into(),
            )
        };
        let salt = hex::decode(&wire.salt)
            .and_then(|bytes| <[u8; KDF_SALT_BYTES]>::try_from(bytes).ok())
            .ok_or_else(refused)?;
        let within = (DEFAULT_KDF_MEMORY_KIB..=MAX_KDF_MEMORY_KIB).contains(&wire.memory_kib)
            && (DEFAULT_KDF_PASSES..=MAX_KDF_PASSES).contains(&wire.passes)
            && (1..=MAX_KDF_LANES).contains(&wire.lanes);
        if !within {
            return Err(refused());
        }
        Ok(Self {
            salt,
            memory_kib: wire.memory_kib,
            passes: wire.passes,
            lanes: wire.lanes,
        })
    }

    pub fn wire(&self) -> KdfWire {
        KdfWire {
            salt: hex::encode(&self.salt),
            memory_kib: self.memory_kib,
            passes: self.passes,
            lanes: self.lanes,
        }
    }

    /// What a password wrap is bound to, so a wrap made under other settings
    /// does not open and lowering them later gains nothing.
    fn bound(&self) -> String {
        format!(
            "password\n{}\n{}\n{}\n{}",
            hex::encode(&self.salt),
            self.memory_kib,
            self.passes,
            self.lanes
        )
    }
}

/// The two keys one password gives.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct PasswordKeys {
    /// Goes to the server, which keeps only a hash of it.
    pub login_key: [u8; LOGIN_KEY_BYTES],
    /// Stays here and opens the account key.
    key_encryption: [u8; ACCOUNT_KEY_BYTES],
}

/// Stretches `password` once, which takes a moment on purpose.
pub fn stretch(password: &str, settings: &KdfSettings) -> Result<PasswordKeys> {
    let params = Params::new(
        settings.memory_kib,
        settings.passes,
        settings.lanes,
        Some(KDF_OUTPUT_BYTES),
    )
    .map_err(|error| VaultimeError::Cloud(format!("invalid stretch settings: {error}")))?;
    let mut stretched = Zeroizing::new([0_u8; KDF_OUTPUT_BYTES]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), &settings.salt, &mut *stretched)
        .map_err(|error| {
            VaultimeError::Cloud(format!("failed to stretch the password: {error}"))
        })?;
    Ok(PasswordKeys {
        login_key: *expand(&*stretched, LOGIN_KEY_INFO),
        key_encryption: *expand(&*stretched, KEY_ENCRYPTION_INFO),
    })
}

/// The key that sets a new password when the old one is forgotten: 128
/// random bits the player keeps on paper or in a file.
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct RecoveryKey([u8; RECOVERY_KEY_BYTES]);

impl RecoveryKey {
    /// A new recovery key. Its check characters for a sync folder differ
    /// from those for an account in both places, as the labels shift them
    /// apart (`check`), so each form tells a key of the other by them, and no
    /// key of one passes the check of the other.
    pub fn new() -> Result<Self> {
        Ok(Self(random()?))
    }

    /// The key as typed: Crockford's base32 in groups, either case, where O
    /// reads as 0 and I and L as 1. None when it is not one or a character
    /// is wrong.
    pub fn parse(typed: &str) -> Option<Self> {
        Self::parse_checked(typed, RECOVERY_CHECK_LABEL)
    }

    /// `parse` for a recovery key of something else, whose check characters
    /// come from `label`, so each form says when the player typed the key of
    /// the other.
    pub fn parse_checked(typed: &str, label: &[u8]) -> Option<Self> {
        // Room for all of it at once, so no growing buffer leaves a copy.
        let mut chars: Zeroizing<Vec<u8>> = Zeroizing::new(Vec::with_capacity(typed.len()));
        chars.extend(
            typed
                .bytes()
                .filter(|byte| !matches!(byte, b'-' | b' ' | b'\t' | b'\n' | b'\r'))
                .map(|byte| match byte.to_ascii_uppercase() {
                    b'O' => b'0',
                    b'I' | b'L' => b'1',
                    other => other,
                }),
        );
        if chars.len() != RECOVERY_DATA_CHARS + RECOVERY_CHECK_CHARS {
            return None;
        }
        let mut value = Zeroizing::new(0_u128);
        for char in &chars[..RECOVERY_DATA_CHARS] {
            let digit = u128::from(check_symbols::value_of(*char)?);
            *value = value.checked_mul(1 << SYMBOL_BITS)?.checked_add(digit)?;
        }
        let key = Self(value.to_be_bytes());
        (key.check(label)[..] == chars[RECOVERY_DATA_CHARS..]).then_some(key)
    }

    /// The key of `bytes`, for tests whose outputs must stay the same.
    #[cfg(test)]
    pub(crate) fn of_bytes(bytes: [u8; RECOVERY_KEY_BYTES]) -> Self {
        Self(bytes)
    }

    /// The key to show once, in groups of four, made in one buffer that is
    /// wiped as it drops.
    pub fn display(&self) -> Zeroizing<String> {
        self.display_checked(RECOVERY_CHECK_LABEL)
    }

    /// `display` with the check characters of `label`, see `parse_checked`.
    pub fn display_checked(&self, label: &[u8]) -> Zeroizing<String> {
        let chars = RECOVERY_DATA_CHARS + RECOVERY_CHECK_CHARS;
        let dashes = (chars - 1) / RECOVERY_GROUP_CHARS;
        let mut shown = Zeroizing::new(String::with_capacity(chars + dashes));
        let values = self.values();
        let symbols = values
            .iter()
            .map(|value| ALPHABET[usize::from(*value)])
            .chain(self.check(label));
        for (place, symbol) in symbols.enumerate() {
            if place > 0 && place % RECOVERY_GROUP_CHARS == 0 {
                shown.push('-');
            }
            shown.push(char::from(symbol));
        }
        shown
    }

    pub fn login_key(&self) -> Zeroizing<[u8; LOGIN_KEY_BYTES]> {
        expand(&self.0, RECOVERY_LOGIN_INFO)
    }

    fn key_encryption(&self) -> Zeroizing<[u8; ACCOUNT_KEY_BYTES]> {
        expand(&self.0, RECOVERY_KEY_ENCRYPTION_INFO)
    }

    /// A key made from this one for `info` alone, as the sync folder wraps
    /// its key with one.
    pub(crate) fn derive(&self, info: &[u8]) -> Zeroizing<[u8; ACCOUNT_KEY_BYTES]> {
        expand(&self.0, info)
    }

    /// The values of the key's data characters, the first the highest.
    fn values(&self) -> Zeroizing<[u8; RECOVERY_DATA_CHARS]> {
        let mut value = Zeroizing::new(u128::from_be_bytes(self.0));
        let mut values = Zeroizing::new([0_u8; RECOVERY_DATA_CHARS]);
        for each in values.iter_mut().rev() {
            *each = u8::try_from(*value % (1 << SYMBOL_BITS)).unwrap_or_default();
            *value >>= SYMBOL_BITS;
        }
        values
    }

    /// The check characters, see `check_symbols`, which catch any one or
    /// two wrong characters and so every two that swapped places. The hash
    /// of `label` shifts them alike for every key, which keeps every such
    /// typo caught and fails a key of another kind with a label of its own.
    fn check(&self, label: &[u8]) -> [u8; RECOVERY_CHECK_CHARS] {
        let checks: [u8; RECOVERY_CHECK_CHARS] = check_symbols::checks(&*self.values());
        let shift = Sha256::digest(label);
        std::array::from_fn(|index| {
            ALPHABET[usize::from(checks[index] ^ shift[index]) % ALPHABET.len()]
        })
    }
}

/// The random key of an account and, for an account that began in 0.7, the
/// backup key of its passphrase, which opens the backups made before.
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct AccountKey {
    key: [u8; ACCOUNT_KEY_BYTES],
    legacy: Option<[u8; ACCOUNT_KEY_BYTES]>,
}

/// The kind of key a wrap is opened with.
enum Wrapper<'a> {
    Password(&'a PasswordKeys, &'a KdfSettings),
    Recovery(&'a RecoveryKey),
}

impl Wrapper<'_> {
    fn key(&self) -> Zeroizing<[u8; ACCOUNT_KEY_BYTES]> {
        match self {
            Self::Password(keys, _) => Zeroizing::new(keys.key_encryption),
            Self::Recovery(key) => key.key_encryption(),
        }
    }

    fn aad(&self) -> Vec<u8> {
        let bound = match self {
            Self::Password(_, settings) => settings.bound(),
            Self::Recovery(_) => "recovery".to_owned(),
        };
        format!("vaultime wrap v1\n{bound}").into_bytes()
    }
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
    pub fn keeping(legacy: &[u8; ACCOUNT_KEY_BYTES]) -> Result<Self> {
        Ok(Self {
            key: random()?,
            legacy: Some(*legacy),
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
        SigningKey::from_bytes(&Zeroizing::new(expand(&self.key, SIGNING_INFO)))
    }

    /// Encrypts backups and artwork.
    pub fn backup_key(&self) -> Zeroizing<[u8; ACCOUNT_KEY_BYTES]> {
        expand(&self.key, BACKUP_INFO)
    }

    /// Names artwork by its content.
    pub fn artwork_key(&self) -> Zeroizing<[u8; ACCOUNT_KEY_BYTES]> {
        expand(&self.key, ARTWORK_INFO)
    }

    /// Seals device names.
    pub fn names_key(&self) -> Zeroizing<[u8; ACCOUNT_KEY_BYTES]> {
        expand(&self.key, NAMES_INFO)
    }

    /// Seals the key of the player's sync folder for the account's devices.
    pub fn folder_wrap_key(&self) -> Zeroizing<[u8; ACCOUNT_KEY_BYTES]> {
        expand(&self.key, FOLDER_WRAP_INFO)
    }

    /// Makes the tags devices name themselves by to the server.
    pub fn device_tag_key(&self) -> Zeroizing<[u8; ACCOUNT_KEY_BYTES]> {
        expand(&self.key, DEVICE_TAG_INFO)
    }

    /// The backup key of 0.7, for the backups made before the switch.
    pub fn legacy(&self) -> Option<&[u8; ACCOUNT_KEY_BYTES]> {
        self.legacy.as_ref()
    }

    pub fn wrap_with_password(
        &self,
        keys: &PasswordKeys,
        settings: &KdfSettings,
    ) -> Result<String> {
        self.wrap(&Wrapper::Password(keys, settings))
    }

    pub fn wrap_with_recovery(&self, recovery: &RecoveryKey) -> Result<String> {
        self.wrap(&Wrapper::Recovery(recovery))
    }

    /// The account key in a password wrap, checked against the key id the
    /// server names. None when the password is not the one that wrapped it.
    pub fn open_password_wrap(
        wrap: &str,
        keys: &PasswordKeys,
        settings: &KdfSettings,
        key_id: &str,
    ) -> Option<Self> {
        Self::open(wrap, &Wrapper::Password(keys, settings), key_id)
    }

    pub fn open_recovery_wrap(wrap: &str, recovery: &RecoveryKey, key_id: &str) -> Option<Self> {
        Self::open(wrap, &Wrapper::Recovery(recovery), key_id)
    }

    /// The key as the credential store keeps it.
    pub fn stored(&self) -> Zeroizing<String> {
        Zeroizing::new(hex::encode(&self.plain()))
    }

    pub fn from_stored(text: &str) -> Option<Self> {
        Self::from_plain(&Zeroizing::new(hex::decode(text.trim())?))
    }

    fn wrap(&self, wrapper: &Wrapper) -> Result<String> {
        let nonce: [u8; WRAP_NONCE_BYTES] = random()?;
        let key = wrapper.key();
        let sealed = XChaCha20Poly1305::new((&*key).into())
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: &self.plain(),
                    aad: &wrapper.aad(),
                },
            )
            .map_err(|error| VaultimeError::Cloud(format!("failed to wrap the key: {error}")))?;
        Ok(hex::encode(
            &[&[WRAP_VERSION][..], &nonce, &sealed].concat(),
        ))
    }

    fn open(wrap: &str, wrapper: &Wrapper, key_id: &str) -> Option<Self> {
        let bytes = hex::decode(wrap)?;
        let (&version, rest) = bytes.split_first()?;
        if version != WRAP_VERSION {
            return None;
        }
        let (nonce, sealed) = rest.split_at_checked(WRAP_NONCE_BYTES)?;
        let key = wrapper.key();
        let plain = Zeroizing::new(
            XChaCha20Poly1305::new((&*key).into())
                .decrypt(
                    &XNonce::from(<[u8; WRAP_NONCE_BYTES]>::try_from(nonce).ok()?),
                    Payload {
                        msg: sealed,
                        aad: &wrapper.aad(),
                    },
                )
                .ok()?,
        );
        let key = Self::from_plain(&plain)?;
        (key.key_id().eq_ignore_ascii_case(key_id)).then_some(key)
    }

    fn plain(&self) -> Zeroizing<Vec<u8>> {
        // Room for both, so no copy is left behind when it grows.
        let mut plain = Zeroizing::new(Vec::with_capacity(2 * ACCOUNT_KEY_BYTES));
        plain.extend_from_slice(&self.key);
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

/// A key in hex, as a request sends it, which wipes itself once it goes.
pub struct SecretHex(Zeroizing<String>);

impl SecretHex {
    pub fn of(bytes: &[u8]) -> Self {
        Self(Zeroizing::new(hex::encode(bytes)))
    }

    /// Hex the sign-in record kept.
    pub fn kept(hex: &str) -> Self {
        Self(Zeroizing::new(hex.to_owned()))
    }
}

impl Serialize for SecretHex {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// HKDF-SHA256 of `key` under `info`, without a salt, as every input is a
/// random or stretched key already, wiped once dropped.
fn expand<const N: usize>(key: &[u8], info: &[u8]) -> Zeroizing<[u8; N]> {
    let mut out = Zeroizing::new([0_u8; N]);
    Hkdf::<Sha256>::new(None, key)
        .expand(info, &mut *out)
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

    /// Settings with the default cost and a fixed salt.
    fn settings() -> KdfSettings {
        KdfSettings {
            salt: [3; KDF_SALT_BYTES],
            ..KdfSettings::new().unwrap()
        }
    }

    // Accounts made today must open with every later version. The HKDF and
    // HMAC values were checked against Python's standard library.
    #[test]
    fn password_keys_stay_the_same() {
        let keys = stretch("correct horse battery staple", &settings()).unwrap();
        assert_eq!(
            hex::encode(&keys.login_key),
            "1109f0c004bcaef54a38a3abc0c5d1065e0431ae5614addebb03bb9d59e7c0f7"
        );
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
            hex::encode(&*account.backup_key()),
            "4356dc3617c929805b894f20ae30b6e0004d08651188759e8849a797f7ced5aa"
        );
    }

    #[test]
    fn largest_wrap_fits_the_server() {
        // A key with the key of 0.7 beside it, the longest the app wraps.
        let moved = AccountKey::from_stored(&"7".repeat(4 * ACCOUNT_KEY_BYTES)).unwrap();
        let recovery = RecoveryKey::new().unwrap();
        // The server's `MAX_WRAP_HEX_CHARS`, worked out from this.
        assert_eq!(moved.wrap_with_recovery(&recovery).unwrap().len(), 210);
    }

    #[test]
    fn wrap_needs_password_and_settings() {
        // Another key id or the recovery key opens nothing either.
        let settings = settings();
        let keys = stretch("correct horse battery staple", &settings).unwrap();
        let account = AccountKey::new().unwrap();
        let wrap = account.wrap_with_password(&keys, &settings).unwrap();
        let id = account.key_id();
        assert!(
            AccountKey::open_password_wrap(&wrap, &keys, &settings, &id) == Some(account.clone())
        );

        let wrong = stretch("correct horse battery stapler", &settings).unwrap();
        assert!(AccountKey::open_password_wrap(&wrap, &wrong, &settings, &id).is_none());
        let lowered = KdfSettings {
            passes: settings.passes + 1,
            ..settings.clone()
        };
        assert!(AccountKey::open_password_wrap(&wrap, &keys, &lowered, &id).is_none());
        let other = AccountKey::new().unwrap().key_id();
        assert!(AccountKey::open_password_wrap(&wrap, &keys, &settings, &other).is_none());
        let recovery = RecoveryKey::new().unwrap();
        assert!(AccountKey::open_recovery_wrap(&wrap, &recovery, &id).is_none());
    }

    #[test]
    fn recovery_wrap_carries_old_key() {
        // The key of 0.7 comes along, and the stored form reads back.
        let account = AccountKey::keeping(&[5; ACCOUNT_KEY_BYTES]).unwrap();
        let recovery = RecoveryKey::new().unwrap();
        let wrap = account.wrap_with_recovery(&recovery).unwrap();
        let opened = AccountKey::open_recovery_wrap(&wrap, &recovery, &account.key_id()).unwrap();
        assert_eq!(opened.legacy(), Some(&[5; ACCOUNT_KEY_BYTES]));
        assert!(AccountKey::from_stored(&opened.stored()) == Some(opened));
        assert!(AccountKey::from_stored("00ff").is_none());
    }

    #[test]
    fn key_copies_wipe_themselves() {
        // Each wipes itself when dropped.
        fn wiped_on_drop<T: ZeroizeOnDrop>() {}
        wiped_on_drop::<AccountKey>();
        wiped_on_drop::<RecoveryKey>();
        wiped_on_drop::<PasswordKeys>();
        // What a drop runs.
        let mut key = AccountKey::keeping(&[5; ACCOUNT_KEY_BYTES]).unwrap();
        key.zeroize();
        assert!(key.key == [0; ACCOUNT_KEY_BYTES] && key.legacy.is_none());
        let mut recovery = RecoveryKey::new().unwrap();
        recovery.zeroize();
        assert_eq!(recovery.0, [0; RECOVERY_KEY_BYTES]);
        let mut keys = stretch("correct horse battery staple", &settings()).unwrap();
        keys.zeroize();
        assert_eq!(keys.login_key, [0; LOGIN_KEY_BYTES]);
        // Copies handed out wipe themselves too.
        let _: Zeroizing<String> = AccountKey::new().unwrap().stored();
        let _: Zeroizing<[u8; LOGIN_KEY_BYTES]> = RecoveryKey::new().unwrap().login_key();
    }

    #[test]
    fn derived_keys_wiped() {
        // Each comes wrapped, so nothing of it stays once dropped.
        let account = AccountKey::new().unwrap();
        let recovery = RecoveryKey::new().unwrap();
        let _: [Zeroizing<[u8; ACCOUNT_KEY_BYTES]>; 5] = [
            account.backup_key(),
            account.artwork_key(),
            account.names_key(),
            account.folder_wrap_key(),
            account.device_tag_key(),
        ];
        let _: Zeroizing<[u8; LOGIN_KEY_BYTES]> = recovery.login_key();
        let _: Zeroizing<[u8; ACCOUNT_KEY_BYTES]> = recovery.derive(b"test");
    }

    #[test]
    fn subkeys_and_key_all_differ() {
        let account = AccountKey::new().unwrap();
        let keys = [
            *account.backup_key(),
            *account.artwork_key(),
            *account.names_key(),
            *account.device_tag_key(),
            account.key,
        ];
        for (index, key) in keys.iter().enumerate() {
            assert!(!keys[index + 1..].contains(key));
        }
    }

    #[test]
    fn recovery_key_reads_however_typed() {
        // Lowercase, with spaces or none, and o or l for zero or one.
        let key = RecoveryKey::new().unwrap();
        let shown = String::clone(&key.display());
        assert_eq!(shown.len(), 34, "{shown}");
        assert_eq!(shown.split('-').count(), 7, "{shown}");
        assert!(RecoveryKey::parse(&shown) == Some(key.clone()));
        let typed = shown
            .to_lowercase()
            .replace('-', " ")
            .replace('0', "o")
            .replace('1', "l");
        assert!(RecoveryKey::parse(&typed) == Some(key.clone()));
        assert!(RecoveryKey::parse(&format!(" {} ", shown.replace('-', ""))) == Some(key));
    }

    #[test]
    fn kinds_never_share_checks() {
        // The labels shift both check characters apart, whatever the key.
        let shift = |label: &[u8]| Sha256::digest(label)[..2].to_vec();
        let (account, folder) = (
            shift(RECOVERY_CHECK_LABEL),
            shift(SYNC_FOLDER_RECOVERY_CHECK_LABEL),
        );
        let symbols = ALPHABET.len();
        for place in 0..RECOVERY_CHECK_CHARS {
            let apart = usize::from(account[place] ^ folder[place]) % symbols;
            assert_ne!(apart, 0, "{place}");
        }
        for key in [
            FIXED_KEY,
            RecoveryKey(0_u128.to_be_bytes()),
            RecoveryKey::new().unwrap(),
        ] {
            let account = key.check(RECOVERY_CHECK_LABEL);
            let folder = key.check(SYNC_FOLDER_RECOVERY_CHECK_LABEL);
            assert!(account.iter().zip(folder).all(|(one, other)| *one != other));
        }
    }

    #[test]
    fn mistyped_recovery_key_caught_locally() {
        // A changed, missing or extra character, or a key past 128 bits.
        let shown = String::clone(&FIXED_KEY.display());
        let mut chars: Vec<char> = shown.chars().collect();
        chars[5] = if chars[5] == 'A' { 'B' } else { 'A' };
        let typo: String = chars.into_iter().collect();
        assert!(RecoveryKey::parse(&typo).is_none());
        assert!(RecoveryKey::parse(&shown[..shown.len() - 1]).is_none());
        assert!(RecoveryKey::parse(&format!("{shown}A")).is_none());
        assert!(
            RecoveryKey::parse("ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ-ZZZZ").is_none(),
            "over 128 bits"
        );
        assert!(RecoveryKey::parse("UUUU-UUUU-UUUU-UUUU-UUUU-UUUU-UUUU").is_none());
    }

    /// A key whose shown form never changes, as saved keys must keep working.
    const FIXED_KEY: RecoveryKey = RecoveryKey(*b"vaultime-recover");

    #[test]
    fn shown_key_stays_the_same() {
        assert_eq!(*FIXED_KEY.display(), "3PC5-TPRX-39DN-JJTW-K5CD-QQCS-BJJN");
    }

    #[test]
    fn shown_key_one_buffer() {
        let shown: Zeroizing<String> = RecoveryKey::new().unwrap().display();
        // A buffer that grew would have left copies of the key behind.
        assert_eq!(shown.capacity(), shown.len());
    }

    #[test]
    fn every_typo_is_caught() {
        for key in [FIXED_KEY, RecoveryKey::new().unwrap()] {
            let shown = String::clone(&key.display());
            let whole: Vec<u8> = shown.bytes().filter(|byte| *byte != b'-').collect();
            let parses = |chars: &[u8]| RecoveryKey::parse(std::str::from_utf8(chars).unwrap());
            // Every other character at every place, the checks too.
            for place in 0..whole.len() {
                for symbol in ALPHABET.iter().filter(|symbol| **symbol != whole[place]) {
                    let mut chars = whole.clone();
                    chars[place] = *symbol;
                    let typo = char::from(*symbol);
                    assert!(parses(&chars).is_none(), "{typo} at {place} in {shown}");
                }
            }
            // Two different characters that swapped places, wherever they are.
            for first in 0..whole.len() {
                for second in first + 1..whole.len() {
                    let mut chars = whole.clone();
                    chars.swap(first, second);
                    if chars != whole {
                        assert!(parses(&chars).is_none(), "{first} and {second} in {shown}");
                    }
                }
            }
        }
    }

    #[test]
    fn server_settings_kept_within_bounds() {
        // Weaker settings, more memory than the cap or a bad salt are refused.
        let good = settings().wire();
        assert_eq!(KdfSettings::from_wire(&good).unwrap(), settings());
        for weaker in [
            KdfWire {
                memory_kib: DEFAULT_KDF_MEMORY_KIB - 1,
                ..good.clone()
            },
            KdfWire {
                passes: DEFAULT_KDF_PASSES - 1,
                ..good.clone()
            },
            KdfWire {
                lanes: 0,
                ..good.clone()
            },
            KdfWire {
                memory_kib: MAX_KDF_MEMORY_KIB + 1,
                ..good.clone()
            },
            KdfWire {
                salt: "00".into(),
                ..good.clone()
            },
            KdfWire {
                salt: "zz".repeat(KDF_SALT_BYTES),
                ..good.clone()
            },
        ] {
            assert!(KdfSettings::from_wire(&weaker).is_err(), "{weaker:?}");
        }
    }
}
