// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Adding a phone to the account by a QR code a signed-in PC shows. The code
//! holds a one-time secret and the PC's one-time key, so the phone's request
//! and the account key the PC seals for it stay unreadable to the server
//! that relays them, and both screens show the same digits, which the player
//! compares before the PC lets the phone in.

use std::collections::HashMap;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey, StaticSecret};

use crate::constants::LINK_CODE_DIGITS;
use crate::error::{Result, VaultimeError};
use crate::hex;

/// The start of a link's QR code, with the version of the exchange.
const SCHEME: &str = "vaultime-link";
const VERSION: &str = "1";
const KEY_BYTES: usize = 32;
const NONCE_BYTES: usize = 24;

/// What a link's QR code holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkCode {
    /// The server's checked base address, always https.
    pub server: String,
    pub account_id: String,
    pub username: String,
    /// The id of the account key, which the phone checks the key it gets by.
    pub key_id: String,
    /// The PC's one-time X25519 key.
    pub pc_key: [u8; KEY_BYTES],
    /// The one-time secret only the camera carries.
    pub secret: [u8; KEY_BYTES],
    /// The fingerprint of the server's own certificate the PC trusts, in
    /// the form `certificate::fingerprint` writes.
    pub pin: Option<String>,
}

impl LinkCode {
    /// The text of the QR code.
    pub fn text(&self) -> String {
        let mut url = Url::parse(&format!("{SCHEME}:{VERSION}")).expect("a fixed address");
        {
            let mut pairs = url.query_pairs_mut();
            pairs
                .append_pair("s", &self.server)
                .append_pair("a", &self.account_id)
                .append_pair("u", &self.username)
                .append_pair("k", &self.key_id)
                .append_pair("p", &URL_SAFE_NO_PAD.encode(self.pc_key))
                .append_pair("x", &URL_SAFE_NO_PAD.encode(self.secret));
            if let Some(pin) = self.pin.as_deref().and_then(pin_bytes) {
                pairs.append_pair("c", &URL_SAFE_NO_PAD.encode(pin));
            }
        }
        url.into()
    }

    /// The code a camera read, or none for any other text.
    pub fn parse(text: &str) -> Option<Self> {
        let url = Url::parse(text.trim()).ok()?;
        if url.scheme() != SCHEME || url.path() != VERSION {
            return None;
        }
        let pairs: HashMap<String, String> = url.query_pairs().into_owned().collect();
        let field = |name: &str| pairs.get(name).filter(|value| !value.is_empty()).cloned();
        let server = field("s").filter(|server| server.starts_with("https://"))?;
        Some(Self {
            server,
            account_id: field("a")?,
            username: field("u")?,
            key_id: field("k")?,
            pc_key: key_of(&field("p")?)?,
            secret: key_of(&field("x")?)?,
            pin: match field("c") {
                Some(pin) => Some(pin_text(&key_of(&pin)?)),
                None => None,
            },
        })
    }
}

fn key_of(text: &str) -> Option<[u8; KEY_BYTES]> {
    URL_SAFE_NO_PAD.decode(text).ok()?.try_into().ok()
}

/// The bytes of a stored fingerprint, pairs of hex digits between colons.
fn pin_bytes(pin: &str) -> Option<[u8; KEY_BYTES]> {
    hex::decode(&pin.replace(':', ""))?.try_into().ok()
}

fn pin_text(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// What the phone tells the PC, sealed with the code's secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneRequest {
    /// The phone's one-time X25519 key, base64url.
    pub ephemeral: String,
    /// The phone's ledger device id, which its device row takes.
    pub device_id: String,
    pub ledger_keys: Vec<String>,
    /// Hash of the secret the phone claims its session with, hex.
    pub claim_hash: String,
    pub name: String,
    pub platform: String,
    pub app_version: String,
}

/// What the PC hands the phone, sealed to the two of them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    /// The account key in its stored form.
    pub account_key: String,
    /// The PC's ledger device id and keys, which the phone trusts.
    pub device_id: String,
    pub ledger_keys: Vec<String>,
}

/// The token the phone shows the server, made from the code's secret.
pub fn token(secret: &[u8; KEY_BYTES]) -> [u8; KEY_BYTES] {
    derive(None, secret, b"vaultime link token v1")
}

/// The id the server knows a link by: the hash of its token.
pub fn link_id(token: &[u8; KEY_BYTES]) -> String {
    hex::encode(&Sha256::digest(token))
}

/// Seals the phone's request so only who saw the code `text` opens it.
pub fn seal_request(text: &str, secret: &[u8; KEY_BYTES], request: &[u8]) -> Result<String> {
    seal(&request_key(secret), request, &request_aad(text))
}

