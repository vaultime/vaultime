// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The usage history as the phone hands it over.

use serde::{Deserialize, Serialize};

/// One entry of the usage history as the phone recorded it: Android's event
/// type, its time in milliseconds since 1970, the app and its activity.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RawUsageEvent {
    pub kind: i32,
    pub at_ms: i64,
    #[serde(default)]
    pub package: String,
    #[serde(default)]
    pub class: String,
    /// Whether a read cannot place it on the phone's timeline, as for a
    /// line of the usage journal, which keeps the time it was copied at
    /// while a set of the clock since may have moved Android's history.
    /// Never stored.
    #[serde(skip)]
    pub unplaced: bool,
}

// The types of Android's `UsageEvents.Event` that move a stretch.
const ACTIVITY_RESUMED: i32 = 1;
const ACTIVITY_PAUSED: i32 = 2;
const SCREEN_NON_INTERACTIVE: i32 = 16;
const ACTIVITY_STOPPED: i32 = 23;
const DEVICE_SHUTDOWN: i32 = 26;
const DEVICE_STARTUP: i32 = 27;

/// The event types a read asks the phone for, all others move no stretch.
/// An activity pauses before it stops, unless its app went away while it
/// was in front, as when the app crashed, so only a stop without a pause
/// before it ends a stretch. The Kotlin side names them, and a test holds it
/// to this list.
#[cfg(test)]
pub(super) const STRETCH_KINDS: [i32; 6] = [
    ACTIVITY_RESUMED,
    ACTIVITY_PAUSED,
    SCREEN_NON_INTERACTIVE,
    ACTIVITY_STOPPED,
    DEVICE_SHUTDOWN,
    DEVICE_STARTUP,
];

/// What an event means for the stretches apps spend in front.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UsageKind {
    /// An activity of the app came to the front.
    Resumed,
    /// An activity of the app left the front.
    Left,
    /// An activity of the app stopped, after it left the front or, when its
    /// app went away, without leaving it first.
    Stopped,
    /// The screen turned off.
    ScreenOff,
    /// The phone shut down.
    Shutdown,
    /// The phone started, after a shutdown or without one, as after a crash.
    Startup,
}

impl RawUsageEvent {
    /// None for the kinds that move no stretch.
    pub(super) fn usage_kind(&self) -> Option<UsageKind> {
        match self.kind {
            ACTIVITY_RESUMED => Some(UsageKind::Resumed),
            ACTIVITY_PAUSED => Some(UsageKind::Left),
            ACTIVITY_STOPPED => Some(UsageKind::Stopped),
            SCREEN_NON_INTERACTIVE => Some(UsageKind::ScreenOff),
            DEVICE_SHUTDOWN => Some(UsageKind::Shutdown),
            DEVICE_STARTUP => Some(UsageKind::Startup),
            _ => None,
        }
    }
}

/// Events for the tests, by the names Android gives their types.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    fn event(kind: i32, at_ms: i64, package: &str, class: &str) -> RawUsageEvent {
        RawUsageEvent {
            kind,
            at_ms,
            package: package.into(),
            class: class.into(),
            unplaced: false,
        }
    }

    pub(crate) fn resumed(at_ms: i64, package: &str) -> RawUsageEvent {
        resumed_activity(at_ms, package, "Main")
    }

    pub(crate) fn resumed_activity(at_ms: i64, package: &str, class: &str) -> RawUsageEvent {
        event(ACTIVITY_RESUMED, at_ms, package, class)
    }

    pub(crate) fn paused(at_ms: i64, package: &str) -> RawUsageEvent {
        paused_activity(at_ms, package, "Main")
    }

    pub(crate) fn paused_activity(at_ms: i64, package: &str, class: &str) -> RawUsageEvent {
        event(ACTIVITY_PAUSED, at_ms, package, class)
    }

    pub(crate) fn stopped_activity(at_ms: i64, package: &str, class: &str) -> RawUsageEvent {
        event(ACTIVITY_STOPPED, at_ms, package, class)
    }

    pub(crate) fn screen_off(at_ms: i64) -> RawUsageEvent {
        event(SCREEN_NON_INTERACTIVE, at_ms, "android", "")
    }

    pub(crate) fn shutdown(at_ms: i64) -> RawUsageEvent {
        event(DEVICE_SHUTDOWN, at_ms, "android", "")
    }

    pub(crate) fn startup(at_ms: i64) -> RawUsageEvent {
        event(DEVICE_STARTUP, at_ms, "android", "")
    }
}
