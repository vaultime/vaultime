// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! This PC's key at a start: from the credential store as the binding names
//! it, from the key files of an older Vaultime, which move into the store,
//! or a new one. Every call on the store is quiet, as nothing asks the
//! player before the window shows.

use std::collections::HashMap;
use std::path::Path;

use ed25519_dalek::SigningKey;
use log::{info, warn};
use zeroize::Zeroizing;

use super::binding::{self, Binding, CopiedFrom, Kept};
use super::identity::{
    Identity, install, key_from, list_own_keys, public_of, random_seed, read_optional,
    read_previous, remove_durably, replace_private, store_seed,
};
use crate::constants::{DEVICE_KEY_FILE, DEVICE_KEY_PASSING_FILE, DEVICE_KEY_PREVIOUS_FILE};
use crate::error::{Result, VaultimeError};
use crate::hex;
use crate::secure_storage::{self, quietly};

/// What a start found of this PC's key.
struct Loaded {
    current: String,
    key: Option<SigningKey>,
    earlier: Vec<String>,
    seeds: HashMap<String, SigningKey>,
    kept: Kept,
    unbegun: bool,
    owes: bool,
    pending: Option<String>,
    copied_from: Option<CopiedFrom>,
}

impl Loaded {
    fn binding(&self) -> Binding {
        Binding {
            current: self.current.clone(),
            earlier: self.earlier.clone(),
            marker: binding::marker(&self.current),
            kept: self.kept,
            pending: self.pending.clone(),
            unbegun: self.unbegun,
            owes: self.owes,
            copied_from: self.copied_from.clone(),
        }
    }
}

/// Whose data folder a start found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Folder {
    /// This machine's.
    Own,
    /// One copied from another machine, which becomes a new device, see
    /// `backup::copied`. Until then this PC acts as the one the copy names,
    /// without its key, which stays on that machine.
    Copied,
}

/// Loads this PC's signing key from the credential store, as the binding in
/// `app_dir` names it, or makes one on the first start, and remembers the
/// device id its ledger names. Backups leave the store and the binding out,
/// so the key stays on this PC.
///
/// A store that does not answer without asking leaves the key waiting, and
/// the PC records with owed pins until it reads, see `super::waiting`. A
/// store that answers without the key lost it, and the PC goes on under a
/// new one without a handover, as nothing that could sign one is left. The
/// key files of an older Vaultime move into the store, and go at a later
/// start once the store still holds every key, the only proof at hand that
/// it keeps them across a restart. A machine whose store takes nothing keeps
/// the key in its file, bound by the binding, until one does.
pub fn load_key(app_dir: &Path, device_id: &str) -> Result<Folder> {
    let found = binding::read(app_dir)?;
    // The marker names another machine whatever the store says, as a copy
    // of a whole home folder or profile may bring the store along.
    if let Some(found) = found.as_ref().filter(|found| found.copied()) {
        warn!("this data folder was copied from another machine");
        install_loaded(
            app_dir,
            device_id,
            Loaded {
                copied_from: found.copied_from.clone(),
                ..held(found, None)
            },
        )?;
        return Ok(Folder::Copied);
    }
    let mut loaded = match found {
        Some(found) => from_binding(app_dir, found)?,
        None => without_binding(app_dir)?,
    };
    // A copy that took over the PC it came from went down before the note
    // of the copy went, see `forget_copy`.
    if loaded
        .copied_from
        .as_ref()
        .is_some_and(|from| from.device_id == device_id)
    {
        loaded.copied_from = None;
        if let Err(error) = binding::write(app_dir, &loaded.binding()) {
            warn!("the note of the copy goes at the next start: {error}");
        }
    }
    install_loaded(app_dir, device_id, loaded)?;
    Ok(Folder::Own)
}

/// Whether a start in `app_dir` would go on with the key a start before
/// left: a binding names it, kept where the next start finds it, the ledger
/// under it began, and the folder is no copy, so a start in the background
/// converts nothing and, but for a key the store lost, makes no key.
#[cfg(any(target_os = "android", test))]
pub(crate) fn settled(app_dir: &Path) -> Result<bool> {
    Ok(binding::read(app_dir)?.is_some_and(|found| {
        !found.copied()
            && found.copied_from.is_none()
            && !found.unbegun
            && found.kept != Kept::Memory
    }))
}

