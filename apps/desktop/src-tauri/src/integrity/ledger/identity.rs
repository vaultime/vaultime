// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::binding::{self, Binding, Kept};
use crate::backup::{sync_dir, sync_written};
use crate::constants::{
    DEVICE_KEY_BINDING_FILE, DEVICE_KEY_FILE, DEVICE_KEY_PASSING_FILE, DEVICE_KEY_PREVIOUS_FILE,
    DEVICE_KEYS_FILE,
};
use crate::error::{Result, VaultimeError};
use crate::hex;
use crate::secure_storage;
use ed25519_dalek::SigningKey;
use log::warn;
use rusqlite::Connection;
#[cfg(test)]
use std::collections::HashMap;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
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
    /// Earlier keys whose private halves it keeps for a handover.
    pub(super) previous: Vec<SigningKey>,
    /// The data folder its key files are in, unknown to a test PC.
    pub(super) app_dir: Option<PathBuf>,
    /// Whether a key file was there when the key loaded, or its ledger
    /// began since, so a ledger without entries was emptied.
    pub(super) key_before: bool,
    /// Whether the key was made where no key file was and waits under its
    /// passing name, see `load_key`, so a start that stops before its
    /// ledger began can drop it again.
    pub(super) made_now: bool,
}

/// This PC's identity, from when its key is loaded.
#[cfg(not(test))]
static IDENTITY: Mutex<Option<Identity>> = Mutex::new(None);

/// Loads this PC's signing key from `app_dir`, or makes one on the first
/// start, and remembers the device id its ledger names. Backups leave the
/// key file out, so the key stays on this PC. A damaged file is set aside
/// for a new key, and the ledger goes on under that one. Its older entries
/// stay checkable, as each names the key it was signed with.
///
/// A first start's key waits under its passing name until the ledger's
/// first entry under it committed, see `note_began`, so a start that went
/// down in between leaves no key file that reads as an emptied ledger. The
/// next start goes on with that key: it signed nothing that stayed, or its
/// first entry committed and only the move went down, which this start
/// finishes.
pub fn load_key(app_dir: &Path, device_id: &str) -> Result<()> {
    let path = app_dir.join(DEVICE_KEY_FILE);
    let passing = app_dir.join(DEVICE_KEY_PASSING_FILE);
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
    let parsed = saved.as_deref().and_then(parse_seed);
    let key_before = saved.is_some();
    let seed = if let Some(seed) = parsed {
        // A key left under its passing name was replaced since, see `NewKey`.
        if let Err(error) = fs::remove_file(&passing)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            warn!("{} stays: {error}", passing.display());
        }
        seed
    } else if !key_before {
        if let Some(seed) = read_optional(&passing)?.as_deref().and_then(parse_seed) {
            seed
        } else {
            let seed = random_seed()?;
            replace_private(&passing, &hex::encode(&seed))?;
            seed
        }
    } else {
        let aside = path.with_extension("damaged");
        warn!(
            "{} is damaged, set aside as {}",
            path.display(),
            aside.display()
        );
        crate::backup::move_durably(&path, &aside).map_err(|error| {
            VaultimeError::Integrity(format!("failed to set {} aside: {error}", path.display()))
        })?;
        let seed = random_seed()?;
        replace_private(&path, &hex::encode(&seed))?;
        seed
    };
    let key = SigningKey::from_bytes(&seed);
    let current = hex::encode(key.verifying_key().as_bytes());
    // A key under its passing name is listed once it is in place.
    let own = if key_before {
        list_own_keys(app_dir, [current])?
    } else {
        let mut own = list_own_keys(app_dir, [])?;
        own.insert(current);
        own
    };
    let previous = read_previous(app_dir)?;
    keep_in_store(app_dir, &key, &previous);
    install(Identity {
        key,
        device: device_id.to_owned(),
        own,
        previous,
        app_dir: Some(app_dir.to_owned()),
        key_before,
        made_now: !key_before,
    });
    Ok(())
}

