// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The keys the core keeps in the system's credential store, which work in
//! the background reads only without asking, so a locked store never opens
//! a prompt nobody waits for, nor one a device on the network brings up.
//! Once the window comes in front, the first time in a run, the core reads
//! the keys it needs, which may have the store ask the player to unlock it,
//! and holds them for the run, so the work in the background finds them. A
//! store that stays locked then waits for the player's Unlock.

use std::path::Path;

use crate::cloud::session;
use crate::pairing::{self, pins};

/// What a read in front found.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Loaded {
    /// The pairing key, which syncs with paired devices need.
    pub pairing: bool,
    /// The cloud sign-in, its key and its server's certificate, which the
    /// automatic merges and backups need.
    pub cloud: bool,
}

/// Reads, as the player is in front, the keys the work in the background
/// will need: the pairing key while a device is paired and it is not held
/// yet, and the cloud sign-in unless `cloud` says cloud backup is off. A key
/// the store gives no answer for stays unread, which the work that needs it
/// says.
pub fn load_in_front(app_dir: &Path, cloud: bool) -> Loaded {
    // A computer that removed this device is never dialed again.
    let paired = pins::load(app_dir).is_ok_and(|pins| {
        pins.devices
            .iter()
            .any(|pin| pin.role != pins::Role::Host || pin.removed() != Some(pins::Removed::There))
    });
    let pairing = paired
        && !pairing::key_held()
        && pairing::unlock(app_dir)
            .inspect_err(|error| log::warn!("could not read the pairing key: {error}"))
            .is_ok();
    let cloud = cloud
        && session::unlock()
            .inspect_err(|error| log::warn!("could not read the cloud sign-in: {error}"))
            .is_ok_and(|signed_in| signed_in);
    Loaded { pairing, cloud }
}

/// Whether this device uses cloud backup, the only time the core reads the
/// cloud sign-in or reaches the account's server. Unset on PCs from before
/// the switch, whose start decides it, it counts as on, and a setting that
/// does not read as off.
pub fn cloud_backup_on(db: &crate::db::connection::Database) -> bool {
    crate::db::repo::settings::get_setting(db, crate::constants::CLOUD_BACKUP_SETTING)
        .is_ok_and(|setting| setting.as_deref() != Some("false"))
}

/// Reads the keys the background needs the first time the window comes in
/// front in this run, and tells the pages what it read.
#[cfg(desktop)]
pub fn on_front<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    use std::sync::atomic::{AtomicBool, Ordering};
    use tauri::{Emitter, Manager};

    /// Whether the window came in front in this run.
    static IN_FRONT_BEFORE: AtomicBool = AtomicBool::new(false);
    if IN_FRONT_BEFORE.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("vaultime-credentials".into())
        .spawn(move || {
            let app_dir = app.state::<crate::AppContext>().app_dir.clone();
            let cloud =
                cloud_backup_on(&app.state::<std::sync::Arc<crate::db::connection::Database>>());
            let loaded = load_in_front(&app_dir, cloud);
            // Quietly, after the reads that may have unlocked the store.
            crate::boot::retry_key(
                &app,
                &app.state::<std::sync::Arc<crate::db::connection::Database>>(),
            );
            if loaded.pairing {
                let _ = app.emit(crate::constants::PAIRING_CHANGED_EVENT, ());
            }
            if loaded.cloud {
                let _ = app.emit(crate::constants::CLOUD_SIGN_IN_READ_EVENT, ());
            }
        });
    if let Err(error) = spawned {
        log::warn!("could not read the keys of this device: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pairing::{KeyTrouble, Reading, own_key};
    use crate::secure_storage;

    fn guest() -> pins::Pin {
        pins::Pin {
            role: pins::Role::Guest,
            device_id: "phone".into(),
            name: "Pixel".into(),
            platform: "android".into(),
            key: pins::key_text(&[7; 32]),
            addresses: Vec::new(),
            paired_at: "2026-12-03T01:00:00Z".into(),
            last_sync: None,
            last_error: Some(pairing::KEY_LOCKED.into()),
            waiting: None,
            networks: Vec::new(),
            locked: true,
            removal: None,
        }
    }

    #[test]
    fn front_window_reads_pairing_key() {
        let dir = crate::test_support::scratch("credentials-front");
        std::fs::create_dir_all(&*dir).unwrap();
        let made = own_key(Reading::Pairing).unwrap();
        pairing::forget_key();
        // A new run whose store stays locked to the background.
        secure_storage::lock_quietly(true);
        assert!(matches!(
            own_key(Reading::Background),
            Err(KeyTrouble::Locked)
        ));
        // With nothing paired, or only a computer that removed this
        // device, it reads nothing.
        assert_eq!(load_in_front(&dir, false), Loaded::default());
        let mut removed = pins::Pin {
            role: pins::Role::Host,
            ..guest()
        };
        removed.note_removed(pins::Removed::There);
        pins::update(&dir, |pins| pins.pin(removed)).unwrap();
        assert_eq!(load_in_front(&dir, false), Loaded::default());
        assert!(matches!(
            own_key(Reading::Background),
            Err(KeyTrouble::Locked)
        ));
        pins::update(&dir, |pins| pins.pin(guest())).unwrap();
        assert_eq!(
            load_in_front(&dir, false),
            Loaded {
                pairing: true,
                cloud: false
            }
        );
        assert_eq!(own_key(Reading::Background).unwrap(), made);
        let pin = pins::load(&dir).unwrap().guests().next().cloned().unwrap();
        assert_eq!((pin.locked, pin.last_error), (false, None));
        // Held for the run, so it reads no more.
        assert_eq!(load_in_front(&dir, false), Loaded::default());
        secure_storage::lock_quietly(false);
        pairing::forget_key();
    }

    #[test]
    fn window_reads_cloud_sign_in() {
        // The window comes in front, with cloud backup off and then on.
        let dir = crate::test_support::scratch("credentials-cloud");
        std::fs::create_dir_all(&*dir).unwrap();
        let stored = session::Stored {
            server: "https://cloud.example.com".into(),
            account_id: "account-1".into(),
            username: "anna".into(),
            device_id: "device-1".into(),
            access_token: "access".into(),
            refresh_token: "refresh".into(),
            expires_at: chrono::Utc::now() + chrono::TimeDelta::minutes(15),
            refresh_expires_at: chrono::Utc::now() + chrono::TimeDelta::days(30),
        };
        session::keep(
            &stored,
            &crate::cloud::keys::AccountKey::new().unwrap(),
            crate::cloud::record::Trust::None,
        )
        .unwrap();
        secure_storage::forget_held();
        secure_storage::lock_quietly(true);
        let background =
            || secure_storage::quietly(session::Online::open).map(|online| online.account_id);
        assert_eq!(background().unwrap_err().kind(), "locked");
        // With cloud backup off, it reads nothing.
        assert_eq!(load_in_front(&dir, false), Loaded::default());
        assert_eq!(background().unwrap_err().kind(), "locked");
        assert_eq!(
            load_in_front(&dir, true),
            Loaded {
                pairing: false,
                cloud: true
            }
        );
        assert_eq!(background().unwrap(), "account-1");
        secure_storage::lock_quietly(false);
    }
}
