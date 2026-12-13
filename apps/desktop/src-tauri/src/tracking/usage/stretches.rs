// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The stretches apps spent in front, from the usage history.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::events::{RawUsageEvent, UsageKind};
use crate::constants::{USAGE_LATE_STOP_MS, USAGE_SEAMLESS_GAP_MS};

/// A stretch an app spent in front, in milliseconds since 1970.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Stretch {
    pub package: String,
    pub from_ms: i64,
    pub to_ms: i64,
}

/// The stretches the usage history closes, and the start of each one still
/// open after its last event.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct InFront {
    pub closed: Vec<Stretch>,
    pub open: BTreeMap<String, i64>,
}

/// The stretches the apps in `tracked` spent in front, from `events` in the
/// order they happened. A stretch opens when an activity of the app comes
/// to the front and closes once none of its activities is there any more,
/// the screen turns off or the phone shuts down. An activity leaves the
/// front when it pauses, or when it stops without pausing, as its app went
/// away, like after a crash. In split screen another app comes to the front
/// beside it, which leaves its stretch open. A start without a shutdown
/// before it, as after a crash of the phone, closes every stretch at the
/// last event before it, the last moment known.
pub(super) fn in_front(events: &[RawUsageEvent], tracked: &HashSet<String>) -> InFront {
    let mut in_front = InFront::default();
    // The activities of each tracked app in front now.
    let mut activities: HashMap<&str, HashSet<&str>> = HashMap::new();
    let mut screens = Screens::default();
    let mut last_ms = None;
    for event in events {
        let Some(kind) = event.usage_kind() else {
            continue;
        };
        let package = event.package.as_str();
        let class = event.class.as_str();
        match kind {
            UsageKind::Resumed if tracked.contains(package) => {
                activities.entry(package).or_default().insert(class);
                screens.resumed(package, class, event.at_ms);
                in_front
                    .open
                    .entry(package.to_owned())
                    .or_insert(event.at_ms);
            }
            UsageKind::Left if tracked.contains(package) => {
                screens.paused(package, class, event.at_ms);
                leave(&mut activities, &mut in_front, package, class, event.at_ms);
            }
            UsageKind::Stopped if tracked.contains(package) => {
                if !screens.stops_a_paused_one(package, class, event.at_ms) {
                    leave(&mut activities, &mut in_front, package, class, event.at_ms);
                }
            }
            UsageKind::ScreenOff | UsageKind::Shutdown => {
                activities.clear();
                screens = Screens::default();
                in_front.close_all(event.at_ms);
            }
            UsageKind::Startup => {
                activities.clear();
                screens = Screens::default();
                in_front.close_all(last_ms.unwrap_or(event.at_ms));
            }
            UsageKind::Resumed | UsageKind::Left | UsageKind::Stopped => {}
        }
        last_ms = Some(event.at_ms);
    }
    in_front.seamless()
}

/// Takes the activity `class` of `package` out of the front, and closes the
/// app's stretch at `at_ms` once none of its activities is there.
fn leave<'a>(
    activities: &mut HashMap<&'a str, HashSet<&'a str>>,
    in_front: &mut InFront,
    package: &'a str,
    class: &str,
    at_ms: i64,
) {
    let Some(open) = activities.get_mut(package) else {
        return;
    };
    if !open.remove(class) {
        return;
    }
    if open.is_empty() {
        activities.remove(package);
        in_front.close(package, at_ms);
    }
}

/// When the screens of each kind last came to the front and paused, so a
/// stop tells the late stop of a screen that paused before from one that
/// went away while in front.
#[derive(Default)]
struct Screens<'a> {
    resumed_at: HashMap<(&'a str, &'a str), i64>,
    /// The pauses of each kind of screen that no stop followed yet.
    pausing: HashMap<(&'a str, &'a str), Vec<i64>>,
}

impl<'a> Screens<'a> {
    fn resumed(&mut self, package: &'a str, class: &'a str, at_ms: i64) {
        self.resumed_at.insert((package, class), at_ms);
    }

    fn paused(&mut self, package: &'a str, class: &'a str, at_ms: i64) {
        self.pausing
            .entry((package, class))
            .or_default()
            .push(at_ms);
    }

