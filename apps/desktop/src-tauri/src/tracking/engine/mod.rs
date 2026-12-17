// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Polls running processes and turns them into game sessions.

use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use log::{error, info};

use crate::backup::after_play::AfterPlay;
use crate::constants::{
    BACKGROUND_ACTIVE_SETTING, DEFAULT_IDLE_THRESHOLD_SECS, IDLE_THRESHOLD_SETTING,
    MIN_IDLE_THRESHOLD_SECS, POLL_INTERVAL, TRACKER_QUIT_WAIT_SECS,
};
#[cfg(test)]
use crate::constants::{
    CHECKPOINT_INTERVAL, CLOCK_DRIFT_PPM, CLOCK_OFFSET_MAX_MS, CLOCK_STEP_RECORD_MS,
    FOREGROUND_GRACE, MISSED_TICKS_BEFORE_END,
};
use crate::db::connection::Database;
use crate::db::models::Game;
use crate::db::repo::sessions::Checkpoint;
use crate::db::repo::{games, ignored, sessions, settings};
use crate::discovery::auto::LookAgain;
#[cfg(test)]
use crate::discovery::metadata::is_likely_game_executable;
use crate::discovery::moved::UpdatedGames;
use crate::error::VaultimeError;
use crate::integrity;
use crate::paths::path_key;
use crate::platform;
#[cfg(test)]
use crate::platform::activity::capture_activity_snapshot;
#[cfg(test)]
use crate::platform::activity::{ActivitySnapshot, IdleTime};
#[cfg(test)]
use crate::platform::process::RunningProcess;
use crate::platform::process::{ExecutableIndex, ProcessList};
use crate::tracking::live::{LiveCounters, LiveSessions};
use crate::tracking::seen::SeenPrograms;

mod counting;
mod observe;
mod tick;

use counting::Clocks;
use counting::ElapsedMs;
use counting::PauseDrift;
#[cfg(test)]
use counting::apply_observation;
use counting::close_orphaned_sessions;
#[cfg(test)]
use counting::parse_wall_timestamp;
use counting::save_checkpoint;
#[cfg(test)]
use counting::should_count_as_active;
#[cfg(test)]
use counting::tick_parts;
#[cfg(test)]
use counting::{
    REASON_CLOCK_SET_AHEAD, REASON_CLOCK_SET_BACK, REASON_MONOTONIC_JUMPED, clock_reason,
    drift_allowed_ms, step_to_note,
};
use observe::FolderCache;
pub use observe::FolderMatch;
use observe::GameIndex;
pub use observe::folder_match;
#[cfg(test)]
use observe::fronts;
#[cfg(test)]
use observe::observe_games;
#[cfg(test)]
use observe::own_folder;
#[cfg(test)]
use tick::count_running_sessions;
use tick::end_active_session;
#[cfg(test)]
use tick::end_finished_sessions;
use tick::poll_tick;
#[cfg(test)]
use tick::start_sessions;
#[cfg(test)]
use tick::{act_on, look, opened};

/// Tracks a currently running game session.
struct ActiveSession {
    session_id: String,
    game_id: String,
    started_at_wall: DateTime<Utc>,
    last_wall_at: DateTime<Utc>,
    last_tick_at: Instant,
    runtime_ms: i64,
    active_ms: i64,
    idle_ms: i64,
    last_signal_at: Instant,
    last_foreground_at: Option<Instant>,
    /// The last input the idle time told of, as of the last counted tick.
    last_input_at: Option<Instant>,
    /// The clock that counts through sleep at the last counted tick.
    last_since_boot_ms: Option<i64>,
    /// How long the pauses left out lasted, by the clock that counts through
    /// sleep, or the wall clock where that does not read.
    paused_ms: i64,
    /// How far the steps of the wall clock the session noted moved its
    /// clock, those inside pauses too.
    clock_offset_ms: i64,
    /// The steps of the wall clock since the start too small to note alone
    /// that no event noted yet, which add up, see `step_to_note`.
    unnoted_step_ms: i64,
    /// What the last pause drifted, while time sync may still set it right,
    /// see `PauseDrift`.
    pause_drift: Option<PauseDrift>,
    /// How long the PC had slept since boot, at the last tick.
    last_asleep_ms: Option<i64>,
    /// How long the tracker had waited for the database in all, at the
    /// last tick.
    last_waited_ms: i64,
    integrity_status: String,
    /// The reason a check of the clocks found to flag the session, kept
    /// until the flag is stored, as a retaken tick may hold too small a
    /// part to find it again.
    pending_flag: Option<&'static str>,
    /// Whether the last counted tick was active. None before the first one.
    last_tick_active: Option<bool>,
    /// The checkpoint fields as of the last counted tick.
    last_checkpoint_fields: Checkpoint,
    /// What the database holds, as of the last checkpoint.
    stored: Checkpoint,
    stored_at: Instant,
    /// Ticks in a row the game was missing from the process list.
    missed_ticks: u32,
    /// Where the session ends when the game stays gone, worked out at the
    /// first of them. A later tick may come only after the PC slept.
    missing_since: Option<DateTime<Utc>>,
}