/// Keeps this PC's keys in the credential store too, `key` and the earlier
/// `previous`, and names them in the binding with the marker of this
/// machine. A store that does not take them quietly leaves them in their
/// files, which a later start moves. A key that a step went down keeping
/// leaves the store, unless it is one of these.
fn keep_in_store(app_dir: &Path, key: &SigningKey, previous: &[SigningKey]) {
    let current = public_of(key);
    let earlier = earlier_keys(previous, &current);
    let found = binding::read(app_dir).unwrap_or_else(|error| {
        warn!("the key binding is written again: {error}");
        None
    });
    let pending = found
        .as_ref()
        .and_then(|found| found.pending.clone())
        .filter(|pending| *pending != current && !earlier.contains(pending))
        .filter(|pending| {
            secure_storage::quietly(|| secure_storage::clear_ledger_key(pending))
                .inspect_err(|error| warn!("a key left in the store stays for now: {error}"))
                .is_err()
        });
    let marker = binding::marker(&current);
    let kept_already = found.as_ref().is_some_and(|found| {
        found.current == current
            && found.earlier == earlier
            && found.kept == Kept::Store
            && found.marker == marker
            && found.pending == pending
    });
    if kept_already {
        return;
    }
    let stored = secure_storage::quietly(|| {
        std::iter::once(key)
            .chain(previous)
            .try_for_each(store_seed)
    });
    if let Err(error) = &stored {
        warn!("the ledger keys stay in their files for now: {error}");
    }
    let written = binding::write(
        app_dir,
        &Binding {
            current,
            earlier,
            marker,
            kept: if stored.is_ok() {
                Kept::Store
            } else {
                Kept::File
            },
            pending,
        },
    );
    if let Err(error) = written {
        warn!("the key binding is written at the next start: {error}");
    }
}

/// Keeps the seed of `key` in the credential store and reads it back, so
/// a store that took it holds it.
fn store_seed(key: &SigningKey) -> Result<()> {
    let public = public_of(key);
    let seed = hex::encode(&key.to_bytes());
    secure_storage::store_ledger_key(&public, &seed)?;
    if secure_storage::load_ledger_key(&public)?.as_deref() == Some(seed.as_str()) {
        Ok(())
    } else {
        Err(VaultimeError::Integrity(
            "the credential store did not keep the ledger key".into(),
        ))
    }
}

/// The public halves of `previous`, oldest first, without `current` and
/// without repeats.
fn earlier_keys(previous: &[SigningKey], current: &str) -> Vec<String> {
    let mut earlier: Vec<String> = Vec::new();
    for key in previous.iter().map(public_of) {
        if key != current && !earlier.contains(&key) {
            earlier.push(key);
        }
    }
    earlier
}

fn public_of(key: &SigningKey) -> String {
    hex::encode(key.verifying_key().as_bytes())
}

/// The seed a key file holds in hex, if it reads.
fn parse_seed(saved: &str) -> Option<[u8; 32]> {
    hex::decode(saved.trim()).and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
}

/// Whether this PC had a key before this start or its ledger began since,
/// so a ledger without entries was emptied.
pub(super) fn key_before() -> Result<bool> {
    with_identity(|identity| identity.key_before)
}

/// The data folder this PC's key files are in, unknown to a test PC.
pub(super) fn app_dir() -> Result<Option<PathBuf>> {
    with_identity(|identity| identity.app_dir.clone())
}

/// Notes that this PC's ledger began, see `key_before`, once its first
/// entry committed, and moves a key that waits under its passing name in
/// place. Should the move fail, the key stays there, safe on the disk, and
/// the next start moves it, see `load_key`.
pub(crate) fn note_began() -> Result<()> {
    let waiting = with_identity(|identity| {
        identity.key_before = true;
        let made_now = std::mem::take(&mut identity.made_now);
        let key = hex::encode(identity.key.verifying_key().as_bytes());
        identity
            .app_dir
            .clone()
            .filter(|_| made_now)
            .map(|dir| (dir, key))
    })?;
    if let Some((app_dir, key)) = waiting {
        let passing = app_dir.join(DEVICE_KEY_PASSING_FILE);
        if let Err(error) = crate::backup::move_durably(&passing, &app_dir.join(DEVICE_KEY_FILE)) {
            warn!(
                "the ledger key stays as {} until the next start: {error}",
                passing.display()
            );
        } else if let Err(error) = list_own_keys(&app_dir, [key]) {
            warn!("the ledger key is listed as this PC's own at the next start: {error}");
        }
    }
    Ok(())
}