    /// Whether a stop at `at_ms` belongs to a screen of that kind that
    /// paused before: one that paused and no screen of its kind came back
    /// since, or that came back at most `USAGE_LATE_STOP_MS` before, as
    /// Android stops the old screen only once the new one settled. A pause
    /// further back was the same screen coming back without a stop.
    fn stops_a_paused_one(&mut self, package: &'a str, class: &'a str, at_ms: i64) -> bool {
        let resumed = self.resumed_at.get(&(package, class)).copied();
        let Some(pausing) = self.pausing.get_mut(&(package, class)) else {
            return false;
        };
        pausing.retain(|paused| {
            !resumed
                .is_some_and(|resumed| *paused <= resumed && at_ms - resumed > USAGE_LATE_STOP_MS)
        });
        if pausing.is_empty() {
            return false;
        }
        pausing.remove(0);
        true
    }
}

impl InFront {
    /// Joins the stretches of an app less than `USAGE_SEAMLESS_GAP_MS`
    /// apart, like a move between two of its screens, into one.
    fn seamless(mut self) -> Self {
        self.closed
            .sort_by(|a, b| (&a.package, a.from_ms).cmp(&(&b.package, b.from_ms)));
        let mut joined: Vec<Stretch> = Vec::with_capacity(self.closed.len());
        for stretch in self.closed {
            match joined.last_mut() {
                Some(last)
                    if last.package == stretch.package
                        && stretch.from_ms - last.to_ms < USAGE_SEAMLESS_GAP_MS =>
                {
                    last.to_ms = last.to_ms.max(stretch.to_ms);
                }
                _ => joined.push(stretch),
            }
        }
        // A stretch still open goes back to the start of one it follows
        // right after.
        for (package, from_ms) in &mut self.open {
            if let Some(index) = joined.iter().rposition(|stretch| {
                &stretch.package == package && *from_ms - stretch.to_ms < USAGE_SEAMLESS_GAP_MS
            }) {
                *from_ms = joined.remove(index).from_ms;
            }
        }
        self.closed = joined;
        self
    }

    fn close(&mut self, package: &str, at_ms: i64) {
        if let Some(from_ms) = self.open.remove(package)
            && at_ms > from_ms
        {
            self.closed.push(Stretch {
                package: package.to_owned(),
                from_ms,
                to_ms: at_ms,
            });
        }
    }