pub fn open_request(text: &str, secret: &[u8; KEY_BYTES], sealed: &str) -> Option<Vec<u8>> {
    open(&request_key(secret), sealed, &request_aad(text))
}

fn request_key(secret: &[u8; KEY_BYTES]) -> [u8; KEY_BYTES] {
    derive(None, secret, b"vaultime link request v1")
}

fn request_aad(text: &str) -> Vec<u8> {
    format!("vaultime link request v1\n{text}").into_bytes()
}

/// The hash of all both sides agree on: the code, the phone's one-time key
/// and its request as sent.
pub fn transcript(text: &str, phone_key: &[u8; KEY_BYTES], request: &[u8]) -> [u8; KEY_BYTES] {
    let mut hash = Sha256::new();
    hash.update(format!(
        "vaultime link v1\n{text}\n{}\n",
        URL_SAFE_NO_PAD.encode(phone_key)
    ));
    hash.update(request);
    hash.finalize().into()
}

/// What the two one-time keys agree on: the key that seals the grant and
/// the digits both screens show.
pub struct Agreement {
    seal_key: [u8; KEY_BYTES],
    pub digits: String,
    transcript: [u8; KEY_BYTES],
}

impl Agreement {
    pub fn new(
        own: &StaticSecret,
        other: &[u8; KEY_BYTES],
        secret: &[u8; KEY_BYTES],
        transcript: [u8; KEY_BYTES],
    ) -> Result<Self> {
        let shared = own.diffie_hellman(&PublicKey::from(*other));
        // A key of low order would leave the secret alone to protect the grant.
        if !shared.was_contributory() {
            return Err(VaultimeError::Cloud(
                "the other device sent a key that cannot be used".into(),
            ));
        }
        let ikm = [shared.as_bytes().as_slice(), secret].concat();
        let code: [u8; 4] = derive(Some(&transcript), &ikm, b"vaultime link code v1");
        let digits = u32::from_be_bytes(code) % 10_u32.pow(LINK_CODE_DIGITS);
        Ok(Self {
            seal_key: derive(Some(&transcript), &ikm, b"vaultime link seal v1"),
            digits: format!("{digits:0width$}", width = LINK_CODE_DIGITS as usize),
            transcript,
        })
    }

    pub fn seal_grant(&self, grant: &Grant) -> Result<String> {
        let plain = serde_json::to_vec(grant)
            .map_err(|error| VaultimeError::Cloud(format!("failed to write the grant: {error}")))?;
        seal(&self.seal_key, &plain, &self.grant_aad())
    }

    pub fn open_grant(&self, sealed: &str) -> Option<Grant> {
        serde_json::from_slice(&open(&self.seal_key, sealed, &self.grant_aad())?).ok()
    }

    fn grant_aad(&self) -> Vec<u8> {
        format!("vaultime link grant v1\n{}", hex::encode(&self.transcript)).into_bytes()
    }
}

/// A new one-time key and its public half.
pub fn one_time_key() -> Result<(StaticSecret, [u8; KEY_BYTES])> {
    let secret = StaticSecret::from(random()?);
    let public = PublicKey::from(&secret).to_bytes();
    Ok((secret, public))
}

pub fn random() -> Result<[u8; KEY_BYTES]> {
    let mut bytes = [0; KEY_BYTES];
    getrandom::fill(&mut bytes)
        .map_err(|error| VaultimeError::Cloud(format!("no random bytes: {error}")))?;
    Ok(bytes)
}

pub fn encode_key(key: &[u8; KEY_BYTES]) -> String {
    URL_SAFE_NO_PAD.encode(key)
}

pub fn decode_key(text: &str) -> Option<[u8; KEY_BYTES]> {
    key_of(text)
}

fn derive<const N: usize>(salt: Option<&[u8]>, ikm: &[u8], info: &[u8]) -> [u8; N] {
    let mut out = [0; N];
    Hkdf::<Sha256>::new(salt, ikm)
        .expand(info, &mut out)
        .expect("a short output");
    out
}

fn seal(key: &[u8; KEY_BYTES], plain: &[u8], aad: &[u8]) -> Result<String> {
    let nonce: [u8; NONCE_BYTES] = {
        let mut bytes = [0; NONCE_BYTES];
        getrandom::fill(&mut bytes)
            .map_err(|error| VaultimeError::Cloud(format!("no random bytes: {error}")))?;
        bytes
    };
    let sealed = XChaCha20Poly1305::new(key.into())
        .encrypt(&XNonce::from(nonce), Payload { msg: plain, aad })
        .map_err(|_| VaultimeError::Cloud("failed to seal for the link".into()))?;
    Ok(hex::encode(&[nonce.as_slice(), &sealed].concat()))
}

