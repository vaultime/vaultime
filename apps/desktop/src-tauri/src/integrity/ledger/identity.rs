// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::binding::{self, Binding, CopiedFrom, Kept};
use crate::backup::{sync_dir, sync_written};
use crate::constants::{
    DEVICE_KEY_BINDING_FILE, DEVICE_KEY_FILE, DEVICE_KEY_PREVIOUS_FILE, DEVICE_KEYS_FILE,
};
use crate::error::{Result, VaultimeError};
use crate::hex;
use crate::secure_storage;
use ed25519_dalek::SigningKey;
use log::warn;
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::OnceLock;
#[cfg(not(test))]
use std::sync::{Mutex, PoisonError};
use zeroize::Zeroizing;

/// Who this PC is in its ledger.
#[derive(Clone)]
pub(super) struct Identity {
    /// The public half of the key it signs with, in hex.
    pub(super) current: String,
    /// That key, while this run holds it. None while it waits for the
    /// credential store, see `super::waiting`.
    pub(super) key: Option<SigningKey>,
    /// The device id its ledger names, which a takeover changes.
    pub(super) device: String,
    /// Keys it counts as its own besides the current one: the ones it signed
    /// with before and the ones it took over.
    pub(super) own: HashSet<String>,
    /// The keys restores replaced, oldest first, whose seeds it keeps for a
    /// handover.
    pub(super) earlier: Vec<String>,
    /// The seeds of earlier keys this run read or made, by public half.
    pub(super) seeds: HashMap<String, SigningKey>,
    /// The data folder its binding is in, unknown to a test PC.
    pub(super) app_dir: Option<PathBuf>,
    /// Whether a key was there when it loaded, or its ledger began since,
    /// so a ledger without entries was emptied.
    pub(super) key_before: bool,
    /// Whether this start made the key and its ledger did not begin yet,
    /// see `binding::Binding::unbegun`, so a start that stops before can
    /// drop it again.
    pub(super) made_now: bool,
    /// Where the key is kept.
    pub(super) kept: Kept,
    /// The pins the ledger owes while the key waits, see `super::waiting`.
    pub(super) owed: Vec<super::waiting::Owed>,
    /// Whether a run waited for the key and may have left sessions to sign
    /// late, or the stand-ins of rows that point at nothing failed to go
    /// in, see `binding::Binding::owes`.
    pub(super) owes: bool,
    /// The PC whose copied data folder this one came from, see
    /// `backup::copied`.
    pub(super) copied_from: Option<CopiedFrom>,
}

impl Identity {
    /// A PC that holds `key`, kept in the store, with nothing else known.
    #[cfg(test)]
    pub(super) fn holding(key: SigningKey, device: String) -> Self {
        Self {
            current: public_of(&key),
            key: Some(key),
            device,
            own: HashSet::new(),
            earlier: Vec::new(),
            seeds: HashMap::new(),
            app_dir: None,
            key_before: false,
            made_now: false,
            kept: Kept::Store,
            owed: Vec::new(),
            owes: false,
            copied_from: None,
        }
    }

    /// What the binding says of this PC.
    pub(super) fn binding(&self) -> Binding {
        Binding {
            current: self.current.clone(),
            earlier: self.earlier.clone(),
            marker: binding::marker(&self.current),
            kept: self.kept,
            pending: None,
            unbegun: self.made_now,
            owes: self.owes,
            copied_from: self.copied_from.clone(),
        }
    }
}

/// This PC's identity, from when its key is loaded.
#[cfg(not(test))]
static IDENTITY: Mutex<Option<Identity>> = Mutex::new(None);

/// Keeps the seed of `key` in the credential store and reads it back, so
/// a store that took it holds it.
pub(super) fn store_seed(key: &SigningKey) -> Result<()> {
    let public = public_of(key);
    let seed = Zeroizing::new(hex::encode(&*Zeroizing::new(key.to_bytes())));
    secure_storage::store_ledger_key(&public, &seed)?;
    if secure_storage::load_ledger_key(&public)?
        .as_deref()
        .map(String::as_str)
        == Some(seed.as_str())
    {
        Ok(())
    } else {
        Err(VaultimeError::Integrity(
            "the credential store did not keep the ledger key".into(),
        ))
    }
}