    fn close_all(&mut self, at_ms: i64) {
        let open: Vec<String> = self.open.keys().cloned().collect();
        for package in open {
            self.close(&package, at_ms);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::events::testing::*;
    use super::*;

    const GAME: &str = "com.example.game";
    const CHAT: &str = "com.example.chat";
    const MINUTE: i64 = 60_000;

    fn tracked() -> HashSet<String> {
        HashSet::from([GAME.to_owned()])
    }

    fn stretch(from_ms: i64, to_ms: i64) -> Stretch {
        Stretch {
            package: GAME.into(),
            from_ms,
            to_ms,
        }
    }

    #[test]
    fn in_front_until_it_leaves() {
        let read = in_front(&[resumed(0, GAME), paused(30 * MINUTE, GAME)], &tracked());
        assert_eq!(read.closed, vec![stretch(0, 30 * MINUTE)]);
        assert!(read.open.is_empty());
    }

    #[test]
    fn non_game_apps_never_count() {
        let read = in_front(&[resumed(0, CHAT), paused(MINUTE, CHAT)], &tracked());
        assert_eq!(read, InFront::default());
    }

    #[test]
    fn screen_off_ends_stretch() {
        // A shutdown ends one as well.
        let events = [
            resumed(0, GAME),
            screen_off(10 * MINUTE),
            // Some phones pause the game only after the screen went off.
            paused(10 * MINUTE + 300, GAME),
            resumed(20 * MINUTE, GAME),
            shutdown(25 * MINUTE),
        ];
        let read = in_front(&events, &tracked());
        assert_eq!(
            read.closed,
            vec![stretch(0, 10 * MINUTE), stretch(20 * MINUTE, 25 * MINUTE)]
        );
        assert!(read.open.is_empty());
    }

    #[test]
    fn start_ends_at_last_event() {
        // A start without a shutdown before it.
        let events = [
            resumed(0, GAME),
            resumed_activity(5 * MINUTE, GAME, "Battle"),
            // The phone died, it starts again two hours later.
            startup(125 * MINUTE),
        ];
        let read = in_front(&events, &tracked());
        assert_eq!(read.closed, vec![stretch(0, 5 * MINUTE)]);
    }

    #[test]
    fn own_screen_change_keeps_front() {
        // Android pauses the old activity, resumes the new one and stops
        // the old one after that.
        let events = [
            resumed_activity(0, GAME, "Menu"),
            paused_activity(10 * MINUTE, GAME, "Menu"),
            resumed_activity(10 * MINUTE + 50, GAME, "Battle"),
            stopped_activity(10 * MINUTE + 400, GAME, "Menu"),
            paused_activity(40 * MINUTE, GAME, "Battle"),
        ];
        let read = in_front(&events, &tracked());
        assert_eq!(read.closed, vec![stretch(0, 40 * MINUTE)]);

        // Still on its second screen when the history ends.
        let read = in_front(&events[..4], &tracked());
        assert!(read.closed.is_empty());
        assert_eq!(read.open, BTreeMap::from([(GAME.to_owned(), 0)]));
    }

    #[test]
    fn old_screen_stop_keeps_front() {
        // The late stop of an earlier screen of the same kind.
        let events = [
            resumed(0, GAME),
            paused(10 * MINUTE, GAME),
            // A new screen of the same kind, then the old one stops.
            resumed(10 * MINUTE + 50, GAME),
            stopped_activity(10 * MINUTE + 400, GAME, "Main"),
            paused(40 * MINUTE, GAME),
        ];
        let read = in_front(&events, &tracked());
        assert_eq!(read.closed, vec![stretch(0, 40 * MINUTE)]);
    }

    #[test]
    fn return_after_gap_starts_stretch() {
        // Coming back after the few seconds that still join two stretches.
        let back = USAGE_SEAMLESS_GAP_MS;
        let events = [
            resumed(0, GAME),
            paused(MINUTE, GAME),
            resumed(MINUTE + back, GAME),
            paused(2 * MINUTE, GAME),
        ];
        let read = in_front(&events, &tracked());
        assert_eq!(
            read.closed,
            vec![stretch(0, MINUTE), stretch(MINUTE + back, 2 * MINUTE)]
        );
    }

    #[test]
    fn split_screen_neighbor_changes_nothing() {
        // Another app beside the game in split screen.
        let events = [
            resumed(0, GAME),
            resumed(5 * MINUTE, CHAT),
            paused(9 * MINUTE, CHAT),
            paused(20 * MINUTE, GAME),
        ];
        let read = in_front(&events, &tracked());
        assert_eq!(read.closed, vec![stretch(0, 20 * MINUTE)]);
    }

    #[test]
    fn still_in_front_stays_open() {
        let read = in_front(&[resumed(7 * MINUTE, GAME)], &tracked());
        assert!(read.closed.is_empty());
        assert_eq!(read.open, BTreeMap::from([(GAME.to_owned(), 7 * MINUTE)]));
    }

    #[test]
    fn stop_without_pause_leaves_front() {
        // The game crashed at 20:30, so Android stops its screen without a pause.
        let read = in_front(
            &[
                resumed(0, GAME),
                stopped_activity(30 * MINUTE, GAME, "Main"),
            ],
            &tracked(),
        );
        assert_eq!(read.closed, vec![stretch(0, 30 * MINUTE)]);
        assert!(read.open.is_empty());

        // Another of its screens still in front keeps it there.
        let read = in_front(
            &[
                resumed_activity(0, GAME, "Main"),
                resumed_activity(MINUTE, GAME, "Overlay"),
                stopped_activity(30 * MINUTE, GAME, "Overlay"),
            ],
            &tracked(),
        );
        assert!(read.closed.is_empty());
        assert_eq!(read.open, BTreeMap::from([(GAME.to_owned(), 0)]));
    }

    #[test]
    fn return_ends_at_later_stop() {
        // A dialog of another app paused the game, which came back without
        // a stop, then crashed long after.
        let events = [
            resumed(0, GAME),
            paused(10 * MINUTE, GAME),
            resumed(10 * MINUTE + USAGE_SEAMLESS_GAP_MS - 1, GAME),
            stopped_activity(30 * MINUTE, GAME, "Main"),
        ];
        let read = in_front(&events, &tracked());
        assert_eq!(read.closed, vec![stretch(0, 30 * MINUTE)]);

        // A stop just after a screen of the same kind came back is the old
        // one's, however late Android writes it within the wait.
        let late = [
            resumed(0, GAME),
            paused(10 * MINUTE, GAME),
            resumed(10 * MINUTE + 50, GAME),
            stopped_activity(10 * MINUTE + 50 + USAGE_LATE_STOP_MS, GAME, "Main"),
        ];
        let read = in_front(&late, &tracked());
        assert!(read.closed.is_empty());
        assert_eq!(read.open, BTreeMap::from([(GAME.to_owned(), 0)]));
    }

    #[test]
    fn leaving_before_front_is_ignored() {
        let read = in_front(
            &[
                paused(MINUTE, GAME),
                stopped_activity(2 * MINUTE, GAME, "Main"),
            ],
            &tracked(),
        );
        assert_eq!(read, InFront::default());
    }
}
