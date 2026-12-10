// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Hands this PC's play over once a session ended, so the other devices
//! show it soon, not only at their next look of the hour or of the day. The
//! tracker tells it at each tick whether a session of this PC runs. Once the
//! last one ended and `AFTER_PLAY_SETTLE` passed without a new one, so a game
//! that restarts joins the play before it, the hosts this PC paired with as
//! a guest get a sync, and the pages run their cloud check, whose upload
//! goes once this PC's newest cloud backup is `CLOUD_AFTER_PLAY_INTERVAL_SECS`
//! old, and when it is younger the pages look again once it is that old.
//! Nothing goes out while a game runs. A start counts as play that settled
//! for the cloud, as a run may have ended before its play went up there, as
//! the local backup at a start does, see `auto::back_up_at_start`.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use log::warn;

use crate::constants::AFTER_PLAY_SETTLE;

/// What hands this PC's play over once it settled.
pub struct Hands {
    /// Asks the pages for their cloud check, which they run as they are.
    pub cloud: Box<dyn Fn() + Send + Sync>,
    /// Syncs with the hosts this PC paired with as a guest, on a thread of
    /// its own, as it may wait for the network.
    pub guest: Box<dyn Fn() + Send + Sync>,
}

/// Where the play of this run stands, see the module. Without `Hands`, as in
/// tests of the tracker, it hands nothing over.
#[derive(Default)]
pub struct AfterPlay {
    state: Mutex<State>,
    hands: Option<Hands>,
}

struct State {
    /// Whether the tracker ticked yet, as no session is known to run before.
    ticked: bool,
    /// Whether a session ran at the tracker's last tick.
    running: bool,
    /// When the last session ended, while its play settles.
    ended: Option<Instant>,
    /// How many times play settled, the start counting as once.
    settled: u64,
    /// What `settled` stood at when the cloud last took this PC's play.
    carried: u64,
    /// When the pages run their cloud check again, as the hourly floor or
    /// the server's pace held the upload, or as play settled while they
    /// looked.
    cloud_again: Option<Instant>,
    /// The sync with the hosts.
    guest: Work,
}

impl Default for State {
    fn default() -> Self {
        Self {
            ticked: false,
            running: false,
            ended: None,
            settled: 1,
            carried: 0,
            cloud_again: None,
            guest: Work::default(),
        }
    }
}

impl State {
    /// Whether no session runs and no play settles.
    fn quiet(&self) -> bool {
        !self.running && self.ended.is_none()
    }

    /// Whether play settled that the cloud has not taken yet.
    fn owes_cloud(&self) -> bool {
        self.settled > self.carried
    }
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
    cloud: bool,
    guest: bool,
}

/// What the cloud owes as a cloud check reads it, which goes back with
/// what the check came to, see `AfterPlay::cloud_checked`.
#[derive(Debug, Clone, Copy)]
pub struct Owed {
    settled: u64,
    /// Whether play settled that the cloud lacks while no session runs or
    /// settles, so the upload goes once the newest backup is an hour old.
    pub due: bool,
}

