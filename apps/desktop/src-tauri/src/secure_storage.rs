// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The cloud sign-in and keys, kept in the system's credential store.

use argon2::Argon2;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use crate::constants::BACKUP_KEY_BYTES;
use crate::error::{Result, VaultimeError};

// Renaming the service or an account would lose the stored logins and keys.
// Development builds keep their own entries, as a renewal from one would end
// the sign-in of the installed app.
const INSTALLED_SERVICE: &str = "de.codfish.vaultime";
const KEYRING_SERVICE: &str = if cfg!(debug_assertions) {
    "de.codfish.vaultime.dev"
} else {
    INSTALLED_SERVICE
};
const CLOUD_SESSION_ACCOUNT: &str = "cloud-session";
const CLOUD_BACKUP_KEY_ACCOUNT_PREFIX: &str = "cloud-backup-key:";
/// The sign-in from 0.8 on, which the core keeps instead of the page.
const ACCOUNT_SESSION_ACCOUNT: &str = "cloud-account";
const ACCOUNT_KEY_ACCOUNT_PREFIX: &str = "cloud-account-key:";
/// The fingerprint of a server's own certificate the player trusted, by
/// its address. It stays with this device, as backups leave the store out.
const SERVER_CERTIFICATE_ACCOUNT_PREFIX: &str = "cloud-server-certificate:";
/// This install's static key for pairings over the network at home.
const PAIRING_KEY_ACCOUNT: &str = "pairing-key";
/// Written and deleted again to see that the store takes writes.
const WRITE_CHECK_ACCOUNT: &str = "write-check";

#[cfg(not(test))]
use keyring_store as store;
#[cfg(test)]
use memory_store as store;

pub fn store_cloud_session(session_json: &str) -> Result<()> {
    store::set(CLOUD_SESSION_ACCOUNT, session_json)
}

pub fn load_cloud_session() -> Result<Option<String>> {
    store::get(CLOUD_SESSION_ACCOUNT)
}

pub fn clear_cloud_session() -> Result<()> {
    store::delete(CLOUD_SESSION_ACCOUNT)
}

pub fn store_account_session(json: &str) -> Result<()> {
    store::set(ACCOUNT_SESSION_ACCOUNT, json)
}

pub fn load_account_session() -> Result<Option<String>> {
    store::get(ACCOUNT_SESSION_ACCOUNT)
}

pub fn clear_account_session() -> Result<()> {
    store::delete(ACCOUNT_SESSION_ACCOUNT)
}

pub fn store_account_key(account_id: &str, stored: &str) -> Result<()> {
    store::set(&format!("{ACCOUNT_KEY_ACCOUNT_PREFIX}{account_id}"), stored)
}

pub fn load_account_key(account_id: &str) -> Result<Option<String>> {
    store::get(&format!("{ACCOUNT_KEY_ACCOUNT_PREFIX}{account_id}"))
}

pub fn store_server_certificate(address: &str, fingerprint: &str) -> Result<()> {
    store::set(
        &format!("{SERVER_CERTIFICATE_ACCOUNT_PREFIX}{address}"),
        fingerprint,
    )
}

pub fn load_server_certificate(address: &str) -> Result<Option<String>> {
    store::get(&format!("{SERVER_CERTIFICATE_ACCOUNT_PREFIX}{address}"))
}

pub fn store_pairing_key(stored: &str) -> Result<()> {
    store::set(PAIRING_KEY_ACCOUNT, stored)
}

pub fn load_pairing_key() -> Result<Option<String>> {
    store::get(PAIRING_KEY_ACCOUNT)
}

pub fn clear_account_key(account_id: &str) -> Result<()> {
    store::delete(&format!("{ACCOUNT_KEY_ACCOUNT_PREFIX}{account_id}"))
}

/// Fails while the store takes no writes. A locked Secret Service answers a
/// read of a missing entry without asking to be unlocked, while a write asks.
pub fn check_writes() -> Result<()> {
    store::set(WRITE_CHECK_ACCOUNT, "1")?;
    store::delete(WRITE_CHECK_ACCOUNT)
}

/// Stores the key a passphrase gives. With `expected_key_check`, the key check
/// of the newest cloud backup, a passphrase that does not open it is refused.
pub fn store_cloud_backup_key(
    account_id: &str,
    passphrase: &str,
    expected_key_check: Option<&str>,
) -> Result<()> {
    let key = derive_cloud_backup_key(account_id, passphrase)?;
    if let Some(expected) = expected_key_check
        && expected != crate::backup::crypto::key_check(&key)?
    {
        return Err(VaultimeError::Invalid(
            "This passphrase does not open the cloud backups of this account.".into(),
        ));
    }
    let encoded = STANDARD.encode(key);
    store::set(&backup_key_account(account_id), &encoded)?;
    Ok(())
}