/// Makes this PC the one `loaded` says, as `device_id`.
fn install_loaded(app_dir: &Path, device_id: &str, loaded: Loaded) -> Result<()> {
    // A key whose ledger did not begin is listed once it did.
    let own = if loaded.unbegun {
        let mut own = list_own_keys(app_dir, [])?;
        own.insert(loaded.current.clone());
        own
    } else {
        list_own_keys(app_dir, [loaded.current.clone()])?
    };
    install(Identity {
        current: loaded.current,
        key: loaded.key,
        device: device_id.to_owned(),
        own,
        earlier: loaded.earlier,
        seeds: loaded.seeds,
        app_dir: Some(app_dir.to_owned()),
        key_before: !loaded.unbegun,
        made_now: loaded.unbegun,
        kept: loaded.kept,
        owed: Vec::new(),
        owes: loaded.owes,
        copied_from: loaded.copied_from,
    });
    Ok(())
}

/// Notes in the binding of a copied folder that its conversion is under
/// way, with what it saved, so a start after a crash goes on with it.
pub(crate) fn note_copying(app_dir: &Path, from: &CopiedFrom) -> Result<()> {
    let mut found = binding::read(app_dir)?.ok_or_else(|| {
        VaultimeError::Integrity("the binding of the copied folder is gone".into())
    })?;
    found.copied_from = Some(from.clone());
    binding::write(app_dir, &found)
}

/// Makes this PC a new device `device_id` with a new key, which a copied
/// data folder becomes, noting `from` in its binding, so its ledger begins
/// by naming that PC and the next start restores its backup. The key goes
/// into the store where it takes it quietly, else it is held in memory
/// alone, as no other device knows this one yet.
pub(crate) fn begin_as_copy(app_dir: &Path, device_id: &str, from: CopiedFrom) -> Result<()> {
    let loaded = fresh(app_dir, Vec::new(), true, Some(from))?;
    install_loaded(app_dir, device_id, loaded)
}

/// A folder without a binding: one of an older Vaultime with its key files,
/// one whose first start there went down before its ledger began, or a
/// fresh install.
fn without_binding(app_dir: &Path) -> Result<Loaded> {
    let path = app_dir.join(DEVICE_KEY_FILE);
    if let Some(saved) = read_optional(&path)? {
        if let Some(key) = key_from(&saved, None) {
            return migrate(app_dir, key, &read_previous(app_dir)?, &[], false, None);
        }
        // Set aside for a new key, and the ledger goes on under that one.
        // Its older entries stay checkable, as each names its key.
        let aside = path.with_extension("damaged");
        warn!(
            "{} is damaged, set aside as {}",
            path.display(),
            aside.display()
        );
        crate::backup::move_durably(&path, &aside).map_err(|error| {
            VaultimeError::Integrity(format!("failed to set {} aside: {error}", path.display()))
        })?;
        return fresh(app_dir, Vec::new(), false, None);
    }
    let passing = app_dir.join(DEVICE_KEY_PASSING_FILE);
    match read_optional(&passing)?.and_then(|saved| key_from(&saved, None)) {
        Some(key) => {
            let loaded = migrate(app_dir, key, &[], &[], true, None)?;
            if let Err(error) = remove_durably(&passing) {
                warn!("{error}");
            }
            Ok(loaded)
        }
        None => fresh(app_dir, Vec::new(), true, None),
    }
}

/// Moves `key` and the earlier `previous` from their files into the
/// credential store, read back quietly, and names them in a binding with
/// this machine's marker. A store that does not take them leaves them in
/// their files, bound all the same, and a later start tries again. The
/// files stay until a later start, see `finish_move`. The binding keeps
/// the earlier keys a binding named before, `earlier`, whose seeds stay in
/// the store, and the note of a copy, `copied_from`.
fn migrate(
    app_dir: &Path,
    key: SigningKey,
    previous: &[SigningKey],
    earlier: &[String],
    unbegun: bool,
    copied_from: Option<CopiedFrom>,
) -> Result<Loaded> {
    let current = public_of(&key);
    let stored = quietly(|| {
        std::iter::once(&key)
            .chain(previous)
            .try_for_each(store_seed)
    });
    let kept = match &stored {
        Ok(()) => {
            info!("the ledger keys moved into the credential store");
            Kept::Store
        }
        Err(error) => {
            warn!("the ledger keys stay in their files for now: {error}");
            Kept::File
        }
    };
    let path = app_dir.join(DEVICE_KEY_FILE);
    let in_file =
        read_optional(&path)?.is_some_and(|saved| key_from(&saved, Some(&current)).is_some());
    if kept == Kept::File && !in_file {
        replace_private(&path, &hex::encode(&key.to_bytes()))?;
    }
    let loaded = Loaded {
        earlier: earlier_keys(earlier, previous, &current),
        seeds: previous
            .iter()
            .map(|key| (public_of(key), key.clone()))
            .collect(),
        current,
        key: Some(key),
        kept,
        unbegun,
        owes: false,
        pending: None,
        copied_from,
    };
    // The files still hold every key, so the next start tries again.
    if let Err(error) = binding::write(app_dir, &loaded.binding()) {
        warn!("the key binding is written at the next start: {error}");
    }
    Ok(loaded)
}

