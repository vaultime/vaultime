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
//! Where no pages run, as in the Steam Deck's Game Mode, the core runs that
//! upload itself, see `CloudHand`.
//! The sync folder gets the play at the start of the next hour, by this PC's
//! clock, so the times its files change, which a sync service sees, show at
//! most the hour play ended, never the minute. Two sessions within an hour
//! go there once. Nothing goes out while a game runs, and the sync folder
//! then waits for the start of the hour after the play settled, as it does
//! for an hour whose start this PC slept through, see
//! `AFTER_PLAY_HOUR_GRACE`. A start counts as play that settled, for the
//! cloud and at the start of the next hour for the sync folder, as a run may
//! have ended before its play went there, and the local backup at a start
//! skips one within the hour after the newest, see `auto::back_up_at_start`.
//! Where that backup holds it all, the hand-over copies it again, which
//! writes nothing new into the sync folder.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, TimeDelta, TimeZone, Timelike, Utc};
use log::warn;

use crate::constants::{AFTER_PLAY_HOUR_GRACE, AFTER_PLAY_SETTLE, CLOUD_CORE_CHECK_RETRY};

/// What hands this PC's play over once it settled.
pub struct Hands {
    /// Runs the cloud check.
    pub cloud: CloudHand,
    /// Syncs with the hosts this PC paired with as a guest, on a thread of
    /// its own, as it may wait for the network.
    pub guest: Box<dyn Fn() + Send + Sync>,
    /// Hands the play over to the sync folder, on a thread of its own, and
    /// says whether it got there.
    pub folder: Box<dyn Fn() -> bool + Send + Sync>,
}