/// Drops the key this start made where no key file was, as a start that
/// stops before its ledger began signed nothing with it, so the next start
/// makes its own and still begins the ledger with the sessions it finds. A
/// key whose first entry committed at an earlier start stays.
pub(crate) fn drop_key_made_now(conn: &Connection) -> Result<()> {
    let (app_dir, key) = with_identity(|identity| {
        let key = hex::encode(identity.key.verifying_key().as_bytes());
        (identity.app_dir.clone().filter(|_| identity.made_now), key)
    })?;
    if super::tail(conn, &key)?.is_some() {
        return Ok(());
    }
    match app_dir {
        Some(app_dir) => {
            let path = app_dir.join(DEVICE_KEY_PASSING_FILE);
            fs::remove_file(&path)
                .and_then(|()| sync_dir(&app_dir))
                .map_err(|error| {
                    VaultimeError::Integrity(format!(
                        "failed to remove {}: {error}",
                        path.display()
                    ))
                })?;
            // The next start keeps its own key, so this one leaves the store.
            binding::remove(&app_dir)?;
            if let Err(error) = secure_storage::quietly(|| secure_storage::clear_ledger_key(&key)) {
                warn!("the dropped key stays in the credential store: {error}");
            }
            Ok(())
        }
        None => Ok(()),
    }
}

/// The earlier keys kept next to the key file, a seed in hex a line.
fn read_previous(app_dir: &Path) -> Result<Vec<SigningKey>> {
    let listed = read_optional(&app_dir.join(DEVICE_KEY_PREVIOUS_FILE))?.unwrap_or_default();
    Ok(listed
        .lines()
        .filter_map(|line| hex::decode(line.trim()))
        .filter_map(|bytes| <[u8; 32]>::try_from(bytes).ok())
        .map(|seed| SigningKey::from_bytes(&seed))
        .collect())
}

fn read_optional(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(contents) => Ok(Some(contents)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(VaultimeError::Integrity(format!(
            "failed to read {}: {error}",
            path.display()
        ))),
    }
}

/// Replaces a file only this user may read, so a crash or a power cut
/// leaves either the old contents or the new ones, both on the disk.
fn replace_private(path: &Path, contents: &str) -> Result<()> {
    let mut staged = path.as_os_str().to_owned();
    staged.push(".new");
    let staged = PathBuf::from(staged);
    let _ = fs::remove_file(&staged);
    write_private(&staged, contents)?;
    crate::backup::move_durably(&staged, path).map_err(|error| {
        VaultimeError::Integrity(format!("failed to write {}: {error}", path.display()))
    })
}

/// Adds `keys`, public keys in hex, to the list of keys this PC counts as
/// its own, and returns that list.
fn list_own_keys(
    app_dir: &Path,
    keys: impl IntoIterator<Item = String>,
) -> Result<HashSet<String>> {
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
    let mut listed_keys: HashSet<String> = listed
        .lines()
        .map(str::trim)
        .filter(|line| hex::decode(line).is_some_and(|bytes| bytes.len() == 32))
        .map(str::to_owned)
        .collect();
    let mut contents = listed;
    let mut added = false;
    for key in keys {
        if listed_keys.insert(key.clone()) {
            if !contents.is_empty() && !contents.ends_with('\n') {
                contents.push('\n');
            }
            contents.push_str(&key);
            contents.push('\n');
            added = true;
        }
    }
    // Written whole, never appended to, so a power cut cannot cut it short.
    if added {
        super::lifecycle::replace_file(&path, &contents).map_err(|error| {
            VaultimeError::Integrity(format!("failed to write {}: {error}", path.display()))
        })?;
    }
    Ok(listed_keys)
}

/// Counts `keys` as this PC's own from now on, and lists those
/// `device-keys` lacks there, so the next start counts them too.
pub(super) fn add_own_keys(keys: &HashSet<String>) -> Result<()> {
    let (new, app_dir) = with_identity(|identity| {
        let new: Vec<String> = keys
            .iter()
            .filter(|key| !identity.own.contains(*key))
            .cloned()
            .collect();
        identity.own.extend(new.iter().cloned());
        (new, identity.app_dir.clone())
    })?;
    match app_dir {
        Some(app_dir) if !new.is_empty() => list_own_keys(&app_dir, new).map(drop),
        _ => Ok(()),
    }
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
    std::io::Write::write_all(&mut file, contents.as_bytes())
        .and_then(|()| sync_written(&file))
        .map_err(|error| {
            VaultimeError::Integrity(format!("failed to write {}: {error}", path.display()))
        })
}