/// A new key, kept in the credential store where it takes it quietly, held
/// in memory alone where the store is locked, and in the key file on a
/// machine without a store, after the keys restores replaced, `earlier`.
/// The binding keeps the note of a copy, `copied_from`.
fn fresh(
    app_dir: &Path,
    earlier: Vec<String>,
    unbegun: bool,
    copied_from: Option<CopiedFrom>,
) -> Result<Loaded> {
    let key = SigningKey::from_bytes(&random_seed()?);
    let kept = match quietly(|| store_seed(&key)) {
        Ok(()) => Kept::Store,
        Err(error) if error.kind() == "locked" => {
            warn!(
                "the credential store is locked, so the new ledger key waits in memory until it opens"
            );
            Kept::Memory
        }
        Err(error) => {
            warn!("no credential store took the new ledger key, so its file keeps it: {error}");
            Kept::File
        }
    };
    let loaded = Loaded {
        current: public_of(&key),
        key: Some(key),
        earlier,
        seeds: HashMap::new(),
        kept,
        unbegun,
        owes: false,
        pending: None,
        copied_from,
    };
    // The binding first: a key file without one reads as an older
    // Vaultime's key, whose ledger began.
    binding::write(app_dir, &loaded.binding())?;
    if loaded.kept == Kept::File
        && let Some(key) = &loaded.key
    {
        replace_private(
            &app_dir.join(DEVICE_KEY_FILE),
            &hex::encode(&key.to_bytes()),
        )?;
    }
    Ok(loaded)
}

/// A folder with a binding, which names where its key is kept.
fn from_binding(app_dir: &Path, found: Binding) -> Result<Loaded> {
    let pending = clear_pending(&found);
    let in_file =
        read_optional(&app_dir.join(DEVICE_KEY_FILE))?.and_then(|saved| key_from(&saved, None));
    if let Some(key) = in_file.as_ref().filter(|key| !found.names(&public_of(key))) {
        let mut loaded = after_downgrade(app_dir, &found, key.clone())?;
        if pending.is_some() {
            loaded.pending = pending;
            if let Err(error) = binding::write(app_dir, &loaded.binding()) {
                warn!("the key binding is written again at the next start: {error}");
            }
        }
        return Ok(loaded);
    }
    let file_key = current_in_files(app_dir, &found, in_file)?;
    let mut loaded = match found.kept {
        Kept::Memory => {
            // The store may have taken it as the run before closed, before
            // the binding said so.
            if let Some(key) = quietly(|| secure_storage::load_ledger_key(&found.current))
                .ok()
                .flatten()
                .and_then(|saved| key_from(&saved, Some(&found.current)))
            {
                let loaded = held(&found, Some(key));
                binding::write(app_dir, &loaded.binding())?;
                loaded
            } else {
                warn!(
                    "the ledger key of an earlier run never reached the credential store, so a new one begins"
                );
                fresh(
                    app_dir,
                    found.earlier.clone(),
                    found.unbegun,
                    found.copied_from.clone(),
                )?
            }
        }
        Kept::File => match file_key {
            Some(key) => migrate(
                app_dir,
                key,
                &read_previous(app_dir)?,
                &found.earlier,
                found.unbegun,
                found.copied_from.clone(),
            )?,
            None => lost(app_dir, &found)?,
        },
        Kept::Store => match quietly(|| secure_storage::load_ledger_key(&found.current)) {
            Ok(saved) => match saved.and_then(|saved| key_from(&saved, Some(&found.current))) {
                Some(key) => {
                    finish_move(app_dir, &found);
                    held(&found, Some(key))
                }
                // The store answers without the key, which a file from
                // before the move may still hold.
                None => match file_key {
                    Some(key) => migrate(
                        app_dir,
                        key,
                        &read_previous(app_dir)?,
                        &found.earlier,
                        found.unbegun,
                        found.copied_from.clone(),
                    )?,
                    None => lost(app_dir, &found)?,
                },
            },
            Err(error) => match file_key {
                Some(key) => {
                    warn!(
                        "the credential store did not answer, so the key file signs for now: {error}"
                    );
                    let mut loaded = held(&found, Some(key));
                    loaded.seeds = read_previous(app_dir)?
                        .into_iter()
                        .map(|key| (public_of(&key), key))
                        .collect();
                    loaded
                }
                None => waiting(app_dir, &found, &error),
            },
        },
    };
    // Pins a run before owed are signed late, also by a key that replaced
    // a lost one.
    let owes = found.owes && !loaded.owes;
    loaded.owes |= owes;
    if loaded.pending != pending || owes {
        loaded.pending = pending;
        if let Err(error) = binding::write(app_dir, &loaded.binding()) {
            warn!("the key binding is written again at the next start: {error}");
        }
    }
    Ok(loaded)
}