fn open(key: &[u8; KEY_BYTES], sealed: &str, aad: &[u8]) -> Option<Vec<u8>> {
    let bytes = hex::decode(sealed)?;
    let (nonce, sealed) = bytes.split_at_checked(NONCE_BYTES)?;
    XChaCha20Poly1305::new(key.into())
        .decrypt(
            &XNonce::from(<[u8; NONCE_BYTES]>::try_from(nonce).ok()?),
            Payload { msg: sealed, aad },
        )
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(pin: Option<&str>) -> LinkCode {
        LinkCode {
            server: "https://vaultime.example.com:8443".into(),
            account_id: "6f1c2a4e-1d1b-4b3a-9c1e-2f3a4b5c6d7e".into(),
            username: "anna.b-c_d".into(),
            key_id: "00112233445566778899aabbccddeeff".into(),
            pc_key: [7; KEY_BYTES],
            secret: [9; KEY_BYTES],
            pin: pin.map(str::to_owned),
        }
    }

    #[test]
    fn a_code_reads_back_as_it_was_made() {
        let pin = pin_text(&[0xAB; KEY_BYTES]);
        for made in [code(None), code(Some(&pin))] {
            let text = made.text();
            assert!(
                text.starts_with("vaultime-link:1?s=https%3A%2F%2F"),
                "{text}"
            );
            assert_eq!(LinkCode::parse(&format!(" {text}\n")), Some(made));
        }
    }

    #[test]
    fn any_other_text_is_no_code() {
        let text = code(None).text();
        for other in [
            String::new(),
            "https://vaultime.example.com".into(),
            text.replacen("vaultime-link:1", "vaultime-link:2", 1),
            text.replacen("https%3A", "http%3A", 1),
            text.replacen("&x=", "&y=", 1),
            text.replacen("&p=", "&p=AA", 1),
        ] {
            assert_eq!(LinkCode::parse(&other), None, "{other}");
        }
    }

    #[test]
    fn the_server_knows_a_link_by_a_hash_that_reveals_no_secret() {
        let secret = [9; KEY_BYTES];
        let token = token(&secret);
        assert_ne!(token, secret);
        assert_eq!(link_id(&token), hex::encode(&Sha256::digest(token)));
        assert_ne!(link_id(&token), hex::encode(&Sha256::digest(secret)));
    }

    #[test]
    fn only_who_saw_the_code_opens_the_request() {
        let text = code(None).text();
        let secret = [9; KEY_BYTES];
        let sealed = seal_request(&text, &secret, b"request").unwrap();
        assert_eq!(
            open_request(&text, &secret, &sealed).as_deref(),
            Some(&b"request"[..])
        );
        assert_eq!(open_request(&text, &[8; KEY_BYTES], &sealed), None);
        assert_eq!(open_request(&format!("{text}&z=1"), &secret, &sealed), None);
        assert_eq!(open_request(&text, &secret, "00ff"), None);
    }

    #[test]
    fn both_devices_agree_and_a_changed_request_agrees_on_nothing() {
        let text = code(None).text();
        let secret = [9; KEY_BYTES];
        let (pc, pc_key) = one_time_key().unwrap();
        let (phone, phone_key) = one_time_key().unwrap();
        let heard = transcript(&text, &phone_key, b"request");
        let on_pc = Agreement::new(&pc, &phone_key, &secret, heard).unwrap();
        let on_phone = Agreement::new(&phone, &pc_key, &secret, heard).unwrap();
        assert_eq!(on_pc.digits, on_phone.digits);
        assert_eq!(on_pc.digits.len(), LINK_CODE_DIGITS as usize);

        let grant = Grant {
            account_key: "key".into(),
            device_id: "pc-1".into(),
            ledger_keys: vec!["aa".repeat(32)],
        };
        let sealed = on_pc.seal_grant(&grant).unwrap();
        assert_eq!(on_phone.open_grant(&sealed), Some(grant));
        let changed = transcript(&text, &phone_key, b"requests");
        let elsewhere = Agreement::new(&phone, &pc_key, &secret, changed).unwrap();
        assert_eq!(elsewhere.open_grant(&sealed), None);
        let other_secret = Agreement::new(&phone, &pc_key, &[8; KEY_BYTES], heard).unwrap();
        assert_eq!(other_secret.open_grant(&sealed), None);
    }

    #[test]
    fn a_key_of_low_order_is_refused() {
        let (pc, _) = one_time_key().unwrap();
        let heard = transcript("code", &[0; KEY_BYTES], b"request");
        assert!(Agreement::new(&pc, &[0; KEY_BYTES], &[9; KEY_BYTES], heard).is_err());
    }
}
