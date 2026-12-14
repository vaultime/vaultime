// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The sign-in of this device as one entry of the credential store,
//! `cloud-sign-in`: its server and what it trusts there beyond the system's
//! checks, the account with its key, and the tokens of the session. Every
//! write puts the whole record and counts once the store gave it back, so
//! no step leaves part of a sign-in behind. The sign-in of 0.8, kept in two
//! entries, moves into it once.

use std::io;
use std::sync::{Mutex, MutexGuard, PoisonError};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::client::RequestId;
use super::keys::AccountKey;
use super::session::{self, Stored};
use crate::constants::{CREDENTIAL_MAX_BYTES, SIGN_IN_RECORD_VERSION};
use crate::error::{Result, VaultimeError};
use crate::secure_storage::{self, SecretText};

/// Shown for a record that does not fit one credential.
const TOO_LONG: &str = concat!(
    "this sign-in does not fit the credential store of this ",
    device!(),
    ", as its server address or account name is too long."
);

/// Shown for a record a newer Vaultime wrote.
const NEWER: &str = "the sign-in was kept by a newer Vaultime. Update Vaultime, or sign out \
    and sign in again.";

/// Held over every write of the record and over each read, which may move
/// the sign-in of 0.8 into it, so a renewal that ends late never writes
/// over a sign-out or another sign-in, and a move never over a renewal.
static WRITES: Mutex<()> = Mutex::new(());

/// The hold on the record, which its reads and writes take as proof.
pub struct Writing {
    _held: MutexGuard<'static, ()>,
}

pub fn writing() -> Writing {
    Writing {
        _held: WRITES.lock().unwrap_or_else(PoisonError::into_inner),
    }
}

/// What a sign-in trusts on its server beyond the system's checks.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trust {
    /// The system's checks alone.
    #[default]
    None,
    /// The one certificate of this fingerprint, as the player compared it
    /// or a code passed it on, for a server whose own no authority signs.
    Leaf(String),
}

impl Trust {
    /// The fingerprint of the certificate trusted, if one is.
    pub fn leaf(&self) -> Option<&str> {
        match self {
            Self::None => None,
            Self::Leaf(fingerprint) => Some(fingerprint),
        }
    }
}

/// The sign-in as the record keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    version: u32,
    pub server: String,
    pub trust: Trust,
    pub username: String,
    account_key: SecretText,
    state: State,
}

/// Where the sign-in stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum State {
    SignedIn(SignedIn),
}

/// A sign-in the server opened, with the tokens of its session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct SignedIn {
    account_id: String,
    /// The server's row of this device, which every token is bound to.
    device_id: String,
    access_token: SecretText,
    expires_at: DateTime<Utc>,
    refresh_token: SecretText,
    refresh_expires_at: DateTime<Utc>,
    /// The id of the renewal of these tokens, named before it goes and
    /// kept until its answer was written, so every send of it, also after
    /// a restart, carries the same.
    renewal: Option<RequestId>,
}

impl Record {
    /// The record of the sign-in `stored` with `key`, trusting `trust` on
    /// its server.
    pub fn signed_in(stored: &Stored, key: &AccountKey, trust: Trust) -> Self {
        Self {
            version: SIGN_IN_RECORD_VERSION,
            server: stored.server.clone(),
            trust,
            username: stored.username.clone(),
            account_key: SecretText::from(key.stored().as_str()),
            state: State::SignedIn(SignedIn {
                account_id: stored.account_id.clone(),
                device_id: stored.device_id.clone(),
                access_token: stored.access_token.clone(),
                expires_at: stored.expires_at,
                refresh_token: stored.refresh_token.clone(),
                refresh_expires_at: stored.refresh_expires_at,
                renewal: None,
            }),
        }
    }

    /// The sign-in as requests use it.
    pub fn stored(&self) -> Stored {
        let State::SignedIn(signed_in) = &self.state;
        Stored {
            server: self.server.clone(),
            account_id: signed_in.account_id.clone(),
            username: self.username.clone(),
            device_id: signed_in.device_id.clone(),
            access_token: signed_in.access_token.clone(),
            refresh_token: signed_in.refresh_token.clone(),
            expires_at: signed_in.expires_at,
            refresh_expires_at: signed_in.refresh_expires_at,
        }
    }

    pub fn key(&self) -> Result<AccountKey> {
        AccountKey::from_stored(&self.account_key)
            .ok_or_else(|| VaultimeError::Cloud("the kept sign-in holds a damaged key".into()))
    }