/// The key an older Vaultime made and keeps in `device-key` after this one
/// moved the keys into the store, as after going back to it for a while.
/// It signed last, so it goes on as the current key, and the key the
/// binding `found` names joins the earlier ones, whose seeds stay in the
/// store. Nothing could sign a handover to it, so other devices confirm it
/// once. Pins a run before owed are still signed late.
fn after_downgrade(app_dir: &Path, found: &Binding, key: SigningKey) -> Result<Loaded> {
    warn!("an older Vaultime signed with a key of its own, so this PC goes on with it");
    let mut earlier = found.earlier.clone();
    earlier.push(found.current.clone());
    let mut loaded = migrate(
        app_dir,
        key,
        &read_previous(app_dir)?,
        &earlier,
        false,
        found.copied_from.clone(),
    )?;
    if found.owes {
        loaded.owes = true;
        binding::write(app_dir, &loaded.binding())?;
    }
    Ok(loaded)
}

/// The key `found` names as current from the key files: `in_file`, the
/// key in `device-key`, or the one `device-key-previous` keeps when the
/// file holds the key a step began to keep there and went down before its
/// binding, see `NewKey::write_files`. That key goes, as from the store.
fn current_in_files(
    app_dir: &Path,
    found: &Binding,
    in_file: Option<SigningKey>,
) -> Result<Option<SigningKey>> {
    let Some(key) = in_file else {
        return Ok(None);
    };
    let public = public_of(&key);
    if public == found.current {
        return Ok(Some(key));
    }
    if found.pending.as_deref() != Some(public.as_str()) {
        return Ok(None);
    }
    let Some(current) = read_previous(app_dir)?
        .into_iter()
        .find(|key| public_of(key) == found.current)
    else {
        return Ok(None);
    };
    replace_private(
        &app_dir.join(DEVICE_KEY_FILE),
        &hex::encode(&current.to_bytes()),
    )?;
    Ok(Some(current))
}

/// The key the binding `found` names, held, or waiting without `key`.
fn held(found: &Binding, key: Option<SigningKey>) -> Loaded {
    Loaded {
        current: found.current.clone(),
        key,
        earlier: found.earlier.clone(),
        seeds: HashMap::new(),
        kept: Kept::Store,
        unbegun: found.unbegun,
        owes: found.owes,
        pending: found.pending.clone(),
        copied_from: found.copied_from.clone(),
    }
}

/// The key the binding `found` names, waiting for a store that did not
/// answer without asking. The binding notes that this run may owe pins, so
/// the first run that holds the key signs what this one could not.
fn waiting(app_dir: &Path, found: &Binding, error: &VaultimeError) -> Loaded {
    warn!("this PC's ledger key waits for the credential store: {error}");
    let loaded = Loaded {
        owes: true,
        ..held(found, None)
    };
    if !found.owes
        && let Err(error) = binding::write(app_dir, &loaded.binding())
    {
        warn!("the key binding does not note the owed pins: {error}");
    }
    loaded
}

/// A key the store or its file no longer holds, while they answer: a new
/// key goes on, without a handover, as nothing that could sign one is left.
fn lost(app_dir: &Path, found: &Binding) -> Result<Loaded> {
    warn!(
        "the key {} of this PC's ledger is gone, so it goes on under a new key",
        found.current
    );
    fresh(
        app_dir,
        found.earlier.clone(),
        found.unbegun,
        found.copied_from.clone(),
    )
}

/// Takes a new key that a step went down keeping out of the store again,
/// unless the binding names it. Returns it while it stays there.
fn clear_pending(found: &Binding) -> Option<String> {
    found
        .pending
        .clone()
        .filter(|pending| *pending != found.current && !found.earlier.contains(pending))
        .filter(|pending| {
            quietly(|| secure_storage::clear_ledger_key(pending))
                .inspect_err(|error| warn!("a key left in the store stays for now: {error}"))
                .is_err()
        })
}

