// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use crate::constants::{DEVICE_KEY_FILE, DEVICE_KEYS_FILE};
use crate::error::{Result, VaultimeError};
use crate::hex;
use ed25519_dalek::SigningKey;
use log::warn;
#[cfg(test)]
use std::collections::HashMap;
use std::collections::HashSet;
use std::fs;
use std::path::Path;
#[cfg(test)]
use std::sync::OnceLock;
#[cfg(not(test))]
use std::sync::{Mutex, PoisonError};

/// Who this PC is in its ledger.
#[derive(Clone)]
pub(super) struct Identity {
    pub(super) key: SigningKey,
    /// The device id its ledger names, which a takeover changes.
    pub(super) device: String,
    /// Keys it counts as its own besides the current one: the ones it signed
    /// with before and the ones it took over.
    pub(super) own: HashSet<String>,
}

/// This PC's identity, from when its key is loaded.
#[cfg(not(test))]
static IDENTITY: Mutex<Option<Identity>> = Mutex::new(None);

/// Loads this PC's signing key from `app_dir`, or makes one on the first
/// start, and remembers the device id its ledger names. Backups leave the
/// key file out, so the key stays on this PC. A damaged file is set aside
/// for a new key, and the ledger goes on under that one. Its older entries
/// stay checkable, as each names the key it was signed with.
pub fn load_key(app_dir: &Path, device_id: &str) -> Result<()> {
    let path = app_dir.join(DEVICE_KEY_FILE);
    let saved = match fs::read_to_string(&path) {
        Ok(saved) => Some(saved),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(VaultimeError::Integrity(format!(
                "failed to read {}: {error}",
                path.display()
            )));
        }
    };
    let parsed = saved.as_deref().and_then(|saved| {
        hex::decode(saved.trim()).and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
    });
    let seed = if let Some(seed) = parsed {
        seed
    } else {
        if saved.is_some() {
            let aside = path.with_extension("damaged");
            warn!(
                "{} is damaged, set aside as {}",
                path.display(),
                aside.display()
            );
            fs::rename(&path, &aside).map_err(|error| {
                VaultimeError::Integrity(format!("failed to set {} aside: {error}", path.display()))
            })?;
        }
        let seed = random_seed()?;
        write_private(&path, &hex::encode(&seed))?;
        seed
    };
    let key = SigningKey::from_bytes(&seed);
    let own = remember_own_key(app_dir, &key)?;
    install(Identity {
        key,
        device: device_id.to_owned(),
        own,
    });
    Ok(())
}

/// Adds the public half of `key` to the list of keys this PC has signed
/// with, and returns that list.
fn remember_own_key(app_dir: &Path, key: &SigningKey) -> Result<HashSet<String>> {
    let path = app_dir.join(DEVICE_KEYS_FILE);
    let listed = match fs::read_to_string(&path) {
        Ok(listed) => listed,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => {
            return Err(VaultimeError::Integrity(format!(
                "failed to read {}: {error}",
                path.display()
            )));
        }
    };
    let mut keys: HashSet<String> = listed
        .lines()
        .map(str::trim)
        .filter(|line| hex::decode(line).is_some_and(|bytes| bytes.len() == 32))
        .map(str::to_owned)
        .collect();
    let current = hex::encode(key.verifying_key().as_bytes());
    if keys.insert(current.clone()) {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|error| {
                VaultimeError::Integrity(format!("failed to open {}: {error}", path.display()))
            })?;
        std::io::Write::write_all(&mut file, format!("{current}\n").as_bytes()).map_err(
            |error| {
                VaultimeError::Integrity(format!("failed to write {}: {error}", path.display()))
            },
        )?;
    }
    Ok(keys)
}

fn random_seed() -> Result<[u8; 32]> {
    let mut seed = [0; 32];
    getrandom::fill(&mut seed)
        .map_err(|error| VaultimeError::Integrity(format!("no randomness for a key: {error}")))?;
    Ok(seed)
}

fn write_private(path: &Path, contents: &str) -> Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path).map_err(|error| {
        VaultimeError::Integrity(format!("failed to create {}: {error}", path.display()))
    })?;
    std::io::Write::write_all(&mut file, contents.as_bytes()).map_err(|error| {
        VaultimeError::Integrity(format!("failed to write {}: {error}", path.display()))
    })
}

/// Runs `f` on this PC's identity.
#[cfg(not(test))]
fn with_identity<T>(f: impl FnOnce(&mut Identity) -> T) -> Result<T> {
    let mut held = IDENTITY.lock().unwrap_or_else(PoisonError::into_inner);
    let identity = held
        .as_mut()
        .ok_or_else(|| VaultimeError::Integrity("this PC's ledger key is not loaded".into()))?;
    Ok(f(identity))
}

