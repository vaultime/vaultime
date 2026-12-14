// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! What the server knows of an account's keys from Vaultime 0.8 on: how the
//! app stretches the password, never the password itself.

use ed25519_dalek::{Signature, VerifyingKey};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::FromRow;

use crate::constants::{
    DEFAULT_KDF_LANES, DEFAULT_KDF_MEMORY_KIB, DEFAULT_KDF_PASSES, KDF_SALT_BYTES, KEY_ID_BYTES,
    LOGIN_KEY_BYTES, MAX_KDF_LANES, MAX_KDF_MEMORY_KIB, MAX_KDF_PASSES, MAX_WRAP_HEX_CHARS,
    SIGN_IN_NAME_MAX_CHARS, USERNAME_MAX_CHARS, USERNAME_MIN_CHARS,
};
use crate::error::{AppError, AppResult};

/// How the app stretches a password with Argon2id, which it needs before it
/// can sign in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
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

/// An HMAC-SHA256 of `value` keyed with the server's hash secret. Each use
/// has a label of its own, so no two uses ever share a hash.
pub fn keyed_hash(secret: &[u8], label: &str, value: &[u8]) -> [u8; 32] {
    let mut mac =
        <Hmac<Sha256> as KeyInit>::new_from_slice(secret).expect("HMAC takes keys of any length");
    mac.update(label.as_bytes());
    mac.update(b"\n");
    mac.update(value);
    mac.finalize().into_bytes().into()
}

impl KdfSettings {
    /// The settings a name of no account gets, the same each time, so
    /// asking tells nobody whether the account exists. `secret` is the
    /// server's hash secret, never one that signs tokens.
    pub fn made_up(name: &str, secret: &str) -> Self {
        let digest = keyed_hash(
            secret.as_bytes(),
            "vaultime made-up salt v2",
            name.as_bytes(),
        );
        Self {
            salt: hex::encode(&digest[..KDF_SALT_BYTES]),
            memory_kib: DEFAULT_KDF_MEMORY_KIB,
            passes: DEFAULT_KDF_PASSES,
            lanes: DEFAULT_KDF_LANES,
        }
    }

    /// Refuses settings weaker than the app's own, so a server cannot be
    /// told to keep a password that is cheap to guess, and ones so large an
    /// app on a phone could not run them.
    pub fn check(&self) -> AppResult<()> {
        hex_bytes("kdf salt", &self.salt, KDF_SALT_BYTES)?;
        let within = (DEFAULT_KDF_MEMORY_KIB..=MAX_KDF_MEMORY_KIB).contains(&self.memory_kib)
            && (DEFAULT_KDF_PASSES..=MAX_KDF_PASSES).contains(&self.passes)
            && (1..=MAX_KDF_LANES).contains(&self.lanes);
        if !within {
            return Err(AppError::bad_request(
                "the password is stretched with settings this server does not take",
            ));
        }
        Ok(())
    }
}

/// What a login key is a hash of, so a login key and a recovery login key
/// never match each other's hash.
pub enum LoginKind {
    Password,
    Recovery,
}

/// How the server keeps a login key the app derived. The app stretched the
/// password already, and the wrapped account key in the same row allows the
/// same guessing, so a slow hash or a pepper here would add nothing.
pub fn login_hash(kind: &LoginKind, login_key: &str) -> AppResult<String> {
    let bytes = hex_bytes("login key", login_key, LOGIN_KEY_BYTES)?;
    let mut hasher = Sha256::new();
    hasher.update(match kind {
        LoginKind::Password => b"vaultime login v1\n".as_slice(),
        LoginKind::Recovery => b"vaultime recovery login v1\n".as_slice(),
    });
    hasher.update(&bytes);
    Ok(hex::encode(hasher.finalize()))
}

/// A username for a new account: letters, digits, dots, dashes and
/// underscores, lowercase.
pub fn new_username(raw: &str) -> AppResult<String> {
    let name = raw.trim().to_ascii_lowercase();
    let length = name.chars().count();
    let allowed = name
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'));
    if !(USERNAME_MIN_CHARS..=USERNAME_MAX_CHARS).contains(&length) || !allowed {
        return Err(AppError::bad_request(format!(
            "a username has {USERNAME_MIN_CHARS} to {USERNAME_MAX_CHARS} letters, digits, dots, dashes or underscores"
        )));
    }
    Ok(name)
}

/// Checks a wrapped key's form. Only the app can open it.
pub fn check_wrap(field: &str, wrap: &str) -> AppResult<()> {
    if wrap.is_empty() || wrap.len() > MAX_WRAP_HEX_CHARS || hex::decode(wrap).is_err() {
        return Err(AppError::bad_request(format!(
            "{field} is not a wrapped key"
        )));
    }
    Ok(())
}

/// Checks a key id's form.
pub fn check_key_id(key_id: &str) -> AppResult<()> {
    hex_bytes("key id", key_id, KEY_ID_BYTES).map(drop)
}