impl ActiveSession {
    fn new(
        session_id: String,
        game_id: String,
        now: Instant,
        started_at_wall: DateTime<Utc>,
        integrity_status: String,
    ) -> Self {
        Self {
            session_id,
            game_id,
            started_at_wall,
            last_wall_at: started_at_wall,
            last_tick_at: now,
            runtime_ms: 0,
            active_ms: 0,
            idle_ms: 0,
            last_signal_at: now,
            last_foreground_at: None,
            last_input_at: None,
            last_since_boot_ms: None,
            paused_ms: 0,
            clock_offset_ms: 0,
            unnoted_step_ms: 0,
            pause_drift: None,
            last_asleep_ms: platform::clock::asleep_ms(),
            last_waited_ms: 0,
            integrity_status,
            pending_flag: None,
            last_tick_active: None,
            last_checkpoint_fields: Checkpoint::default(),
            stored: Checkpoint::default(),
            stored_at: now,
            missed_ticks: 0,
            missing_since: None,
        }
    }

    fn counters(&self) -> LiveCounters {
        LiveCounters {
            runtime_ms: self.runtime_ms,
            active_ms: self.active_ms,
            idle_ms: self.idle_ms,
        }
    }

    /// True when ticks were counted since the last checkpoint.
    fn has_unsaved_time(&self) -> bool {
        self.stored.runtime_ms != self.runtime_ms
    }

    /// The time from the last counted tick to the tick of `clocks`.
    fn elapsed(&self, clocks: &Clocks) -> ElapsedMs {
        ElapsedMs {
            mono: clocks
                .now
                .saturating_duration_since(self.last_tick_at)
                .as_millis() as i64,
            wall: clocks
                .wall
                .signed_duration_since(self.last_wall_at)
                .num_milliseconds(),
            since_boot: clocks
                .since_boot_ms
                .zip(self.last_since_boot_ms)
                .map(|(now, before)| now - before)
                .filter(|since_boot| *since_boot >= 0),
            // A reading that moved back, as WSL2 can have it, tells nothing.
            slept: clocks
                .asleep_ms
                .zip(self.last_asleep_ms)
                .map(|(now_asleep, before_asleep)| now_asleep - before_asleep)
                .filter(|slept| *slept >= 0),
            waited: clocks.waited_ms - self.last_waited_ms,
        }
    }