/// Removes the key files of an older Vaultime once the store holds every
/// seed they hold, `device-key-previous` first, at a start after the one
/// that moved them, also when a restore made a new key since. A seed the
/// store lost by then goes in again. A key file with a key the binding
/// `found` does not name stays, as an older Vaultime may have made it.
fn finish_move(app_dir: &Path, found: &Binding) {
    let key_path = app_dir.join(DEVICE_KEY_FILE);
    let previous_path = app_dir.join(DEVICE_KEY_PREVIOUS_FILE);
    let Ok(in_file) = read_optional(&key_path) else {
        return;
    };
    let Ok(previous) = read_previous(app_dir) else {
        return;
    };
    let in_file = match in_file.map(|saved| key_from(&saved, None)) {
        Some(Some(key)) if found.names(&public_of(&key)) => Some(key),
        None if previous_path.exists() => None,
        _ => return,
    };
    let kept = quietly(|| {
        in_file.iter().chain(&previous).try_for_each(|key| {
            let seed = Zeroizing::new(hex::encode(&*Zeroizing::new(key.to_bytes())));
            match secure_storage::load_ledger_key(&public_of(key))? {
                Some(saved) if saved == seed => Ok(()),
                _ => store_seed(key),
            }
        })
    });
    if let Err(error) = kept {
        warn!("the key files stay until the credential store holds every key: {error}");
        return;
    }
    for (name, path) in [
        (DEVICE_KEY_PREVIOUS_FILE, previous_path),
        (DEVICE_KEY_FILE, key_path),
    ] {
        if !path.exists() {
            continue;
        }
        match remove_durably(&path) {
            Ok(()) => info!("{name} went, as the credential store holds its keys"),
            Err(error) => warn!("{error}"),
        }
    }
}

/// The keys a binding named `known` and then the public halves of
/// `previous`, oldest first, without `current` and without repeats.
fn earlier_keys(known: &[String], previous: &[SigningKey], current: &str) -> Vec<String> {
    let mut earlier: Vec<String> = Vec::new();
    for key in known.iter().cloned().chain(previous.iter().map(public_of)) {
        if key != current && !earlier.contains(&key) {
            earlier.push(key);
        }
    }
    earlier
}

#[cfg(test)]
mod tests {
    use super::super::identity::{act_as, test_pc, with_identity};
    use super::*;
    use crate::constants::DEVICE_KEY_BINDING_FILE;
    use crate::test_support::{Scratch, scratch};
    use std::fs;