/// The public half of an account's signing key.
pub fn signing_key(hex_key: &str) -> AppResult<VerifyingKey> {
    public_key("signing key", hex_key)
}

/// An Ed25519 public key as hex, `field` naming it in the error.
pub fn public_key(field: &str, hex_key: &str) -> AppResult<VerifyingKey> {
    let not_a_key = || AppError::bad_request(format!("{field} is not a key"));
    let bytes: [u8; 32] = hex_bytes(field, hex_key, 32)?
        .try_into()
        .map_err(|_| not_a_key())?;
    VerifyingKey::from_bytes(&bytes).map_err(|_| not_a_key())
}

/// Checks that the new account's signing key signed its own sign-up, so the
/// key the server keeps is one the app holds.
pub fn verify_sign_up(key: &VerifyingKey, body: &[u8], signature: Option<&str>) -> AppResult<()> {
    verify_body(key, "vaultime signup v1", body, signature)
}

/// Checks that the keys an app of 0.7 made for its account signed the move,
/// as a sign-up signs itself.
pub fn verify_upgrade(key: &VerifyingKey, body: &[u8], signature: Option<&str>) -> AppResult<()> {
    verify_body(key, "vaultime upgrade v1", body, signature)
}

fn verify_body(
    key: &VerifyingKey,
    label: &str,
    body: &[u8],
    signature: Option<&str>,
) -> AppResult<()> {
    let message = format!("{label}\n{}", hex::encode(Sha256::digest(body)));
    verify(key, message.as_bytes(), signature)
}

/// Checks the account's signature over a request it makes with one of its
/// challenges: the method, the path and the body.
pub fn verify_change(
    key: &VerifyingKey,
    challenge: &str,
    (method, path): (&str, &str),
    body: &[u8],
    signature: &str,
) -> AppResult<()> {
    let message = format!(
        "vaultime change v1\n{challenge}\n{method} {path}\n{}",
        hex::encode(Sha256::digest(body))
    );
    verify(key, message.as_bytes(), Some(signature))
}

/// Compares two hashes in a time that does not depend on where they differ.
pub fn same_hash(stored: &str, presented: &str) -> bool {
    stored.len() == presented.len()
        && stored
            .bytes()
            .zip(presented.bytes())
            .fold(0_u8, |differs, (a, b)| differs | (a ^ b))
            == 0
}

fn verify(key: &VerifyingKey, message: &[u8], signature: Option<&str>) -> AppResult<()> {
    verify_signed(
        key,
        message,
        signature.unwrap_or_default(),
        "the request is not signed by the account",
    )
}

/// Checks `key`'s signature over `message`, refusing with `refusal`.
pub fn verify_signed(
    key: &VerifyingKey,
    message: &[u8],
    signature: &str,
    refusal: &str,
) -> AppResult<()> {
    let refused = || AppError::forbidden(refusal);
    let bytes: [u8; 64] = hex::decode(signature.trim())
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(refused)?;
    key.verify_strict(message, &Signature::from_bytes(&bytes))
        .map_err(|_| refused())
}

fn hex_bytes(field: &str, value: &str, length: usize) -> AppResult<Vec<u8>> {
    hex::decode(value)
        .ok()
        .filter(|bytes| bytes.len() == length)
        .ok_or_else(|| AppError::bad_request(format!("{field} must be {length} bytes as hex")))
}