    /// Where the session ends when it ends at the tick of `clocks`: as long
    /// after its last counted tick as really passed, so a step of the wall
    /// clock since then, which no event notes, stays out of its end. At its
    /// last counted tick when a sleep or a stall lies between them, as the
    /// game may have gone any time before it.
    fn end_at(&self, clocks: &Clocks) -> DateTime<Utc> {
        let elapsed = self.elapsed(clocks);
        if elapsed.is_gap() || elapsed.is_long() {
            self.last_wall_at
        } else {
            self.last_wall_at + chrono::Duration::milliseconds(elapsed.reference().max(0))
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct TrackingSettings {
    idle_threshold: Duration,
    treat_background_as_active: bool,
}

impl TrackingSettings {
    fn load(db: &Database) -> crate::error::Result<Self> {
        let idle_threshold_seconds = settings::get_setting(db, IDLE_THRESHOLD_SETTING)?
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(DEFAULT_IDLE_THRESHOLD_SECS)
            .max(MIN_IDLE_THRESHOLD_SECS);

        let treat_background_as_active = settings::get_setting(db, BACKGROUND_ACTIVE_SETTING)?
            .is_some_and(|value| matches!(value.as_str(), "1" | "true" | "yes" | "on"));

        Ok(Self {
            idle_threshold: Duration::from_secs(idle_threshold_seconds),
            treat_background_as_active,
        })
    }
}

/// What a tick reads of the library, kept until the database changes, with
/// the indexes a tick matches processes by.
struct Library {
    /// The revision of the database it was read at.
    revision: u64,
    settings: TrackingSettings,
    games: Vec<Game>,
    /// The game each game counts as, by id, for the games linked to one.
    links: HashMap<String, String>,
    /// `path_key` of each game's program, the one inside an app bundle for
    /// a game named by its bundle.
    programs: HashSet<String>,
    /// Programs the player said are no game.
    ignored: ExecutableIndex,
    index: GameIndex,
    updated: UpdatedGames,
}

impl Library {
    /// The library as of now: `kept` while the database has not changed
    /// since it was read, else read again. Its index is built again when
    /// `folders` resolved its folders anew.
    fn current(
        db: &Database,
        kept: Option<Self>,
        folders: &mut FolderCache,
    ) -> crate::error::Result<Self> {
        // While the window is closed only the tracker looks for the writes of
        // a database tool.
        crate::playtime::slices::notice_outside_writes(db)?;
        // Read first, so a change that lands meanwhile moves it past this one.
        let revision = db.revision();
        if let Some(mut kept) = kept.filter(|kept| kept.revision == revision) {
            if !kept.index.is_current(folders) {
                kept.index = GameIndex::new(&kept.games, &kept.links, folders);
            }
            return Ok(kept);
        }
        // A read that fails fails the tick, as defaults or a list kept empty
        // until the next change would count time by other rules than the
        // player chose.
        let settings = TrackingSettings::load(db)?;
        let games = games::list_local_games(db)?;
        let links = games::links(db)?;
        let ignored = ExecutableIndex::new(ignored::paths(db)?.iter().map(String::as_str));
        Ok(Self {
            revision,
            settings,
            index: GameIndex::new(&games, &links, folders),
            updated: UpdatedGames::of(&games),
            programs: games
                .iter()
                .filter_map(|game| game.executable_path.as_deref())
                .map(|path| path_key(&crate::discovery::bundle::runs_for(path)))
                .collect(),
            games,
            links,
            ignored,
        })
    }
}

/// What the tracker keeps between ticks, so a tick reads only what changed.
#[derive(Default)]
struct Kept {
    processes: ProcessList,
    folders: FolderCache,
    library: Option<Library>,
}

#[derive(Debug, Clone, Copy, Default)]
struct GameObservation {
    is_running: bool,
    front: Front,
    has_process_activity: bool,
}

/// Where the window in front leaves a game.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Front {
    /// It shows the game.
    Shown,
    /// It may show the game, as the window of gamescope with the game in it
    /// beside a launcher or another game, which of them has the focus there
    /// not told.
    Unknown,
    /// It shows another program, or none is in front.
    #[default]
    Hidden,
}

/// Handle to the background tracker thread.
pub struct TrackingEngine {
    running: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    /// What the tracker writes and keeps, None for an engine without one.
    work: Option<Arc<Work>>,
    /// Held through a restore, so a second one waits and the first cannot
    /// let tracking go on while the second still swaps the history.
    restoring: Mutex<()>,
    /// The tracker's thread, with what tells that it ended, until a
    /// shutdown takes it. Held through a shutdown, so a second one returns
    /// only once the first is done.
    thread: Mutex<Option<(JoinHandle<()>, Receiver<()>)>>,
}

/// What the tracker writes to and what it keeps between ticks, which any
/// thread may close or note, see `close` and `checkpoint`.
struct Work {
    db: Arc<Database>,
    live: Arc<LiveSessions>,
    /// Set by a close, so no tick opens a session after it, also once a
    /// restore lets tracking go on.
    held: AtomicBool,
    /// Held for the duration of every tick, so `pause` waits for one to
    /// finish and a close never meets a tick halfway. A quit waits for it
    /// only so long, see `close_within`.
    tracker: parking_lot::Mutex<Tracker>,
}

impl Work {
    fn tracker(&self) -> parking_lot::MutexGuard<'_, Tracker> {
        self.tracker.lock()
    }

    /// Ticks once, unless a shutdown, a pause or a close stops tracking.
    fn tick(&self, after_play: &Arc<AfterPlay>, running: &AtomicBool, paused: &AtomicBool) {
        let tracks = || {
            running.load(Ordering::SeqCst)
                && !paused.load(Ordering::SeqCst)
                && !self.held.load(Ordering::SeqCst)
        };
        if !tracks() {
            return;
        }
        let mut tracker = self.tracker();
        // Checked again, as `pause`, a close or a shutdown may have won the
        // race for the lock, and no tick may open a session after a close.
        if tracks() {
            tracker.tick(&self.db, &self.live);
            after_play.tick(!tracker.active.is_empty());
        }
    }

    /// Ends every running session on this thread, each end event with its
    /// pin in one write, once a tick under way finished, and holds
    /// tracking. The first tick after it looks again for sessions this PC
    /// left open, as one whose end write failed stays open while the
    /// tracker no longer runs it.
    fn close(&self) {
        self.close_held(&mut self.tracker());
    }

    /// `close`, once a tick under way finished within `wait`. False when
    /// none did, as a tick that waits for an X server that stopped
    /// answering never ends, and then the sessions stay open.
    fn close_within(&self, wait: Duration) -> bool {
        let Some(mut tracker) = self.tracker.try_lock_for(wait) else {
            return false;
        };
        self.close_held(&mut tracker);
        true
    }

    fn close_held(&self, tracker: &mut Tracker) {
        self.held.store(true, Ordering::SeqCst);
        let active = std::mem::take(&mut tracker.active);
        tracker.tracked_as = None;
        as_tracker(|| end_all_sessions(&self.db, &self.live, active));
    }

    /// Stores a checkpoint of each running session on this thread, with its
    /// counters as of the last tick, unless the database holds them already.
    fn checkpoint(&self) {
        let mut tracker = self.tracker();
        if tracker.active.is_empty() {
            return;
        }
        let device_id = match integrity::ledger::this_device() {
            Ok(device_id) => device_id,
            Err(error) => {
                error!("no checkpoint, as the PC does not read: {error}");
                return;
            }
        };
        let clocks = Clocks::read().on_pc(&device_id);
        as_tracker(|| {
            // The counters show in the live views, so the library stays loaded.
            Database::live_writes(|| {
                for session in tracker.active.values_mut() {
                    let wall = session.last_wall_at;
                    if let Err(error) =
                        save_checkpoint(&self.db, session, wall, clocks.now, &clocks)
                    {
                        error!(
                            "failed to store a checkpoint of session {}: {error}",
                            session.session_id
                        );
                    }
                }
            });
        });
    }
}

/// The sessions this PC held as a restore began, before it fetched its
/// backup, see `TrackingEngine::may_restore`.
#[must_use = "the import of the restore checks it"]
pub struct Recorded(HashSet<String>);

impl Recorded {
    fn now(db: &Database) -> crate::error::Result<Self> {
        let this = integrity::ledger::this_device()?;
        sessions::ids_of_device(db, &this).map(Self)
    }

