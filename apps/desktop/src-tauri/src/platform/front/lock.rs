// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Whether the session's lock screen is up, as logind tells it. The lock
//! screens of KDE Plasma and GNOME note it there, while the window manager
//! may still name the window before them as the one in front. Those of
//! Sway, Hyprland and niri note nothing, so there a session reads as open.

use std::sync::OnceLock;

use zbus::blocking::Connection;
use zbus::zvariant::OwnedValue;

use crate::constants::LOGIND_CALL_TIMEOUT;

/// logind's name on the system bus.
const LOGIND: &str = "org.freedesktop.login1";
/// The session of the caller, or the display session of its user for a
/// program outside one, as one the desktop started runs.
const SESSION_PATH: &str = "/org/freedesktop/login1/session/auto";
const SESSION: &str = "org.freedesktop.login1.Session";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
/// The property a lock screen sets while it is up.
const LOCKED_HINT: &str = "LockedHint";

/// Whether the lock screen of this session is up.
pub(crate) fn session_locked() -> bool {
    static SYSTEM_BUS: OnceLock<Option<Connection>> = OnceLock::new();
    #[cfg(test)]
    if !super::REACH_DESKTOP.load(std::sync::atomic::Ordering::SeqCst) {
        return false;
    }
    SYSTEM_BUS
        .get_or_init(|| {
            zbus::blocking::connection::Builder::system()
                .ok()?
                .method_timeout(LOGIND_CALL_TIMEOUT)
                .build()
                .ok()
        })
        .as_ref()
        .is_some_and(locked_on)
}

/// Whether logind on `bus` tells that the session's lock screen is up. A
/// logind that does not answer, or none, leaves the session open.
fn locked_on(bus: &Connection) -> bool {
    bus.call_method(
        Some(LOGIND),
        SESSION_PATH,
        Some(PROPERTIES),
        "Get",
        &(SESSION, LOCKED_HINT),
    )
    .ok()
    .and_then(|reply| reply.body().deserialize::<OwnedValue>().ok())
    .and_then(|value| bool::try_from(value).ok())
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::front::tests::Bus;

    /// logind's session, with its lock screen up or not.
    struct FakeSession {
        locked: bool,
    }

    #[zbus::interface(name = "org.freedesktop.login1.Session")]
    impl FakeSession {
        #[zbus(property, name = "LockedHint")]
        fn locked_hint(&self) -> bool {
            self.locked
        }
    }

    #[test]
    fn logind_tells_lock_screen() {
        assert!(!locked_on(&Bus::start().connect()), "no logind");
        for locked in [true, false] {
            let bus = Bus::start();
            let _logind = zbus::blocking::connection::Builder::address(bus.address())
                .unwrap()
                .name(LOGIND)
                .unwrap()
                .serve_at(SESSION_PATH, FakeSession { locked })
                .unwrap()
                .build()
                .unwrap();
            assert_eq!(locked_on(&bus.connect()), locked);
        }
    }
}