    fn folder() -> Scratch {
        let dir = scratch("loading");
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn seed_of(key: &SigningKey) -> String {
        hex::encode(&key.to_bytes())
    }

    fn stored(public: &str) -> Option<String> {
        secure_storage::load_ledger_key(public)
            .unwrap()
            .map(|seed| seed.as_str().to_owned())
    }

    fn bound(dir: &Path) -> Binding {
        binding::read(dir).unwrap().unwrap()
    }

    /// The key this PC holds now and where it is kept.
    fn loaded() -> (Option<SigningKey>, String, Kept) {
        with_identity(|pc| (pc.key.clone(), pc.current.clone(), pc.kept)).unwrap()
    }

    /// A folder of an older Vaultime with its key files.
    fn old_folder(earlier: &[&SigningKey]) -> (Scratch, SigningKey) {
        let dir = folder();
        let key = test_pc("old").0;
        fs::write(dir.join(DEVICE_KEY_FILE), seed_of(&key)).unwrap();
        let previous: String = earlier.iter().map(|key| seed_of(key) + "\n").collect();
        if !previous.is_empty() {
            fs::write(dir.join(DEVICE_KEY_PREVIOUS_FILE), previous).unwrap();
        }
        (dir, key)
    }

    #[test]
    fn fresh_key_goes_into_store() {
        let dir = folder();
        load_key(&dir, "pc").unwrap();
        let (key, current, kept) = loaded();
        assert_eq!(kept, Kept::Store);
        assert_eq!(stored(&current), key.as_ref().map(seed_of));
        let found = bound(&dir);
        assert!(found.unbegun && !found.owes);
        assert_eq!(found.marker, binding::marker(&current));
        assert!(!dir.join(DEVICE_KEY_FILE).exists());
        // The next start goes on with it.
        load_key(&dir, "pc").unwrap();
        assert_eq!(loaded().1, current);
        act_as(None);
    }

    #[test]
    fn copy_note_goes_after_takeover() {
        let dir = folder();
        let from = CopiedFrom {
            device_id: "old".into(),
            head: None,
            backup: None,
            restored: true,
        };
        begin_as_copy(&dir, "new", from).unwrap();
        // The copy took over the old PC and went down before the note went.
        assert_eq!(load_key(&dir, "old").unwrap(), Folder::Own);
        assert!(super::super::identity::copied_from().unwrap().is_none());
        assert!(bound(&dir).copied_from.is_none());
        act_as(None);
    }

    #[test]
    fn locked_store_holds_in_memory() {
        let dir = folder();
        secure_storage::lock_quietly(true);
        load_key(&dir, "pc").unwrap();
        let (key, first, kept) = loaded();
        assert!(key.is_some());
        assert_eq!(kept, Kept::Memory);
        assert!(!dir.join(DEVICE_KEY_FILE).exists());
        // Closed before the store took it, the key is gone for good.
        secure_storage::lock_quietly(false);
        load_key(&dir, "pc").unwrap();
        let (_, second, kept) = loaded();
        assert_ne!(second, first);
        assert_eq!(kept, Kept::Store);
        act_as(None);
    }

    #[test]
    fn no_store_keeps_file() {
        let dir = folder();
        // A store that does not answer at all, as on a machine without one.
        secure_storage::fail_next(1, false);
        load_key(&dir, "pc").unwrap();
        let (key, current, kept) = loaded();
        assert_eq!(kept, Kept::File);
        assert_eq!(
            fs::read_to_string(dir.join(DEVICE_KEY_FILE)).unwrap(),
            seed_of(&key.unwrap())
        );
        assert_eq!(bound(&dir).kept, Kept::File);
        // The next start whose store answers moves it in.
        load_key(&dir, "pc").unwrap();
        assert_eq!(loaded().1, current);
        assert_eq!(bound(&dir).kept, Kept::Store);
        assert!(stored(&current).is_some());
        act_as(None);
    }

    #[test]
    fn old_files_move_into_store() {
        let earlier = test_pc("earlier").0;
        let (dir, key) = old_folder(&[&earlier]);
        load_key(&dir, "pc").unwrap();
        assert_eq!(loaded().1, public_of(&key));
        assert_eq!(stored(&public_of(&key)), Some(seed_of(&key)));
        assert_eq!(stored(&public_of(&earlier)), Some(seed_of(&earlier)));
        let found = bound(&dir);
        assert_eq!((found.kept, found.unbegun), (Kept::Store, false));
        assert_eq!(found.earlier, [public_of(&earlier)]);
        // The files stay until a later start finds the store kept them.
        assert!(dir.join(DEVICE_KEY_FILE).exists());
        assert!(dir.join(DEVICE_KEY_PREVIOUS_FILE).exists());
        load_key(&dir, "pc").unwrap();
        assert!(!dir.join(DEVICE_KEY_FILE).exists());
        assert!(!dir.join(DEVICE_KEY_PREVIOUS_FILE).exists());
        assert_eq!(loaded().0.map(|key| public_of(&key)), Some(public_of(&key)));
        act_as(None);
    }

    #[test]
    fn key_move_survives_any_crash() {
        // Moving key files into the store, down at each step.
        let earlier = test_pc("earlier").0;
        let (dir, key) = old_folder(&[&earlier]);
        // Down after the first entry: the next start writes them again.
        secure_storage::store_ledger_key(&public_of(&key), &seed_of(&key)).unwrap();
        load_key(&dir, "pc").unwrap();
        assert_eq!(bound(&dir).kept, Kept::Store);
        // The store lost an entry by the next start, which the file gives
        // back before it goes.
        secure_storage::clear_ledger_key(&public_of(&earlier)).unwrap();
        load_key(&dir, "pc").unwrap();
        assert_eq!(stored(&public_of(&earlier)), Some(seed_of(&earlier)));
        assert!(!dir.join(DEVICE_KEY_PREVIOUS_FILE).exists());
        // Down after one file went: the next start removes the other.
        fs::write(dir.join(DEVICE_KEY_FILE), seed_of(&key)).unwrap();
        load_key(&dir, "pc").unwrap();
        assert!(!dir.join(DEVICE_KEY_FILE).exists());
        assert_eq!(loaded().1, public_of(&key));
        act_as(None);
    }

    #[test]
    fn locked_move_signs_from_file() {
        let (dir, key) = old_folder(&[]);
        secure_storage::lock_quietly(true);
        load_key(&dir, "pc").unwrap();
        assert_eq!(bound(&dir).kept, Kept::File);
        // Moved, then locked at the next start: the file signs meanwhile.
        secure_storage::lock_quietly(false);
        load_key(&dir, "pc").unwrap();
        secure_storage::forget_held();
        secure_storage::lock_quietly(true);
        load_key(&dir, "pc").unwrap();
        assert_eq!(loaded().0.map(|key| public_of(&key)), Some(public_of(&key)));
        assert!(dir.join(DEVICE_KEY_FILE).exists());
        assert!(!bound(&dir).owes);
        act_as(None);
    }

    #[test]
    fn locked_store_waits() {
        let dir = folder();
        load_key(&dir, "pc").unwrap();
        let current = loaded().1;
        secure_storage::forget_held();
        secure_storage::lock_quietly(true);
        load_key(&dir, "pc").unwrap();
        let (key, waits_for, kept) = loaded();
        assert!(key.is_none());
        assert_eq!((waits_for, kept), (current.clone(), Kept::Store));
        assert!(bound(&dir).owes);
        assert_eq!(super::super::key_id().unwrap(), current);
        act_as(None);
    }

    #[test]
    fn waiting_first_key_stays_unbegun() {
        let dir = folder();
        load_key(&dir, "pc").unwrap();
        secure_storage::forget_held();
        secure_storage::lock_quietly(true);
        load_key(&dir, "pc").unwrap();
        let db = crate::db::connection::Database::open_in_memory().unwrap();
        db.with_transaction(super::super::open)
            .unwrap()
            .keep()
            .unwrap();
        assert!(bound(&dir).unbegun);
        secure_storage::lock_quietly(false);
        act_as(None);
    }

    #[test]
    fn memory_key_found_in_store() {
        let dir = folder();
        let key = test_pc("memory").0;
        // The store took the key as the run closed, before the binding said so.
        bind(&dir, &key, &[], Kept::Memory, None);
        secure_storage::store_ledger_key(&public_of(&key), &seed_of(&key)).unwrap();
        load_key(&dir, "pc").unwrap();
        assert_eq!(loaded().1, public_of(&key));
        assert_eq!(loaded().2, Kept::Store);
        assert_eq!(bound(&dir).kept, Kept::Store);
        act_as(None);
    }

    #[test]
    fn lost_key_keeps_owed_pins() {
        let dir = folder();
        let key = test_pc("waited").0;
        bind(&dir, &key, &[], Kept::Store, None);
        let mut found = bound(&dir);
        found.owes = true;
        binding::write(&dir, &found).unwrap();
        // The store answers without the key a run that waited left.
        load_key(&dir, "pc").unwrap();
        assert_ne!(loaded().1, public_of(&key));
        assert!(bound(&dir).owes);
        assert!(with_identity(|pc| pc.owes).unwrap());
        act_as(None);
    }

    #[test]
    fn fresh_file_key_named_first() {
        let dir = folder();
        // No store answers, so the new key goes into its file.
        secure_storage::fail_next(1, false);
        load_key(&dir, "pc").unwrap();
        let (key, current, kept) = loaded();
        assert_eq!(kept, Kept::File);
        assert_eq!(bound(&dir).current, current);
        assert!(bound(&dir).unbegun);
        // A start that went down before it began drops the file first.
        let db = crate::db::connection::Database::open_in_memory().unwrap();
        db.with_conn(super::super::identity::drop_key_made_now)
            .unwrap();
        assert!(!dir.join(DEVICE_KEY_FILE).exists());
        assert!(!dir.join(DEVICE_KEY_BINDING_FILE).exists());
        assert!(key.is_some());
        act_as(None);
    }

    #[test]
    fn lost_key_begins_anew() {
        let dir = folder();
        load_key(&dir, "pc").unwrap();
        let (_, first, _) = loaded();
        super::super::identity::note_began().unwrap();
        // The store answers without it, as after it was wiped.
        secure_storage::clear_ledger_key(&first).unwrap();
        secure_storage::forget_held();
        load_key(&dir, "pc").unwrap();
        let (key, second, kept) = loaded();
        assert!(key.is_some());
        assert_ne!(second, first);
        assert_eq!(kept, Kept::Store);
        assert!(!bound(&dir).unbegun);
        assert!(super::super::own_keys().unwrap().contains(&first));
        act_as(None);
    }

    /// Writes a binding in `dir` that names `current` and `earlier`.
    fn bind(
        dir: &Path,
        current: &SigningKey,
        earlier: &[&SigningKey],
        kept: Kept,
        pending: Option<&SigningKey>,
    ) {
        let current = public_of(current);
        binding::write(
            dir,
            &Binding {
                marker: binding::marker(&current),
                current,
                earlier: earlier.iter().map(|key| public_of(key)).collect(),
                kept,
                pending: pending.map(public_of),
                unbegun: false,
                owes: false,
                copied_from: None,
            },
        )
        .unwrap();
    }

    #[test]
    fn store_loss_keeps_earlier_keys() {
        let dir = folder();
        let (earlier, key) = (test_pc("earlier").0, test_pc("current").0);
        bind(&dir, &key, &[&earlier], Kept::Store, None);
        // The store lost the current key, which the file from the move holds.
        fs::write(dir.join(DEVICE_KEY_FILE), seed_of(&key)).unwrap();
        load_key(&dir, "pc").unwrap();
        assert_eq!(loaded().1, public_of(&key));
        assert_eq!(bound(&dir).earlier, [public_of(&earlier)]);
        act_as(None);
    }

    #[test]
    fn file_key_down_before_binding() {
        let dir = folder();
        let (old, new) = (test_pc("old").0, test_pc("new").0);
        bind(&dir, &old, &[], Kept::File, Some(&new));
        // Down after the new key went into its file, before the binding.
        fs::write(dir.join(DEVICE_KEY_PREVIOUS_FILE), seed_of(&old) + "\n").unwrap();
        fs::write(dir.join(DEVICE_KEY_FILE), seed_of(&new)).unwrap();
        load_key(&dir, "pc").unwrap();
        assert_eq!(loaded().1, public_of(&old));
        assert_eq!(
            fs::read_to_string(dir.join(DEVICE_KEY_FILE)).unwrap(),
            seed_of(&old)
        );
        assert_eq!(bound(&dir).pending, None);
        assert_eq!(stored(&public_of(&new)), None);
        // The next start keeps the old key and ends the move.
        load_key(&dir, "pc").unwrap();
        assert_eq!(loaded().1, public_of(&old));
        assert!(!dir.join(DEVICE_KEY_FILE).exists());
        act_as(None);
    }

    #[test]
    fn move_ends_after_restore() {
        let dir = folder();
        let (earlier, key) = (test_pc("earlier").0, test_pc("current").0);
        // A restore made a new key before a start removed the moved files.
        bind(&dir, &key, &[&earlier], Kept::Store, None);
        for stored_key in [&earlier, &key] {
            secure_storage::store_ledger_key(&public_of(stored_key), &seed_of(stored_key)).unwrap();
        }
        fs::write(dir.join(DEVICE_KEY_FILE), seed_of(&earlier)).unwrap();
        load_key(&dir, "pc").unwrap();
        assert!(!dir.join(DEVICE_KEY_FILE).exists());
        assert_eq!(loaded().1, public_of(&key));
        act_as(None);
    }

    #[test]
    fn downgrade_key_goes_on() {
        let dir = folder();
        let (earlier, key) = (test_pc("earlier").0, test_pc("current").0);
        bind(&dir, &key, &[&earlier], Kept::Store, None);
        for stored_key in [&earlier, &key] {
            secure_storage::store_ledger_key(&public_of(stored_key), &seed_of(stored_key)).unwrap();
        }
        // An older Vaultime found no key file and made a key of its own.
        let older = test_pc("older").0;
        fs::write(dir.join(DEVICE_KEY_FILE), seed_of(&older)).unwrap();
        load_key(&dir, "pc").unwrap();
        assert_eq!(loaded().1, public_of(&older));
        assert_eq!(stored(&public_of(&older)), Some(seed_of(&older)));
        let found = bound(&dir);
        assert_eq!(found.kept, Kept::Store);
        assert_eq!(found.earlier, [public_of(&earlier), public_of(&key)]);
        // The next start ends the move of its file.
        load_key(&dir, "pc").unwrap();
        assert_eq!(loaded().1, public_of(&older));
        assert!(!dir.join(DEVICE_KEY_FILE).exists());
        act_as(None);
    }

    #[test]
    fn passing_key_moves_once() {
        let dir = folder();
        let key = test_pc("passing").0;
        fs::write(dir.join(DEVICE_KEY_PASSING_FILE), seed_of(&key)).unwrap();
        load_key(&dir, "pc").unwrap();
        assert_eq!(loaded().1, public_of(&key));
        assert!(bound(&dir).unbegun);
        assert!(!dir.join(DEVICE_KEY_PASSING_FILE).exists());
        assert_eq!(stored(&public_of(&key)), Some(seed_of(&key)));
        assert!(dir.join(DEVICE_KEY_BINDING_FILE).exists());
        act_as(None);
    }
}