    /// Fails once this PC holds a session it did not hold then, as of a
    /// game that ran and ended while the backup came, which the import would
    /// replace.
    pub fn check(&self, db: &Database) -> crate::error::Result<()> {
        if Self::now(db)?.0.is_subset(&self.0) {
            return Ok(());
        }
        Err(VaultimeError::Backup(
            concat!(
                "this ",
                device!(),
                " recorded play while it fetched the backup, which the restore would replace, so nothing was restored. Start the restore again to go on. It saves a backup with that play first."
            )
            .into(),
        ))
    }
}

/// Runs `work` as the tracker's thread does: quietly, as nothing in the
/// background asks the player, and as the recorder whose pins wait while
/// the key does.
fn as_tracker<T>(work: impl FnOnce() -> T) -> T {
    crate::secure_storage::quietly(|| crate::integrity::ledger::recording(work))
}

impl TrackingEngine {
    /// Spawns the tracker on a background thread. It keeps `live` up to date
    /// with the counters of the running sessions, tells `after_play` at each
    /// tick whether one runs, asks `look_again` for a look for new games when
    /// a program it does not know runs from a Steam library or a game folder,
    /// and tracks as the PC the ledger names at each tick.
    pub fn start(
        db: Arc<Database>,
        live: Arc<LiveSessions>,
        after_play: Arc<AfterPlay>,
        look_again: Arc<LookAgain>,
    ) -> Self {
        let running = Arc::new(AtomicBool::new(true));
        let paused = Arc::new(AtomicBool::new(false));
        let work = Arc::new(Work {
            db,
            live,
            held: AtomicBool::new(false),
            tracker: parking_lot::Mutex::new(Tracker {
                seen: SeenPrograms::asking(look_again),
                ..Tracker::default()
            }),
        });

        // The sender goes as the thread ends, a panic included.
        let (ends, ended) = mpsc::channel();
        let thread = {
            let running = Arc::clone(&running);
            let paused = Arc::clone(&paused);
            let work = Arc::clone(&work);
            std::thread::Builder::new()
                .name("vaultime-tracker".into())
                .spawn(move || {
                    let _ends: Sender<()> = ends;
                    as_tracker(|| poll_loop(&work, &after_play, &running, &paused));
                })
                .expect("failed to spawn tracking thread")
        };

        info!("tracking engine started");
        Self {
            running,
            paused,
            work: Some(work),
            restoring: Mutex::new(()),
            thread: Mutex::new(Some((thread, ended))),
        }
    }