/// The key whose seed `saved` holds in hex, if it reads as one with the
/// public half `public`, or as any key without one.
pub(super) fn key_from(saved: &str, public: Option<&str>) -> Option<SigningKey> {
    let key = parse_seed(saved).map(|seed| SigningKey::from_bytes(&seed))?;
    public
        .is_none_or(|public| public_of(&key).eq_ignore_ascii_case(public))
        .then_some(key)
}

pub(super) fn public_of(key: &SigningKey) -> String {
    hex::encode(key.verifying_key().as_bytes())
}

/// The seed a key file holds in hex, if it reads.
pub(super) fn parse_seed(saved: &str) -> Option<[u8; 32]> {
    hex::decode(saved.trim()).and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
}

/// Whether this PC had a key before this start or its ledger began since,
/// so a ledger without entries was emptied.
pub(super) fn key_before() -> Result<bool> {
    with_identity(|identity| identity.key_before)
}

/// The data folder this PC's binding is in, unknown to a test PC.
pub(super) fn app_dir() -> Result<Option<PathBuf>> {
    with_identity(|identity| identity.app_dir.clone())
}

/// Notes that this PC's ledger began, see `key_before`, once its first
/// entry committed, and says so in the binding. Should that write fail,
/// the next start goes on with the same key and finds the entry.
pub(crate) fn note_began() -> Result<()> {
    let began = with_identity(|identity| {
        identity.key_before = true;
        let made_now = std::mem::take(&mut identity.made_now);
        let binding = identity.binding();
        identity
            .app_dir
            .clone()
            .filter(|_| made_now)
            .map(|dir| (dir, binding))
    })?;
    if let Some((app_dir, binding)) = began {
        if let Err(error) = binding::write(&app_dir, &binding) {
            warn!("the key binding notes the ledger's beginning at the next start: {error}");
        } else if let Err(error) = list_own_keys(&app_dir, [binding.current]) {
            warn!("the ledger key is listed as this PC's own at the next start: {error}");
        }
    }
    Ok(())
}

/// Drops the key this start made where none was, as a start that stops
/// before its ledger began signed nothing with it, so the next start makes
/// its own and still begins the ledger with the sessions it finds. A key
/// whose first entry committed at an earlier start stays, and so does the
/// key of a copied data folder with the binding that notes the copy, as the
/// next start goes on with a key whose ledger did not begin and restores
/// the copy's backup then.
pub(crate) fn drop_key_made_now(conn: &Connection) -> Result<()> {
    let (app_dir, key, kept) = with_identity(|identity| {
        (
            identity
                .app_dir
                .clone()
                .filter(|_| identity.made_now && identity.copied_from.is_none()),
            identity.current.clone(),
            identity.kept,
        )
    })?;
    if super::tail(conn, &key)?.is_some() {
        return Ok(());
    }
    let Some(app_dir) = app_dir else {
        return Ok(());
    };
    // The key file first: one without its binding reads as an older
    // Vaultime's key, whose ledger began.
    if kept == Kept::File {
        let path = app_dir.join(DEVICE_KEY_FILE);
        remove_durably(&path)?;
    }
    binding::remove(&app_dir)?;
    if let Err(error) = secure_storage::quietly(|| secure_storage::clear_ledger_key(&key)) {
        warn!("the dropped key stays in the credential store: {error}");
    }
    Ok(())
}

/// Removes the file at `path`, if it is there, and waits until that is on
/// the disk.
pub(crate) fn remove_durably(path: &Path) -> Result<()> {
    let removed = match fs::remove_file(path) {
        Ok(()) => path.parent().map_or(Ok(()), sync_dir),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    };
    removed.map_err(|error| {
        VaultimeError::Integrity(format!("failed to remove {}: {error}", path.display()))
    })
}

