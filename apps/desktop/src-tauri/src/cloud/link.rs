// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Adding a phone to the account by a QR code a signed-in PC shows. The code
//! holds a one-time secret and the PC's one-time key, so the phone's request
//! and the account key the PC seals for it stay unreadable to the server
//! that relays them, and both screens show the same digits, which the player
//! compares before the PC lets the phone in.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use chrono::{DateTime, Utc};
use hkdf::Hkdf;
use qrcode::{Color, EcLevel, QrCode};
use reqwest::{Method, StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::{Zeroize, Zeroizing};

use super::account::{SessionReply, plain_label_for, stored_of};
use super::anchor::{self, Anchor};
use super::client::{Once, Refusal, RequestId, Server, read as read_json};
use super::keys::AccountKey;
use super::record;
use super::session::{self, Online};
use super::tags::Tags;
use crate::assets::is_plain_name;
use crate::backup::crypto::seal_pc_name;
use crate::constants::{
    LINK_CODE_DIGITS, LINK_GRANT_GROWN_SINCE, LINK_GRANT_MAX_HEX_CHARS,
    LINK_GRANT_OLD_MAX_HEX_CHARS, MAX_SCAN_FRAME_PIXELS,
};
use crate::db::repo::devices::clean_name;
use crate::error::{Result, VaultimeError};
use crate::hex;
use crate::integrity::ledger::{self, Proof, Side, Standing, standing};

/// The start of a link's QR code, with the version of the exchange.
const SCHEME: &str = "vaultime-link";
const VERSION: &str = "1";
const KEY_BYTES: usize = 32;
const NONCE_BYTES: usize = 24;
/// Bytes of a SHA-256 digest.
const DIGEST_BYTES: usize = 32;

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
    /// SHA-256 of the certificate the PC saw for the server, the only one
    /// the phone takes while it joins.
    pub certificate: [u8; DIGEST_BYTES],
}

impl Drop for LinkCode {
    fn drop(&mut self) {
        self.secret.zeroize();
    }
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
                .append_pair("x", &URL_SAFE_NO_PAD.encode(self.secret))
                .append_pair("c", &URL_SAFE_NO_PAD.encode(self.certificate));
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
        let server = field("s").filter(|server| over_https(server))?;
        Some(Self {
            server,
            account_id: field("a")?,
            username: field("u")?,
            key_id: field("k")?,
            pc_key: key_of(&field("p")?)?,
            secret: key_of(&field("x")?)?,
            certificate: key_of(&field("c")?)?,
        })
    }

    /// The certificate as the checks name it.
    fn pin(&self) -> String {
        pin_text(&self.certificate)
    }
}

/// Whether `address` is reached over https, its scheme in any case, as a
/// checked address keeps it as typed.
fn over_https(address: &str) -> bool {
    Url::parse(address).is_ok_and(|url| url.scheme() == "https")
}

fn key_of<const N: usize>(text: &str) -> Option<[u8; N]> {
    URL_SAFE_NO_PAD.decode(text).ok()?.try_into().ok()
}

/// The bytes of a fingerprint, pairs of hex digits between colons.
fn pin_bytes(pin: &str) -> Option<[u8; DIGEST_BYTES]> {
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
    /// Signatures over the code and `ephemeral` by the ledger keys the
    /// phone holds, which prove it is the device it names.
    #[serde(default)]
    pub proofs: Vec<Proof>,
}

/// What the PC hands the phone, sealed to the two of them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    /// The account key in its stored form.
    pub account_key: crate::secure_storage::SecretText,
    /// The PC's ledger device id and keys, which the phone trusts.
    pub device_id: String,
    pub ledger_keys: Vec<String>,
    /// Signatures over the link's transcript by the ledger keys the PC
    /// holds, which prove it is the device it names.
    #[serde(default)]
    pub proofs: Vec<Proof>,
    /// The authority the server's chain ends in, among those this PC's
    /// system trusts, for a phone whose own checks refuse the chain. None
    /// where the PC found none, as for a server's own certificate, where it
    /// would pass the longest grant the phone reads, and in the grant of a
    /// PC before 0.9.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Anchor>,
}

/// What both sides of a link know before the phone's request, which the
/// phone's claim signs: the code and the phone's one-time key.
fn opening(text: &str, phone_key: &[u8; KEY_BYTES]) -> [u8; KEY_BYTES] {
    Sha256::digest(format!(
        "vaultime link claim v1\n{text}\n{}",
        URL_SAFE_NO_PAD.encode(phone_key)
    ))
    .into()
}

/// The token the phone shows the server, made from the code's secret.
pub fn token(secret: &[u8; KEY_BYTES]) -> Zeroizing<[u8; KEY_BYTES]> {
    Zeroizing::new(derive(None, secret, b"vaultime link token v1"))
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
    unseal(&request_key(secret), sealed, &request_aad(text))
}

fn request_key(secret: &[u8; KEY_BYTES]) -> Zeroizing<[u8; KEY_BYTES]> {
    Zeroizing::new(derive(None, secret, b"vaultime link request v1"))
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
    /// What both sides heard, which the PC's claim signs.
    fn heard(&self) -> &[u8] {
        &self.transcript
    }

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
        let ikm = Zeroizing::new([shared.as_bytes().as_slice(), secret].concat());
        let code: [u8; 4] = derive(Some(&transcript), &ikm, b"vaultime link code v1");
        let digits = u32::from_be_bytes(code) % 10_u32.pow(LINK_CODE_DIGITS);
        Ok(Self {
            seal_key: derive(Some(&transcript), &ikm, b"vaultime link seal v1"),
            digits: format!("{digits:0width$}", width = LINK_CODE_DIGITS as usize),
            transcript,
        })
    }

    pub fn seal_grant(&self, grant: &Grant) -> Result<String> {
        let plain = Zeroizing::new(serde_json::to_vec(grant).map_err(|error| {
            VaultimeError::Cloud(format!("failed to write the grant: {error}"))
        })?);
        seal(&self.seal_key, &plain, &self.grant_aad())
    }

    pub fn open_grant(&self, sealed: &str) -> Option<Grant> {
        let plain = Zeroizing::new(unseal(&self.seal_key, sealed, &self.grant_aad())?);
        serde_json::from_slice(&plain).ok()
    }

    fn grant_aad(&self) -> Vec<u8> {
        format!("vaultime link grant v1\n{}", hex::encode(&self.transcript)).into_bytes()
    }
}

impl Drop for Agreement {
    fn drop(&mut self) {
        self.seal_key.zeroize();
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

fn unseal(key: &[u8; KEY_BYTES], sealed: &str, aad: &[u8]) -> Option<Vec<u8>> {
    let bytes = hex::decode(sealed)?;
    let (nonce, sealed) = bytes.split_at_checked(NONCE_BYTES)?;
    XChaCha20Poly1305::new(key.into())
        .decrypt(
            &XNonce::from(<[u8; NONCE_BYTES]>::try_from(nonce).ok()?),
            Payload { msg: sealed, aad },
        )
        .ok()
}

/// This device in its own ledger: the id its backups name, the key it
/// signs with and every key it counts as its own.
pub struct OwnLedger {
    pub device_id: String,
    pub current: String,
    pub keys: HashSet<String>,
}

impl OwnLedger {
    /// The keys a link carries: the one it signs with, then the others in a
    /// fixed order, as many as a server keeps for a device, so a request and
    /// a grant fit the server's caps.
    fn sent_keys(&self) -> Vec<String> {
        ledger::named_keys(&self.current, self.keys.iter().cloned())
    }

    /// This device's proofs over `exchange` by the keys of `keys` it holds.
    fn proofs(&self, side: Side, keys: &[String], exchange: &[u8]) -> Result<Vec<Proof>> {
        let mut proofs = ledger::prove(side, &self.device_id, keys, exchange)?;
        proofs.retain(|proof| keys.contains(&proof.key));
        Ok(proofs)
    }
}

/// The keys this device trusts for another device, `None` for one it has
/// seen without trusting any.
pub type Known<'a> = &'a dyn Fn(&str) -> Result<Option<HashSet<String>>>;
/// Records that this device trusts `keys` as keys of the device `device_id`.
pub type Trust<'a> = &'a mut dyn FnMut(&str, &HashSet<String>) -> Result<()>;
/// Notes the keys of the PC that let this phone in, as `Some`, before the
/// claim keeps its sign-in, and lets go of them with `None` once `Trust`
/// recorded them or the sign-in was not kept, so a start that finds them
/// still noted records them then, see `trust_left_over`.
pub type Note<'a> = &'a mut dyn FnMut(Option<(&str, &HashSet<String>)>) -> Result<()>;

/// The link a PC opened and the text its QR code shows.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct OpenedLink {
    pub text: String,
    /// The modules of its QR code, a row each, `1` for a dark one.
    pub rows: Vec<String>,
    #[cfg_attr(test, ts(type = "string"))]
    pub expires_at: DateTime<Utc>,
}

/// How the link a PC opened is going.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub enum LinkStatus {
    /// No phone joined yet.
    Waiting,
    /// A phone asks to join, and shows these digits. `unproven` when this
    /// PC trusts keys for the id it names and none of them signed, so it
    /// only says it is that device.
    Asking {
        name: String,
        digits: String,
        unproven: bool,
    },
    /// The PC let it in, and it collects its sign-in.
    LettingIn {
        name: String,
    },
    Joined {
        name: String,
    },
    Ended {
        reason: LinkEnd,
    },
}

/// Why a link ended before a phone joined.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub enum LinkEnd {
    /// It ran out of time, or the PC closed it.
    Expired,
    /// A second phone used the code.
    SecondPhone,
    /// The phone's request could not be read.
    Unreadable,
    /// The phone named this PC, or no id a device can have.
    KnownDevice,
}

/// The link this PC opened, until it ends.
struct Opened {
    code: LinkCode,
    text: String,
    own: StaticSecret,
    id: String,
    joined: Option<(PhoneRequest, Agreement, Standing)>,
    /// The authority the chain of the certificate the code names ends in,
    /// which the grant hands the phone.
    anchor: Option<Anchor>,
}

static OPENED: Mutex<Option<Opened>> = Mutex::new(None);

fn opened() -> MutexGuard<'static, Option<Opened>> {
    OPENED.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Deserialize)]
struct OpenedReply {
    expires_at: DateTime<Utc>,
}

#[derive(Deserialize)]
struct LinkReply {
    state: String,
    request: Option<String>,
}

/// Opens a link for a phone to join the account `online` is signed in to,
/// ending any other this PC opened.
pub fn open(online: &Online) -> Result<OpenedLink> {
    let address = online.server.address();
    if !over_https(address) {
        return Err(VaultimeError::Invalid(
            "A phone joins only a server reached over https.".into(),
        ));
    }
    let secret = Zeroizing::new(random()?);
    let (own, pc_key) = one_time_key()?;
    let id = link_id(&token(&secret));
    // On connections of its own, so the code names the certificate the
    // server shows now.
    let fresh = online.server.unshared()?;
    let reply: OpenedReply = online
        .send_over(&fresh, |server, token| {
            server
                .request(Method::POST, "/v2/links", Some(token))
                .json(&json!({ "id": id }))
        })?
        .map_err(Refusal::into_error)?;
    let seen = fresh.seen();
    let certificate = seen
        .as_ref()
        .and_then(|seen| pin_bytes(&seen.fingerprint))
        .ok_or_else(|| {
            VaultimeError::Cloud("could not tell which certificate the server showed".into())
        })?;
    // Only a chain the system's checks let through ends in one of its roots.
    let anchor = seen
        .filter(|seen| !seen.own)
        .and_then(|seen| anchor::find(address, &seen.chain));
    let code = LinkCode {
        server: address.to_owned(),
        account_id: online.account_id.clone(),
        username: online.tokens().username,
        key_id: online.key.key_id(),
        pc_key,
        secret: *secret,
        certificate,
    };
    let text = code.text();
    let rows = qr_rows(&text)?;
    *opened() = Some(Opened {
        code,
        text: text.clone(),
        own,
        id,
        joined: None,
        anchor,
    });
    Ok(OpenedLink {
        text,
        rows,
        expires_at: reply.expires_at,
    })
}

/// The modules of the QR code that shows `text`, a row each.
pub(crate) fn qr_rows(text: &str) -> Result<Vec<String>> {
    let code = QrCode::with_error_correction_level(text.as_bytes(), EcLevel::M)
        .map_err(|error| VaultimeError::Cloud(format!("failed to draw the code: {error}")))?;
    let dark = |color: &Color| if *color == Color::Dark { '1' } else { '0' };
    Ok(code
        .to_colors()
        .chunks(code.width())
        .map(|row| row.iter().map(dark).collect())
        .collect())
}