    /// An engine without a tracker, for a phone, which never sees a game
    /// run. Restores still take its lock, so two never swap the history at
    /// once.
    pub fn idle() -> Self {
        Self {
            running: Arc::new(AtomicBool::new(false)),
            paused: Arc::new(AtomicBool::new(false)),
            work: None,
            restoring: Mutex::new(()),
            thread: Mutex::new(None),
        }
    }

    /// Stops the tracker for good, closes the running sessions on this
    /// thread and waits for the tracker's thread to end, so a quit leaves
    /// none to be recovered on the next start, whatever ends the process
    /// after. A tick that holds the tracker longer than
    /// `TRACKER_QUIT_WAIT_SECS`, as one that waits for an X server that
    /// stopped answering, leaves the sessions open for the next start to
    /// recover, so the quit goes on. A second call, also one from another
    /// thread meanwhile, finds nothing left to do and returns once the
    /// first is done.
    pub fn shutdown(&self) {
        self.shutdown_within(Duration::from_secs(TRACKER_QUIT_WAIT_SECS));
    }

    /// `shutdown`, waiting at most `wait` for the tracker.
    fn shutdown_within(&self, wait: Duration) {
        let deadline = Instant::now() + wait;
        self.running.store(false, Ordering::SeqCst);
        let mut thread = self.thread.lock().unwrap_or_else(PoisonError::into_inner);
        let Some((thread, ended)) = thread.take() else {
            return;
        };
        if let Some(work) = &self.work
            && !work.close_within(wait)
        {
            error!(
                "a tick still held the tracker after {} s, as a display server may not answer, so Vaultime quits with the running sessions open, which the next start recovers",
                wait.as_secs()
            );
            return;
        }
        thread.thread().unpark();
        let left = deadline.saturating_duration_since(Instant::now());
        if matches!(ended.recv_timeout(left), Err(RecvTimeoutError::Timeout)) {
            error!(
                "the tracker's thread did not end within {} s, so Vaultime quits without it",
                wait.as_secs()
            );
            return;
        }
        if thread.join().is_err() {
            error!("tracking thread panicked during shutdown");
        }
    }

    /// Closes the running sessions on this thread and holds tracking until
    /// `go_on`, as the end of the login session or a shutdown comes, which
    /// the quit follows. A game that still runs once tracking goes on gets
    /// a session of its own.
    pub fn close_sessions(&self) {
        if let Some(work) = &self.work {
            work.close();
        }
        info!("tracking holds, its sessions closed");
    }