/// Who runs the cloud check after play.
pub enum CloudHand {
    /// The pages, which this asks for their check and which run it as they
    /// are, merges first.
    Pages(Box<dyn Fn() + Send + Sync>),
    /// The core, where no pages run, as in Game Mode: this uploads the
    /// automatic cloud backup through `cloud_owed` and `cloud_checked` as
    /// the pages' check does, on a thread of its own, one at a time. A check
    /// that failed goes again after `CLOUD_CORE_CHECK_RETRY`, as no pages
    /// check every hour.
    Core(Box<dyn Fn() + Send + Sync>),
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
    /// The start of the hour at which settled play goes into the sync
    /// folder.
    folder_at: Option<DateTime<Utc>>,
    /// Whether the hand-over into the sync folder runs.
    folder_running: bool,
    /// The sync with the hosts.
    guest: Work,
    /// The core's own cloud check, see `CloudHand::Core`.
    cloud: Work,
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
            folder_at: None,
            folder_running: false,
            guest: Work::default(),
            cloud: Work::default(),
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
    folder: bool,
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
    /// the pages tries again, or the core's own after
    /// `CLOUD_CORE_CHECK_RETRY`.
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
        self.tick_when(running, Instant::now(), &Local::now());
    }

    /// `tick` at `now`, when this PC's clock shows `wall`.
    fn tick_when<Tz: TimeZone>(self: &Arc<Self>, running: bool, now: Instant, wall: &DateTime<Tz>) {
        let due = self.due_at(running, now, wall);
        if due.cloud
            && let Some(hands) = &self.hands
        {
            match &hands.cloud {
                CloudHand::Pages(ask) => ask(),
                CloudHand::Core(_) => self.run(
                    |state| &mut state.cloud,
                    |hands| {
                        if let CloudHand::Core(check) = &hands.cloud {
                            check();
                        }
                    },
                ),
            }
        }
        if due.guest {
            self.run(|state| &mut state.guest, |hands| (hands.guest)());
        }
        if due.folder {
            self.hand_to_folder(next_hour(wall));
        }
    }

    /// What settled by `now`, with whether a session runs then, when this
    /// PC's clock shows `wall`.
    fn due_at<Tz: TimeZone>(&self, running: bool, now: Instant, wall: &DateTime<Tz>) -> Due {
        let mut state = self.lock();
        let first = !std::mem::replace(&mut state.ticked, true);
        if first {
            // The start counts as play that settled, see the module.
            state.folder_at = Some(next_hour(wall));
        }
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
            // Also when an hour it waited for passed meanwhile, as a game ran
            // then.
            state.folder_at = Some(next_hour(wall));
            return Due {
                cloud: true,
                guest: true,
                folder: false,
            };
        }
        let again = first || state.cloud_again.is_some_and(|again| now >= again);
        let cloud = again && state.quiet() && state.owes_cloud();
        if cloud {
            state.cloud_again = None;
        }
        let folder = Self::folder_due(&mut state, wall);
        Due {
            cloud,
            guest: false,
            folder,
        }
    }

    /// Whether settled play goes into the sync folder at `wall`: at the start
    /// of the hour it waits for, no later than `AFTER_PLAY_HOUR_GRACE`, while
    /// no session runs or settles. Past that, or once the clock went back
    /// before the hour before it, it waits for the start of the next hour.
    fn folder_due<Tz: TimeZone>(state: &mut State, wall: &DateTime<Tz>) -> bool {
        let Some(hour) = state.folder_at else {
            return false;
        };
        let at = wall.with_timezone(&Utc);
        let next = next_hour(wall);
        let late = TimeDelta::from_std(AFTER_PLAY_HOUR_GRACE).unwrap_or(TimeDelta::MAX);
        if at < hour {
            if hour > next {
                state.folder_at = Some(next);
            }
            return false;
        }
        if at - hour > late {
            state.folder_at = Some(next);
            return false;
        }
        if !state.quiet() {
            return false;
        }
        state.folder_at = None;
        true
    }

    /// Hands the play over to the sync folder on a thread of its own. While
    /// one still runs, as into a folder that does not answer, or once one
    /// failed, it goes at `retry_at`, the start of the next hour, never as
    /// soon as the one before ended, which would show the minute.
    fn hand_to_folder(self: &Arc<Self>, retry_at: DateTime<Utc>) {
        if self.hands.is_none() {
            return;
        }
        {
            let mut state = self.lock();
            if state.folder_running {
                state.folder_at.get_or_insert(retry_at);
                return;
            }
            state.folder_running = true;
        }
        let this = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name("vaultime-after-play-folder".into())
            .spawn(move || {
                let through = this.hands.as_ref().is_some_and(|hands| {
                    catch_unwind(AssertUnwindSafe(|| (hands.folder)())).unwrap_or_else(|_| {
                        warn!("handing play over to the sync folder panicked");
                        false
                    })
                });
                let mut state = this.lock();
                state.folder_running = false;
                if !through {
                    state.folder_at.get_or_insert(retry_at);
                }
            });
        if let Err(error) = spawned {
            warn!("could not hand play over to the sync folder: {error}");
            let mut state = self.lock();
            state.folder_running = false;
            state.folder_at.get_or_insert(retry_at);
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
        let core = self
            .hands
            .as_ref()
            .is_some_and(|hands| matches!(hands.cloud, CloudHand::Core(_)));
        let mut state = self.lock();
        if owed.due {
            match check {
                CloudCheck::Carried => state.carried = state.carried.max(owed.settled),
                CloudCheck::Later(wait) => state.cloud_again = now.checked_add(wait),
                CloudCheck::Failed if core => {
                    state.cloud_again = now.checked_add(CLOUD_CORE_CHECK_RETRY);
                }
                CloudCheck::Failed => {}
            }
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

/// The start of the hour after `wall`, by the clock of its zone, or of the
/// hour by the clock of the world where its zone has no such time.
fn next_hour<Tz: TimeZone>(wall: &DateTime<Tz>) -> DateTime<Utc> {
    let hour = wall
        .with_minute(0)
        .and_then(|wall| wall.with_second(0))
        .and_then(|wall| wall.with_nanosecond(0))
        .map_or_else(
            || {
                let at = wall.with_timezone(&Utc);
                at - TimeDelta::seconds(i64::from(at.minute() * 60 + at.second()))
                    - TimeDelta::nanoseconds(i64::from(at.nanosecond()))
            },
            |hour| hour.with_timezone(&Utc),
        );
    hour + TimeDelta::hours(1)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    /// Play handed over, with what it told the pages, the guest syncs it
    /// started and its hand-overs into the sync folder.
    struct Told {
        after_play: Arc<AfterPlay>,
        clouds: mpsc::Receiver<()>,
        syncs: mpsc::Receiver<()>,
        folders: mpsc::Receiver<()>,
    }

    /// `told` whose hand-overs into the sync folder get there.
    fn told() -> Told {
        told_with_folder(true)
    }

    /// `told` whose hand-overs into the sync folder say `through`.
    fn told_with_folder(through: bool) -> Told {
        let (cloud, clouds) = mpsc::channel();
        let (synced, syncs) = mpsc::channel();
        let (handed, folders) = mpsc::channel();
        let (cloud, synced, handed) = (Mutex::new(cloud), Mutex::new(synced), Mutex::new(handed));
        let after_play = AfterPlay::new(Hands {
            cloud: CloudHand::Pages(Box::new(move || {
                let _ = cloud.lock().unwrap().send(());
            })),
            guest: Box::new(move || {
                let _ = synced.lock().unwrap().send(());
            }),
            folder: Box::new(move || {
                let _ = handed.lock().unwrap().send(());
                through
            }),
        });
        Told {
            after_play,
            clouds,
            syncs,
            folders,
        }
    }

    impl AfterPlay {
        /// `tick` at `now` with a clock that never reaches the hour.
        fn tick_at(self: &Arc<Self>, running: bool, now: Instant) {
            self.tick_when(running, now, &DateTime::<Utc>::UNIX_EPOCH);
        }
    }

    /// A tick `minutes` past 16:00 of a day, by the monotonic clock and by the
    /// wall clock.
    fn past_four(start: Instant, minutes: u64) -> (Instant, DateTime<Utc>) {
        let four = DateTime::parse_from_rfc3339("2026-12-11T16:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let after = Duration::from_mins(minutes);
        (start + after, four + TimeDelta::from_std(after).unwrap())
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
            cloud: CloudHand::Pages(Box::new(|| {})),
            guest: Box::new(move || {
                let _ = synced.lock().unwrap().send(());
                let _ = released.lock().unwrap().recv();
            }),
            folder: Box::new(|| true),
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

    /// Play handed over where the core runs the cloud check, with each
    /// check it ran, which waits for `release` before it ends.
    fn core_checks() -> (Arc<AfterPlay>, mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (release, released) = mpsc::channel::<()>();
        let (checked, checks) = mpsc::channel();
        let (released, checked) = (Mutex::new(released), Mutex::new(checked));
        let after_play = AfterPlay::new(Hands {
            cloud: CloudHand::Core(Box::new(move || {
                let _ = checked.lock().unwrap().send(());
                let _ = released.lock().unwrap().recv();
            })),
            guest: Box::new(|| {}),
            folder: Box::new(|| true),
        });
        (after_play, checks, release)
    }

    #[test]
    fn core_checks_one_at_a_time() {
        let (after_play, checks, release) = core_checks();
        let start = Instant::now();
        // A start counts as play that settled.
        after_play.tick_at(false, start);
        checks.recv_timeout(Duration::from_secs(5)).unwrap();
        // Play settled twice more while the first check ran.
        for from in [start + AFTER_PLAY_SETTLE, start + AFTER_PLAY_SETTLE * 3] {
            after_play.tick_at(true, from);
            after_play.tick_at(false, from);
            after_play.tick_at(false, from + AFTER_PLAY_SETTLE);
        }
        assert!(checks.recv_timeout(Duration::from_millis(100)).is_err());
        release.send(()).unwrap();
        // One more check reads what it owes then.
        checks.recv_timeout(Duration::from_secs(5)).unwrap();
        release.send(()).unwrap();
        assert!(checks.recv_timeout(Duration::from_millis(100)).is_err());
    }

    #[test]
    fn failed_core_check_tries_later() {
        let (after_play, checks, release) = core_checks();
        let start = Instant::now();
        after_play.tick_at(false, start);
        checks.recv_timeout(Duration::from_secs(5)).unwrap();
        let owed = after_play.cloud_owed();
        after_play.cloud_checked_at(owed, CloudCheck::Failed, start);
        release.send(()).unwrap();
        while after_play.lock().cloud.running {
            std::thread::sleep(Duration::from_millis(5));
        }
        after_play.tick_at(false, start + CLOUD_CORE_CHECK_RETRY / 2);
        assert!(checks.recv_timeout(Duration::from_millis(100)).is_err());
        after_play.tick_at(false, start + CLOUD_CORE_CHECK_RETRY);
        checks.recv_timeout(Duration::from_secs(5)).unwrap();
        release.send(()).unwrap();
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
    fn cloud_checks_again_once_due() {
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
    fn newer_play_stays_owed() {
        let told = told();
        let start = Instant::now();
        told.after_play.tick_at(false, start);
        let owed = told.after_play.cloud_owed();
        // Play settled while the check ran. The pages run their check once
        // more after it, which then finds that play still owed.
        told.settle_from(start + Duration::from_secs(10));
        assert_eq!(told.cloud_checks(), 2);
        let later = start + AFTER_PLAY_SETTLE * 2;
        told.after_play
            .cloud_checked_at(owed, CloudCheck::Carried, later);
        assert!(told.after_play.cloud_owed().due);
    }

    impl Told {
        /// A tick `minutes` past four, see `past_four`.
        fn at(&self, start: Instant, minutes: u64, running: bool) {
            let (now, wall) = past_four(start, minutes);
            self.after_play.tick_when(running, now, &wall);
        }

        /// A session that ends `minutes` past four and settles, ticked each
        /// minute from its end on.
        fn ends_at(&self, start: Instant, minutes: u64) {
            self.at(start, minutes, true);
            for minute in minutes..=minutes + AFTER_PLAY_SETTLE.as_secs() / 60 {
                self.at(start, minute, false);
            }
        }

        /// How many times the play went to the sync folder, once each
        /// hand-over ended.
        fn folder_hand_overs(&self) -> usize {
            let count = self.folders.try_iter().count();
            while self.after_play.lock().folder_running {
                std::thread::sleep(Duration::from_millis(5));
            }
            count + self.folders.try_iter().count()
        }
    }

    #[test]
    fn folder_waits_for_hour() {
        let told = told();
        let start = Instant::now();
        told.ends_at(start, 20);
        for minute in 23..60 {
            told.at(start, minute, false);
        }
        assert_eq!(told.folder_hand_overs(), 0);
        told.at(start, 60, false);
        assert_eq!(told.folder_hand_overs(), 1);
        told.at(start, 120, false);
        assert_eq!(told.folder_hand_overs(), 0);
    }

    #[test]
    fn two_sessions_go_once() {
        let told = told();
        let start = Instant::now();
        told.ends_at(start, 10);
        told.ends_at(start, 50);
        told.at(start, 60, false);
        told.at(start, 61, false);
        assert_eq!(told.folder_hand_overs(), 1);
    }

    #[test]
    fn game_over_hour_waits() {
        let told = told();
        let start = Instant::now();
        told.ends_at(start, 20);
        // Another game runs over the hour and ends at 17:40.
        told.at(start, 55, true);
        told.at(start, 60, true);
        told.ends_at(start, 100);
        for minute in 103..120 {
            told.at(start, minute, false);
        }
        assert_eq!(told.folder_hand_overs(), 0);
        told.at(start, 120, false);
        assert_eq!(told.folder_hand_overs(), 1);
    }

    #[test]
    fn failed_copy_waits_an_hour() {
        // A hand over after play into a sync folder that fails.
        let told = told_with_folder(false);
        let start = Instant::now();
        told.ends_at(start, 20);
        told.at(start, 60, false);
        assert_eq!(told.folder_hand_overs(), 1);
        told.at(start, 90, false);
        assert_eq!(told.folder_hand_overs(), 0);
        told.at(start, 120, false);
        assert_eq!(told.folder_hand_overs(), 1);
    }

    #[test]
    fn sleep_waits_for_next_hour() {
        // The PC slept from 16:21, while the play that ended at 16:20
        // settled, to 17:10, which the monotonic clock counts on Windows and
        // not on Linux or a Mac.
        for slept in [Duration::from_mins(49), Duration::ZERO] {
            let told = told();
            let start = Instant::now();
            told.at(start, 20, true);
            told.at(start, 20, false);
            told.at(start, 21, false);
            let woke = start + Duration::from_mins(21) + slept;
            let tick = |minutes: u64| {
                let now = woke + Duration::from_mins(minutes - 70);
                told.after_play
                    .tick_when(false, now, &past_four(start, minutes).1);
            };
            tick(70);
            assert_eq!(told.cloud_checks(), usize::from(!slept.is_zero()));
            tick(71);
            tick(72);
            assert_eq!(told.cloud_checks(), usize::from(slept.is_zero()));
            for minute in 73..120 {
                tick(minute);
            }
            assert_eq!(told.folder_hand_overs(), 0);
            tick(120);
            assert_eq!(told.folder_hand_overs(), 1);
        }
    }

    #[test]
    fn restart_hands_over_at_hour() {
        // The run before settled play at 16:22 and quit at 16:40, as for an
        // update, and the backups at quit and start skip one so soon after
        // the newest, see `auto::back_up_at_start`.
        let start = Instant::now();
        let before = told();
        before.ends_at(start, 20);
        before.at(start, 40, false);
        assert_eq!(before.folder_hand_overs(), 0);
        let told = told();
        for minute in 40..60 {
            told.at(start, minute, false);
        }
        assert_eq!(told.folder_hand_overs(), 0);
        told.at(start, 60, false);
        assert_eq!(told.folder_hand_overs(), 1);
        told.at(start, 120, false);
        assert_eq!(told.folder_hand_overs(), 0);
    }

    #[test]
    fn clock_back_waits_an_hour() {
        let told = told();
        let start = Instant::now();
        told.ends_at(start, 20);
        // The clock went back from 16:30 to 13:10.
        let (now, wall) = past_four(start, 30);
        let back = wall - TimeDelta::minutes(200);
        told.after_play.tick_when(false, now, &back);
        let fourteen = back + TimeDelta::minutes(50);
        told.after_play
            .tick_when(false, now + Duration::from_mins(50), &fourteen);
        assert_eq!(told.folder_hand_overs(), 1);
    }

    #[test]
    fn next_hour_by_zone() {
        let wall = DateTime::parse_from_rfc3339("2026-12-11T16:20:30.5+05:30").unwrap();
        assert_eq!(
            next_hour(&wall),
            DateTime::parse_from_rfc3339("2026-12-11T17:00:00+05:30").unwrap()
        );
        let on_the_hour = DateTime::parse_from_rfc3339("2026-12-11T17:00:00Z").unwrap();
        assert_eq!(
            next_hour(&on_the_hour),
            DateTime::parse_from_rfc3339("2026-12-11T18:00:00Z").unwrap()
        );
    }
}