/// The account's backup key, None while no passphrase is set on this PC.
pub fn find_cloud_backup_key(account_id: &str) -> Result<Option<[u8; BACKUP_KEY_BYTES]>> {
    let Some(encoded) = load_cloud_backup_key_encoded(account_id)? else {
        return Ok(None);
    };
    let decoded = STANDARD
        .decode(encoded)
        .map_err(|error| VaultimeError::Cloud(format!("invalid stored backup key: {error}")))?;

    let bytes: [u8; BACKUP_KEY_BYTES] = decoded
        .try_into()
        .map_err(|_| VaultimeError::Cloud("stored backup key has an unexpected length".into()))?;

    Ok(Some(bytes))
}

pub fn clear_cloud_backup_key(account_id: &str) -> Result<()> {
    store::delete(&backup_key_account(account_id))?;
    Ok(())
}

fn derive_cloud_backup_key(account_id: &str, passphrase: &str) -> Result<[u8; BACKUP_KEY_BYTES]> {
    let salt = format!("vaultime-cloud-backup-passphrase:{account_id}");
    let mut output = [0_u8; BACKUP_KEY_BYTES];
    Argon2::default()
        .hash_password_into(passphrase.as_bytes(), salt.as_bytes(), &mut output)
        .map_err(|error| VaultimeError::Cloud(format!("failed to derive backup key: {error}")))?;
    Ok(output)
}

fn backup_key_account(account_id: &str) -> String {
    format!("{CLOUD_BACKUP_KEY_ACCOUNT_PREFIX}{account_id}")
}

fn load_cloud_backup_key_encoded(account_id: &str) -> Result<Option<String>> {
    store::get(&backup_key_account(account_id))
}

/// The system's credential store: the Windows Credential Manager, the
/// Secret Service on Linux, the Keychain on macOS, or on Android a file of
/// its own sealed with a key in the Keystore.
mod keyring_store {
    #[cfg(desktop)]
    use keyring::Entry;
    // A phone's store is set when the app starts (`phone::android`).
    #[cfg(mobile)]
    use keyring_core::Entry;
    use keyring_core::Error;

    use crate::error::{Result, VaultimeError};

    /// The ignored test writes to a service of its own, never to the app's.
    const SERVICE: &str = if cfg!(test) {
        "de.codfish.vaultime.test"
    } else {
        super::KEYRING_SERVICE
    };

    /// The pairing key goes with the pins next to the database, which a
    /// development build shares with the installed app, so both keep it in
    /// the installed app's entry.
    fn service(account: &str) -> &'static str {
        if account == super::PAIRING_KEY_ACCOUNT && !cfg!(test) {
            super::INSTALLED_SERVICE
        } else {
            SERVICE
        }
    }

    pub(super) fn get(account: &str) -> Result<Option<String>> {
        match entry(account)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(Error::NoEntry) => Ok(None),
            Err(error) => Err(failed(error)),
        }
    }

    pub(super) fn set(account: &str, value: &str) -> Result<()> {
        entry(account)?.set_password(value).map_err(failed)
    }

    pub(super) fn delete(account: &str) -> Result<()> {
        match entry(account)?.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(error) => Err(failed(error)),
        }
    }

    fn entry(account: &str) -> Result<Entry> {
        Entry::new(service(account), account).map_err(|error| {
            VaultimeError::Cloud(format!("failed to access secure storage: {error}"))
        })
    }

    fn failed(error: Error) -> VaultimeError {
        VaultimeError::Cloud(format!("secure storage error: {error}"))
    }
}

#[cfg(test)]
pub use memory_store::{fail_next, share, shared};