    /// Lets tracking go on after `close_sessions`, as a shutdown did not
    /// happen. A restore under way keeps it paused until it ends.
    pub fn go_on(&self) {
        if let Some(work) = &self.work {
            work.held.store(false, Ordering::SeqCst);
        }
        info!("tracking goes on");
    }

    /// Stores a checkpoint of each running session on this thread now, with
    /// the time of the last tick, as an end that may come soon, like a
    /// logout, would leave the time since the last one to recover.
    pub fn checkpoint(&self) {
        if let Some(work) = &self.work {
            work.checkpoint();
        }
    }

    /// Stops tracking and returns once no tick is in progress.
    pub fn pause(&self) {
        self.paused.store(true, Ordering::SeqCst);
        if let Some(work) = &self.work {
            drop(work.tracker());
        }
        info!("tracking paused");
    }

    pub fn resume(&self) {
        self.paused.store(false, Ordering::SeqCst);
        info!("tracking resumed");
    }

    /// Runs a restore with tracking paused. Refuses while a game of this PC
    /// is being tracked, because the restore replaces the session tables,
    /// and once `shutdown` ended the tracker, as the restore would run
    /// beside the last steps of the quit. Tracking goes on after it, as the
    /// PC a takeover made this one, unless a close holds it, see
    /// `close_sessions`. A restore that waits on a download or a slow folder
    /// first fetches its backup with tracking going on, after `may_restore`,
    /// and brings only the import here, after `Recorded::check`.
    pub fn while_paused<T>(
        &self,
        db: &Database,
        restore: impl FnOnce() -> crate::error::Result<T>,
    ) -> crate::error::Result<T> {
        let _restoring = self
            .restoring
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.pause();
        let _paused = Paused(self);
        self.goes_on()?;
        Self::none_tracked(db)?;
        restore()
    }

    /// Fails once `shutdown` ended the tracker. A phone's engine has none.
    fn goes_on(&self) -> crate::error::Result<()> {
        if self.work.is_some() && !self.running.load(Ordering::SeqCst) {
            return Err(VaultimeError::Backup(
                "the backup was not restored, as Vaultime quits".into(),
            ));
        }
        Ok(())
    }

    /// Fails while a game of this PC is being tracked.
    fn none_tracked(db: &Database) -> crate::error::Result<()> {
        let active = integrity::ledger::this_device()
            .and_then(|this| sessions::get_active_sessions(db, &this))?;
        if active.is_empty() {
            Ok(())
        } else {
            Err(VaultimeError::Backup(
                "close all running games before restoring a backup".into(),
            ))
        }
    }

    /// Fails while a game of this PC is being tracked, as `while_paused`
    /// would then, so a restore says so before it fetches its backup. Gives
    /// what the import checks for play that came meanwhile.
    pub fn may_restore(db: &Database) -> crate::error::Result<Recorded> {
        Self::none_tracked(db)?;
        Recorded::now(db)
    }

    /// Whether a pause holds tracking now.
    #[cfg(test)]
    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    /// True while the tracker thread runs and neither a pause nor a close
    /// holds it.
    pub fn is_running(&self) -> bool {
        let alive = self
            .thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|(thread, _)| !thread.is_finished());
        let held = self
            .work
            .as_ref()
            .is_some_and(|work| work.held.load(Ordering::SeqCst));
        alive && self.running.load(Ordering::SeqCst) && !self.paused.load(Ordering::SeqCst) && !held
    }

    /// Ticks once on this thread, as the tracker's thread does.
    #[cfg(test)]
    fn tick_once(&self) {
        if let Some(work) = &self.work {
            as_tracker(|| work.tick(&Arc::default(), &self.running, &self.paused));
        }
    }
}

/// The pause of a restore, which ends as it drops, so tracking goes on also
/// after a restore that panicked.
struct Paused<'a>(&'a TrackingEngine);

impl Drop for Paused<'_> {
    fn drop(&mut self) {
        self.0.resume();
    }
}

impl Drop for TrackingEngine {
    fn drop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
    }
}

