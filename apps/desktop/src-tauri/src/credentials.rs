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

use crate::pairing::{self, pins};

/// What a read in front found.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Loaded {
    /// The pairing key, which syncs with paired devices need.
    pub pairing: bool,
}

/// Reads, as the player is in front, the keys the work in the background
/// will need and does not hold yet: the pairing key while a device is
/// paired. A key the store gives no answer for stays unread, which the work
/// that needs it says.
pub fn load_in_front(app_dir: &Path) -> Loaded {
    let paired = pins::load(app_dir).is_ok_and(|pins| !pins.devices.is_empty());
    let pairing = paired
        && !pairing::key_held()
        && pairing::unlock(app_dir)
            .inspect_err(|error| log::warn!("could not read the pairing key: {error}"))
            .is_ok();
    Loaded { pairing }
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
            if load_in_front(&app_dir).pairing {
                let _ = app.emit(crate::constants::PAIRING_CHANGED_EVENT, ());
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
        // With nothing paired, it reads nothing.
        assert_eq!(load_in_front(&dir), Loaded::default());
        assert!(matches!(
            own_key(Reading::Background),
            Err(KeyTrouble::Locked)
        ));
        pins::update(&dir, |pins| pins.pin(guest())).unwrap();
        assert_eq!(load_in_front(&dir), Loaded { pairing: true });
        assert_eq!(own_key(Reading::Background).unwrap(), made);
        let pin = pins::load(&dir).unwrap().devices.remove(0);
        assert_eq!((pin.locked, pin.last_error), (false, None));
        // Held for the run, so it reads no more.
        assert_eq!(load_in_front(&dir), Loaded::default());
        secure_storage::lock_quietly(false);
        pairing::forget_key();
    }
}