/// The earlier keys kept next to the key file before the store held them,
/// a seed in hex a line.
pub(super) fn read_previous(app_dir: &Path) -> Result<Vec<SigningKey>> {
    let listed = read_optional(&app_dir.join(DEVICE_KEY_PREVIOUS_FILE))?.unwrap_or_default();
    Ok(listed
        .lines()
        .filter_map(|line| key_from(line, None))
        .collect())
}

pub(super) fn read_optional(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(contents) => Ok(Some(contents)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(VaultimeError::Integrity(format!(
            "failed to read {}: {error}",
            path.display()
        ))),
    }
}

/// Where `replace_private` writes the new contents of `path` before it
/// moves them in place, which a crash in between leaves there.
pub(crate) fn staged_path(path: &Path) -> PathBuf {
    let mut staged = path.as_os_str().to_owned();
    staged.push(".new");
    PathBuf::from(staged)
}

/// Replaces a file only this user may read, so a crash or a power cut
/// leaves either the old contents or the new ones, both on the disk.
pub(super) fn replace_private(path: &Path, contents: &str) -> Result<()> {
    let staged = staged_path(path);
    let _ = fs::remove_file(&staged);
    write_private(&staged, contents)?;
    crate::backup::move_durably(&staged, path).map_err(|error| {
        VaultimeError::Integrity(format!("failed to write {}: {error}", path.display()))
    })
}