    /// The renewal of the tokens named ahead, if one is.
    pub fn renewal(&self) -> Option<&RequestId> {
        let State::SignedIn(signed_in) = &self.state;
        signed_in.renewal.as_ref()
    }

    /// The same sign-in with the renewal of `id` named ahead.
    #[must_use]
    pub fn renewing(&self, id: RequestId) -> Self {
        let State::SignedIn(signed_in) = &self.state;
        Self {
            state: State::SignedIn(SignedIn {
                renewal: Some(id),
                ..signed_in.clone()
            }),
            ..self.clone()
        }
    }

    /// The same sign-in with the tokens of `renewed`, whose renewal ended.
    #[must_use]
    pub fn renewed(&self, renewed: &Stored) -> Self {
        let State::SignedIn(signed_in) = &self.state;
        Self {
            state: State::SignedIn(SignedIn {
                access_token: renewed.access_token.clone(),
                expires_at: renewed.expires_at,
                refresh_token: renewed.refresh_token.clone(),
                refresh_expires_at: renewed.refresh_expires_at,
                renewal: None,
                ..signed_in.clone()
            }),
            ..self.clone()
        }
    }
}

/// The record, with the sign-in of 0.8 moved into it first when only that
/// is kept.
pub fn read(writing: &Writing) -> Result<Option<Record>> {
    match secure_storage::load_sign_in()?.map(|bytes| parse(&bytes)) {
        Some(Parsed::Reads(record)) => Ok(Some(*record)),
        Some(Parsed::Newer) => Err(VaultimeError::Cloud(NEWER.into())),
        Some(Parsed::Damaged(error)) => Err(VaultimeError::Cloud(format!(
            "the kept sign-in is damaged: {error}"
        ))),
        None => moved_from_old(writing),
    }
}

/// Whether the store keeps a sign-in that reads, which a new one never
/// takes the place of. One that does not read can be replaced, as nothing
/// could end it.
pub fn reads(writing: &Writing) -> Result<bool> {
    match secure_storage::load_sign_in()?.map(|bytes| parse(&bytes)) {
        Some(Parsed::Reads(_) | Parsed::Newer) => Ok(true),
        Some(Parsed::Damaged(_)) => Ok(false),
        None => Ok(read(writing)?.is_some()),
    }
}

/// What the bytes of a record read as.
enum Parsed {
    Reads(Box<Record>),
    /// A record in a layout of a newer Vaultime.
    Newer,
    Damaged(serde_json::Error),
}

fn parse(bytes: &[u8]) -> Parsed {
    #[derive(Deserialize)]
    struct Layout {
        version: u32,
    }
    match serde_json::from_slice::<Layout>(bytes) {
        Ok(layout) if layout.version != SIGN_IN_RECORD_VERSION => Parsed::Newer,
        Ok(_) => match serde_json::from_slice(bytes) {
            Ok(record) => Parsed::Reads(Box::new(record)),
            Err(error) => Parsed::Damaged(error),
        },
        Err(error) => Parsed::Damaged(error),
    }
}

/// Bytes up to what one credential holds, never grown, so no copy of a
/// secret is left behind unwiped.
struct Bounded(Zeroizing<Vec<u8>>);