/// How the link this PC opened is going. Once a phone joined, `known` says
/// which keys this PC trusts for the device it names, and once it got its
/// sign-in, `trust` records its keys. Nothing holds the link while the
/// server answers or the keys are recorded, so Approve and Close never
/// wait for a poll.
pub fn status(
    online: &Online,
    own: &OwnLedger,
    known: Known<'_>,
    trust: Trust<'_>,
) -> Result<LinkStatus> {
    let Some(id) = opened().as_ref().map(|link| link.id.clone()) else {
        return Ok(ended(LinkEnd::Expired));
    };
    let path = format!("/v2/links/{id}");
    let reply = match online
        .send::<LinkReply>(|server, token| server.request(Method::GET, &path, Some(token)))?
    {
        Ok(reply) => Some(reply),
        Err(refusal) if refusal.status == StatusCode::NOT_FOUND => None,
        Err(refusal) => return Err(refusal.into_error()),
    };
    let mut guard = opened();
    let Some(link) = guard.as_mut() else {
        return Ok(ended(LinkEnd::Expired));
    };
    // One opened anew meanwhile waits for a poll of its own.
    if link.id != id {
        return Ok(LinkStatus::Waiting);
    }
    let Some(reply) = reply else {
        *guard = None;
        return Ok(ended(LinkEnd::Expired));
    };
    let name = link
        .joined
        .as_ref()
        .map_or_default(|(request, ..)| request.name.clone());
    match reply.state.as_str() {
        "waiting" => Ok(LinkStatus::Waiting),
        "joined" => {
            if link.joined.is_none() {
                match read_request(link, reply.request.as_deref(), own, known)? {
                    Ok(joined) => link.joined = Some(joined),
                    Err(reason) => {
                        *guard = None;
                        drop(guard);
                        end_on_server(online, &id);
                        return Ok(ended(reason));
                    }
                }
            }
            let (request, agreement, stands) = link.joined.as_ref().expect("read above");
            Ok(LinkStatus::Asking {
                name: request.name.clone(),
                digits: agreement.digits.clone(),
                unproven: *stands == Standing::Unproven,
            })
        }
        "approved" => Ok(LinkStatus::LettingIn { name }),
        "claimed" => {
            // The keys of a phone that only says it is a device known here
            // count once the player confirms them.
            let to_trust = link
                .joined
                .as_ref()
                .filter(|(_, _, stands)| stands.trusts())
                .map(|(request, ..)| {
                    let keys: HashSet<String> = request.ledger_keys.iter().cloned().collect();
                    (request.device_id.clone(), keys)
                });
            drop(guard);
            // A write that fails leaves the link for the next poll.
            if let Some((device, keys)) = to_trust {
                trust(&device, &keys)?;
            }
            let mut guard = opened();
            if guard.as_ref().is_some_and(|link| link.id == id) {
                *guard = None;
            }
            Ok(LinkStatus::Joined { name })
        }
        _ => {
            *guard = None;
            Ok(ended(LinkEnd::SecondPhone))
        }
    }
}

fn ended(reason: LinkEnd) -> LinkStatus {
    LinkStatus::Ended { reason }
}

/// How the claim of the other side of a link to be `device_id` with `keys`
/// stands, signed with `proofs` from `side` over `exchange`, as a pairing
/// weighs it. None when it names this device. Its callers refuse an id no
/// device can have before, as what came does not read then.
fn claim_of(
    own: &OwnLedger,
    device_id: &str,
    keys: &[String],
    known: Known<'_>,
    (side, exchange, proofs): (Side, &[u8], &[Proof]),
) -> Result<Option<Standing>> {
    if device_id == own.device_id {
        return Ok(None);
    }
    let known = known(device_id)?;
    Ok(Some(standing(
        known.as_ref(),
        side,
        device_id,
        keys,
        exchange,
        proofs,
    )))
}

/// The request of the phone that joined, with what both agree on, or why
/// this PC does not let it ask.
fn read_request(
    link: &Opened,
    sealed: Option<&str>,
    own: &OwnLedger,
    known: Known<'_>,
) -> Result<std::result::Result<(PhoneRequest, Agreement, Standing), LinkEnd>> {
    let Some(raw) = sealed.and_then(|sealed| open_request(&link.text, &link.code.secret, sealed))
    else {
        return Ok(Err(LinkEnd::Unreadable));
    };
    let Some((request, phone_key)) = serde_json::from_slice::<PhoneRequest>(&raw)
        .ok()
        .filter(|request| is_plain_name(&request.device_id))
        .and_then(|request| Some((decode_key(&request.ephemeral)?, request)))
        .map(|(key, request)| (request, key))
    else {
        return Ok(Err(LinkEnd::Unreadable));
    };
    let opened = opening(&link.text, &phone_key);
    let claimed = (Side::Phone, opened.as_slice(), request.proofs.as_slice());
    let Some(stands) = claim_of(
        own,
        &request.device_id,
        &request.ledger_keys,
        known,
        claimed,
    )?
    else {
        return Ok(Err(LinkEnd::KnownDevice));
    };
    let heard = transcript(&link.text, &phone_key, &raw);
    match Agreement::new(&link.own, &phone_key, &link.code.secret, heard) {
        Ok(agreement) => Ok(Ok((request, agreement, stands))),
        Err(_) => Ok(Err(LinkEnd::Unreadable)),
    }
}

/// Lets in the phone that asks, sealing the account key to it.
pub fn approve(online: &Online, own: &OwnLedger) -> Result<()> {
    let guard = opened();
    let (link, (request, agreement, _)) = guard
        .as_ref()
        .and_then(|link| Some((link, link.joined.as_ref()?)))
        .ok_or_else(|| VaultimeError::Invalid("No phone waits to be let in.".into()))?;
    let ledger_keys = own.sent_keys();
    let grant = Grant {
        account_key: online.key.stored().into(),
        proofs: own.proofs(Side::Pc, &ledger_keys, agreement.heard())?,
        device_id: own.device_id.clone(),
        ledger_keys,
        anchor: link.anchor.clone(),
    };
    let body = json!({
        "device": {
            "client_device_id": Tags::of(&online.key).tag(&request.device_id),
            "device_name": plain_label_for(&request.platform),
            "platform": request.platform,
            "app_version": request.app_version,
            "sealed_name": (!request.name.is_empty())
                .then(|| seal_pc_name(&request.name, &online.key.names_key()))
                .transpose()?,
        },
        "claim_hash": request.claim_hash,
        "grant": sealed_within(agreement, grant, grant_cap(&request.app_version))?,
    });
    let path = format!("/v2/links/{}/approve", link.id);
    online
        .change::<Value>(Method::POST, &path, Some(&body))?
        .map_err(Refusal::into_error)?;
    Ok(())
}

/// The longest grant a phone of `app_version` reads, as hex, as its
/// sealed request names it: `LINK_GRANT_MAX_HEX_CHARS` from
/// `LINK_GRANT_GROWN_SINCE` on, else, also for a version that does not
/// read, `LINK_GRANT_OLD_MAX_HEX_CHARS`.
fn grant_cap(app_version: &str) -> usize {
    let mut numbers = app_version.split('.').map(str::parse::<u64>);
    match (numbers.next(), numbers.next()) {
        (Some(Ok(major)), Some(Ok(minor))) if (major, minor) >= LINK_GRANT_GROWN_SINCE => {
            LINK_GRANT_MAX_HEX_CHARS
        }
        _ => LINK_GRANT_OLD_MAX_HEX_CHARS,
    }
}

/// `grant` sealed with `agreement`, without its authority where the grant
/// would pass `cap` with it, the longest grant the phone reads, so the
/// answer to its claim stays within what it reads, and the phone keeps the
/// certificate instead. The cap of a phone of 0.9 or later holds the
/// largest authority beside every ledger key a PC sends, so only an older
/// phone, as a development build names itself before the version is
/// raised, may lose it, beside nearly as many ledger keys as a server
/// keeps for a PC.
fn sealed_within(agreement: &Agreement, grant: Grant, cap: usize) -> Result<String> {
    let sealed = agreement.seal_grant(&grant)?;
    if sealed.len() <= cap || grant.anchor.is_none() {
        return Ok(sealed);
    }
    agreement.seal_grant(&Grant {
        anchor: None,
        ..grant
    })
}

/// Ends the link this PC opened, as when the player closes the code or
/// denies the phone.
pub fn close(online: &Online) {
    if let Some(link) = opened().take() {
        end_on_server(online, &link.id);
    }
}

fn end_on_server(online: &Online, id: &str) {
    let path = format!("/v2/links/{id}");
    let ended =
        online.send::<Value>(|server, token| server.request(Method::DELETE, &path, Some(token)));
    if let Err(error) = ended {
        log::warn!("the link could not be ended on the server: {error}");
    }
}

/// What a phone shows of a code before it joins.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct LinkPreview {
    pub server: String,
    pub username: String,
}

/// How a phone's claim of its sign-in went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub enum ClaimStatus {
    /// The PC did not let it in yet.
    Waiting,
    /// It is signed in to the account.
    Joined,
    /// The link ended.
    Ended,
}

/// A code this phone read, then joined with.
enum PhoneLink {
    Read { code: Box<LinkCode>, text: String },
    Joined(Box<Joining>),
}

struct Joining {
    code: LinkCode,
    /// The id every claim of this join carries, so a claim sent again gets
    /// the sign-in the server handed out before.
    claim_id: RequestId,
    /// What it sent, sent the same again on a retry.
    body: Value,
    claim: [u8; KEY_BYTES],
    /// Shared with a claim that asks, which opens the grant of an answer
    /// that comes after the player let go of the code.
    agreement: Arc<Agreement>,
}

impl Drop for Joining {
    fn drop(&mut self) {
        self.claim.zeroize();
        if let Some(Value::String(token)) = self.body.get_mut("token") {
            token.zeroize();
        }
    }
}

static JOINING: Mutex<Option<PhoneLink>> = Mutex::new(None);

fn joining() -> MutexGuard<'static, Option<PhoneLink>> {
    JOINING.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Deserialize)]
struct Claimed {
    session: SessionReply,
    grant: String,
}

/// Reads the code a phone's camera saw, to show which account it joins.
pub fn read(text: &str) -> Result<LinkPreview> {
    refuse_while_signed_in()?;
    let code = LinkCode::parse(text)
        .ok_or_else(|| VaultimeError::Invalid("That is no code of Vaultime.".into()))?;
    let preview = LinkPreview {
        server: code.server.clone(),
        username: code.username.clone(),
    };
    *joining() = Some(PhoneLink::Read {
        code: Box::new(code),
        text: text.trim().to_owned(),
    });
    Ok(preview)
}

/// Reads a code of Vaultime in a grey camera frame, `width` bytes a row,
/// `None` while it shows none.
pub fn read_frame(width: usize, luma: &[u8]) -> Result<Option<LinkPreview>> {
    let texts = texts_in_frame(width, luma)?;
    match texts.iter().find(|text| LinkCode::parse(text).is_some()) {
        Some(text) => read(text).map(Some),
        None if texts.is_empty() => Ok(None),
        None => Err(VaultimeError::Invalid(
            "That is no code of Vaultime.".into(),
        )),
    }
}

/// The texts of the QR codes in a camera frame of grey bytes, a row after
/// another, `width` a row.
pub(crate) fn texts_in_frame(width: usize, luma: &[u8]) -> Result<Vec<String>> {
    if width == 0 || !luma.len().is_multiple_of(width) || luma.len() > MAX_SCAN_FRAME_PIXELS {
        return Err(VaultimeError::Invalid(
            "The camera sent a picture of no size Vaultime reads.".into(),
        ));
    }
    let height = luma.len() / width;
    let mut image =
        rqrr::PreparedImage::prepare_from_greyscale(width, height, |x, y| luma[y * width + x]);
    Ok(image
        .detect_grids()
        .into_iter()
        .filter_map(|grid| grid.decode().ok().map(|(_, text)| text))
        .collect())
}

/// Whether `text` is a code that adds a phone to an account.
pub(crate) fn is_link_code(text: &str) -> bool {
    LinkCode::parse(text).is_some()
}

/// Joins with the code read last, as the device `me` named `name`, and
/// returns the digits to show. A retry sends what it sent before.
pub fn join(me: &OwnLedger, name: &str) -> Result<String> {
    refuse_while_signed_in()?;
    // The code stays where the player's Cancel and a new code find it while
    // the server is asked.
    let (digits, address, pin, sent) = {
        let mut guard = joining();
        let joining = match guard.take() {
            Some(PhoneLink::Read { code, text }) => {
                match start_join((*code).clone(), &text, me, name) {
                    Ok(joining) => Box::new(joining),
                    Err(error) => {
                        // The player tries again once what failed is back,
                        // as a ledger key that waits for its store.
                        *guard = Some(PhoneLink::Read { code, text });
                        return Err(error);
                    }
                }
            }
            Some(PhoneLink::Joined(joining)) => joining,
            None => return Err(no_code()),
        };
        let taken = (
            joining.agreement.digits.clone(),
            joining.code.server.clone(),
            joining.code.pin(),
            Sent(joining.body.clone()),
        );
        *guard = Some(PhoneLink::Joined(joining));
        taken
    };
    let server = Server::with_pin(&address, Some(pin))?;
    // Its claim needs a server that replays, so the join asks it first.
    server.require_replay()?;
    let answer = server.send::<Value>(
        server
            .request(Method::POST, "/v2/links/join", None)
            .json(&sent.0),
    )?;
    // A code the player let go of meanwhile is no longer this join's, nor
    // a join of the same code scanned again, told by its sealed request.
    let mut guard = joining();
    let still = matches!(
        guard.as_ref(),
        Some(PhoneLink::Joined(joining)) if joining.body["request"] == sent.0["request"]
    );
    if !still {
        return Err(no_code());
    }
    match answer {
        Ok(_) => Ok(digits),
        Err(refusal) => {
            // A server that failed or asks to wait may have taken it, and
            // takes only the same sealed request again as this phone.
            if refusal.is_final() {
                *guard = None;
            }
            Err(refused_link(refusal))
        }
    }
}