/// What a cloud check came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudCheck {
    /// It carried the play, or none was needed.
    Carried,
    /// The upload waits this long, for the hourly floor or the server.
    Later(Duration),
    /// It failed, or waits for a time it cannot tell, so the next check of
    /// the pages tries again.
    Failed,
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
        if due.cloud
            && let Some(hands) = &self.hands
        {
            (hands.cloud)();
        }
        if due.guest {
            self.run(|state| &mut state.guest, |hands| (hands.guest)());
        }
    }

    /// What settled by `now`, with whether a session runs then.
    fn due_at(&self, running: bool, now: Instant) -> Due {
        let mut state = self.lock();
        let first = !std::mem::replace(&mut state.ticked, true);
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
            state.settled += 1;
            state.cloud_again = None;
            return Due {
                cloud: true,
                guest: true,
            };
        }
        let again = first || state.cloud_again.is_some_and(|again| now >= again);
        let cloud = again && state.quiet() && state.owes_cloud();
        if cloud {
            state.cloud_again = None;
        }
        Due {
            cloud,
            guest: false,
        }
    }

    /// What the cloud owes now, which a cloud check reads before it looks.
    pub fn cloud_owed(&self) -> Owed {
        let state = self.lock();
        Owed {
            settled: state.settled,
            due: state.ticked && state.quiet() && state.owes_cloud(),
        }
    }

    /// Notes what the cloud check that read `owed` came to.
    pub fn cloud_checked(&self, owed: Owed, check: CloudCheck) {
        self.cloud_checked_at(owed, check, Instant::now());
    }

    fn cloud_checked_at(&self, owed: Owed, check: CloudCheck, now: Instant) {
        let mut state = self.lock();
        if owed.due {
            match check {
                CloudCheck::Carried => state.carried = state.carried.max(owed.settled),
                CloudCheck::Later(wait) => state.cloud_again = now.checked_add(wait),
                CloudCheck::Failed => {}
            }
        }
        // The pages' check for play that settled meanwhile joined this one,
        // which may have read the floor before it, so they look again.
        if state.settled > owed.settled {
            state.cloud_again = Some(now);
        }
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

    use super::*;

    /// Play handed over, with what it told the pages and the guest syncs it
    /// started.
    struct Told {
        after_play: Arc<AfterPlay>,
        clouds: mpsc::Receiver<()>,
        syncs: mpsc::Receiver<()>,
    }

    fn told() -> Told {
        let (cloud, clouds) = mpsc::channel();
        let (synced, syncs) = mpsc::channel();
        let (cloud, synced) = (Mutex::new(cloud), Mutex::new(synced));
        let after_play = AfterPlay::new(Hands {
            cloud: Box::new(move || {
                let _ = cloud.lock().unwrap().send(());
            }),
            guest: Box::new(move || {
                let _ = synced.lock().unwrap().send(());
            }),
        });
        Told {
            after_play,
            clouds,
            syncs,
        }
    }

    impl Told {
        /// Ticks from `start` with a session that ends at once and then
        /// settles.
        fn settle_from(&self, start: Instant) {
            self.after_play.tick_at(true, start);
            self.after_play.tick_at(false, start);
            self.after_play.tick_at(false, start + AFTER_PLAY_SETTLE);
        }

        /// How many times the pages were asked for a cloud check.
        fn cloud_checks(&self) -> usize {
            self.clouds.try_iter().count()
        }
    }

    #[test]
    fn waits_for_play_to_settle() {
        let told = told();
        let start = Instant::now();
        let ended = start + Duration::from_secs(60);
        told.after_play.tick_at(true, start);
        told.after_play.tick_at(false, ended);
        told.after_play
            .tick_at(false, ended + AFTER_PLAY_SETTLE / 2);
        told.after_play.tick_at(
            false,
            ended + AFTER_PLAY_SETTLE.saturating_sub(Duration::from_millis(1)),
        );
        assert!(told.syncs.try_recv().is_err());
        assert_eq!(told.cloud_checks(), 0);
        told.after_play.tick_at(false, ended + AFTER_PLAY_SETTLE);
        told.syncs.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(told.cloud_checks(), 1);
        // Settled play goes once.
        told.after_play
            .tick_at(false, ended + AFTER_PLAY_SETTLE * 2);
        assert!(told.syncs.recv_timeout(Duration::from_millis(100)).is_err());
        assert_eq!(told.cloud_checks(), 0);
    }

    #[test]
    fn a_restart_joins_the_play() {
        let told = told();
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        told.after_play.tick_at(true, at(0));
        told.after_play.tick_at(false, at(10));
        // The game came back within the settle and ran on.
        told.after_play.tick_at(true, at(40));
        told.after_play.tick_at(true, at(10) + AFTER_PLAY_SETTLE);
        told.after_play.tick_at(false, at(300));
        told.after_play
            .tick_at(false, at(300) + AFTER_PLAY_SETTLE / 2);
        assert!(told.syncs.try_recv().is_err());
        assert!(!told.after_play.cloud_owed().due);
        told.after_play.tick_at(false, at(300) + AFTER_PLAY_SETTLE);
        told.syncs.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(told.after_play.cloud_owed().due);
    }

    #[test]
    fn nothing_before_play() {
        let told = told();
        let start = Instant::now();
        told.after_play.tick_at(false, start);
        told.after_play
            .tick_at(false, start + AFTER_PLAY_SETTLE * 2);
        assert!(told.syncs.recv_timeout(Duration::from_millis(100)).is_err());
    }

    #[test]
    fn a_running_sync_goes_again() {
        let (release, released) = mpsc::channel::<()>();
        let (synced, syncs) = mpsc::channel();
        let (released, synced) = (Mutex::new(released), Mutex::new(synced));
        let after_play = AfterPlay::new(Hands {
            cloud: Box::new(|| {}),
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

    #[test]
    fn a_start_owes_the_cloud() {
        let told = told();
        let start = Instant::now();
        assert!(!told.after_play.cloud_owed().due, "before the first tick");
        told.after_play.tick_at(false, start);
        assert_eq!(told.cloud_checks(), 1);
        let owed = told.after_play.cloud_owed();
        assert!(owed.due);
        told.after_play
            .cloud_checked_at(owed, CloudCheck::Carried, start);
        assert!(!told.after_play.cloud_owed().due);
        told.after_play.tick_at(false, start + AFTER_PLAY_SETTLE);
        assert_eq!(told.cloud_checks(), 0);
    }

    #[test]
    fn game_at_start_holds_cloud() {
        let told = told();
        let start = Instant::now();
        told.after_play.tick_at(true, start);
        assert_eq!(told.cloud_checks(), 0);
        assert!(!told.after_play.cloud_owed().due);
        told.settle_from(start + Duration::from_secs(60));
        assert_eq!(told.cloud_checks(), 1);
        assert!(told.after_play.cloud_owed().due);
    }

    #[test]
    fn the_cloud_looks_again_once_due() {
        let told = told();
        let start = Instant::now();
        told.after_play.tick_at(false, start);
        let owed = told.after_play.cloud_owed();
        told.cloud_checks();
        let wait = Duration::from_mins(20);
        told.after_play
            .cloud_checked_at(owed, CloudCheck::Later(wait), start);
        told.after_play.tick_at(false, start + wait / 2);
        assert_eq!(told.cloud_checks(), 0);
        told.after_play.tick_at(false, start + wait);
        assert_eq!(told.cloud_checks(), 1);
        // A check that failed waits for the pages' own next one.
        let owed = told.after_play.cloud_owed();
        told.after_play
            .cloud_checked_at(owed, CloudCheck::Failed, start + wait);
        told.after_play.tick_at(false, start + wait * 2);
        assert_eq!(told.cloud_checks(), 0);
        assert!(told.after_play.cloud_owed().due);
    }

    #[test]
    fn play_settled_meanwhile_looks_again() {
        let told = told();
        let start = Instant::now();
        told.after_play.tick_at(false, start);
        let owed = told.after_play.cloud_owed();
        // Play settled while the check ran, whose own check joined it.
        told.settle_from(start + Duration::from_secs(10));
        assert_eq!(told.cloud_checks(), 2);
        let later = start + AFTER_PLAY_SETTLE * 2;
        told.after_play
            .cloud_checked_at(owed, CloudCheck::Carried, later);
        assert!(told.after_play.cloud_owed().due);
        told.after_play.tick_at(false, later);
        assert_eq!(told.cloud_checks(), 1);
    }
}
