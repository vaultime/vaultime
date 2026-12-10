// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Hands this PC's play over once a session ended, so the other devices
//! show it soon, not only at their next look of the hour. The tracker tells
//! it at each tick whether a session of this PC runs. Once the last one
//! ended and `AFTER_PLAY_SETTLE` passed without a new one, so a game that
//! restarts joins the play before it, the hosts this PC paired with as a
//! guest get a sync. Nothing goes out while a game runs.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use log::warn;

use crate::constants::AFTER_PLAY_SETTLE;

/// What hands this PC's play over once it settled, each on a thread of its
/// own, as it may wait for the network.
pub struct Hands {
    /// Syncs with the hosts this PC paired with as a guest.
    pub guest: Box<dyn Fn() + Send + Sync>,
}

/// Where the play of this run stands, see the module. Without `Hands`, as in
/// tests of the tracker, it hands nothing over.
#[derive(Default)]
pub struct AfterPlay {
    state: Mutex<State>,
    hands: Option<Hands>,
}

#[derive(Default)]
struct State {
    /// Whether a session ran at the tracker's last tick.
    running: bool,
    /// When the last session ended, while its play settles.
    ended: Option<Instant>,
    /// The sync with the hosts.
    guest: Work,
}

/// A hand-over on a thread of its own: whether it runs, and whether play
/// settled meanwhile, which it then hands over once more, as it may have
/// taken what it hands over before.
#[derive(Default)]
struct Work {
    running: bool,
    again: bool,
}

/// What a tick hands over.
#[derive(Debug, Default, PartialEq, Eq)]
struct Due {
    guest: bool,
}

impl AfterPlay {
    pub fn new(hands: Hands) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::default(),
            hands: Some(hands),
        })
    }

    /// Notes at a tick of the tracker whether a session of this PC runs, and
    /// hands over the play that settled.
    pub fn tick(self: &Arc<Self>, running: bool) {
        self.tick_at(running, Instant::now());
    }

    fn tick_at(self: &Arc<Self>, running: bool, now: Instant) {
        let due = self.due_at(running, now);
        if due.guest {
            self.run(|state| &mut state.guest, |hands| (hands.guest)());
        }
    }

    /// What settled by `now`, with whether a session runs then.
    fn due_at(&self, running: bool, now: Instant) -> Due {
        let mut state = self.lock();
        if running {
            // A game that restarted joins the play before it, which settles
            // once that session ended.
            state.ended = None;
        } else if state.running {
            state.ended = Some(now);
        }
        state.running = running;
        let settled = state
            .ended
            .is_some_and(|ended| now.saturating_duration_since(ended) >= AFTER_PLAY_SETTLE);
        if settled {
            state.ended = None;
        }
        Due { guest: settled }
    }

    /// Runs `hand` on a thread of its own, the `work` that `of` picks, once
    /// more after it ended when it runs now.
    fn run(self: &Arc<Self>, of: fn(&mut State) -> &mut Work, hand: fn(&Hands)) {
        if self.hands.is_none() {
            return;
        }
        {
            let mut state = self.lock();
            let work = of(&mut state);
            if work.running {
                work.again = true;
                return;
            }
            work.running = true;
        }
        let this = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name("vaultime-after-play".into())
            .spawn(move || {
                loop {
                    // One that panics leaves the next its turn.
                    if let Some(hands) = &this.hands
                        && catch_unwind(AssertUnwindSafe(|| hand(hands))).is_err()
                    {
                        warn!("handing play over panicked");
                    }
                    let mut state = this.lock();
                    let work = of(&mut state);
                    if !std::mem::take(&mut work.again) {
                        work.running = false;
                        return;
                    }
                }
            });
        if let Err(error) = spawned {
            warn!("could not hand play over: {error}");
            of(&mut self.lock()).running = false;
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    /// Play handed over with the guest syncs it started, which it tells
    /// `synced`.
    fn told() -> (Arc<AfterPlay>, mpsc::Receiver<()>) {
        let (synced, syncs) = mpsc::channel();
        let synced = Mutex::new(synced);
        let after_play = AfterPlay::new(Hands {
            guest: Box::new(move || {
                let _ = synced.lock().unwrap().send(());
            }),
        });
        (after_play, syncs)
    }

    #[test]
    fn waits_for_play_to_settle() {
        let (after_play, syncs) = told();
        let start = Instant::now();
        let ended = start + Duration::from_secs(60);
        after_play.tick_at(true, start);
        after_play.tick_at(false, ended);
        after_play.tick_at(false, ended + AFTER_PLAY_SETTLE / 2);
        after_play.tick_at(
            false,
            ended + AFTER_PLAY_SETTLE.saturating_sub(Duration::from_millis(1)),
        );
        assert!(syncs.try_recv().is_err());
        after_play.tick_at(false, ended + AFTER_PLAY_SETTLE);
        syncs.recv_timeout(Duration::from_secs(5)).unwrap();
        // Settled play goes once.
        after_play.tick_at(false, ended + AFTER_PLAY_SETTLE * 2);
        assert!(syncs.recv_timeout(Duration::from_millis(100)).is_err());
    }

    #[test]
    fn a_restart_joins_the_play() {
        let (after_play, syncs) = told();
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        after_play.tick_at(true, at(0));
        after_play.tick_at(false, at(10));
        // The game came back within the settle and ran on.
        after_play.tick_at(true, at(40));
        after_play.tick_at(true, at(10) + AFTER_PLAY_SETTLE);
        after_play.tick_at(false, at(300));
        after_play.tick_at(false, at(300) + AFTER_PLAY_SETTLE / 2);
        assert!(syncs.try_recv().is_err());
        after_play.tick_at(false, at(300) + AFTER_PLAY_SETTLE);
        syncs.recv_timeout(Duration::from_secs(5)).unwrap();
    }

    #[test]
    fn nothing_before_play() {
        let (after_play, syncs) = told();
        let start = Instant::now();
        after_play.tick_at(false, start);
        after_play.tick_at(false, start + AFTER_PLAY_SETTLE * 2);
        assert!(syncs.recv_timeout(Duration::from_millis(100)).is_err());
    }

    #[test]
    fn a_running_sync_goes_again() {
        let (release, released) = mpsc::channel::<()>();
        let (synced, syncs) = mpsc::channel();
        let (released, synced) = (Mutex::new(released), Mutex::new(synced));
        let after_play = AfterPlay::new(Hands {
            guest: Box::new(move || {
                let _ = synced.lock().unwrap().send(());
                let _ = released.lock().unwrap().recv();
            }),
        });
        let start = Instant::now();
        let settle_from = |from: Instant| {
            after_play.tick_at(true, from);
            after_play.tick_at(false, from);
            after_play.tick_at(false, from + AFTER_PLAY_SETTLE);
        };
        settle_from(start);
        syncs.recv_timeout(Duration::from_secs(5)).unwrap();
        // Play settled twice more while the first sync ran.
        settle_from(start + AFTER_PLAY_SETTLE * 2);
        settle_from(start + AFTER_PLAY_SETTLE * 4);
        assert!(syncs.recv_timeout(Duration::from_millis(100)).is_err());
        release.send(()).unwrap();
        // One more sync carries both.
        syncs.recv_timeout(Duration::from_secs(5)).unwrap();
        release.send(()).unwrap();
        assert!(syncs.recv_timeout(Duration::from_millis(100)).is_err());
    }
}