fn start_join(code: LinkCode, text: &str, me: &OwnLedger, name: &str) -> Result<Joining> {
    let (own, phone_key) = one_time_key()?;
    let claim = random()?;
    let ledger_keys = me.sent_keys();
    let request = PhoneRequest {
        ephemeral: encode_key(&phone_key),
        proofs: me.proofs(Side::Phone, &ledger_keys, &opening(text, &phone_key))?,
        device_id: me.device_id.clone(),
        ledger_keys,
        claim_hash: hex::encode(&Sha256::digest(claim)),
        name: clean_name(name),
        platform: std::env::consts::OS.to_owned(),
        app_version: env!("CARGO_PKG_VERSION").to_owned(),
    };
    let raw = serde_json::to_vec(&request)
        .map_err(|error| VaultimeError::Cloud(format!("failed to write the request: {error}")))?;
    let agreement = Agreement::new(
        &own,
        &code.pc_key,
        &code.secret,
        transcript(text, &phone_key, &raw),
    )?;
    let body = json!({
        "token": hex::encode(&*token(&code.secret)),
        "request": seal_request(text, &code.secret, &raw)?,
    });
    Ok(Joining {
        code,
        claim_id: RequestId::new()?,
        body,
        claim,
        agreement: Arc::new(agreement),
    })
}

/// Asks for the sign-in the PC let this phone in with, under the join's
/// claim id, so one sent again gets the same. Once it comes, it checks that
/// it is the account of the code and this device, and with `known` that the
/// PC takes no place here, as the PC checks the phone. It then keeps it in
/// one write of the sign-in record, with the certificate the code named
/// where this device's own checks refuse it, and records with `trust` the
/// keys of the PC that let it in, noted with `note` before, or ends a
/// sign-in it refuses on the server and forgets the code.
pub fn claim(
    me: &OwnLedger,
    known: Known<'_>,
    note: Note<'_>,
    trust: Trust<'_>,
) -> Result<ClaimStatus> {
    // A claim before may have kept its sign-in while the player scanned a
    // new code, which then takes none over it.
    refuse_while_signed_in()?;
    // The code stays where the player's Cancel and a new code find it while
    // the server is asked.
    let (server, sent, request, id, agreement) = {
        let guard = joining();
        let Some(PhoneLink::Joined(joining)) = guard.as_ref() else {
            return Err(no_code());
        };
        let server = Server::with_pin(&joining.code.server, Some(joining.code.pin()))?;
        let body = json!({ "token": joining.body["token"], "claim": hex::encode(&joining.claim) });
        let id = joining.claim_id.clone();
        let agreement = Arc::clone(&joining.agreement);
        (
            server,
            Sent(body),
            joining.body["request"].clone(),
            id,
            agreement,
        )
    };
    server.require_replay()?;
    let answer = match server.deliver(&id, || {
        Ok(server
            .request(Method::POST, "/v2/links/claim", None)
            .json(&sent.0))
    })? {
        Once::Answered(answer) => answer,
        // The next poll sends it again under its id.
        Once::Lost(error) => return Err(error),
    };
    // As in `join`, told by the sealed request, which holds no secret.
    let mut guard = joining();
    let still = matches!(
        guard.as_ref(),
        Some(PhoneLink::Joined(joining)) if joining.body["request"] == request
    );
    if !still {
        drop(guard);
        end_unwanted(&server, &agreement, answer);
        return Ok(ClaimStatus::Ended);
    }
    let response = match answer {
        Err(refusal) if refusal.status == StatusCode::NOT_FOUND => {
            *guard = None;
            return Ok(ClaimStatus::Ended);
        }
        Err(refusal) => return Err(refusal.into_error()),
        Ok(response) if response.status() == StatusCode::ACCEPTED => {
            return Ok(ClaimStatus::Waiting);
        }
        Ok(response) => response,
    };
    let claimed: Claimed = read_json(response)?;
    let Some(PhoneLink::Joined(joining)) = guard.as_ref() else {
        return Ok(ClaimStatus::Ended);
    };
    let taken = take_grant(joining, &claimed, me, known);
    // The code stays until the sign-in is kept, so a claim beside this one
    // that got the same answer keeps it too instead of ending it.
    drop(guard);
    let stored = stored_of(&server, claimed.session);
    let taken = taken.and_then(|taken| taken);
    // Only what vouches for a certificate this device's own checks refuse
    // as no authority they know vouches for it, as a server's own, goes
    // into the record.
    let trusted = match &taken {
        Ok((_, grant, _)) => trust_of(&server, grant.anchor.as_ref()),
        Err(_) => server.trust(),
    };
    let kept = taken.and_then(|(key, grant, stands)| {
        // The keys of a computer that only says it is one known here count
        // once the player confirms them, as for a backup that brings them.
        let keys: HashSet<String> = grant.ledger_keys.iter().cloned().collect();
        let to_trust = stands.trusts().then_some((grant.device_id, keys));
        if let Some((device, keys)) = &to_trust {
            note(Some((device, keys)))?;
        }
        session::keep(&stored, &key, trusted.clone())
            .inspect_err(|_| {
                if to_trust.is_some()
                    && let Err(error) = note(None)
                {
                    log::warn!("could not let go of the keys of a claim that failed: {error}");
                }
            })
            .map(|_| to_trust)
    });
    forget_code(&request);
    let to_trust = match kept {
        Ok(to_trust) => to_trust,
        Err(error) => {
            end_claimed(&server, &trusted, &stored);
            return Err(error);
        }
    };
    if let Some((device, keys)) = to_trust {
        match trust(&device, &keys) {
            Ok(()) => {
                if let Err(error) = note(None) {
                    log::warn!("the keys of the PC that let this phone in stay noted: {error}");
                }
            }
            Err(error) => log::warn!(
                "the keys of the PC that let this phone in go into its ledger at the next start: {error}"
            ),
        }
    }
    Ok(ClaimStatus::Joined)
}

/// What the sign-in of a claim through `server` trusts beyond this phone's
/// own checks. Where they refused the certificate the code named, that is
/// the authority `anchor` of the grant where it vouches for the chain the
/// server showed with it, for the server's name and with a key a phone
/// keeps, so the phone follows the certificates it renews, else that
/// certificate.
fn trust_of(server: &Server, anchor: Option<&Anchor>) -> record::Trust {
    let trust = server.trust();
    let vouched = anchor.filter(|anchor| {
        trust.leaf().is_some()
            && anchor.fits()
            && server
                .seen()
                .is_some_and(|seen| anchor.vouches(server.address(), &seen.chain))
    });
    vouched.map_or(trust, |anchor| record::Trust::Anchor(anchor.clone()))
}

/// Lets go of the code of the join that sent `request`, which its claim
/// spent, unless the player picked another one meanwhile.
fn forget_code(request: &Value) {
    let mut guard = joining();
    if matches!(guard.as_ref(), Some(PhoneLink::Joined(joining)) if &joining.body["request"] == request)
    {
        *guard = None;
    }
}

/// Records with `trust` the keys of the PC that let this phone in, `device`
/// with `keys`, which a claim noted but did not record, while this device
/// keeps a sign-in, as the claim kept it before the keys. Once it returns,
/// the note may go.
pub(crate) fn trust_left_over(
    device: &str,
    keys: &HashSet<String>,
    trust: Trust<'_>,
) -> Result<()> {
    // A claim that kept no sign-in vouches for nothing.
    if session::kept()?.is_none() {
        return Ok(());
    }
    trust(device, keys)
}

/// A copy of what a claim sends, wiped as it drops like `Joining`.
struct Sent(Value);

impl Drop for Sent {
    fn drop(&mut self) {
        for value in self
            .0
            .as_object_mut()
            .into_iter()
            .flat_map(|map| map.values_mut())
        {
            if let Value::String(text) = value {
                text.zeroize();
            }
        }
    }
}

/// Ends the sign-in `stored` a claim through `server` got, through the
/// authority `trusted` names where it names one, so a sign-out left for
/// later still reaches the server once the authority renewed its
/// certificate, else through `server`.
fn end_claimed(server: &Server, trusted: &record::Trust, stored: &session::Stored) {
    let through = trusted
        .anchor()
        .and_then(|_| Server::trusting(server.address(), trusted).ok());
    session::end_through(
        through.as_ref().unwrap_or(server),
        &stored.refresh_token,
        stored.refresh_expires_at,
    );
}

/// Ends the sign-in the `answer` to a claim handed out for a code the
/// player let go of meanwhile, through what the claim would have trusted,
/// as the grant `agreement` opens names it.
fn end_unwanted(
    server: &Server,
    agreement: &Agreement,
    answer: std::result::Result<reqwest::blocking::Response, Refusal>,
) {
    if let Ok(response) = answer
        && response.status() == StatusCode::OK
        && let Ok(claimed) = read_json::<Claimed>(response)
    {
        // A claim beside this one kept the very sign-in, which may have
        // been renewed since.
        let kept = session::kept().ok().flatten();
        if kept.is_some_and(|kept| {
            kept.account_id == claimed.session.account.id
                && kept.device_id == claimed.session.device.id
        }) {
            return;
        }
        let anchor = agreement
            .open_grant(&claimed.grant)
            .and_then(|grant| grant.anchor);
        let trusted = trust_of(server, anchor.as_ref());
        end_claimed(server, &trusted, &stored_of(server, claimed.session));
    }
}

/// The account key and the grant of a claim with how the PC's claim to its
/// id stands, or why this device refuses them: a grant for another account
/// or device.
fn take_grant(
    joining: &Joining,
    claimed: &Claimed,
    me: &OwnLedger,
    known: Known<'_>,
) -> Result<std::result::Result<(AccountKey, Grant, Standing), VaultimeError>> {
    let foreign = || VaultimeError::Cloud("the server answered with another account.".into());
    let Some(grant) = joining.agreement.open_grant(&claimed.grant) else {
        return Ok(Err(foreign()));
    };
    let Some(key) = AccountKey::from_stored(&grant.account_key)
        .filter(|key| key.key_id() == joining.code.key_id)
    else {
        return Ok(Err(foreign()));
    };
    let session = &claimed.session;
    if session.account.id != joining.code.account_id
        || session.account.username != joining.code.username
        || session.device.client_device_id != Tags::of(&key).tag(&me.device_id)
        || !is_plain_name(&grant.device_id)
    {
        return Ok(Err(foreign()));
    }
    let claimed = (Side::Pc, joining.agreement.heard(), grant.proofs.as_slice());
    let Some(stands) = claim_of(me, &grant.device_id, &grant.ledger_keys, known, claimed)? else {
        return Ok(Err(VaultimeError::Invalid(
            concat!(
                "That computer named this ",
                device!(),
                ", so this ",
                device!(),
                " does not join through it."
            )
            .into(),
        )));
    };
    Ok(Ok((key, grant, stands)))
}

fn refuse_while_signed_in() -> Result<()> {
    if session::kept()?.is_some() {
        return Err(VaultimeError::Invalid(
            concat!(
                "This ",
                device!(),
                " is signed in already. Sign out first to join another account."
            )
            .into(),
        ));
    }
    session::outbox_has_room()
}

fn no_code() -> VaultimeError {
    VaultimeError::Invalid("Scan the code on your computer first.".into())
}