/// Runs `f` on this PC's identity.
#[cfg(not(test))]
fn with_identity<T>(f: impl FnOnce(&mut Identity) -> T) -> Result<T> {
    let mut held = IDENTITY.lock().unwrap_or_else(PoisonError::into_inner);
    let identity = held.as_mut().ok_or_else(|| {
        VaultimeError::Integrity(concat!("this ", device!(), "'s ledger key is not loaded").into())
    })?;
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
                previous: Vec::new(),
                app_dir: None,
                key_before: false,
                made_now: false,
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

/// The PC this test thread acts as, for another thread to act as it too.
#[cfg(test)]
pub(crate) fn acting_as() -> (SigningKey, String) {
    identity().unwrap()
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

/// Signs `message` with `key_id`, an earlier key of this PC it still keeps,
/// as when that key hands the PC's ledger on the server over. None when it
/// keeps no such key.
pub(crate) fn sign_as(key_id: &str, message: &[u8]) -> Result<Option<String>> {
    use ed25519_dalek::Signer;
    with_identity(|identity| {
        identity
            .previous
            .iter()
            .find(|key| hex::encode(key.verifying_key().as_bytes()).eq_ignore_ascii_case(key_id))
            .map(|key| hex::encode(&key.sign(message).to_bytes()))
    })
}

/// The public keys of the earlier keys this PC keeps for a handover.
pub(super) fn kept_keys() -> Result<HashSet<String>> {
    with_identity(|identity| {
        identity
            .previous
            .iter()
            .map(|key| hex::encode(key.verifying_key().as_bytes()))
            .collect()
    })
}

/// Signs `message` with this PC's key and every earlier key it keeps, as
/// a claim to be this PC does. Returns each key's id with its signature in
/// hex.
pub(crate) fn sign_all(message: &[u8]) -> Result<Vec<(String, String)>> {
    use ed25519_dalek::Signer;
    with_identity(|identity| {
        let current = identity.key.verifying_key();
        // A step that made a new key and went down kept that key as well.
        std::iter::once(&identity.key)
            .chain(
                identity
                    .previous
                    .iter()
                    .filter(|key| key.verifying_key() != current),
            )
            .map(|key| {
                (
                    hex::encode(key.verifying_key().as_bytes()),
                    hex::encode(&key.sign(message).to_bytes()),
                )
            })
            .collect()
    })
}

/// The key this PC kept last for a handover, with its signature that hands
/// `device`'s ledger over to the current key, unless `handed_over` names it.
///
/// Of the kept keys no ledger holds the handover of, it is the newest one
/// whose ledger `has_ledger` finds, the key that signed last, as when the
/// step that made a new key went down more than once. When this PC's own
/// ledgers are all `gone`, it is the oldest, whose ledger went and the keys
/// after which never began.
pub(super) fn pending_handover(
    device: &str,
    handed_over: &HashSet<String>,
    has_ledger: impl Fn(&str) -> Result<bool>,
    gone: bool,
) -> Result<Option<(String, String)>> {
    use ed25519_dalek::Signer;
    with_identity(|identity| {
        let current = identity.key.verifying_key();
        let waiting: Vec<(&SigningKey, String)> = identity
            .previous
            .iter()
            .filter(|key| key.verifying_key() != current)
            .map(|key| (key, hex::encode(key.verifying_key().as_bytes())))
            .filter(|(_, key)| !handed_over.contains(key))
            .collect();
        let mut chosen = None;
        for (key, id) in waiting.iter().rev() {
            if has_ledger(id)? {
                chosen = Some((*key, id));
                break;
            }
        }
        let oldest = waiting.first().filter(|_| gone).map(|(key, id)| (*key, id));
        let Some((old, old_key)) = chosen.or(oldest) else {
            return Ok(None);
        };
        let message = handover_message(device, &hex::encode(current.as_bytes()));
        Ok(Some((
            old_key.clone(),
            hex::encode(&old.sign(message.as_bytes()).to_bytes()),
        )))
    })?
}

/// What an earlier key signs to hand `device`'s ledger over to `new_key`.
pub(super) fn handover_message(device: &str, new_key: &str) -> String {
    format!("vaultime ledger handover v1\n{device}\n{new_key}")
}

/// A new key for this PC, which every restore starts, so its ledger begins a
/// new chain where the restored copy of the old one would step back. The old
/// key stays one of its own and is kept to hand over to the new one. Dropped
/// before `keep`, it puts the key and its files back as they were.
pub(crate) struct NewKey {
    /// The key it replaced, the keys counted as own then and whether that
    /// key waited under its passing name.
    before: Option<(SigningKey, HashSet<String>, bool)>,
    written: Vec<(PathBuf, Option<String>)>,
    /// The public half of the new key once the credential store holds it.
    stored: Option<String>,
}

impl NewKey {
    /// Makes this PC sign with a new key from now on.
    pub(crate) fn begin() -> Result<Self> {
        let new = SigningKey::from_bytes(&random_seed()?);
        let before = with_identity(|identity| {
            let old = std::mem::replace(&mut identity.key, new);
            let own = identity.own.clone();
            identity
                .own
                .insert(hex::encode(old.verifying_key().as_bytes()));
            identity.previous.push(old.clone());
            // The new key goes straight in place.
            (old, own, std::mem::take(&mut identity.made_now))
        })?;
        Ok(Self {
            before: Some(before),
            written: Vec::new(),
            stored: None,
        })
    }

    /// The old key's id and its signature that hands `device`'s ledger over
    /// to the new key, for the new ledger's first entry.
    pub(crate) fn handover(&self, device: &str) -> Result<(String, String)> {
        use ed25519_dalek::Signer;
        let (old, ..) = self
            .before
            .as_ref()
            .ok_or_else(|| VaultimeError::Integrity("the new key is kept already".into()))?;
        let message = handover_message(device, &key_id()?);
        Ok((
            hex::encode(old.verifying_key().as_bytes()),
            hex::encode(&old.sign(message.as_bytes()).to_bytes()),
        ))
    }

    /// Writes the new key next to the database and into the credential
    /// store and keeps the old one's seed, so the next start signs with the
    /// new key and can still hand over. The binding names the new key
    /// pending first, so a start after a crash takes it out of the store
    /// again unless it became the current one.
    pub(crate) fn write_files(&mut self, app_dir: &Path) -> Result<()> {
        let old = self
            .before
            .as_ref()
            .map(|(old, ..)| old.clone())
            .ok_or_else(|| VaultimeError::Integrity("the new key is kept already".into()))?;
        let new = identity()?.0;
        let (old_public, new_public) = (public_of(&old), public_of(&new));
        let binding_path = app_dir.join(DEVICE_KEY_BINDING_FILE);
        self.written
            .push((binding_path.clone(), read_optional(&binding_path)?));
        let found = binding::read(app_dir)?;
        let mut binding = found.clone().unwrap_or_else(|| Binding {
            current: old_public.clone(),
            earlier: Vec::new(),
            marker: binding::marker(&old_public),
            kept: Kept::File,
            pending: None,
        });
        binding.pending = Some(new_public.clone());
        binding::write(app_dir, &binding)?;
        match store_seed(&new) {
            Ok(()) => self.stored = Some(new_public.clone()),
            Err(error) => warn!("the new ledger key stays in its file for now: {error}"),
        }
        // The old seed first: a start that finds the new key finds it kept.
        let previous_path = app_dir.join(DEVICE_KEY_PREVIOUS_FILE);
        let listed = read_optional(&previous_path)?;
        let mut previous = listed.clone().unwrap_or_default();
        if !previous.is_empty() && !previous.ends_with('\n') {
            previous.push('\n');
        }
        previous.push_str(&hex::encode(&old.to_bytes()));
        previous.push('\n');
        self.written.push((previous_path.clone(), listed));
        replace_private(&previous_path, &previous)?;
        let keys_path = app_dir.join(DEVICE_KEYS_FILE);
        self.written
            .push((keys_path.clone(), read_optional(&keys_path)?));
        list_own_keys(
            app_dir,
            [&old, &new].map(|key| hex::encode(key.verifying_key().as_bytes())),
        )?;
        let key_path = app_dir.join(DEVICE_KEY_FILE);
        self.written
            .push((key_path.clone(), read_optional(&key_path)?));
        replace_private(&key_path, &hex::encode(&new.to_bytes()))?;
        if !binding.earlier.contains(&old_public) {
            binding.earlier.push(old_public);
        }
        binding.earlier.retain(|key| *key != new_public);
        // The earlier keys are in the store only where the old one was.
        let kept_before = found.is_some_and(|found| found.kept == Kept::Store);
        binding.kept = if kept_before && self.stored.is_some() {
            Kept::Store
        } else {
            Kept::File
        };
        binding.marker = binding::marker(&new_public);
        binding.current = new_public;
        binding.pending = None;
        binding::write(app_dir, &binding)
    }

    /// Keeps the new key.
    pub(crate) fn keep(mut self) {
        self.before = None;
        self.written.clear();
        self.stored = None;
    }
}

impl Drop for NewKey {
    fn drop(&mut self) {
        let old_public = self.before.as_ref().map(|(old, ..)| public_of(old));
        if let Some((old, own, made_now)) = self.before.take() {
            let _ = with_identity(|identity| {
                identity
                    .previous
                    .retain(|key| key.verifying_key() != old.verifying_key());
                identity.key = old;
                identity.own = own;
                identity.made_now = made_now;
            });
        }
        // An entry that stays is named pending, so a later start removes it.
        let stays = self.stored.take().filter(|public| {
            secure_storage::clear_ledger_key(public)
                .inspect_err(|error| warn!("the new key stays in the store for now: {error}"))
                .is_err()
        });
        for (path, mut previous) in self.written.drain(..).rev() {
            if let (Some(public), Some(old)) = (&stays, &old_public)
                && path.ends_with(DEVICE_KEY_BINDING_FILE)
            {
                previous = naming_pending(previous.as_deref(), old, public).or(previous);
            }
            let undone = match previous {
                Some(contents) => replace_private(&path, &contents),
                None => fs::remove_file(&path)
                    .and_then(|()| path.parent().map_or(Ok(()), sync_dir))
                    .map_err(|error| {
                        VaultimeError::Integrity(format!("{}: {error}", path.display()))
                    }),
            };
            if let Err(error) = undone {
                warn!("could not put {} back: {error}", path.display());
            }
        }
    }
}

/// The binding to put back after a new key's entry stayed in the store:
/// the one from `before`, or one of the `old` key, naming that entry
/// `pending`. None when the one from before does not read.
fn naming_pending(before: Option<&str>, old: &str, pending: &str) -> Option<String> {
    let mut binding = match before {
        Some(text) => serde_json::from_str::<Binding>(text).ok()?,
        None => Binding {
            current: old.to_owned(),
            earlier: Vec::new(),
            marker: binding::marker(old),
            kept: Kept::File,
            pending: None,
        },
    };
    binding.pending = Some(pending.to_owned());
    serde_json::to_string_pretty(&binding).ok()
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

/// The keys this PC signed with, from its first to the one it signs with
/// now, as each restore handed its ledger over to the next. The kept keys
/// come in the order they were kept, and the current one last, also when a
/// step that made it went down and kept it too, or while it waits under its
/// passing name. Keys it counts as its own without their seeds, as ones it
/// took over or found only in a ledger, are older than all of these and in
/// no line.
pub(crate) fn key_line() -> Result<Vec<String>> {
    with_identity(|identity| {
        let current = identity.key.verifying_key();
        identity
            .previous
            .iter()
            .filter(|key| key.verifying_key() != current)
            .chain(std::iter::once(&identity.key))
            .map(|key| hex::encode(key.verifying_key().as_bytes()))
            .collect()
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

#[cfg(test)]
mod key_line_tests {
    use super::*;

    #[test]
    fn current_key_ends_line() {
        act_as(Some(&test_pc("line")));
        let first = key_id().unwrap();
        let step = NewKey::begin().unwrap();
        let second = key_id().unwrap();
        assert_eq!(key_line().unwrap(), [first.clone(), second.clone()]);
        // A step that went down kept the key it made as well.
        with_identity(|identity| identity.previous.insert(0, identity.key.clone())).unwrap();
        assert_eq!(key_line().unwrap(), [first, second]);
        drop(step);
        act_as(None);
    }
}

#[cfg(test)]
mod store_tests {
    use super::*;
    use crate::test_support::scratch;

    fn stored(key: &SigningKey) -> Option<String> {
        secure_storage::load_ledger_key(&public_of(key)).unwrap()
    }

    fn seed_of(key: &SigningKey) -> String {
        hex::encode(&key.to_bytes())
    }

    /// A data folder whose key file holds a key, and the earlier ones.
    fn folder(earlier: &[&SigningKey]) -> (crate::test_support::Scratch, SigningKey) {
        let dir = scratch("store");
        fs::create_dir_all(&dir).unwrap();
        let key = test_pc("store").0;
        fs::write(dir.join(DEVICE_KEY_FILE), seed_of(&key)).unwrap();
        let previous: String = earlier.iter().map(|key| seed_of(key) + "\n").collect();
        if !previous.is_empty() {
            fs::write(dir.join(DEVICE_KEY_PREVIOUS_FILE), previous).unwrap();
        }
        (dir, key)
    }

    fn bound(dir: &Path) -> Binding {
        binding::read(dir).unwrap().unwrap()
    }

    #[test]
    fn keys_copied_into_store() {
        let old = test_pc("old").0;
        let (dir, key) = folder(&[&old]);
        load_key(&dir, "pc").unwrap();
        assert_eq!(stored(&key), Some(seed_of(&key)));
        assert_eq!(stored(&old), Some(seed_of(&old)));
        let found = bound(&dir);
        assert_eq!(found.current, public_of(&key));
        assert_eq!(found.earlier, [public_of(&old)]);
        assert_eq!(found.kept, Kept::Store);
        assert_eq!(found.marker, binding::marker(&public_of(&key)));
        // The key file stays.
        assert!(dir.join(DEVICE_KEY_FILE).exists());
        act_as(None);
    }

    #[test]
    fn locked_store_keeps_file() {
        let (dir, key) = folder(&[]);
        secure_storage::lock_quietly(true);
        load_key(&dir, "pc").unwrap();
        assert_eq!(bound(&dir).kept, Kept::File);
        assert_eq!(stored(&key), None);
        // A later start whose store is open moves the key in.
        secure_storage::lock_quietly(false);
        load_key(&dir, "pc").unwrap();
        assert_eq!(bound(&dir).kept, Kept::Store);
        assert_eq!(stored(&key), Some(seed_of(&key)));
        act_as(None);
    }

    #[test]
    fn failed_store_keeps_file() {
        let old = test_pc("old").0;
        let (dir, key) = folder(&[&old]);
        // The second write fails, as a store that stops answering.
        secure_storage::fail_next(2, false);
        secure_storage::store_ledger_key("warm-up", "0").unwrap_err();
        load_key(&dir, "pc").unwrap();
        assert_eq!(bound(&dir).kept, Kept::File);
        // Down before the binding: the next start writes the same again.
        binding::remove(&dir).unwrap();
        load_key(&dir, "pc").unwrap();
        let found = bound(&dir);
        assert_eq!(
            (found.kept, found.earlier),
            (Kept::Store, vec![public_of(&old)])
        );
        assert_eq!(stored(&key), Some(seed_of(&key)));
        act_as(None);
    }

    #[test]
    fn new_key_goes_into_store() {
        let (dir, key) = folder(&[]);
        load_key(&dir, "pc").unwrap();
        let mut step = NewKey::begin().unwrap();
        step.write_files(&dir).unwrap();
        let new = identity().unwrap().0;
        let found = bound(&dir);
        assert_eq!(found.current, public_of(&new));
        assert_eq!(found.earlier, [public_of(&key)]);
        assert_eq!((found.kept, found.pending), (Kept::Store, None));
        assert_eq!(stored(&new), Some(seed_of(&new)));
        // Dropped, it takes the key out of the store and the binding back.
        drop(step);
        let found = bound(&dir);
        assert_eq!((found.current, found.earlier), (public_of(&key), vec![]));
        assert_eq!(stored(&new), None);
        act_as(None);
    }

    #[test]
    fn leftover_key_leaves_store() {
        let (dir, key) = folder(&[]);
        load_key(&dir, "pc").unwrap();
        let mut step = NewKey::begin().unwrap();
        step.write_files(&dir).unwrap();
        let new = identity().unwrap().0;
        // The entry does not go, so the binding names it pending.
        secure_storage::fail_next(1, false);
        drop(step);
        assert_eq!(bound(&dir).pending, Some(public_of(&new)));
        assert_eq!(stored(&new), Some(seed_of(&new)));
        // A start whose store stays locked leaves it named.
        secure_storage::lock_quietly(true);
        load_key(&dir, "pc").unwrap();
        assert_eq!(bound(&dir).pending, Some(public_of(&new)));
        secure_storage::lock_quietly(false);
        load_key(&dir, "pc").unwrap();
        let found = bound(&dir);
        assert_eq!((found.current, found.pending), (public_of(&key), None));
        assert_eq!(stored(&new), None);
        act_as(None);
    }
}