/// A name typed to sign in, as accounts are looked up. Names of 0.7 were
/// email addresses, so sign-in takes any characters a name ever had. Only
/// ASCII is lowercased, as a server of 0.7 and `new_username` kept names,
/// so a lookup matches the kept name exactly and a name has one count of
/// tries, whatever the database's locale.
pub fn sign_in_name(raw: &str) -> AppResult<String> {
    let name = raw.trim().to_ascii_lowercase();
    if name.is_empty() {
        return Err(AppError::bad_request("a username is required"));
    }
    if name.chars().count() > SIGN_IN_NAME_MAX_CHARS {
        return Err(AppError::bad_request(format!(
            "a username has at most {SIGN_IN_NAME_MAX_CHARS} characters"
        )));
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn made_up_settings_stay_fixed() {
        // Fixed for a name, they differ by name and by the server's secret.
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
    fn hashes_differ_by_label() {
        let hash = keyed_hash(b"secret", "one", b"anna");
        assert_eq!(hash, keyed_hash(b"secret", "one", b"anna"));
        assert_ne!(hash, keyed_hash(b"secret", "two", b"anna"));
        assert_ne!(hash, keyed_hash(b"other", "one", b"anna"));
        // The label ends where the value begins.
        assert_ne!(
            keyed_hash(b"secret", "a", b"b"),
            keyed_hash(b"secret", "ab", b"")
        );
    }

    #[test]
    fn settings_below_apps_own_refused() {
        // Settings over the cap and a short salt are refused too.
        let made_up = KdfSettings::made_up("anna", "secret");
        assert!(made_up.check().is_ok());
        for weaker in [
            KdfSettings {
                memory_kib: DEFAULT_KDF_MEMORY_KIB - 1,
                ..made_up.clone()
            },
            KdfSettings {
                passes: DEFAULT_KDF_PASSES - 1,
                ..made_up.clone()
            },
            KdfSettings {
                lanes: 0,
                ..made_up.clone()
            },
            KdfSettings {
                memory_kib: MAX_KDF_MEMORY_KIB + 1,
                ..made_up.clone()
            },
            KdfSettings {
                salt: "00ff".into(),
                ..made_up.clone()
            },
        ] {
            assert!(weaker.check().is_err(), "{weaker:?}");
        }
    }

    #[test]
    fn login_keys_hash_by_kind() {
        // One key as a password and as a recovery key, and a short key is refused.
        let key = "ab".repeat(LOGIN_KEY_BYTES);
        let password = login_hash(&LoginKind::Password, &key).unwrap();
        assert_eq!(password.len(), 64);
        assert_ne!(password, login_hash(&LoginKind::Recovery, &key).unwrap());
        assert!(login_hash(&LoginKind::Password, "abcd").is_err());
    }

    #[test]
    fn new_usernames_take_plain_characters() {
        // Trimmed and lowercased, while spaces, @, umlauts and odd lengths are refused.
        assert_eq!(new_username(" Anna.B_2-x ").unwrap(), "anna.b_2-x");
        for refused in [
            "ab",
            "anna b",
            "anna@example.com",
            "änna",
            &"a".repeat(USERNAME_MAX_CHARS + 1),
        ] {
            assert!(new_username(refused).is_err(), "{refused:?}");
        }
    }

    #[test]
    fn only_account_key_signs_signup() {
        // A changed body or a missing signature fails too.
        use ed25519_dalek::{Signer, SigningKey};
        let signer = SigningKey::from_bytes(&[7; 32]);
        let body = br#"{"username":"anna"}"#;
        let mut message = b"vaultime signup v1\n".to_vec();
        message.extend_from_slice(hex::encode(Sha256::digest(body)).as_bytes());
        let signature = hex::encode(signer.sign(&message).to_bytes());
        let key = signing_key(&hex::encode(signer.verifying_key().to_bytes())).unwrap();
        assert!(verify_sign_up(&key, body, Some(&signature)).is_ok());
        assert!(verify_sign_up(&key, br#"{"username":"ben"}"#, Some(&signature)).is_err());
        assert!(verify_sign_up(&key, body, None).is_err());
        let other = SigningKey::from_bytes(&[8; 32]).verifying_key();
        assert!(verify_sign_up(&other, body, Some(&signature)).is_err());
    }

    #[test]
    fn change_signed_over_whole_request() {
        // The challenge, the method, the path and the body each count.
        use ed25519_dalek::{Signer, SigningKey};
        let signer = SigningKey::from_bytes(&[9; 32]);
        let key = signer.verifying_key();
        let body = br#"{"device_name":"Desk"}"#;
        let message = format!(
            "vaultime change v1\nc0ffee\nPOST /v2/devices/register\n{}",
            hex::encode(Sha256::digest(body))
        );
        let signature = hex::encode(signer.sign(message.as_bytes()).to_bytes());
        let request = ("POST", "/v2/devices/register");
        assert!(verify_change(&key, "c0ffee", request, body, &signature).is_ok());
        assert!(verify_change(&key, "c0ffef", request, body, &signature).is_err());
        assert!(
            verify_change(
                &key,
                "c0ffee",
                ("DELETE", "/v2/devices/register"),
                body,
                &signature
            )
            .is_err()
        );
        assert!(verify_change(&key, "c0ffee", request, b"{}", &signature).is_err());
    }

    #[test]
    fn hashes_compare_whole() {
        assert!(same_hash("abcd", "abcd"));
        assert!(!same_hash("abcd", "abce"));
        assert!(!same_hash("abcd", "abc"));
    }

    #[test]
    fn sign_in_names_trimmed_lowercase() {
        // Only ASCII, as 0.7 kept names, and blank and over long names are refused.
        assert_eq!(sign_in_name("  Anna ").unwrap(), "anna");
        assert_eq!(
            sign_in_name("Player@Example.com").unwrap(),
            "player@example.com"
        );
        assert_eq!(sign_in_name("JÖRG@x.de").unwrap(), "jÖrg@x.de");
        let refusal = |name: &str| match sign_in_name(name) {
            Err(AppError::BadRequest(message)) => message,
            other => panic!("{other:?}"),
        };
        assert_eq!(refusal("   "), "a username is required");
        assert_eq!(
            refusal(&"a".repeat(SIGN_IN_NAME_MAX_CHARS + 1)),
            format!("a username has at most {SIGN_IN_NAME_MAX_CHARS} characters")
        );
    }
}