/// Adds `keys`, public keys in hex, to the list of keys this PC counts as
/// its own, and returns that list.
pub(super) fn list_own_keys(
    app_dir: &Path,
    keys: impl IntoIterator<Item = String>,
) -> Result<HashSet<String>> {
    let path = app_dir.join(DEVICE_KEYS_FILE);
    let listed = read_optional(&path)?.unwrap_or_default();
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

thread_local! {
    /// Whether this thread leaves a new key of this PC to the app's start.
    static NO_NEW_KEYS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `work` making no new key of this PC on this thread, as a start in
/// the background leaves one to the app's start: what would make one fails
/// before it writes anything.
pub(crate) fn without_new_keys<T>(work: impl FnOnce() -> T) -> T {
    struct Back(bool);
    impl Drop for Back {
        fn drop(&mut self) {
            NO_NEW_KEYS.set(self.0);
        }
    }
    let _back = Back(NO_NEW_KEYS.replace(true));
    work()
}

pub(super) fn random_seed() -> Result<[u8; 32]> {
    if NO_NEW_KEYS.get() {
        return Err(VaultimeError::Integrity(
            concat!(
                "a new key of this ",
                device!(),
                " waits for the app's start"
            )
            .into(),
        ));
    }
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
pub(super) fn with_identity<T>(f: impl FnOnce(&mut Identity) -> T) -> Result<T> {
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
pub(super) fn with_identity<T>(f: impl FnOnce(&mut Identity) -> T) -> Result<T> {
    let (key, device) = TEST_PC.with(|pc| pc.borrow().clone()).unwrap_or_else(|| {
        let key = SHARED_TEST_KEY.get_or_init(|| SigningKey::from_bytes(&random_seed().unwrap()));
        (key.clone(), "test-pc".to_owned())
    });
    TEST_IDENTITIES.with(|identities| {
        let mut identities = identities.borrow_mut();
        let identity = identities
            .entry(public_of(&key))
            .or_insert_with(|| Identity::holding(key, device));
        Ok(f(identity))
    })
}

/// A test thread that loads a key acts as that PC from then on, also
/// while the key waits, by the key it loaded or the key the binding names.
#[cfg(test)]
pub(super) fn install(identity: Identity) {
    let key = identity
        .key
        .clone()
        .unwrap_or_else(|| SigningKey::from_bytes(&random_seed().unwrap()));
    let pc = (key, identity.device.clone());
    TEST_IDENTITIES.with(|identities| {
        identities.borrow_mut().insert(public_of(&pc.0), identity);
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

/// The PC this test thread acts as, none for the shared one, for a thread
/// it starts to act as it too.
#[cfg(test)]
pub(crate) fn acting() -> Option<(SigningKey, String)> {
    TEST_PC.with(|pc| pc.borrow().clone())
}

/// The PC this test thread acts as, for another thread to act as it too.
#[cfg(test)]
pub(crate) fn acting_as() -> (SigningKey, String) {
    (signing_key().unwrap(), this_device().unwrap())
}

/// The key this PC signs with, unless it waits for the credential store.
pub(super) fn signing_key() -> Result<SigningKey> {
    with_identity(|identity| identity.key.clone())?.ok_or_else(super::waiting::key_waits)
}

/// Signs `message` with this PC's key, as a backup tells the server where
/// it brings the PC's ledger. Returns the key's id and the signature in hex.
pub(crate) fn sign(message: &[u8]) -> Result<(String, String)> {
    use ed25519_dalek::Signer;
    let key = signing_key()?;
    Ok((public_of(&key), hex::encode(&key.sign(message).to_bytes())))
}

/// The seed of the earlier key `public`, from this run or the credential
/// store. None when neither keeps it.
fn earlier_seed(public: &str) -> Result<Option<SigningKey>> {
    if let Some(key) = with_identity(|identity| identity.seeds.get(public).cloned())? {
        return Ok(Some(key));
    }
    let Some(key) =
        secure_storage::load_ledger_key(public)?.and_then(|saved| key_from(&saved, Some(public)))
    else {
        return Ok(None);
    };
    with_identity(|identity| identity.seeds.insert(public.to_owned(), key.clone()))?;
    Ok(Some(key))
}

/// Signs `message` with `key_id`, an earlier key of this PC it still keeps,
/// as when that key hands the PC's ledger on the server over. None when it
/// keeps no such key.
pub(crate) fn sign_as(key_id: &str, message: &[u8]) -> Result<Option<String>> {
    use ed25519_dalek::Signer;
    let earlier = with_identity(|identity| {
        identity
            .earlier
            .iter()
            .find(|key| key.eq_ignore_ascii_case(key_id))
            .cloned()
    })?;
    let Some(earlier) = earlier else {
        return Ok(None);
    };
    Ok(earlier_seed(&earlier)?.map(|key| hex::encode(&key.sign(message).to_bytes())))
}

/// The public keys of the earlier keys this PC keeps for a handover.
pub(super) fn kept_keys() -> Result<HashSet<String>> {
    with_identity(|identity| identity.earlier.iter().cloned().collect())
}

/// Signs `message` with this PC's key and every earlier key it keeps, as
/// a claim to be this PC does. Returns each key's id with its signature in
/// hex.
pub(crate) fn sign_all(message: &[u8]) -> Result<Vec<(String, String)>> {
    use ed25519_dalek::Signer;
    let key = signing_key()?;
    let current = public_of(&key);
    let earlier = with_identity(|identity| identity.earlier.clone())?;
    let mut keys = vec![key];
    for public in earlier.iter().filter(|public| **public != current) {
        keys.extend(earlier_seed(public)?);
    }
    Ok(keys
        .iter()
        .map(|key| (public_of(key), hex::encode(&key.sign(message).to_bytes())))
        .collect())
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
    let (current, earlier) =
        with_identity(|identity| (identity.current.clone(), identity.earlier.clone()))?;
    let waiting: Vec<&String> = earlier
        .iter()
        .filter(|key| **key != current && !handed_over.contains(*key))
        .collect();
    let mut chosen = None;
    for key in waiting.iter().rev() {
        if has_ledger(key)? {
            chosen = Some(*key);
            break;
        }
    }
    let oldest = waiting.first().copied().filter(|_| gone);
    let Some(old_key) = chosen.or(oldest) else {
        return Ok(None);
    };
    let Some(old) = earlier_seed(old_key)? else {
        warn!("the earlier key {old_key} is no longer kept, so it hands nothing over");
        return Ok(None);
    };
    let message = handover_message(device, &current);
    Ok(Some((
        old_key.clone(),
        hex::encode(&old.sign(message.as_bytes()).to_bytes()),
    )))
}

/// What an earlier key signs to hand `device`'s ledger over to `new_key`.
pub(super) fn handover_message(device: &str, new_key: &str) -> String {
    format!("vaultime ledger handover v1\n{device}\n{new_key}")
}

/// A new key for this PC, which every restore starts, so its ledger begins a
/// new chain where the restored copy of the old one would step back. The old
/// key stays one of its own and is kept to hand over to the new one. Dropped
/// before `keep`, it puts the key, its store entry and its files back as
/// they were.
pub(crate) struct NewKey {
    /// This PC's identity before it.
    before: Option<Identity>,
    written: Vec<(PathBuf, Option<String>)>,
    /// The public half of the new key once the credential store holds it.
    stored: Option<String>,
}

impl NewKey {
    /// Makes this PC sign with a new key from now on. Needs the old key,
    /// which hands over to it.
    pub(crate) fn begin() -> Result<Self> {
        let new = SigningKey::from_bytes(&random_seed()?);
        let before = with_identity(|identity| {
            let before = identity.clone();
            let old = identity.key.clone()?;
            identity.key = Some(new.clone());
            let old_public = std::mem::replace(&mut identity.current, public_of(&new));
            identity.own.insert(old_public.clone());
            if !identity.earlier.contains(&old_public) {
                identity.earlier.push(old_public.clone());
            }
            identity.seeds.insert(old_public, old);
            // The new key goes straight in place.
            identity.made_now = false;
            Some(before)
        })?;
        let Some(before) = before else {
            return Err(super::waiting::key_waits());
        };
        Ok(Self {
            before: Some(before),
            written: Vec::new(),
            stored: None,
        })
    }

    /// The old key, which hands over to the new one.
    fn old(&self) -> Result<&SigningKey> {
        self.before
            .as_ref()
            .and_then(|before| before.key.as_ref())
            .ok_or_else(|| VaultimeError::Integrity("the new key is kept already".into()))
    }

    /// The old key's id and its signature that hands `device`'s ledger over
    /// to the new key, for the new ledger's first entry.
    pub(crate) fn handover(&self, device: &str) -> Result<(String, String)> {
        use ed25519_dalek::Signer;
        let old = self.old()?;
        let message = handover_message(device, &key_id()?);
        Ok((
            public_of(old),
            hex::encode(&old.sign(message.as_bytes()).to_bytes()),
        ))
    }

    /// Keeps the new key where the old one was kept: in the credential
    /// store, or in the key file on a machine whose store took none. The
    /// binding names the new key pending first, so a start after a crash
    /// takes it out of the store again unless it became the current one. A
    /// store that does not take it fails the step, as the old key there
    /// shows the store is meant to hold it.
    pub(crate) fn write_files(&mut self, app_dir: &Path) -> Result<()> {
        let old = self.old()?.clone();
        let old_kept = self
            .before
            .as_ref()
            .map_or(Kept::Store, |before| before.kept);
        let new = signing_key()?;
        let (old_public, new_public) = (public_of(&old), public_of(&new));
        let binding_path = app_dir.join(DEVICE_KEY_BINDING_FILE);
        self.written
            .push((binding_path.clone(), read_optional(&binding_path)?));
        let mut binding = with_identity(|identity| identity.binding())?;
        binding.current.clone_from(&old_public);
        binding.marker = binding::marker(&old_public);
        binding.earlier.retain(|key| *key != old_public);
        binding.kept = old_kept;
        binding.pending = Some(new_public.clone());
        binding::write(app_dir, &binding)?;
        let kept = match store_seed(&new) {
            Ok(()) => {
                self.stored = Some(new_public.clone());
                Kept::Store
            }
            Err(error) if old_kept == Kept::Store => return Err(error),
            // A key no store took yet is held in memory alone, as the old one.
            Err(error) if old_kept == Kept::Memory => {
                warn!("the new ledger key waits for the credential store: {error}");
                Kept::Memory
            }
            Err(error) => {
                warn!("the new ledger key stays in its file for now: {error}");
                Kept::File
            }
        };
        let keys_path = app_dir.join(DEVICE_KEYS_FILE);
        self.written
            .push((keys_path.clone(), read_optional(&keys_path)?));
        list_own_keys(app_dir, [old_public, new_public.clone()])?;
        if kept == Kept::File {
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
            let key_path = app_dir.join(DEVICE_KEY_FILE);
            self.written
                .push((key_path.clone(), read_optional(&key_path)?));
            replace_private(&key_path, &hex::encode(&new.to_bytes()))?;
        }
        let binding = with_identity(|identity| {
            identity.kept = kept;
            identity.binding()
        })?;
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
        let Some(before) = self.before.take() else {
            return;
        };
        let old_public = before.current.clone();
        let _ = with_identity(|identity| {
            identity.key = before.key;
            identity.current = before.current;
            identity.own = before.own;
            identity.earlier = before.earlier;
            identity.made_now = before.made_now;
            identity.kept = before.kept;
        });
        // An entry that stays is named pending, so a later start removes it.
        let stays = self.stored.take().filter(|public| {
            secure_storage::clear_ledger_key(public)
                .inspect_err(|error| warn!("the new key stays in the store for now: {error}"))
                .is_err()
        });
        for (path, mut previous) in self.written.drain(..).rev() {
            if let Some(public) = &stays
                && path.ends_with(DEVICE_KEY_BINDING_FILE)
            {
                previous = naming_pending(previous.as_deref(), &old_public, public).or(previous);
            }
            let undone = match previous {
                Some(contents) => replace_private(&path, &contents),
                None => remove_durably(&path),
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
            kept: Kept::Store,
            pending: None,
            unbegun: false,
            owes: false,
            copied_from: None,
        },
    };
    binding.pending = Some(pending.to_owned());
    serde_json::to_string_pretty(&binding).ok()
}

/// This PC's public key in hex, which names its ledger.
pub fn key_id() -> Result<String> {
    with_identity(|identity| identity.current.clone())
}

/// Every key this PC counts as its own: the ones it has signed with, the
/// current one included, and the ones it took over.
pub(crate) fn own_keys() -> Result<HashSet<String>> {
    with_identity(|identity| {
        let mut keys = identity.own.clone();
        keys.insert(identity.current.clone());
        keys
    })
}

/// The keys this PC signed with, from its first to the one it signs with
/// now, as each restore handed its ledger over to the next. The kept keys
/// come in the order they were kept, and the current one last. Keys it
/// counts as its own without their seeds, as ones it took over or found
/// only in a ledger, are older than all of these and in no line.
pub(crate) fn key_line() -> Result<Vec<String>> {
    with_identity(|identity| {
        identity
            .earlier
            .iter()
            .filter(|key| **key != identity.current)
            .chain(std::iter::once(&identity.current))
            .cloned()
            .collect()
    })
}

/// The PC whose copied data folder this one came from, if it did.
pub(crate) fn copied_from() -> Result<Option<CopiedFrom>> {
    with_identity(|identity| identity.copied_from.clone())
}

/// Notes that the backup of the copied data folder this PC came from was
/// restored here, so no start restores it again.
pub(crate) fn note_copy_restored() -> Result<()> {
    let found = with_identity(|identity| {
        if let Some(from) = identity.copied_from.as_mut() {
            from.restored = true;
        }
        identity
            .app_dir
            .clone()
            .map(|dir| (dir, identity.binding()))
    })?;
    match found {
        Some((dir, binding)) => binding::write(&dir, &binding),
        None => Ok(()),
    }
}

/// Drops the note of the copied data folder this PC came from once it
/// continues as the PC it came from.
pub(crate) fn forget_copy() -> Result<()> {
    let found = with_identity(|identity| {
        let continued = identity
            .copied_from
            .as_ref()
            .is_some_and(|from| from.device_id == identity.device);
        if !continued {
            return None;
        }
        identity.copied_from = None;
        identity
            .app_dir
            .clone()
            .map(|dir| (dir, identity.binding()))
    })?;
    match found {
        Some((dir, binding)) => binding::write(&dir, &binding),
        None => Ok(()),
    }
}

/// The device id this PC's ledger names.
pub fn this_device() -> Result<String> {
    with_identity(|identity| identity.device.clone())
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
        with_identity(|identity| identity.earlier.push(identity.current.clone())).unwrap();
        assert_eq!(key_line().unwrap(), [first, second]);
        drop(step);
        act_as(None);
    }
}