fn refused_link(refusal: Refusal) -> VaultimeError {
    match refusal.status {
        StatusCode::NOT_FOUND => {
            VaultimeError::Invalid("This code ended. Show a new one on your computer.".into())
        }
        StatusCode::CONFLICT => VaultimeError::Invalid(
            "Another phone used this code. Show a new one on your computer.".into(),
        ),
        _ => refusal.into_error(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use chrono::TimeDelta;

    use super::super::certificate;
    use super::super::fake::{
        TestAuthority, TestCertificate, serve, serve_tls_for, serve_tls_with, serve_with,
    };
    use super::*;
    use crate::cloud::record::Trust as RecordTrust;
    use crate::constants::{
        ACCOUNT_KEY_BYTES, DEVICE_NAME_MAX_CHARS, LINK_REQUEST_MAX_HEX_CHARS,
        MAX_LEDGER_KEYS_PER_PC,
    };
    use crate::error::PinnedBy;
    use crate::secure_storage;

    /// The link a PC opened and the code a phone read are one each for the
    /// whole app, so the tests that use them take turns.
    static TURN: Mutex<()> = Mutex::new(());

    fn turn() -> MutexGuard<'static, ()> {
        TURN.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn code() -> LinkCode {
        LinkCode {
            server: "https://vaultime.example.com:8443".into(),
            account_id: "6f1c2a4e-1d1b-4b3a-9c1e-2f3a4b5c6d7e".into(),
            username: "anna.b-c_d".into(),
            key_id: "00112233445566778899aabbccddeeff".into(),
            pc_key: [7; KEY_BYTES],
            secret: [9; KEY_BYTES],
            certificate: [0xAB; DIGEST_BYTES],
        }
    }

    #[test]
    fn code_reads_back_as_made() {
        // Spaces and a line break around it are trimmed.
        let made = code();
        let text = made.text();
        assert!(
            text.starts_with("vaultime-link:1?s=https%3A%2F%2F"),
            "{text}"
        );
        assert_eq!(LinkCode::parse(&format!(" {text}\n")), Some(made));
    }

    #[test]
    fn capitalized_server_still_uses_https() {
        let mut made = code();
        made.server = "Https://NAS.local:8443".into();
        assert_eq!(LinkCode::parse(&made.text()), Some(made));
        assert!(over_https("HTTPS://192.168.1.20:8080"));
        assert!(!over_https("HTTP://127.0.0.1:8080"));
    }

    #[test]
    fn other_text_is_no_code() {
        let text = code().text();
        for other in [
            String::new(),
            "https://vaultime.example.com".into(),
            text.replacen("vaultime-link:1", "vaultime-link:2", 1),
            text.replacen("https%3A", "http%3A", 1),
            text.replacen("&x=", "&y=", 1),
            text.replacen("&p=", "&p=AA", 1),
            // A code without the certificate its PC saw.
            text.replacen("&c=", "&d=", 1),
        ] {
            assert_eq!(LinkCode::parse(&other), None, "{other}");
        }
    }

    #[test]
    fn link_id_reveals_no_secret() {
        // The server knows a link by a hash of its token, never of the secret.
        let secret = [9; KEY_BYTES];
        let token = *token(&secret);
        assert_ne!(token, secret);
        assert_eq!(link_id(&token), hex::encode(&Sha256::digest(token)));
        assert_ne!(link_id(&token), hex::encode(&Sha256::digest(secret)));
    }

    #[test]
    fn only_code_holder_opens_request() {
        // Another secret, another code text or a bad seal opens nothing.
        let text = code().text();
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
    fn devices_agree_unless_request_changed() {
        // Both see the same digits, and another secret opens no grant either.
        let text = code().text();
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
            proofs: Vec::new(),
            anchor: Some(anchor::largest()),
        };
        let sealed = on_pc.seal_grant(&grant).unwrap();
        assert_eq!(on_phone.open_grant(&sealed), Some(grant.clone()));
        // The grant of an older PC names no authority.
        let older = Grant {
            anchor: None,
            ..grant
        };
        let sealed = on_pc.seal_grant(&older).unwrap();
        assert_eq!(on_phone.open_grant(&sealed), Some(older));
        let changed = transcript(&text, &phone_key, b"requests");
        let elsewhere = Agreement::new(&phone, &pc_key, &secret, changed).unwrap();
        assert_eq!(elsewhere.open_grant(&sealed), None);
        let other_secret = Agreement::new(&phone, &pc_key, &[8; KEY_BYTES], heard).unwrap();
        assert_eq!(other_secret.open_grant(&sealed), None);
    }

    /// `rows` drawn black on white, four pixels a module, with the quiet
    /// zone QR codes ask for.
    fn drawn(rows: &[String]) -> (usize, Vec<u8>) {
        let (scale, quiet) = (4, 4);
        let size = (rows.len() + 2 * quiet) * scale;
        let mut luma = vec![u8::MAX; size * size];
        for (y, row) in rows.iter().enumerate() {
            for (x, module) in row.chars().enumerate() {
                if module == '1' {
                    for dy in 0..scale {
                        let start = ((y + quiet) * scale + dy) * size + (x + quiet) * scale;
                        luma[start..start + scale].fill(0);
                    }
                }
            }
        }
        (size, luma)
    }

    #[test]
    fn shown_code_reads_from_camera() {
        // A blank frame reads as none, and other QR codes or sizes fail.
        let _turn = turn();
        let code = code();
        let rows = qr_rows(&code.text()).unwrap();
        assert!(rows.iter().all(|row| row.len() == rows.len()));
        let (width, luma) = drawn(&rows);
        let preview = read_frame(width, &luma).unwrap().unwrap();
        assert_eq!(
            (preview.server.as_str(), preview.username.as_str()),
            (code.server.as_str(), code.username.as_str())
        );

        let blank = vec![u8::MAX; width * width];
        assert!(read_frame(width, &blank).unwrap().is_none());
        let (width, luma) = drawn(&qr_rows("https://example.com").unwrap());
        assert!(read_frame(width, &luma).is_err());
        assert!(read_frame(width + 1, &luma).is_err());
        assert!(read_frame(0, &luma).is_err());
    }

    #[test]
    fn pairing_names_cloud_setting() {
        let _turn = turn();
        let code = code();
        let (width, luma) = drawn(&qr_rows(&code.text()).unwrap());
        let refused = crate::pairing::code::read_frame(width, &luma).unwrap_err();
        assert!(
            refused.to_string().contains("Use cloud backup"),
            "{refused}"
        );
    }

    #[test]
    fn low_order_key_refused() {
        let (pc, _) = one_time_key().unwrap();
        let heard = transcript("code", &[0; KEY_BYTES], b"request");
        assert!(Agreement::new(&pc, &[0; KEY_BYTES], &[9; KEY_BYTES], heard).is_err());
    }

    fn device(device_id: &str, key: &str) -> OwnLedger {
        OwnLedger {
            device_id: device_id.into(),
            current: key.repeat(64),
            keys: HashSet::from([key.repeat(64)]),
        }
    }

    #[test]
    fn earlier_join_answer_ignored() {
        let _turn = turn();
        let certificate = TestCertificate::own();
        let pin = certificate.fingerprint.clone();
        let (_, served) = serve_tls_with(
            certificate,
            |address| {
                let link = opened_link(address, &AccountKey::new().unwrap(), &pin);
                read(&link.text).unwrap();
                vec![("200 OK", "{}".into())]
            },
            |_| {
                // The player scans the same code again and joins anew while
                // the first join is asked: the same token, a new request.
                let mut guard = joining();
                let Some(PhoneLink::Joined(first)) = guard.as_ref() else {
                    panic!("no join");
                };
                let code = first.code.clone();
                let text = code.text();
                let again = start_join(code, &text, &device("phone-1", "b"), "Pixel").unwrap();
                *guard = Some(PhoneLink::Joined(Box::new(again)));
            },
        );
        join(&device("phone-1", "b"), "Pixel").unwrap_err();
        // The new join stays, for its own answer.
        assert!(matches!(*joining(), Some(PhoneLink::Joined(_))));
        *joining() = None;
        assert_eq!(served.join().unwrap().len(), 1);
    }

    #[test]
    fn busy_server_keeps_the_join() {
        // The server takes only the same sealed request again as this phone.
        let _turn = turn();
        let certificate = TestCertificate::own();
        let pin = certificate.fingerprint.clone();
        let refused = |message: &str| json!({ "error": { "message": message } }).to_string();
        let (_, served) = serve_tls_with(
            certificate,
            |address| {
                let link = opened_link(address, &AccountKey::new().unwrap(), &pin);
                read(&link.text).unwrap();
                vec![
                    ("504 Gateway Timeout", refused("the server took too long")),
                    ("429 Too Many Requests", refused("too many requests")),
                    ("200 OK", r#"{"state":"joined"}"#.into()),
                    ("409 Conflict", refused("another phone used this code")),
                ]
            },
            |_| {},
        );
        let phone = device("phone-1", "b");
        join(&phone, "Pixel").unwrap_err();
        join(&phone, "Pixel").unwrap_err();
        join(&phone, "Pixel").unwrap();
        // A refusal of the request itself ends the code.
        let error = join(&phone, "Pixel").unwrap_err();
        assert!(error.to_string().contains("Another phone"), "{error}");
        assert!(joining().is_none());
        let requests = served.join().unwrap();
        assert_eq!(requests.len(), 4);
        assert!(
            requests
                .iter()
                .all(|sent| sent.json() == requests[0].json())
        );
    }

    #[test]
    fn failed_join_keeps_the_code() {
        let _turn = turn();
        let link = opened_link(
            "https://vaultime.example",
            &AccountKey::new().unwrap(),
            &any_pin(),
        );
        read(&link.text).unwrap();
        // The ledger key waits for its store, so the join proves nothing.
        ledger::act_as(Some(&ledger::test_pc("phone-1")));
        ledger::let_key_wait();
        let phone = OwnLedger {
            device_id: "phone-1".into(),
            current: ledger::key_id().unwrap(),
            keys: ledger::own_keys().unwrap(),
        };
        assert_eq!(join(&phone, "Pixel").unwrap_err().kind(), "locked");
        ledger::act_as(None);
        assert!(matches!(*joining(), Some(PhoneLink::Read { .. })));
        *joining() = None;
    }

    /// `device` that signs with the test's ledger key, which it sends first.
    fn signing(device_id: &str, key: &str) -> OwnLedger {
        let mut device = device(device_id, key);
        device.current = ledger::key_id().unwrap();
        device.keys.insert(device.current.clone());
        device
    }

    /// A device of more keys than a link carries, `current` among them.
    fn many_keys(current: &str) -> OwnLedger {
        let keys = (0..2 * MAX_LEDGER_KEYS_PER_PC)
            .map(|n| format!("{n:064x}"))
            .chain([current.to_owned()])
            .collect();
        OwnLedger {
            device_id: uuid::Uuid::new_v4().to_string(),
            current: current.to_owned(),
            keys,
        }
    }

    /// Proofs by every key `device` sends, as long as real ones.
    fn full_proofs(keys: &[String]) -> Vec<Proof> {
        keys.iter()
            .map(|key| Proof {
                key: key.clone(),
                signature: "f".repeat(2 * ed25519_dalek::SIGNATURE_LENGTH),
            })
            .collect()
    }

    #[test]
    fn link_keys_current_then_sorted() {
        let current = "f".repeat(64);
        let device = many_keys(&current);
        let sent = device.sent_keys();
        assert_eq!(sent.len(), MAX_LEDGER_KEYS_PER_PC);
        assert_eq!(sent[0], current);
        let mut others = sent[1..].to_vec();
        others.sort();
        assert_eq!(others, sent[1..]);
        assert_eq!(sent[1], format!("{:064x}", 0));
    }

    #[test]
    fn largest_join_fits_the_server() {
        let link = opened_link(
            "https://vaultime.example",
            &AccountKey::new().unwrap(),
            &any_pin(),
        );
        let device = many_keys(&"f".repeat(64));
        let (own, phone_key) = one_time_key().unwrap();
        drop(own);
        // Every field at its longest, the name cut and cleaned as a join does.
        let name = format!(
            "\u{1F3AE}\n{}",
            "\u{1F3AE}".repeat(2 * DEVICE_NAME_MAX_CHARS)
        );
        let ledger_keys = device.sent_keys();
        let request = PhoneRequest {
            ephemeral: encode_key(&phone_key),
            proofs: full_proofs(&ledger_keys),
            device_id: device.device_id.clone(),
            ledger_keys,
            claim_hash: hex::encode(&Sha256::digest([9_u8; KEY_BYTES])),
            name: clean_name(&name),
            platform: std::env::consts::OS.to_owned(),
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
        };
        assert_eq!(request.name.chars().count(), DEVICE_NAME_MAX_CHARS);
        let raw = serde_json::to_vec(&request).unwrap();
        let sealed = seal_request(&link.text, &link.code.secret, &raw).unwrap();
        assert!(
            sealed.len() <= LINK_REQUEST_MAX_HEX_CHARS,
            "{}",
            sealed.len()
        );
    }

    /// The grant of `pc`, with the first `count` ledger keys it sends and
    /// proofs as long as real ones, the largest authority and an account key
    /// with the key of 0.7 beside it, the longest a grant carries.
    fn largest_grant(pc: &OwnLedger, count: usize) -> Grant {
        let key = AccountKey::from_stored(&"7".repeat(4 * ACCOUNT_KEY_BYTES)).unwrap();
        let ledger_keys: Vec<String> = pc.sent_keys().into_iter().take(count).collect();
        Grant {
            account_key: key.stored().into(),
            proofs: full_proofs(&ledger_keys),
            device_id: pc.device_id.clone(),
            ledger_keys,
            anchor: Some(anchor::largest()),
        }
    }

    /// A phone's join of a link a PC opened.
    fn phone_joining() -> Joining {
        let link = opened_link(
            "https://vaultime.example",
            &AccountKey::new().unwrap(),
            &any_pin(),
        );
        joined_by(&link, &device("phone-1", "b")).0
    }

    #[test]
    fn largest_grant_fits_the_server() {
        // A phone of 0.9 gets the largest authority beside every ledger key
        // a PC sends.
        let joining = phone_joining();
        let pc = many_keys(&"f".repeat(64));
        let grant = largest_grant(&pc, MAX_LEDGER_KEYS_PER_PC);
        let sealed = sealed_within(&joining.agreement, grant, grant_cap("0.9.0")).unwrap();
        assert_eq!(sealed.len(), LINK_GRANT_MAX_HEX_CHARS);
        let opened = joining.agreement.open_grant(&sealed).unwrap();
        assert_eq!(opened.anchor, Some(anchor::largest()));
    }

    #[test]
    fn older_phone_grant_stays_short() {
        // Every ledger key a PC sends leaves no room for the largest
        // authority, and six keys fewer do.
        let joining = phone_joining();
        let pc = many_keys(&"f".repeat(64));
        for (count, room) in [
            (MAX_LEDGER_KEYS_PER_PC, false),
            (MAX_LEDGER_KEYS_PER_PC - 5, false),
            (MAX_LEDGER_KEYS_PER_PC - 6, true),
        ] {
            let grant = largest_grant(&pc, count);
            let sealed = sealed_within(&joining.agreement, grant, grant_cap("0.8.0")).unwrap();
            assert!(
                sealed.len() <= LINK_GRANT_OLD_MAX_HEX_CHARS,
                "{}",
                sealed.len()
            );
            let opened = joining.agreement.open_grant(&sealed).unwrap();
            assert_eq!(opened.anchor.is_some(), room);
        }
    }

    #[test]
    fn grant_cap_follows_version() {
        // A version that does not read counts as one before 0.9.
        for (version, cap) in [
            ("0.9.0", LINK_GRANT_MAX_HEX_CHARS),
            ("0.9.1-rc.1", LINK_GRANT_MAX_HEX_CHARS),
            ("0.10.0", LINK_GRANT_MAX_HEX_CHARS),
            ("1.0.0", LINK_GRANT_MAX_HEX_CHARS),
            ("0.8.9", LINK_GRANT_OLD_MAX_HEX_CHARS),
            ("v0.9.0", LINK_GRANT_OLD_MAX_HEX_CHARS),
            ("", LINK_GRANT_OLD_MAX_HEX_CHARS),
        ] {
            assert_eq!(grant_cap(version), cap, "{version}");
        }
    }

    /// The fingerprint of a certificate no test server shows.
    fn any_pin() -> String {
        pin_text(&[7; DIGEST_BYTES])
    }

    /// A link a PC opened for the account of `key` at `server`, which
    /// showed the PC the certificate of fingerprint `pin`.
    /// A link opened on `server`, which replays, as a server a phone joins.
    fn opened_link(server: &str, key: &AccountKey, pin: &str) -> Opened {
        super::super::client::note_replaying(server);
        link_on(server, key, pin)
    }

    /// The same on a server that may not replay.
    fn link_on(server: &str, key: &AccountKey, pin: &str) -> Opened {
        let (own, pc_key) = one_time_key().unwrap();
        let code = LinkCode {
            server: server.into(),
            account_id: "account-1".into(),
            username: "anna".into(),
            key_id: key.key_id(),
            pc_key,
            secret: random().unwrap(),
            certificate: pin_bytes(pin).unwrap(),
        };
        let text = code.text();
        let id = link_id(&token(&code.secret));
        Opened {
            code,
            text,
            own,
            id,
            joined: None,
            anchor: None,
        }
    }

    /// The join of `phone` with the code of `link`, and the request it seals.
    fn joined_by(link: &Opened, phone: &OwnLedger) -> (Joining, String) {
        let joining = start_join(link.code.clone(), &link.text, phone, "Pixel").unwrap();
        let request = joining.body["request"].as_str().unwrap().to_owned();
        (joining, request)
    }

    /// Knows no other device.
    fn nobody(_: &str) -> Result<Option<HashSet<String>>> {
        Ok(Some(HashSet::new()))
    }

    /// The device a PC lets ask with `sealed` and how its claim stands, or
    /// why it does not.
    fn asks(
        link: &Opened,
        sealed: Option<&str>,
        known: Known<'_>,
    ) -> std::result::Result<(String, Standing), LinkEnd> {
        read_request(link, sealed, &device("pc-1", "a"), known)
            .unwrap()
            .map(|(request, _, stands)| (request.device_id, stands))
    }

    #[test]
    fn pc_weighs_phone_claim() {
        let key = AccountKey::new().unwrap();
        let link = opened_link("https://vaultime.example.com", &key, &any_pin());
        let phone = signing("phone-1", "b");
        let (joining, request) = joined_by(&link, &phone);
        let (_, agreement, _) = read_request(&link, Some(&request), &device("pc-1", "a"), &nobody)
            .unwrap()
            .unwrap();
        assert_eq!(agreement.digits, joining.agreement.digits);
        // The phone signed with its ledger key, which proves a known id.
        let signer = |_: &str| Ok(Some(HashSet::from([ledger::key_id().unwrap()])));
        let joined = |stands| Ok(("phone-1".to_owned(), stands));
        assert_eq!(
            asks(&link, Some(&request), &signer),
            joined(Standing::Proven)
        );
        assert_eq!(asks(&link, Some(&request), &nobody), joined(Standing::New));
        // Seen without keys, the player vouches for it, as in a pairing.
        let unvouched = |_: &str| Ok(None);
        assert_eq!(
            asks(&link, Some(&request), &unvouched),
            joined(Standing::New)
        );
        // The public keys a device uses prove nothing, as every backup
        // names them.
        let same = |_: &str| Ok(Some(HashSet::from(["b".repeat(64)])));
        assert_eq!(
            asks(&link, Some(&request), &same),
            joined(Standing::Unproven)
        );
        // This PC itself keeps its place.
        let (_, as_pc) = joined_by(&link, &device("pc-1", "b"));
        assert_eq!(
            asks(&link, Some(&as_pc), &nobody),
            Err(LinkEnd::KnownDevice)
        );

        // Nothing, a request for another code, one that is not a request,
        // one with a key of low order and one that names no id a device can
        // have cannot be read.
        let (_, elsewhere) = joined_by(&opened_link(&link.code.server, &key, &any_pin()), &phone);
        let seal = |raw: &[u8]| seal_request(&link.text, &link.code.secret, raw).unwrap();
        let low = PhoneRequest {
            ephemeral: encode_key(&[0; KEY_BYTES]),
            ..serde_json::from_slice(
                &open_request(&link.text, &link.code.secret, &request).unwrap(),
            )
            .unwrap()
        };
        let no_id = PhoneRequest {
            device_id: "../phone-1".into(),
            ..serde_json::from_slice(
                &open_request(&link.text, &link.code.secret, &request).unwrap(),
            )
            .unwrap()
        };
        for sealed in [
            None,
            Some(elsewhere),
            Some(seal(b"no request")),
            Some(seal(&serde_json::to_vec(&low).unwrap())),
            Some(seal(&serde_json::to_vec(&no_id).unwrap())),
        ] {
            assert_eq!(
                asks(&link, sealed.as_deref(), &nobody),
                Err(LinkEnd::Unreadable)
            );
        }
    }

    /// A PC signed in to the account of `key` at `server`.
    fn signed_in(server: &str, key: &AccountKey) -> Online {
        let stored = session::Stored {
            server: server.into(),
            account_id: "account-1".into(),
            username: "anna".into(),
            device_id: "device-1".into(),
            access_token: "access".into(),
            refresh_token: "refresh".into(),
            expires_at: Utc::now() + TimeDelta::minutes(15),
            refresh_expires_at: Utc::now() + TimeDelta::days(30),
        };
        session::keep(&stored, key, crate::cloud::record::Trust::None).unwrap();
        Online::open().unwrap()
    }

    fn state(state: &str, request: Option<&str>) -> (&'static str, String) {
        (
            "200 OK",
            json!({ "state": state, "request": request }).to_string(),
        )
    }

    #[test]
    fn pc_trusts_claimed_phone_keys() {
        // Only once the phone it let in claimed its grant.
        let _turn = turn();
        let key = AccountKey::new().unwrap();
        let link = opened_link("https://vaultime.example.com", &key, &any_pin());
        let phone = device("phone-1", "b");
        let (joining, request) = joined_by(&link, &phone);
        let (address, served) = serve(vec![
            state("waiting", None),
            state("joined", Some(&request)),
            state("approved", Some(&request)),
            state("claimed", Some(&request)),
        ]);
        let online = signed_in(&address, &key);
        *opened() = Some(link);
        let mut trusted = Vec::new();
        let mut trust = |device: &str, keys: &HashSet<String>| -> Result<()> {
            trusted.push((device.to_owned(), keys.clone()));
            Ok(())
        };
        let name = || "Pixel".to_owned();
        let seen: Vec<LinkStatus> = (0..5)
            .map(|_| status(&online, &device("pc-1", "a"), &nobody, &mut trust).unwrap())
            .collect();
        assert_eq!(
            seen,
            [
                LinkStatus::Waiting,
                LinkStatus::Asking {
                    name: name(),
                    digits: joining.agreement.digits.clone(),
                    unproven: false,
                },
                LinkStatus::LettingIn { name: name() },
                LinkStatus::Joined { name: name() },
                ended(LinkEnd::Expired),
            ]
        );
        assert_eq!(trusted, [("phone-1".to_owned(), phone.keys.clone())]);
        assert_eq!(served.join().unwrap().len(), 4);
    }

    #[test]
    fn poll_holds_no_link() {
        // Approve and Close may take the link while the server answers a
        // poll and while the phone's keys are recorded.
        let _turn = turn();
        let key = AccountKey::new().unwrap();
        let link = opened_link("https://vaultime.example.com", &key, &any_pin());
        let (_, request) = joined_by(&link, &device("phone-1", "b"));
        let free = Arc::new(Mutex::new(Vec::new()));
        let noted = Arc::clone(&free);
        let (address, served) = serve_with(
            vec![
                state("joined", Some(&request)),
                state("claimed", Some(&request)),
            ],
            move |_| noted.lock().unwrap().push(OPENED.try_lock().is_ok()),
        );
        let online = signed_in(&address, &key);
        *opened() = Some(link);
        let mut trust = |_: &str, _: &HashSet<String>| -> Result<()> {
            free.lock().unwrap().push(OPENED.try_lock().is_ok());
            Ok(())
        };
        for _ in 0..2 {
            status(&online, &device("pc-1", "a"), &nobody, &mut trust).unwrap();
        }
        assert_eq!(*free.lock().unwrap(), [true, true, true]);
        assert!(opened().is_none());
        assert_eq!(served.join().unwrap().len(), 2);
    }

    #[test]
    fn grant_carries_found_authority() {
        // The authority found as the link opened reaches the phone sealed.
        let _turn = turn();
        let key = AccountKey::new().unwrap();
        let mut link = opened_link("https://vaultime.example.com", &key, &any_pin());
        let found = anchor::of_root(&TestAuthority::new().root());
        link.anchor = Some(found.clone());
        let pc = device("pc-1", "a");
        let (joining, request) = joined_by(&link, &device("phone-1", "b"));
        link.joined = Some(
            read_request(&link, Some(&request), &pc, &nobody)
                .unwrap()
                .unwrap(),
        );
        let challenge = json!({ "challenge": "c1", "replay": 1 }).to_string();
        let (address, served) = serve(vec![("200 OK", challenge), ("200 OK", "{}".into())]);
        let online = signed_in(&address, &key);
        *opened() = Some(link);
        approve(&online, &pc).unwrap();
        *opened() = None;
        let requests = served.join().unwrap();
        assert!(requests[1].head.starts_with("POST /v2/links/"));
        let sealed = requests[1].json()["grant"].as_str().unwrap().to_owned();
        let grant = joining.agreement.open_grant(&sealed).unwrap();
        assert_eq!(grant.anchor, Some(found));
    }

    #[test]
    fn unproven_phone_joins_without_keys() {
        let _turn = turn();
        let key = AccountKey::new().unwrap();
        let link = opened_link("https://vaultime.example.com", &key, &any_pin());
        let (joining, request) = joined_by(&link, &device("phone-1", "b"));
        let (address, served) = serve(vec![
            state("joined", Some(&request)),
            state("claimed", Some(&request)),
        ]);
        let online = signed_in(&address, &key);
        *opened() = Some(link);
        let other = |_: &str| Ok(Some(HashSet::from(["c".repeat(64)])));
        let mut trust = |_: &str, _: &HashSet<String>| -> Result<()> { panic!("trusted") };
        let pc = device("pc-1", "a");
        assert_eq!(
            status(&online, &pc, &other, &mut trust).unwrap(),
            LinkStatus::Asking {
                name: "Pixel".into(),
                digits: joining.agreement.digits.clone(),
                unproven: true,
            }
        );
        assert_eq!(
            status(&online, &pc, &other, &mut trust).unwrap(),
            LinkStatus::Joined {
                name: "Pixel".into()
            }
        );
        assert_eq!(served.join().unwrap().len(), 2);
    }

    #[test]
    fn pc_ends_link_naming_itself() {
        let _turn = turn();
        let key = AccountKey::new().unwrap();
        let link = opened_link("https://vaultime.example.com", &key, &any_pin());
        let id = link.id.clone();
        let (_, request) = joined_by(&link, &device("pc-1", "b"));
        let (address, served) = serve(vec![
            state("joined", Some(&request)),
            ("200 OK", "{}".into()),
        ]);
        let online = signed_in(&address, &key);
        *opened() = Some(link);
        let mut trust = |_: &str, _: &HashSet<String>| -> Result<()> { panic!("trusted") };
        let pc = device("pc-1", "a");
        assert_eq!(
            status(&online, &pc, &nobody, &mut trust).unwrap(),
            ended(LinkEnd::KnownDevice)
        );
        assert_eq!(
            status(&online, &pc, &nobody, &mut trust).unwrap(),
            ended(LinkEnd::Expired)
        );
        let requests = served.join().unwrap();
        assert!(
            requests[1]
                .head
                .starts_with(&format!("DELETE /v2/links/{id} ")),
            "{}",
            requests[1].head
        );
    }

    #[test]
    fn link_gone_on_server_ends() {
        // The server ended it or no longer knows it, and the PC lets it go.
        let _turn = turn();
        let key = AccountKey::new().unwrap();
        let (address, served) = serve(vec![
            state("ended", None),
            ("404 Not Found", r#"{"error":{"message":"gone"}}"#.into()),
        ]);
        let online = signed_in(&address, &key);
        let mut trust = |_: &str, _: &HashSet<String>| -> Result<()> { panic!("trusted") };
        for reason in [LinkEnd::SecondPhone, LinkEnd::Expired] {
            *opened() = Some(opened_link(&address, &key, &any_pin()));
            let seen = status(&online, &device("pc-1", "a"), &nobody, &mut trust).unwrap();
            assert_eq!(seen, ended(reason));
            assert!(opened().is_none());
        }
        assert_eq!(served.join().unwrap().len(), 2);
    }

    /// The keys a device trusted, by device.
    type Trusted = Vec<(String, HashSet<String>)>;
    /// Makes the server's answer to a claim.
    type ClaimAnswer = Box<dyn FnOnce(&Agreement, Grant, Value) -> String>;

    /// The answer to a claim: the session the server hands out and the
    /// grant sealed with `agreement`.
    /// The session a server hands out for the claim of `phone-1` to the
    /// account of `key`.
    fn handed_out(key: &AccountKey) -> Value {
        json!({
            "access_token": "access",
            "refresh_token": "refresh",
            "expires_at": Utc::now() + TimeDelta::minutes(15),
            "refresh_expires_at": Utc::now() + TimeDelta::days(30),
            "account": { "id": "account-1", "username": "anna" },
            "device": { "id": "device-9", "client_device_id": Tags::of(key).tag("phone-1") },
        })
    }

    /// The device whose keys the last claim of this thread left noted.
    static NOTED: Mutex<Option<String>> = Mutex::new(None);

    fn claim_answer(agreement: &Agreement, grant: &Grant, session: &Value) -> String {
        json!({ "session": session, "grant": agreement.seal_grant(grant).unwrap() }).to_string()
    }

    /// How the claim of a phone that joined the account of a PC goes, when
    /// `answer` makes the server's answer of the grant the PC sealed and the
    /// session the server hands out, at a server that shows `certificate`.
    /// A phone that `refuses` the grant, or whose note of the keys fails as
    /// with `note_fails`, ends that session on the server and forgets the
    /// code, while one whose ledger does not take the keys as with
    /// `trust_fails` keeps them noted. Hands back the server's address, how
    /// the claim went and the keys the phone trusted.
    fn claimed(
        certificate: TestCertificate,
        known: Known<'_>,
        ends: (bool, bool, bool),
        answer: impl FnOnce(&Agreement, Grant, Value) -> String,
    ) -> (String, Result<ClaimStatus>, Trusted) {
        claimed_after(str::to_owned, certificate, known, ends, answer)
    }

    /// The same, with the code naming the server `code_server` gives for the
    /// fake's address, which may also set this device up first.
    fn claimed_after(
        code_server: impl FnOnce(&str) -> String,
        certificate: TestCertificate,
        known: Known<'_>,
        (refuses, note_fails, trust_fails): (bool, bool, bool),
        answer: impl FnOnce(&Agreement, Grant, Value) -> String,
    ) -> (String, Result<ClaimStatus>, Trusted) {
        let ends = refuses || note_fails;
        let phone = device("phone-1", "b");
        let pc = signing("pc-1", "a");
        let key = AccountKey::new().unwrap();
        let pin = certificate.fingerprint.clone();
        let (address, served) = serve_tls_for(certificate, |address| {
            let link = opened_link(&code_server(address), &key, &pin);
            let (started, request) = joined_by(&link, &phone);
            let (_, agreement, _) = read_request(&link, Some(&request), &pc, &nobody)
                .unwrap()
                .unwrap();
            *joining() = Some(PhoneLink::Joined(Box::new(started)));
            // Signed with the ledger key of the test's PC, as `approve` does.
            let grant = Grant {
                account_key: key.stored().into(),
                device_id: pc.device_id.clone(),
                ledger_keys: pc.sent_keys(),
                proofs: pc
                    .proofs(Side::Pc, &pc.sent_keys(), agreement.heard())
                    .unwrap(),
                anchor: None,
            };
            let mut answers = vec![("200 OK", answer(&agreement, grant, handed_out(&key)))];
            if ends {
                answers.push(("200 OK", r#"{"success":true}"#.into()));
            }
            answers
        });
        let mut trusted = Vec::new();
        let mut note = |noted: Option<(&str, &HashSet<String>)>| {
            if note_fails && noted.is_some() {
                return Err(VaultimeError::Cloud("the note did not go in".into()));
            }
            *NOTED.lock().unwrap() = noted.map(|(device, _)| device.to_owned());
            Ok(())
        };
        let claimed = claim(&phone, known, &mut note, &mut |device, keys| {
            if trust_fails {
                return Err(VaultimeError::Cloud(
                    "the ledger did not take the keys".into(),
                ));
            }
            trusted.push((device.to_owned(), keys.clone()));
            Ok(())
        });
        if ends {
            assert!(joining().is_none());
        }
        let requests = served.join().unwrap();
        assert_eq!(requests.len(), 1 + usize::from(ends));
        if ends {
            assert!(requests[1].head.starts_with("POST /v2/auth/logout "));
            assert_eq!(requests[1].json()["refresh_token"], "refresh");
        }
        (address, claimed, trusted)
    }

    #[test]
    fn older_server_refuses_phone_join() {
        // Neither the join nor the claim reaches a server of 0.8.
        let _turn = turn();
        let certificate = TestCertificate::own();
        let pin = certificate.fingerprint.clone();
        let phone = device("phone-1", "b");
        let old = || {
            let health = json!({ "service": "vaultime-api", "sign_in": 2 });
            ("200 OK", health.to_string())
        };
        let (_, served) = serve_tls_for(certificate, |address| {
            let link = link_on(address, &AccountKey::new().unwrap(), &pin);
            read(&link.text).unwrap();
            vec![old(), old()]
        });
        let outdated = super::super::client::SERVER_OUTDATED;
        let error = join(&phone, "Pixel").unwrap_err();
        assert!(error.to_string().contains(outdated), "{error}");
        // The code stays, to join once the server runs a newer Vaultime.
        assert!(matches!(*joining(), Some(PhoneLink::Joined(_))));
        let error = claim(&phone, &nobody, &mut |_| Ok(()), &mut |_, _| Ok(())).unwrap_err();
        assert!(error.to_string().contains(outdated), "{error}");
        *joining() = None;
        let requests = served.join().unwrap();
        assert!(
            requests
                .iter()
                .all(|sent| sent.head.starts_with("GET /healthz "))
        );
    }

    #[test]
    fn phone_keeps_claimed_grant() {
        // The sign in, the PC's keys and the certificate it came with.
        let _turn = turn();
        // The PC signed with a key this phone trusts for it.
        let signer = |_: &str| Ok(Some(HashSet::from([ledger::key_id().unwrap()])));
        let certificate = TestCertificate::own();
        let pin = certificate.fingerprint.clone();
        let (address, claimed, trusted) = claimed(
            certificate,
            &signer,
            (false, false, false),
            |agreement, grant, session| claim_answer(agreement, &grant, &session),
        );
        assert_eq!(claimed.unwrap(), ClaimStatus::Joined);
        assert_eq!(trusted, [("pc-1".to_owned(), signing("pc-1", "a").keys)]);
        let kept = session::kept().unwrap().unwrap();
        assert_eq!(
            (kept.server.as_str(), kept.device_id.as_str()),
            (address.as_str(), "device-9")
        );
        // The record trusts it, and the address keeps nothing of it.
        assert_eq!(
            session::kept_record().unwrap().unwrap().trust,
            RecordTrust::Leaf(pin)
        );
        assert_eq!(
            secure_storage::load_server_certificate(&address).unwrap(),
            None
        );
        assert_eq!(*NOTED.lock().unwrap(), None);
    }

    #[test]
    fn claim_frees_code_meanwhile() {
        let _turn = turn();
        let certificate = TestCertificate::own();
        let pin = certificate.fingerprint.clone();
        let (phone, key) = (device("phone-1", "b"), AccountKey::new().unwrap());
        let free = Arc::new(AtomicBool::new(true));
        let waited = Arc::new(AtomicBool::new(false));
        let (seen, waiting) = (Arc::clone(&free), Arc::clone(&waited));
        let (_, served) = serve_tls_with(
            certificate,
            |address| {
                let link = opened_link(address, &key, &pin);
                let (started, _) = joined_by(&link, &phone);
                *joining() = Some(PhoneLink::Joined(Box::new(started)));
                let session = json!({ "session": handed_out(&key), "grant": "never opened" });
                vec![
                    ("202 Accepted", "{}".into()),
                    ("200 OK", session.to_string()),
                    ("200 OK", r#"{"success":true}"#.into()),
                ]
            },
            move |turn| {
                // Tried only, as a claim that held the code would wait for
                // this answer.
                let Ok(mut code) = JOINING.try_lock() else {
                    seen.store(false, Ordering::SeqCst);
                    return;
                };
                if turn == 1 {
                    waiting.store(code.is_some(), Ordering::SeqCst);
                } else {
                    // The player lets go of the code while the second asks.
                    *code = None;
                }
            },
        );
        let mut trust = |_: &str, _: &HashSet<String>| -> Result<()> { panic!("trusted") };
        assert_eq!(
            claim(&phone, &nobody, &mut |_| Ok(()), &mut trust).unwrap(),
            ClaimStatus::Waiting
        );
        assert!(waited.load(Ordering::SeqCst), "the code went while waiting");
        assert_eq!(
            claim(&phone, &nobody, &mut |_| Ok(()), &mut trust).unwrap(),
            ClaimStatus::Ended
        );
        assert!(
            free.load(Ordering::SeqCst),
            "the code stayed locked while asking"
        );
        assert!(joining().is_none());
        // The session handed out for the code let go of ends.
        let requests = served.join().unwrap();
        assert_eq!(requests.len(), 3);
        assert!(requests[2].head.starts_with("POST /v2/auth/logout "));
        assert_eq!(requests[2].json()["refresh_token"], "refresh");
        assert_eq!(session::kept().unwrap(), None);
    }

    #[test]
    fn scan_waits_for_no_join() {
        let _turn = turn();
        let certificate = TestCertificate::own();
        let pin = certificate.fingerprint.clone();
        let other = opened_link(
            "https://vaultime.example.com:8443",
            &AccountKey::new().unwrap(),
            &any_pin(),
        );
        let scanned = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&scanned);
        let (_, served) = serve_tls_with(
            certificate,
            |address| {
                let link = opened_link(address, &AccountKey::new().unwrap(), &pin);
                read(&link.text).unwrap();
                let gone = r#"{"error":{"message":"the code ran out"}}"#;
                vec![("404 Not Found", gone.into())]
            },
            move |_| {
                // The player scans another code while the join is asked.
                // Tried only, as a join that held the code would wait for
                // this answer.
                if JOINING.try_lock().is_ok() {
                    seen.store(read(&other.text).is_ok(), Ordering::SeqCst);
                }
            },
        );
        join(&device("phone-1", "b"), "Pixel").unwrap_err();
        assert!(scanned.load(Ordering::SeqCst), "the scan waited");
        // The refused join leaves the new code alone.
        assert!(matches!(*joining(), Some(PhoneLink::Read { .. })));
        *joining() = None;
        assert_eq!(served.join().unwrap().len(), 1);
    }

    #[test]
    fn scan_waits_for_no_logout() {
        let _turn = turn();
        let certificate = TestCertificate::own();
        let pin = certificate.fingerprint.clone();
        let (phone, key) = (device("phone-1", "b"), AccountKey::new().unwrap());
        let other = opened_link(
            "https://vaultime.example.com:8443",
            &AccountKey::new().unwrap(),
            &any_pin(),
        );
        let scanned = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&scanned);
        let (_, served) = serve_tls_with(
            certificate,
            |address| {
                let link = opened_link(address, &key, &pin);
                let (started, _) = joined_by(&link, &phone);
                *joining() = Some(PhoneLink::Joined(Box::new(started)));
                // A grant that never opens, so the phone ends the session.
                let session = json!({ "session": handed_out(&key), "grant": "never opened" });
                vec![
                    ("200 OK", session.to_string()),
                    ("200 OK", r#"{"success":true}"#.into()),
                ]
            },
            move |turn| {
                // The player scans another code while the logout hangs.
                // Tried only, as a claim that held the code would wait for
                // this answer.
                if turn == 2 && JOINING.try_lock().is_ok() {
                    seen.store(read(&other.text).is_ok(), Ordering::SeqCst);
                }
            },
        );
        let mut trust = |_: &str, _: &HashSet<String>| -> Result<()> { panic!("trusted") };
        claim(&phone, &nobody, &mut |_| Ok(()), &mut trust).unwrap_err();
        assert!(scanned.load(Ordering::SeqCst), "the scan waited");
        // The claim leaves the new code alone.
        assert!(matches!(*joining(), Some(PhoneLink::Read { .. })));
        *joining() = None;
        let requests = served.join().unwrap();
        assert!(requests[1].head.starts_with("POST /v2/auth/logout "));
    }

    #[test]
    fn signed_in_claims_nothing() {
        let _turn = turn();
        let certificate = TestCertificate::own();
        let pin = certificate.fingerprint.clone();
        let (phone, key) = (device("phone-1", "b"), AccountKey::new().unwrap());
        let (address, served) = serve_tls_for(certificate, |address| {
            let link = opened_link(address, &key, &pin);
            let (started, _) = joined_by(&link, &phone);
            *joining() = Some(PhoneLink::Joined(Box::new(started)));
            Vec::new()
        });
        // A claim of a code scanned before kept its sign-in meanwhile.
        let stored = session::Stored {
            server: address,
            account_id: "account-1".into(),
            username: "anna".into(),
            device_id: "device-9".into(),
            access_token: "access".into(),
            refresh_token: "refresh".into(),
            expires_at: Utc::now() + TimeDelta::minutes(15),
            refresh_expires_at: Utc::now() + TimeDelta::days(30),
        };
        session::keep(&stored, &key, crate::cloud::record::Trust::None).unwrap();
        let mut trust = |_: &str, _: &HashSet<String>| -> Result<()> { panic!("trusted") };
        let refused = claim(&phone, &nobody, &mut |_| Ok(()), &mut trust).unwrap_err();
        assert!(
            refused
                .to_string()
                .contains(concat!("This ", device!(), " is signed in already")),
            "{refused}"
        );
        *joining() = None;
        assert!(served.join().unwrap().is_empty());
    }

    #[test]
    fn unkept_claim_ends_session() {
        let _turn = turn();
        let signer = |_: &str| Ok(Some(HashSet::from([ledger::key_id().unwrap()])));
        let (address, claimed, trusted) = claimed(
            TestCertificate::own(),
            &signer,
            (false, true, false),
            |agreement, grant, session| claim_answer(agreement, &grant, &session),
        );
        assert!(claimed.unwrap_err().to_string().contains("note"));
        assert_eq!(session::kept().unwrap(), None);
        assert!(trusted.is_empty());
        // Nor does the certificate of the code stay trusted.
        assert_eq!(
            secure_storage::load_server_certificate(&address).unwrap(),
            None
        );
    }

    #[test]
    fn unrecorded_keys_stay_noted() {
        // The sign-in stays, and a start records the keys.
        let _turn = turn();
        let signer = |_: &str| Ok(Some(HashSet::from([ledger::key_id().unwrap()])));
        let (_, claimed, trusted) = claimed(
            TestCertificate::own(),
            &signer,
            (false, false, true),
            |agreement, grant, session| claim_answer(agreement, &grant, &session),
        );
        assert_eq!(claimed.unwrap(), ClaimStatus::Joined);
        assert!(session::kept().unwrap().is_some());
        assert!(trusted.is_empty());
        assert_eq!(NOTED.lock().unwrap().as_deref(), Some("pc-1"));
        let mut later = Vec::new();
        let keys = signing("pc-1", "a").keys;
        trust_left_over("pc-1", &keys, &mut |device, keys| {
            later.push((device.to_owned(), keys.clone()));
            Ok(())
        })
        .unwrap();
        assert_eq!(later, [("pc-1".to_owned(), keys.clone())]);
        // Without the sign-in, the note vouches for nothing.
        session::forget().unwrap();
        trust_left_over("pc-1", &keys, &mut |_, _| panic!("trusted")).unwrap();
    }

    #[test]
    fn slashed_code_keeps_certificate() {
        let _turn = turn();
        let certificate = TestCertificate::own();
        let pin = certificate.fingerprint.clone();
        // The PC's code names its server with a slash at the end.
        let (address, claimed, _) = claimed_after(
            |address| format!("{address}/"),
            certificate,
            &nobody,
            (false, false, false),
            |agreement, grant, session| claim_answer(agreement, &grant, &session),
        );
        assert_eq!(claimed.unwrap(), ClaimStatus::Joined);
        assert_eq!(
            session::kept_record().unwrap().unwrap().trust,
            RecordTrust::Leaf(pin)
        );
        assert_eq!(
            secure_storage::load_server_certificate(&address).unwrap(),
            None
        );
    }

    #[test]
    fn failed_join_keeps_old_certificate() {
        let _turn = turn();
        let (address, claimed, _) = claimed_after(
            |address| {
                secure_storage::store_server_certificate(address, "earlier").unwrap();
                address.to_owned()
            },
            TestCertificate::own(),
            &nobody,
            (false, true, false),
            |agreement, grant, session| claim_answer(agreement, &grant, &session),
        );
        claimed.unwrap_err();
        assert_eq!(
            secure_storage::load_server_certificate(&address)
                .unwrap()
                .as_deref(),
            Some("earlier")
        );
    }

    #[test]
    fn unheard_claim_end_told_later() {
        let _turn = turn();
        let certificate = TestCertificate::own();
        let pin = certificate.fingerprint.clone();
        let (phone, key) = (device("phone-1", "b"), AccountKey::new().unwrap());
        let (_, served) = serve_tls_for(certificate, |address| {
            let link = opened_link(address, &key, &pin);
            let (started, _) = joined_by(&link, &phone);
            *joining() = Some(PhoneLink::Joined(Box::new(started)));
            // A grant that never opens, so the phone ends the session.
            let session = json!({ "session": handed_out(&key), "grant": "never opened" });
            vec![
                ("200 OK", session.to_string()),
                (super::super::fake::NO_ANSWER, String::new()),
                ("200 OK", r#"{"success":true}"#.into()),
            ]
        });
        let mut trust = |_: &str, _: &HashSet<String>| -> Result<()> { panic!("trusted") };
        claim(&phone, &nobody, &mut |_| Ok(()), &mut trust).unwrap_err();
        // Told through the certificate of the code, which this device kept
        // nowhere.
        session::end_pending_sign_outs();
        let requests = served.join().unwrap();
        assert_eq!(requests.len(), 3);
        assert!(requests[2].head.starts_with("POST /v2/auth/logout "));
        assert_eq!(requests[2].json()["refresh_token"], "refresh");
    }

    #[test]
    fn phone_keeps_only_own_certificate() {
        let _turn = turn();
        let (certificate, authority) = TestCertificate::signed();
        let found = anchor::of_root(&authority);
        // The phone's system trusts the authority, as the PC's did, so it
        // keeps neither it nor the certificate.
        certificate::trust_authority(Some(authority));
        let (address, claimed, _) =
            claimed(certificate, &nobody, (false, false, false), handing(found));
        certificate::trust_authority(None);
        assert_eq!(claimed.unwrap(), ClaimStatus::Joined);
        assert_eq!(
            secure_storage::load_server_certificate(&address).unwrap(),
            None
        );
        assert_eq!(
            session::kept_record().unwrap().unwrap().trust,
            RecordTrust::None
        );
    }

    /// Makes the phone's own checks trust an authority of other names than
    /// the server's, as Android's know authorities, but none at home, and
    /// refuse its chain as one of an unknown issuer.
    fn phone_checks() {
        certificate::trust_authority(Some(TestCertificate::signed().1));
    }

    /// The answer to a claim whose grant hands the phone `anchor`.
    fn handing(anchor: Anchor) -> impl FnOnce(&Agreement, Grant, Value) -> String {
        move |agreement, grant, session| {
            let grant = Grant {
                anchor: Some(anchor),
                ..grant
            };
            claim_answer(agreement, &grant, &session)
        }
    }

    /// Moves the sign-in kept, with what it trusts, to the server at
    /// `address`, as the same server on another port.
    fn keep_at(address: &str) {
        let kept = session::kept_record().unwrap().unwrap();
        let stored = session::Stored {
            server: address.to_owned(),
            ..kept.stored().unwrap()
        };
        session::forget().unwrap();
        session::keep(&stored, &kept.key().unwrap(), kept.trust).unwrap();
    }

    /// How a request of the sign-in kept goes at a server that shows
    /// `certificate`. Once this device refused it, a client that trusts it
    /// asks once more, so the server ends.
    fn health_at(certificate: TestCertificate) -> Result<Value> {
        let pin = certificate.fingerprint.clone();
        let health = json!({ "service": "vaultime-api" }).to_string();
        let (address, served) = serve_tls_for(certificate, |_| vec![("200 OK", health)]);
        keep_at(&address);
        let online = Online::open().unwrap();
        let answer = online.call::<Value>(Method::GET, "/healthz", None::<&()>);
        if answer.is_err() {
            let api = Server::with_pin(&address, Some(pin)).unwrap();
            api.send::<Value>(api.request(Method::GET, "/healthz", None))
                .unwrap()
                .unwrap();
        }
        assert_eq!(served.join().unwrap().len(), 1);
        answer
    }

    #[test]
    fn phone_follows_authority_renewals() {
        let _turn = turn();
        let authority = TestAuthority::new();
        let found = anchor::of_root(&authority.root());
        phone_checks();
        let (_, claimed, _) = claimed(
            authority.leaf("127.0.0.1"),
            &nobody,
            (false, false, false),
            handing(found.clone()),
        );
        assert_eq!(claimed.unwrap(), ClaimStatus::Joined);
        assert_eq!(
            session::kept_record().unwrap().unwrap().trust,
            RecordTrust::Anchor(found)
        );
        // Each certificate it renews for the server, with a key of its own.
        for _ in 0..2 {
            health_at(authority.leaf("127.0.0.1")).unwrap();
        }
        // One of an authority set up anew asks as a changed certificate.
        let other = TestAuthority::new().leaf("127.0.0.1");
        let changed = other.fingerprint.clone();
        match health_at(other) {
            Err(VaultimeError::UntrustedCertificate {
                fingerprint,
                pinned: Some(PinnedBy::ThisDevice),
            }) => assert_eq!(fingerprint, changed),
            other => panic!("expected a changed certificate, got {other:?}"),
        }
        // One for another name stays refused without asking.
        let error = health_at(authority.leaf("localhost")).unwrap_err();
        assert!(
            !matches!(error, VaultimeError::UntrustedCertificate { .. }),
            "{error:?}"
        );
        certificate::trust_authority(None);
    }

    #[test]
    fn phone_keeps_rsa_authority() {
        // Its key waits beside the sign-in, and the phone takes the
        // certificates it renews.
        let _turn = turn();
        let rsa = TestAuthority::with_key(
            rcgen::KeyPair::generate_rsa_for(&rcgen::PKCS_RSA_SHA256, rcgen::RsaKeySize::_2048)
                .unwrap(),
        );
        let found = anchor::of_root(&rsa.root());
        phone_checks();
        let (_, claimed, _) = claimed(
            rsa.leaf("127.0.0.1"),
            &nobody,
            (false, false, false),
            handing(found.clone()),
        );
        assert_eq!(claimed.unwrap(), ClaimStatus::Joined);
        assert_eq!(
            session::kept_record().unwrap().unwrap().trust,
            RecordTrust::Anchor(found)
        );
        health_at(rsa.leaf("127.0.0.1")).unwrap();
        certificate::trust_authority(None);
    }

    #[test]
    fn lost_authority_key_asks_as_changed() {
        // The phone trusts no authority then, and each certificate the
        // authority renews asks as a changed one does.
        let _turn = turn();
        let authority = TestAuthority::new();
        phone_checks();
        let (_, claimed, _) = claimed(
            authority.leaf("127.0.0.1"),
            &nobody,
            (false, false, false),
            handing(anchor::of_root(&authority.root())),
        );
        claimed.unwrap();
        secure_storage::clear_sign_in_authority().unwrap();
        let renewed = authority.leaf("127.0.0.1");
        let changed = renewed.fingerprint.clone();
        match health_at(renewed) {
            Err(VaultimeError::UntrustedCertificate {
                fingerprint,
                pinned: Some(PinnedBy::ThisDevice),
            }) => assert_eq!(fingerprint, changed),
            other => panic!("expected a changed certificate, got {other:?}"),
        }
        certificate::trust_authority(None);
    }

    #[test]
    fn phone_keeps_leaf_without_authority() {
        // A grant without one, and one of another authority.
        let _turn = turn();
        let authority = TestAuthority::new();
        let other = anchor::of_root(&TestAuthority::new().root());
        let cases = [
            (authority.leaf("127.0.0.1"), None),
            (authority.leaf("127.0.0.1"), Some(other)),
        ];
        phone_checks();
        for (certificate, handed) in cases {
            let pin = certificate.fingerprint.clone();
            let (_, claimed, _) = claimed(
                certificate,
                &nobody,
                (false, false, false),
                move |agreement, grant, session| {
                    let grant = Grant {
                        anchor: handed,
                        ..grant
                    };
                    claim_answer(agreement, &grant, &session)
                },
            );
            assert_eq!(claimed.unwrap(), ClaimStatus::Joined);
            assert_eq!(
                session::kept_record().unwrap().unwrap().trust,
                RecordTrust::Leaf(pin)
            );
            session::forget().unwrap();
        }
        certificate::trust_authority(None);
    }

    #[test]
    fn sign_out_through_kept_authority() {
        // At a certificate the authority renewed, from its slot once the
        // server failed it.
        let _turn = turn();
        let authority = TestAuthority::new();
        let found = anchor::of_root(&authority.root());
        phone_checks();
        let (_, claimed, _) = claimed(
            authority.leaf("127.0.0.1"),
            &nobody,
            (false, false, false),
            handing(found),
        );
        claimed.unwrap();
        let failed = r#"{"error":{"message":"busy"}}"#.to_owned();
        let (address, served) = serve_tls_for(authority.leaf("127.0.0.1"), |_| {
            vec![
                ("503 Service Unavailable", failed),
                ("200 OK", r#"{"success":true}"#.into()),
            ]
        });
        keep_at(&address);
        session::forget_and_end().unwrap();
        assert_eq!(session::kept().unwrap(), None);
        session::end_pending_sign_outs();
        certificate::trust_authority(None);
        let requests = served.join().unwrap();
        assert_eq!(requests.len(), 2);
        for sent in requests {
            assert!(
                sent.head.starts_with("POST /v2/auth/logout "),
                "{}",
                sent.head
            );
            assert_eq!(sent.json()["refresh_token"], "refresh");
        }
    }

    #[test]
    fn failed_keep_ends_through_authority() {
        // A sign-out the server did not hear of keeps the authority.
        let _turn = turn();
        let authority = TestAuthority::new();
        let found = anchor::of_root(&authority.root());
        phone_checks();
        let certificate = authority.leaf("127.0.0.1");
        let pin = certificate.fingerprint.clone();
        let (phone, pc, key) = (
            device("phone-1", "b"),
            signing("pc-1", "a"),
            AccountKey::new().unwrap(),
        );
        let (_, served) = serve_tls_for(certificate, |address| {
            let link = opened_link(address, &key, &pin);
            let (started, request) = joined_by(&link, &phone);
            let (_, agreement, _) = read_request(&link, Some(&request), &pc, &nobody)
                .unwrap()
                .unwrap();
            *joining() = Some(PhoneLink::Joined(Box::new(started)));
            let grant = Grant {
                account_key: key.stored().into(),
                device_id: pc.device_id.clone(),
                ledger_keys: pc.sent_keys(),
                proofs: Vec::new(),
                anchor: Some(found.clone()),
            };
            vec![
                (
                    "200 OK",
                    claim_answer(&agreement, &grant, &handed_out(&key)),
                ),
                (super::super::fake::NO_ANSWER, String::new()),
                ("200 OK", r#"{"success":true}"#.into()),
            ]
        });
        // The store takes no record, then the sign-out's slot.
        secure_storage::fail_next(1, false);
        claim(&phone, &nobody, &mut |_| Ok(()), &mut |_, _| Ok(())).unwrap_err();
        let slot: Value =
            serde_json::from_str(&secure_storage::load_pending_sign_out(0).unwrap().unwrap())
                .unwrap();
        assert_eq!(slot["anchor"], serde_json::to_value(&found).unwrap());
        assert!(slot.get("pin").is_none(), "{slot}");
        session::end_pending_sign_outs();
        certificate::trust_authority(None);
        let requests = served.join().unwrap();
        assert_eq!(requests.len(), 3);
        assert!(requests[2].head.starts_with("POST /v2/auth/logout "));
    }

    #[test]
    fn let_go_claim_ends_through_authority() {
        // The player lets go of the code while the claim asks, and the
        // server does not hear of the sign-out at once.
        let _turn = turn();
        let authority = TestAuthority::new();
        let found = anchor::of_root(&authority.root());
        phone_checks();
        let certificate = authority.leaf("127.0.0.1");
        let pin = certificate.fingerprint.clone();
        let (phone, pc, key) = (
            device("phone-1", "b"),
            signing("pc-1", "a"),
            AccountKey::new().unwrap(),
        );
        let (_, served) = serve_tls_with(
            certificate,
            |address| {
                let link = opened_link(address, &key, &pin);
                let (started, request) = joined_by(&link, &phone);
                let (_, agreement, _) = read_request(&link, Some(&request), &pc, &nobody)
                    .unwrap()
                    .unwrap();
                *joining() = Some(PhoneLink::Joined(Box::new(started)));
                let grant = Grant {
                    account_key: key.stored().into(),
                    device_id: pc.device_id.clone(),
                    ledger_keys: pc.sent_keys(),
                    proofs: Vec::new(),
                    anchor: Some(found.clone()),
                };
                vec![
                    (
                        "200 OK",
                        claim_answer(&agreement, &grant, &handed_out(&key)),
                    ),
                    (super::super::fake::NO_ANSWER, String::new()),
                    ("200 OK", r#"{"success":true}"#.into()),
                ]
            },
            |turn| {
                if turn == 1 {
                    *JOINING.lock().unwrap() = None;
                }
            },
        );
        let mut trust = |_: &str, _: &HashSet<String>| -> Result<()> { panic!("trusted") };
        assert_eq!(
            claim(&phone, &nobody, &mut |_| Ok(()), &mut trust).unwrap(),
            ClaimStatus::Ended
        );
        let slot: Value =
            serde_json::from_str(&secure_storage::load_pending_sign_out(0).unwrap().unwrap())
                .unwrap();
        assert_eq!(slot["anchor"], serde_json::to_value(&found).unwrap());
        assert!(slot.get("pin").is_none(), "{slot}");
        session::end_pending_sign_outs();
        certificate::trust_authority(None);
        let requests = served.join().unwrap();
        assert_eq!(requests.len(), 3);
        assert!(requests[2].head.starts_with("POST /v2/auth/logout "));
        assert_eq!(session::kept().unwrap(), None);
    }

    #[test]
    fn phone_takes_code_certificate() {
        let _turn = turn();
        let (certificate, authority) = TestCertificate::signed();
        certificate::trust_authority(Some(authority));
        let (address, served) = serve_tls_for(certificate, |_| vec![("200 OK", "{}".into())]);
        // A code of a PC that saw another certificate there.
        let link = opened_link(&address, &AccountKey::new().unwrap(), &any_pin());
        read(&link.text).unwrap();
        let refused = join(&device("phone-1", "b"), "Pixel").unwrap_err();
        assert!(
            matches!(
                refused,
                VaultimeError::UntrustedCertificate {
                    pinned: Some(PinnedBy::Code),
                    ..
                }
            ),
            "{refused:?}"
        );
        // The server is one the system trusts, and answers it.
        let api = Server::new(&address).unwrap();
        api.send::<Value>(api.request(Method::GET, "/healthz", None))
            .unwrap()
            .unwrap();
        certificate::trust_authority(None);
        *joining() = None;
        assert_eq!(served.join().unwrap().len(), 1);
    }

    #[test]
    fn qr_code_names_seen_certificate() {
        let _turn = turn();
        let authority = TestAuthority::new();
        let certificate = authority.leaf("127.0.0.1");
        let pin = certificate.fingerprint.clone();
        // The PC trusts the server through an authority of its system,
        // which the grant hands the phone.
        certificate::trust_authority(Some(authority.root()));
        let expires = json!({ "expires_at": Utc::now() + TimeDelta::minutes(5) }).to_string();
        let (address, served) = serve_tls_for(certificate, |_| vec![("201 Created", expires)]);
        let online = signed_in(&address, &AccountKey::new().unwrap());
        let shown = open(&online).unwrap();
        certificate::trust_authority(None);
        let found = opened().take().unwrap().anchor;
        assert_eq!(found, Some(anchor::of_root(&authority.root())));
        let code = LinkCode::parse(&shown.text).unwrap();
        assert_eq!(code.pin(), pin);
        assert_eq!(
            secure_storage::load_server_certificate(&address).unwrap(),
            None
        );
        assert!(
            served.join().unwrap()[0]
                .head
                .starts_with("POST /v2/links ")
        );
    }

    #[test]
    fn foreign_grant_leaves_nothing() {
        // A grant for another account or device, or one that does not open.
        let _turn = turn();
        let changed = |change: fn(&mut Grant, &mut Value)| {
            move |agreement: &Agreement, mut grant: Grant, mut session: Value| {
                change(&mut grant, &mut session);
                claim_answer(agreement, &grant, &session)
            }
        };
        let answers: [ClaimAnswer; 6] = [
            // A grant that does not open.
            Box::new(|_, _, session| json!({ "session": session, "grant": "00ff" }).to_string()),
            Box::new(changed(|grant, _| {
                grant.account_key = AccountKey::new().unwrap().stored().into();
            })),
            Box::new(changed(|_, session| {
                session["account"]["id"] = json!("account-2");
            })),
            Box::new(changed(|_, session| {
                session["account"]["username"] = json!("bob");
            })),
            Box::new(changed(|_, session| {
                session["device"]["client_device_id"] = json!("phone-2");
            })),
            Box::new(changed(|grant, _| grant.device_id = "../pc-1".into())),
        ];
        for answer in answers {
            let (address, claimed, trusted) = claimed(
                TestCertificate::own(),
                &nobody,
                (true, false, false),
                answer,
            );
            let error = claimed.unwrap_err();
            assert!(error.to_string().contains("another account"), "{error}");
            assert!(trusted.is_empty());
            assert_eq!(session::kept().unwrap(), None);
            assert_eq!(
                secure_storage::load_server_certificate(&address).unwrap(),
                None
            );
        }
        // A computer that names this phone says so.
        let (_, claimed, trusted) = claimed(
            TestCertificate::own(),
            &nobody,
            (true, false, false),
            changed(|grant, _| grant.device_id = "phone-1".into()),
        );
        let error = claimed.unwrap_err();
        assert!(error.to_string().contains("named this"), "{error}");
        assert!(trusted.is_empty());
        assert_eq!(session::kept().unwrap(), None);
    }

    #[test]
    fn phone_trusts_pc_keys() {
        let _turn = turn();
        let pc_keys = signing("pc-1", "a").keys;
        // A computer this phone trusts other keys for only says it is that
        // one, as its grant carries no proof by them, so the phone joins
        // and leaves its keys for the player to confirm.
        let other = |_: &str| Ok(Some(HashSet::from(["c".repeat(64)])));
        // Seen without keys, the player vouches for it, as in a pairing.
        let unvouched = |_: &str| Ok(None);
        for (known, trusts) in [(&other as Known<'_>, false), (&unvouched, true)] {
            let (_, claimed, trusted) = claimed(
                TestCertificate::own(),
                known,
                (false, false, false),
                |agreement, grant, session| claim_answer(agreement, &grant, &session),
            );
            assert_eq!(claimed.unwrap(), ClaimStatus::Joined);
            let expected: Trusted = if trusts {
                vec![("pc-1".to_owned(), pc_keys.clone())]
            } else {
                Vec::new()
            };
            assert_eq!(trusted, expected);
            assert!(session::kept().unwrap().is_some());
            session::forget().unwrap();
        }
    }

    /// The keys a phone trusts once the PC let it in.
    fn claim_until_joined(phone: &OwnLedger) -> Vec<(String, HashSet<String>)> {
        let mut trusted = Vec::new();
        loop {
            let mut record = |device: &str, keys: &HashSet<String>| {
                trusted.push((device.to_owned(), keys.clone()));
                Ok(())
            };
            match claim(
                phone,
                &|_| Ok(Some(HashSet::new())),
                &mut |_| Ok(()),
                &mut record,
            )
            .unwrap()
            {
                ClaimStatus::Waiting => std::thread::sleep(std::time::Duration::from_millis(200)),
                ClaimStatus::Joined => return trusted,
                ClaimStatus::Ended => panic!("the link ended"),
            }
        }
    }

    /// A PC signed in to a server with its own certificate shows a code, a
    /// phone on another thread, with a credential store of its own, joins
    /// with it, and both see the same digits. Once the PC lets it in, the
    /// phone keeps a sign-in to the same account and the certificate, and
    /// each trusts the other's ledger keys. A second phone with the same
    /// code is turned away.
    #[test]
    #[ignore = "needs a running API with its own certificate and open sign-ups, set VAULTIME_E2E_API and VAULTIME_E2E_FINGERPRINT"]
    fn phone_joins_through_real_server() {
        use std::thread::{sleep, spawn};
        use std::time::Duration;

        use crate::cloud::account::{ThisDevice, sign_up};
        use crate::cloud::certificate;
        use crate::cloud::devices;

        let api = std::env::var("VAULTIME_E2E_API").unwrap();
        let fingerprint = std::env::var("VAULTIME_E2E_FINGERPRINT").unwrap();
        let name = format!("link-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        let pause = || sleep(Duration::from_millis(200));
        let own = |device: &str, key: &str| OwnLedger {
            device_id: format!("{name}-{device}"),
            current: key.repeat(64),
            keys: HashSet::from([key.repeat(64)]),
        };

        certificate::trust(&api, &fingerprint).unwrap();
        let pc = own("pc", "a");
        let device = ThisDevice {
            client_device_id: pc.device_id.clone(),
            name: Some("Desktop".into()),
        };
        sign_up(&api, &name, "e2e password, long enough", None, &device).unwrap();
        let online = Online::open().unwrap();
        let opened = open(&online).unwrap();

        let text = opened.text.clone();
        let phone = own("phone", "b");
        let phone_id = phone.device_id.clone();
        let joined = spawn(move || {
            let preview = read(&text).unwrap();
            let digits = join(&phone, "Pixel").unwrap();
            let trusted = claim_until_joined(&phone);
            let kept = session::kept().unwrap().unwrap();
            let trust = session::kept_record().unwrap().unwrap().trust;
            (preview, digits, trusted, kept, trust)
        });

        let known = |_: &str| Ok(Some(HashSet::new()));
        let mut trusted = Vec::new();
        let mut poll = || {
            let mut record = |device: &str, keys: &HashSet<String>| {
                trusted.push((device.to_owned(), keys.clone()));
                Ok(())
            };
            status(&online, &pc, &known, &mut record).unwrap()
        };
        let asking = loop {
            match poll() {
                LinkStatus::Waiting => pause(),
                asking => break asking,
            }
        };
        approve(&online, &pc).unwrap();
        loop {
            match poll() {
                LinkStatus::LettingIn { .. } => pause(),
                LinkStatus::Joined { name } => break assert_eq!(name, "Pixel"),
                other => panic!("{other:?}"),
            }
        }
        let (preview, digits, phone_trusted, kept, trust) = joined.join().unwrap();

        let text = opened.text.clone();
        let third = own("second", "c");
        let second = spawn(move || {
            read(&text).unwrap();
            join(&third, "Tablet").unwrap_err().to_string()
        });
        assert!(second.join().unwrap().contains("Another phone"));
        assert_eq!(
            poll(),
            LinkStatus::Ended {
                reason: LinkEnd::Expired
            }
        );

        assert_eq!(
            asking,
            LinkStatus::Asking {
                name: "Pixel".into(),
                digits,
                unproven: false,
            }
        );
        assert_eq!(preview.server, online.server.address());
        assert_eq!(preview.username, name);
        assert_eq!(
            trusted,
            [(phone_id.clone(), HashSet::from(["b".repeat(64)]))]
        );
        assert_eq!(
            phone_trusted,
            [(pc.device_id.clone(), HashSet::from(["a".repeat(64)]))]
        );
        assert_eq!(kept.account_id, online.account_id);
        assert_eq!(trust, RecordTrust::Leaf(fingerprint));
        let listed = devices::list(&online).unwrap();
        let joined = listed
            .iter()
            .find(|device| device.client_device_id == Tags::of(&online.key).tag(&phone_id))
            .unwrap();
        assert_eq!(joined.device_name, "Pixel");
    }
}