/// Sleeps until the next tick, or returns early when `shutdown` wakes the thread.
fn wait_for_next_tick(running: &AtomicBool) {
    let next_tick = Instant::now() + POLL_INTERVAL;
    while running.load(Ordering::SeqCst) {
        let now = Instant::now();
        if now >= next_tick {
            break;
        }
        std::thread::park_timeout(next_tick - now);
    }
}

fn poll_loop(work: &Work, after_play: &Arc<AfterPlay>, running: &AtomicBool, paused: &AtomicBool) {
    while running.load(Ordering::SeqCst) {
        work.tick(after_play, running, paused);
        wait_for_next_tick(running);
    }

    work.close();
    platform::activity::let_go();
    info!("tracking engine stopped");
}

/// What the tracker keeps from one tick to the next.
#[derive(Default)]
struct Tracker {
    active: HashMap<String, ActiveSession>,
    kept: Kept,
    seen: SeenPrograms,
    /// The PC it tracks as, which a restore that takes over another PC
    /// changes while Vaultime runs, with the revision of the library it
    /// looked for the sessions that PC left open at. Set once those are
    /// closed.
    tracked_as: Option<(String, u64)>,
}

impl Tracker {
    /// One tick, as the PC the ledger names now. As a new one, at the start
    /// and after a takeover, and once the library changed, as a fill of rows
    /// that point at nothing may give a session of this PC back open, see
    /// `db::dangling`, it first closes the sessions that PC left open and
    /// it does not track, as a start does. The game of one that does not
    /// close gets no new session until it does, so no game has two open at
    /// once, and the others are tracked.
    fn tick(&mut self, db: &Database, live: &LiveSessions) {
        let device_id = match integrity::ledger::this_device() {
            Ok(device_id) => device_id,
            Err(error) => {
                error!("tracking poll failed: {error}");
                return;
            }
        };
        // Read before the look, so a change that lands meanwhile moves it
        // past this one.
        let revision = db.revision();
        let mut withheld = HashSet::new();
        let looked = self
            .tracked_as
            .as_ref()
            .is_some_and(|(pc, at)| *pc == device_id && *at == revision);
        if !looked {
            let closed = run_guarded("closing the sessions left open", || {
                withheld = close_orphaned_sessions(db, &device_id, &self.active)?;
                Ok(())
            });
            if closed != Guarded::Done {
                return;
            }
            if withheld.is_empty() {
                if self.tracked_as.as_ref().map(|(pc, _)| pc) != Some(&device_id) {
                    info!("tracking as {device_id}");
                }
                self.tracked_as = Some((device_id.clone(), revision));
            }
        }
        let ticked = run_guarded("tracking poll", || {
            poll_tick(
                db,
                &device_id,
                &withheld,
                live,
                &mut self.kept,
                &mut self.seen,
                &mut self.active,
            )
        });
        if ticked == Guarded::Panicked {
            // The process list may be half refreshed, so it starts over.
            self.kept = Kept::default();
        }
    }
}

/// Ends every tracked session as tracking stops, one whose game went missing
/// where it did.
fn end_all_sessions(db: &Database, live: &LiveSessions, active: HashMap<String, ActiveSession>) {
    let clocks = Clocks::read();
    for mut session in active.into_values() {
        let ended_at = session
            .missing_since
            .unwrap_or_else(|| session.end_at(&clocks));
        end_active_session(db, live, &mut session, ended_at);
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Guarded {
    Done,
    Failed,
    Panicked,
}

/// Runs one step of the tracker and logs how it failed. A panic from a
/// platform API or a bug must not end tracking for the rest of the run, so it
/// is caught here. The panic hook has logged where it happened.
fn run_guarded(what: &str, step: impl FnOnce() -> crate::error::Result<()>) -> Guarded {
    match catch_unwind(AssertUnwindSafe(step)) {
        Ok(Ok(())) => Guarded::Done,
        Ok(Err(error)) => {
            error!("{what} failed: {error}");
            Guarded::Failed
        }
        Err(_) => {
            error!("{what} panicked, tracking carries on");
            Guarded::Panicked
        }
    }
}

#[cfg(test)]
mod tests;