/// Secrets of the test thread, so tests never touch the system's store. A
/// test that runs on more threads hands them on with `shared` and `share`.
#[cfg(test)]
mod memory_store {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, PoisonError};

    use crate::error::{Result, VaultimeError};

    pub type Secrets = Arc<Mutex<HashMap<String, String>>>;

    thread_local! {
        static SECRETS: RefCell<Secrets> = RefCell::default();
        /// The calls of this thread left to fail, and whether reads count.
        static FAILING: Cell<(usize, bool)> = const { Cell::new((0, false)) };
    }

    /// Makes the next `count` writes of this thread fail, and its reads too
    /// with `reads`, as a store that stops answering.
    pub fn fail_next(count: usize, reads: bool) {
        FAILING.set((count, reads));
    }

    fn answers(read: bool) -> Result<()> {
        let (count, reads) = FAILING.get();
        if count == 0 || (read && !reads) {
            return Ok(());
        }
        FAILING.set((count - 1, reads));
        Err(VaultimeError::Cloud(
            "secure storage error: the store did not answer".into(),
        ))
    }

    /// The secrets of this thread, for another thread of the same test.
    pub fn shared() -> Secrets {
        SECRETS.with_borrow(Arc::clone)
    }

    /// Makes `secrets` the ones of this thread.
    pub fn share(secrets: Secrets) {
        SECRETS.set(secrets);
    }

    fn with<T>(change: impl FnOnce(&mut HashMap<String, String>) -> T) -> T {
        SECRETS.with_borrow(|secrets| {
            change(&mut secrets.lock().unwrap_or_else(PoisonError::into_inner))
        })
    }

    pub(super) fn get(account: &str) -> Result<Option<String>> {
        answers(true)?;
        Ok(with(|secrets| secrets.get(account).cloned()))
    }

    pub(super) fn set(account: &str, value: &str) -> Result<()> {
        answers(false)?;
        with(|secrets| secrets.insert(account.into(), value.into()));
        Ok(())
    }

    pub(super) fn delete(account: &str) -> Result<()> {
        answers(false)?;
        with(|secrets| secrets.remove(account));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCOUNT: &str = "account-1";
    const PASSPHRASE: &str = "correct horse battery staple";

    // Writes to the real OS credential store, so it only runs on request:
    // cargo test -- --ignored os_credential_store
    #[test]
    #[ignore = "touches the OS credential store"]
    fn os_credential_store_round_trip() {
        let account = "test-round-trip";
        keyring_store::set(account, "secret-value").unwrap();
        assert_eq!(
            keyring_store::get(account).unwrap().as_deref(),
            Some("secret-value")
        );
        keyring_store::delete(account).unwrap();
        assert_eq!(keyring_store::get(account).unwrap(), None);
        keyring_store::delete(account).unwrap();
    }

    #[cfg(debug_assertions)]
    #[test]
    fn development_builds_leave_the_installed_apps_entries_alone() {
        assert_eq!(KEYRING_SERVICE, "de.codfish.vaultime.dev");
    }

    // Existing cloud backups must stay decryptable across crate upgrades.
    #[test]
    fn backup_key_derivation_is_stable() {
        let key = derive_cloud_backup_key(ACCOUNT, PASSPHRASE).unwrap();
        assert_eq!(
            crate::hex::encode(&key),
            "b1b95eb48a327cdd6aeb2d20d560f2798763232685640fbe390ccbf5d8ecdcc9"
        );
    }

    #[test]
    fn keeps_the_sign_in_until_it_is_cleared() {
        assert_eq!(load_cloud_session().unwrap(), None);
        store_cloud_session("{}").unwrap();
        assert_eq!(load_cloud_session().unwrap().as_deref(), Some("{}"));
        clear_cloud_session().unwrap();
        clear_cloud_session().unwrap();
        assert_eq!(load_cloud_session().unwrap(), None);
    }

    #[test]
    fn keeps_a_backup_key_per_account() {
        assert_eq!(find_cloud_backup_key(ACCOUNT).unwrap(), None);
        store_cloud_backup_key(ACCOUNT, PASSPHRASE, None).unwrap();
        assert_eq!(
            find_cloud_backup_key(ACCOUNT).unwrap(),
            Some(derive_cloud_backup_key(ACCOUNT, PASSPHRASE).unwrap())
        );
        assert_eq!(find_cloud_backup_key("account-2").unwrap(), None);

        clear_cloud_backup_key(ACCOUNT).unwrap();
        assert_eq!(find_cloud_backup_key(ACCOUNT).unwrap(), None);
    }

    #[test]
    fn refuses_a_passphrase_that_does_not_open_the_newest_backup() {
        let key = derive_cloud_backup_key(ACCOUNT, PASSPHRASE).unwrap();
        let check = crate::backup::crypto::key_check(&key).unwrap();
        assert!(store_cloud_backup_key(ACCOUNT, "wrong passphrase", Some(&check)).is_err());
        assert_eq!(find_cloud_backup_key(ACCOUNT).unwrap(), None);
        store_cloud_backup_key(ACCOUNT, PASSPHRASE, Some(&check)).unwrap();
        assert_eq!(find_cloud_backup_key(ACCOUNT).unwrap(), Some(key));
    }

    #[test]
    fn a_damaged_stored_key_is_an_error() {
        store::set(&backup_key_account(ACCOUNT), "not base64!").unwrap();
        assert!(find_cloud_backup_key(ACCOUNT).is_err());
        store::set(&backup_key_account(ACCOUNT), &STANDARD.encode([1_u8; 3])).unwrap();
        assert!(find_cloud_backup_key(ACCOUNT).is_err());
    }
}