#[cfg(not(test))]
pub(super) fn install(identity: Identity) {
    *IDENTITY.lock().unwrap_or_else(PoisonError::into_inner) = Some(identity);
}

#[cfg(test)]
thread_local! {
    /// The PC a test acts as, so one test can play several PCs.
    static TEST_PC: std::cell::RefCell<Option<(SigningKey, String)>> =
        const { std::cell::RefCell::new(None) };
    /// Each PC a test played, by its key, as takeovers left it.
    static TEST_IDENTITIES: std::cell::RefCell<HashMap<String, Identity>> =
        std::cell::RefCell::new(HashMap::new());
}

/// The key of the PC tests share unless they act as one of their own.
#[cfg(test)]
static SHARED_TEST_KEY: OnceLock<SigningKey> = OnceLock::new();

/// Runs `f` on the identity of the PC this test thread acts as.
#[cfg(test)]
fn with_identity<T>(f: impl FnOnce(&mut Identity) -> T) -> Result<T> {
    let (key, device) = TEST_PC.with(|pc| pc.borrow().clone()).unwrap_or_else(|| {
        let key = SHARED_TEST_KEY.get_or_init(|| SigningKey::from_bytes(&random_seed().unwrap()));
        (key.clone(), "test-pc".to_owned())
    });
    TEST_IDENTITIES.with(|identities| {
        let mut identities = identities.borrow_mut();
        let identity = identities
            .entry(hex::encode(key.verifying_key().as_bytes()))
            .or_insert_with(|| Identity {
                key,
                device,
                own: HashSet::new(),
            });
        Ok(f(identity))
    })
}

/// A test thread that loads a key acts as that PC from then on.
#[cfg(test)]
pub(super) fn install(identity: Identity) {
    let pc = (identity.key.clone(), identity.device.clone());
    TEST_IDENTITIES.with(|identities| {
        identities.borrow_mut().insert(
            hex::encode(identity.key.verifying_key().as_bytes()),
            identity,
        );
    });
    act_as(Some(&pc));
}

/// A PC for tests, with a key of its own.
#[cfg(test)]
pub(crate) fn test_pc(device_id: &str) -> (SigningKey, String) {
    (
        SigningKey::from_bytes(&random_seed().unwrap()),
        device_id.to_owned(),
    )
}

/// Makes this thread act as `pc`, or as the shared test PC again.
#[cfg(test)]
pub(crate) fn act_as(pc: Option<&(SigningKey, String)>) {
    TEST_PC.with(|current| *current.borrow_mut() = pc.cloned());
}

/// This PC's signing key and device id.
pub(super) fn identity() -> Result<(SigningKey, String)> {
    with_identity(|identity| (identity.key.clone(), identity.device.clone()))
}

/// Signs `message` with this PC's key, as a backup tells the server where
/// it brings the PC's ledger. Returns the key's id and the signature in hex.
pub(crate) fn sign(message: &[u8]) -> Result<(String, String)> {
    use ed25519_dalek::Signer;
    let (key, _) = identity()?;
    Ok((
        hex::encode(key.verifying_key().as_bytes()),
        hex::encode(&key.sign(message).to_bytes()),
    ))
}

/// This PC's public key in hex, which names its ledger.
pub fn key_id() -> Result<String> {
    Ok(hex::encode(identity()?.0.verifying_key().as_bytes()))
}

/// Every key this PC counts as its own: the ones it has signed with, the
/// current one included, and the ones it took over.
pub(crate) fn own_keys() -> Result<HashSet<String>> {
    with_identity(|identity| {
        let mut keys = identity.own.clone();
        keys.insert(hex::encode(identity.key.verifying_key().as_bytes()));
        keys
    })
}

/// The device id this PC's ledger names.
pub fn this_device() -> Result<String> {
    Ok(identity()?.1)
}

/// Makes this PC continue as `device_id`, counting `keys` as its own too,
/// for as long as this process runs. Returns what it was before.
pub(super) fn switch_identity(
    device_id: &str,
    keys: &HashSet<String>,
) -> Result<(String, HashSet<String>)> {
    with_identity(|identity| {
        let before = (identity.device.clone(), identity.own.clone());
        identity.own.extend(keys.iter().cloned());
        device_id.clone_into(&mut identity.device);
        before
    })
}

pub(super) fn restore_identity(before: (String, HashSet<String>)) {
    let _ = with_identity(|identity| (identity.device, identity.own) = before);
}
