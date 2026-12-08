// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Loads this PC's key at a start, see `load_key`.

use super::binding::{self, Binding, Kept};
use super::identity::{
    Identity, install, list_own_keys, parse_seed, public_of, random_seed, read_optional,
    read_previous, replace_private, store_seed,
};
use crate::constants::{DEVICE_KEY_FILE, DEVICE_KEY_PASSING_FILE};
use crate::error::{Result, VaultimeError};
use crate::hex;
use crate::secure_storage;
use ed25519_dalek::SigningKey;
use log::warn;
use std::fs;
use std::path::Path;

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

#[cfg(test)]
mod tests {
    use super::super::identity::{NewKey, act_as, identity, test_pc};
    use super::*;
    use crate::constants::DEVICE_KEY_PREVIOUS_FILE;
    use crate::test_support::scratch;
    use std::fs;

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