impl io::Write for Bounded {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.0.len() + bytes.len() > CREDENTIAL_MAX_BYTES {
            return Err(io::Error::other(TOO_LONG));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Writes `record` whole. One that would not fit one credential fails
/// before the store hears of it.
pub fn write(_: &Writing, record: &Record) -> Result<()> {
    let mut bytes = Bounded(Zeroizing::new(Vec::with_capacity(CREDENTIAL_MAX_BYTES)));
    serde_json::to_writer(&mut bytes, record).map_err(|error| {
        if error.is_io() {
            VaultimeError::Invalid(TOO_LONG.into())
        } else {
            VaultimeError::Cloud(format!("failed to keep the sign-in: {error}"))
        }
    })?;
    secure_storage::store_sign_in(&bytes.0)
}

/// Deletes the record and what 0.8 kept of a sign-in, which would move in
/// again otherwise.
pub fn clear(_: &Writing) -> Result<()> {
    secure_storage::clear_sign_in()?;
    forget_old()
}

/// Deletes what 0.8 kept of a sign-in.
pub fn forget_old() -> Result<()> {
    secure_storage::clear_account_session()?;
    secure_storage::clear_account_key()
}

/// Moves the sign-in of 0.8 into the record and deletes its entries, once
/// the record reads back. A crash between leaves both, and the record wins.
fn moved_from_old(writing: &Writing) -> Result<Option<Record>> {
    let Some(json) = secure_storage::load_account_session()? else {
        return Ok(None);
    };
    // A Mac reads the entries of 0.8 only once the player let this build
    // in, so they move only in front, and the background waits.
    if cfg!(target_os = "macos") && secure_storage::is_quiet() {
        return Err(secure_storage::locked());
    }
    let old = serde_json::from_str::<Stored>(&json).ok();
    let key = match &old {
        Some(old) => secure_storage::load_account_key(&old.account_id)?
            .and_then(|stored| AccountKey::from_stored(&stored)),
        None => None,
    };
    let (Some(old), Some(key)) = (old, key) else {
        // Nothing opens a sign-in without its key, so it ends here and on
        // its server, and one that does not read could end nowhere.
        log::warn!("the sign-in of 0.8 has no key that opens it, so it ends");
        forget_old()?;
        if let Ok(old) = serde_json::from_str::<Stored>(&json) {
            session::end_on_server(
                &old.server,
                "/v2/auth/logout",
                &old.refresh_token,
                old.refresh_expires_at,
            );
        }
        return Ok(None);
    };
    // 0.8 kept the certificate by the address its sign-in names.
    let trust =
        secure_storage::load_server_certificate(&old.server)?.map_or(Trust::None, Trust::Leaf);
    let record = Record::signed_in(&old, &key, trust);
    write(writing, &record)?;
    if let Err(error) = forget_old() {
        log::warn!("the sign-in of 0.8 moved, but its entries stay for now: {error}");
    }
    Ok(Some(record))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constants::SERVER_ADDRESS_MAX_BYTES;

    /// The longest access token a server hands out: its head, its claims
    /// with three ids and two times of the most digits, and an HS256
    /// signature, each in base64url, as `ACCESS_TOKEN_MAX_CHARS` in the
    /// API's constants works it out.
    fn longest_access_token() -> String {
        let base64 = |bytes: usize| (bytes * 4).div_ceil(3);
        let digits = usize::MAX.ilog10() as usize + 1;
        let claims = r#"{"sub":"","exp":,"iat":,"sid":"","did":""}"#.len() + 3 * 36 + 2 * digits;
        let head = r#"{"typ":"JWT","alg":"HS256"}"#.len();
        "a".repeat(base64(head) + 1 + base64(claims) + 1 + base64(32))
    }

    /// A sign-in with every part at its longest and its account named by
    /// `username`.
    fn signed_in_as(username: String) -> Record {
        let start = "https://a.example/";
        let stored = Stored {
            server: format!(
                "{start}{}",
                "p".repeat(SERVER_ADDRESS_MAX_BYTES - start.len())
            ),
            account_id: "0".repeat(36),
            username,
            device_id: "0".repeat(36),
            access_token: longest_access_token().as_str().into(),
            // 32 random bytes in base64url.
            refresh_token: "r".repeat(43).as_str().into(),
            expires_at: DateTime::<Utc>::MAX_UTC,
            refresh_expires_at: DateTime::<Utc>::MAX_UTC,
        };
        let trust = Trust::Leaf(vec!["AB"; 32].join(":"));
        Record::signed_in(&stored, &AccountKey::new().unwrap(), trust)
            .renewing(RequestId::new().unwrap())
    }

    #[test]
    fn largest_record_fits() {
        // A name of 0.7 at its longest, 254 letters of four bytes each.
        let largest = signed_in_as("\u{1F600}".repeat(254));
        write(&writing(), &largest).unwrap();
        assert_eq!(read(&writing()).unwrap(), Some(largest));
    }

    #[test]
    fn too_long_record_refused() {
        // Control characters take six bytes each in JSON.
        let kept = signed_in_as("anna".into());
        write(&writing(), &kept).unwrap();
        let error = write(&writing(), &signed_in_as("\u{1}".repeat(254))).unwrap_err();
        assert!(error.to_string().contains("does not fit"), "{error}");
        assert_eq!(read(&writing()).unwrap(), Some(kept));
    }

    #[test]
    fn newer_record_stays() {
        let newer = br#"{"version":2,"anything":"else"}"#;
        secure_storage::store_sign_in(newer).unwrap();
        let error = read(&writing()).unwrap_err();
        assert!(error.to_string().contains("newer Vaultime"), "{error}");
        assert!(reads(&writing()).unwrap());
        secure_storage::store_sign_in(b"{}").unwrap();
        assert!(!reads(&writing()).unwrap());
    }
}
