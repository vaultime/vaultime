// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tuning values and limits of the desktop core.

use std::time::Duration;

// Tracking

/// How often the tracker polls running processes. The frontend polls at the
/// same rate, see `ACTIVE_POLL_MS` in `lib/constants.ts`.
pub const POLL_INTERVAL: Duration = Duration::from_secs(5);
/// Age in seconds below which a process's name and command line are read
/// again at every tick outside Windows, two poll intervals, as a loader like
/// Wine renames its process and rewrites its command line early in its start.
pub const PROCESS_SETTLED_SECS: u64 = 2 * POLL_INTERVAL.as_secs();
/// Ticks in a row a game has to be missing from the process list before its
/// session ends, so a game that restarts itself or one bad process list does
/// not split a session in two.
pub const MISSED_TICKS_BEFORE_END: u32 = 2;
/// Longest stretch between two checkpoints of a running session. A
/// checkpoint is also written whenever its time switches between active and
/// idle, before a tracking gap and when it is flagged, so the time between
/// two checkpoints is all of one kind. A crash loses at most this much.
pub const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(30);
/// The ledger pins a checkpoint each time a session's runtime enters a new
/// stretch of this many seconds, about twelve times an hour. After a crash,
/// time past the newest pinned checkpoint counts up to this much, so honest
/// time is never lost and a raised checkpoint gains at most this.
pub const CHECKPOINT_PIN_INTERVAL_SECS: i64 = 300;
/// Bits below the wall clock's milliseconds in a number of the logical
/// clock, which count the changes made within one millisecond. The
/// migration that brought the clock multiplies by 65536 for the same.
pub const CLOCK_COUNTER_BITS: u32 = 16;
/// The clock of a flag a game showed set before the player's choices had
/// clocks, in a library that updated or a backup of version 8 or older. It
/// loses to every choice made since and fills in where none was. The
/// migration that brought the choices writes -1 for the same.
pub const CHOICE_BEFORE_CLOCK: i64 = -1;
/// The clock of a game's own value, kept only while its row shows the
/// choice of a game linked to it. No merge takes it and it never counts for
/// another game.
pub const CHOICE_OWN_CLOCK: i64 = i64::MIN;
/// Longest note on a session, in characters. Same as `SESSION_NOTE_MAX_CHARS`
/// in `lib/constants.ts`.
pub const SESSION_NOTE_MAX_CHARS: usize = 280;
/// Longest session a player can add by hand. Same as
/// `MANUAL_SESSION_MAX_HOURS` in `lib/constants.ts`.
pub const MANUAL_SESSION_MAX: Duration = Duration::from_hours(24);
/// Setting with the timer running for play away from this PC, as JSON with
/// the game and when it started, empty while none runs.
pub const AWAY_TIMER_SETTING: &str = "away_timer";
/// How far the wall clock may stray from the clock that counts through sleep
/// during a timer for play away, in milliseconds, before the timer goes by
/// the second, as reading two clocks apart moves them a little.
pub const AWAY_CLOCK_TOLERANCE_MS: i64 = 2_000;
/// How far the wall clock may drift from the clock that counts through
/// sleep, in millionths of the time passed, as the time sync sets the wall
/// clock right and not that clock: beyond `AWAY_CLOCK_TOLERANCE_MS` in a
/// timer for play away, beyond `CLOCK_STEP_RECORD_MS` in the steps a
/// running session leaves unnoted, and beyond `SAME_START_SLACK_MS` between
/// two sessions of one start of a PC.
pub const CLOCK_DRIFT_PPM: i64 = 500;
/// Millionths in one, the unit of `CLOCK_DRIFT_PPM`.
pub const PER_MILLION: i64 = 1_000_000;
/// Launchers that give every game a folder of its own, so any game program
/// in it counts for the game, whichever build or launcher step runs. Same
/// as `FOLDER_MATCH_LAUNCHERS` in `lib/constants.ts`.
pub const FOLDER_MATCH_LAUNCHERS: [&str; 14] = [
    "steam",
    "epic",
    "gog",
    "heroic",
    "battlenet",
    "riot",
    "hoyoplay",
    "ubisoft",
    "ea",
    "rockstar",
    "xbox",
    "amazon",
    "itch",
    "wargaming",
];
/// Grace period so a quick alt-tab does not count as idle.
pub const FOREGROUND_GRACE: Duration = Duration::from_secs(15);
/// How many parents up from a game's process Vaultime looks for the
/// program it runs nested in, far more than gamescope, Steam's launch
/// wrapper, Proton and Wine put between them.
pub const PROCESS_ANCESTRY_MAX: usize = 32;
/// How long the tracker reuses install folders with their links resolved
/// before it asks the file system again.
pub const INSTALL_FOLDER_REFRESH: Duration = Duration::from_mins(10);
/// Process ids the process list of Windows makes room for at first, doubled
/// while more run.
pub const PROCESS_IDS_FIRST: usize = 1024;
/// UTF-16 units a process path on Windows gets room for at first, more when
/// it needs them.
pub const PROCESS_PATH_UNITS_FIRST: usize = 1024;
/// Idle threshold when the `idle_threshold_seconds` setting is missing or invalid.
/// Same as `DEFAULT_IDLE_THRESHOLD_SECS` in `lib/constants.ts`.
pub const DEFAULT_IDLE_THRESHOLD_SECS: u64 = 300;
/// Lowest idle threshold the setting can choose. Same as
/// `MIN_IDLE_THRESHOLD_SECS` in `lib/constants.ts`.
pub const MIN_IDLE_THRESHOLD_SECS: u64 = 5;
/// CPU usage in percent at or above which a game process counts as active.
pub const PROCESS_ACTIVITY_CPU_PERCENT: f32 = 0.5;
/// A step of the wall clock against the clock that counts through sleep,
/// or the monotonic clock where that does not read, that a running session
/// notes once one tick shows more of it, in milliseconds. Smaller steps add
/// up until they pass it and `CLOCK_DRIFT_PPM` of the session's time.
pub const CLOCK_STEP_RECORD_MS: i64 = 1_000;
/// How far the clocks of two stretches of play of one start of a PC may
/// disagree, past `CLOCK_DRIFT_PPM` of the time since that start, and still
/// read one clock, in milliseconds: the small steps each session leaves
/// unnoted, see `CLOCK_STEP_RECORD_MS`. Two that met on its timeline and
/// disagree more count as of two starts, as a restart that the name of the
/// start missed shows as at least the time since that start and the time
/// the restart took.
pub const SAME_START_SLACK_MS: i64 = 2 * CLOCK_STEP_RECORD_MS;
/// How long after a pause time sync may still set the wall clock right for
/// what it drifted while the PC slept, by the clock that counts through
/// sleep. Both clocks count a sleep by the same hardware clock, whose error
/// shows only once time sync sets the wall clock, at once when it is over a
/// second off, as the time service of Windows does by default, soon after
/// the network is back.
pub const PAUSE_SYNC_WINDOW_MS: i64 = 15 * 60_000;
/// How far the steps of the wall clock a session noted may move its clock
/// in all, back or ahead, before it turns Suspicious, in milliseconds. Its
/// start names it in seconds, so a later change judges no older session.
pub const CLOCK_OFFSET_MAX_MS: i64 = 120_000;
/// Where the system tells no sleep, a longer pause between ticks counts as
/// one and is not counted. On Windows the monotonic clock keeps running
/// during sleep and on Linux it stops, so both clocks are checked. A game
/// may end unseen in a pause this long, so a session that ends after one
/// ends at the tick before. A pause this long that the tracker did not
/// spend waiting for the database counts as a sleep everywhere, as a
/// standby no clock tells freezes it anywhere. The live clock of the page
/// runs on no further, as `MAX_TICK_GAP_MS` in constants.ts.
pub const MAX_TICK_GAP_MS: i64 = 60_000;
/// How far two clocks may part before it counts, in milliseconds: how long
/// the PC slept by its sleep reading, past which a tick, or the time
/// between two activity snapshots, holds a sleep, and how far the monotonic
/// clock ran ahead of the clock that counts through sleep in a tick, past
/// which the session is flagged. Covers timer resolution, not real sleep.
pub const SUSPEND_DETECT_MS: i64 = 2_000;
/// How long without input a Wayland desktop waits before it reports the
/// player idle, in milliseconds, which is how close the idle time read from
/// it comes.
pub const WAYLAND_IDLE_STEP_MS: u32 = 1_000;
/// How long a request to the IPC socket of a Wayland compositor may take
/// to answer, as Hyprland serves it on its main thread.
pub const COMPOSITOR_REQUEST_TIMEOUT: Duration = Duration::from_secs(1);
/// The longest reply or event Vaultime reads from a Wayland compositor, far
/// above what one sends about the windows of a desktop, so one that sends
/// without end cannot fill the memory.
pub const COMPOSITOR_MESSAGE_MAX_BYTES: usize = 4 * 1024 * 1024;
/// How long Vaultime waits before it reads a Wayland compositor again once
/// a reader ended without a report, doubled for each one in a row up to
/// `COMPOSITOR_RETRY_MAX`, so a compositor that keeps refusing is asked
/// rarely, while the X server answers alone.
pub const COMPOSITOR_RETRY_FIRST: Duration = Duration::from_secs(10);
/// The longest wait before Vaultime reads a refusing compositor again.
pub const COMPOSITOR_RETRY_MAX: Duration = Duration::from_mins(10);
/// How long a call to `KWin` over D-Bus may take, as when Vaultime loads its
/// script there or unloads it as it quits.
pub const KWIN_CALL_TIMEOUT: Duration = Duration::from_secs(2);
/// How long the script Vaultime loads into `KWin` may take to report the
/// window in front once `KWin` ran it, which it does as it starts.
pub const KWIN_START_TIMEOUT: Duration = Duration::from_secs(5);
/// The wait between two tries to load the script while `KWin` still unloads
/// the one before, which it does on its next turn.
pub const KWIN_UNLOAD_POLL: Duration = Duration::from_millis(50);
/// How long a call to logind over the system bus may take, as the tracker
/// asks it at every tick whether the session's lock screen is up.
pub const LOGIND_CALL_TIMEOUT: Duration = Duration::from_secs(1);
/// How long a call to the session manager over the session bus may take, as
/// when Vaultime registers with gnome-session or answers it.
pub const SESSION_MANAGER_CALL_TIMEOUT: Duration = Duration::from_secs(2);
/// How long a notice that the login session may end waits for the fresh
/// checkpoint before Vaultime answers anyway, well within the second
/// gnome-session gives before it lists Vaultime as not responding.
pub const SESSION_END_CHECKPOINT_WAIT: Duration = Duration::from_millis(500);
/// How long the end of the login session waits for the running sessions to
/// close before Vaultime answers anyway, below the 10 seconds gnome-session
/// waits for the answer, and the 7 and 10 seconds xfce4-session and
/// ksmserver wait for their clients to leave after `Die`.
pub const SESSION_END_CLOSE_WAIT: Duration = Duration::from_secs(5);
/// How many bytes libSM may write of why it did not connect to the X
/// session manager, which the log shows.
pub const XSMP_ERROR_BYTES: usize = 256;
/// How often connected controllers are read on Windows. `XInput` only reports
/// the current state, so this has to be short enough to catch a quick press.
pub const CONTROLLER_SAMPLE_INTERVAL: Duration = Duration::from_millis(250);
/// A stick or trigger counts as controller input once it moves more than its
/// range divided by this. Smaller moves are noise.
pub const CONTROLLER_AXIS_MOVE_DIVISOR: u32 = 8;
/// Input events read from a controller in one go on Linux.
pub const CONTROLLER_EVENTS_PER_READ: usize = 64;
/// The longest name of the display in front that Vaultime reads from
/// gamescope's root, in bytes, past every X display's name.
pub const GAMESCOPE_DISPLAY_NAME_MAX_BYTES: u32 = 64;
/// How many of gamescope's displays Vaultime reads input on at most, past
/// the Xwaylands gamescope runs, so names written to its root by another
/// program cannot start readers without end.
pub const GAMESCOPE_INPUT_DISPLAYS_MAX: usize = 4;

// Play slices

/// Length of a play slice, in milliseconds. Every UTC offset is a whole
/// number of them, so a slice never spans a local midnight.
pub const PLAY_SLICE_MS: i64 = 15 * 60 * 1_000;
/// Clock time one session's time is spread over at most, in milliseconds.
/// Past it the rest lands in the quarter hour it ended in, so a damaged or
/// made up record cannot fill years with slices.
pub const SESSION_SPREAD_MAX_MS: i64 = 366 * 24 * 60 * 60 * 1_000;
/// Most time one session can hold, in milliseconds, about ten years. Time
/// below zero or past it only comes from a damaged or made up record, which
/// turns Suspicious, and slices count it as this much at most.
pub const SESSION_TIME_MAX_MS: i64 = 10 * 366 * 24 * 60 * 60 * 1_000;
/// The longest time since a start of a PC that a place on its timeline may
/// name, in milliseconds, as long as a session may hold. A place below zero
/// or past it only comes from a damaged or made up record and names no
/// place, so no sum of places runs over.
pub const PLACE_MAX_MS: i64 = SESSION_TIME_MAX_MS;
/// How slices and stretches are worked out. Bump it when that changes, and
/// every PC rebuilds them on its next start.
pub const PLAY_SLICES_VERSION: i64 = 12;
/// Two neighboring stretches of a session become one when their runtime,
/// active and idle time per millisecond on the clock each differ by at most
/// this, in thousandths of a millisecond.
pub const SPAN_JOIN_MAX_DENSITY_GAP_PER_MILLE: i64 = 10;
/// Days in a week, for the journal's weeks. Same as `DAYS_PER_WEEK` in
/// `lib/constants.ts`.
pub const DAYS_PER_WEEK: i64 = 7;
/// Most days the library's recent play and recent trust labels may look
/// back over.
pub const RECENT_PLAY_MAX_DAYS: u32 = 366;
/// Longest session that counts as a quick look on the stats page. Same as
/// `SESSION_QUICK_MAX_MS` in `lib/constants.ts`.
pub const SESSION_QUICK_MAX_MS: i64 = 20 * 60 * 1_000;
/// Longest session that counts as short. Same as `SESSION_SHORT_MAX_MS` in
/// `lib/constants.ts`.
pub const SESSION_SHORT_MAX_MS: i64 = 60 * 60 * 1_000;
/// Longest plain session, longer ones are long. Same as
/// `SESSION_PLAIN_MAX_MS` in `lib/constants.ts`.
pub const SESSION_PLAIN_MAX_MS: i64 = 2 * 60 * 60 * 1_000;
/// Longest long session, longer ones are marathons. Same as
/// `SESSION_LONG_MAX_MS` in `lib/constants.ts`.
pub const SESSION_LONG_MAX_MS: i64 = 4 * 60 * 60 * 1_000;
/// Shortest session that can read as left running. Same as
/// `SESSION_LEFT_RUNNING_MIN_MS` in `lib/constants.ts`.
pub const SESSION_LEFT_RUNNING_MIN_MS: i64 = 30 * 60 * 1_000;
/// Share of idle time in percent from which a session reads as left running.
/// Same as `SESSION_LEFT_RUNNING_MIN_PERCENT` in `lib/constants.ts`.
pub const SESSION_LEFT_RUNNING_MIN_PERCENT: i64 = 60;
/// Hours of play in a game worth a mark, the first ones, see
/// `playtime::milestones`.
pub const MILESTONE_HOURS: [u32; 7] = [10, 25, 50, 100, 250, 500, 1000];
/// Past the last of `MILESTONE_HOURS`, a mark every this many hours.
pub const MILESTONE_STEP_HOURS: u32 = 1000;
/// Earlier sessions a game needs before one can be its longest yet, see
/// `playtime::milestones`.
pub const SESSION_RECORD_MIN_EARLIER: usize = 5;
/// Shortest session that can be the longest yet of its game or its year.
pub const SESSION_RECORD_MIN_MS: i64 = 2 * 60 * 60 * 1_000;
/// Earlier sessions of every game a year needs before one can be its
/// longest yet.
pub const MILESTONE_YEAR_RECORD_MIN_EARLIER: usize = 20;
/// A break without play of a game of at least this long makes the session
/// after it a return on the game's page, see `playtime::milestones`. A
/// journal line says a return after a shorter break already.
pub const MILESTONE_BACK_AWAY_MIN_MS: i64 = 60 * 24 * 60 * 60 * 1_000;
/// Longest a tracked session may begin after the moment a game's launcher
/// last saw play and still be the launch it noted, see
/// `playtime::milestones`. Steam notes that moment when it starts a game,
/// before its cloud sync, its first-run installers, its shader processing
/// and a publisher's own launcher, which can take minutes before the game
/// runs. Within it a launch Vaultime did not see moves a return by at most
/// this much.
pub const MILESTONE_LAUNCH_LEAD_MS: i64 = 30 * 60 * 1_000;
/// Playtime from before Vaultime under this counts as none, so a game with
/// it can still have a first session and a record. Same as
/// `EARLIER_PLAYTIME_MIN_MS` in `lib/constants.ts`.
pub const EARLIER_PLAYTIME_MIN_MS: i64 = 60 * 1_000;
/// Days a current streak is first looked for in. A longer one is looked for
/// in the whole history.
pub const STREAK_FIRST_LOOK_DAYS: i64 = 400;
/// How far apart a time stored in another form, like with an offset other
/// than UTC, may sort from where it lies, so a read by stored times takes
/// this much more on each side and then weighs each on the clock.
pub const STORED_TIME_SLACK_MS: i64 = 24 * 60 * 60 * 1_000;
/// A game's page suggests stepping aside once other games ran beside it for
/// this share of its time on the clock.
pub const STEPS_ASIDE_HINT_MIN_SHARE: f64 = 0.25;
/// Share of that time that must come from games started while it was open,
/// as games start inside a launcher.
pub const STEPS_ASIDE_HINT_MIN_OPENED_FIRST_SHARE: f64 = 0.5;
/// Time other games must run beside a game before its page suggests
/// stepping aside, in milliseconds.
pub const STEPS_ASIDE_HINT_MIN_MS: i64 = 60 * 60 * 1_000;
/// Setting with the `PLAY_SLICES_VERSION` the slices were built with. A
/// restore builds them again for the history it brings and writes it anew.
pub const PLAY_SLICES_VERSION_SETTING: &str = "play_slices_version";
/// Setting with the fingerprint of the trust that decided which copy of
/// phone play counts when the slices were built, see
/// `usage::copies::trust_fingerprint`. A restore writes it anew with them.
pub const PLAY_SLICES_TRUST_SETTING: &str = "play_slices_trust";
/// How long the upkeep thread waits before it builds the play slices
/// again after a build failed, doubled after each further failure.
pub const PLAY_SLICES_RETRY_INTERVAL: Duration = Duration::from_mins(1);
/// The longest the upkeep thread waits between two builds that failed.
pub const PLAY_SLICES_RETRY_INTERVAL_MAX: Duration = Duration::from_hours(1);

// Data folder

/// The database in Vaultime's data folder, under the same name in backups.
pub const DATABASE_FILE: &str = "vaultime.db";
/// How long a connection waits for another program's lock on the database
/// before it gives up.
pub const DATABASE_BUSY_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a start waits between two tries to open a database another
/// program holds.
pub const DATABASE_HELD_RETRY: Duration = Duration::from_millis(250);
/// How long one wait for the app's database connection lasts before it is
/// counted and taken up again, so a standby during a long wait shows.
pub const DATABASE_LOCK_SLICE: Duration = Duration::from_secs(1);
/// How far past its length one wait for the app's database connection still
/// counts, as a busy system wakes a waiting thread late.
pub const DATABASE_LOCK_LATE: Duration = Duration::from_secs(1);
/// Size the write-ahead log is cut back to after a large write, like a
/// restore, so it does not keep that size on disk.
pub const WAL_SIZE_LIMIT_BYTES: i64 = 32 * 1024 * 1024;
/// Unused space in the database file at which a start gives it back to the
/// disk, together with `VACUUM_MIN_FREE_PERCENT`.
pub const VACUUM_MIN_FREE_BYTES: i64 = 8 * 1024 * 1024;
/// Share of the database file, in percent, that has to be unused before a
/// start gives the space back.
pub const VACUUM_MIN_FREE_PERCENT: i64 = 25;
/// Folder of cached artwork in Vaultime's data folder, under the same name
/// in backups.
pub const ASSET_CACHE_DIR: &str = "asset-cache";
/// Folder beside the artwork cache where an image comes together before it
/// moves in whole, so the cache never holds a file that is still open, which
/// a restore that swaps the cache trips over on Windows.
pub const ASSET_STAGING_DIR: &str = "asset-staging";
/// Folder beside the artwork cache where a daily backup keeps what it took
/// under the ledger lock until it is written, see `backup::taken`.
pub const BACKUP_SNAPSHOT_DIR: &str = "backup-snapshot";
/// How long a pass in the background may go on starting steps, well below
/// the ten minutes after which Android may stop a job, as a step that runs
/// still ends.
pub const PHONE_PASS_BUDGET_SECS: u64 = 8 * 60;
/// What a pass in the background hands the worker when nothing is owed.
/// Same as `DONE` in `PhoneSync.kt`, which a test checks.
pub const PHONE_PASS_DONE: i32 = 0;
/// The same when work is owed, which `WorkManager` tries again. Same as
/// `OWED` in `PhoneSync.kt`.
pub const PHONE_PASS_OWED: i32 = 1;
/// The same when the play its copy brought still waits for a later pass.
/// Same as `WAITS` in `PhoneSync.kt`.
pub const PHONE_PASS_WAITS: i32 = 2;

// Device

/// File next to the database that holds this PC's device id.
pub const DEVICE_ID_FILE: &str = "device-id";
/// File next to the database that names the program and version of the
/// Vaultime that started last in Desktop Mode on Linux, which a plugin of
/// the Steam Deck starts in Game Mode. Backups leave it out.
pub const LAUNCH_FILE: &str = "launch.json";
/// File next to the database that the process running on the data folder
/// keeps locked, so no second Vaultime counts every game twice and no two
/// processes write one database, on a desktop and on a phone, see
/// `core_lock`. Backups leave it out.
pub const CORE_LOCK_FILE: &str = "core.lock";
/// File next to the database that a desktop Vaultime keeps locked from the
/// start of its quit until it ends, so a start waits for one that quits and
/// ends at once beside one that runs, see `core_lock`. Backups leave it out.
pub const CORE_QUIT_FILE: &str = "core.quit";
/// How long a phone waits for another process to let go of the data
/// folder, as while Android ends the last one, which marks no quit, before
/// it opens nothing.
pub const CORE_LOCK_WAIT_SECS: u64 = 10;
/// How long a desktop start waits for a Vaultime that quits, as it closes
/// its sessions and backs up, longer than the 90 seconds systemd gives a
/// stopping program by default, before it says that one still quits.
pub const CORE_LOCK_QUIT_WAIT_SECS: u64 = 120;
/// How often that wait looks whether the other process let go.
pub const CORE_LOCK_POLL_MS: u64 = 100;
/// How long a quit tries to mark itself while starts look at the mark,
/// each a moment long, before it quits without the mark.
pub const CORE_QUIT_MARK_WAIT_MS: u64 = 1_000;
/// File next to the database that holds the key this PC signs its ledger
/// with. Backups leave it out.
pub const DEVICE_KEY_FILE: &str = "device-key";
/// The name a key made at a first start waits under until the ledger's
/// first entry under it committed. Backups leave it out.
pub const DEVICE_KEY_PASSING_FILE: &str = "device-key.passing";
/// File next to the key that lists every public key this PC has signed
/// with, so its older entries still count as its own after a new key.
pub const DEVICE_KEYS_FILE: &str = "device-keys";
/// File next to the key with the seeds of this PC's earlier keys, which a
/// restore replaced, so the one the cloud server knows can hand over to the
/// current key. Backups leave it out.
pub const DEVICE_KEY_PREVIOUS_FILE: &str = "device-key-previous";
/// File next to the database that names the keys this PC signs its ledger
/// with and the machine its folder belongs to, while the credential store
/// keeps the keys. Backups leave it out.
pub const DEVICE_KEY_BINDING_FILE: &str = "device-key-binding";
/// Longest a call on the credential store that never asks the player waits
/// for an answer, so a store that hangs holds up no start.
pub const QUIET_STORE_CALL_TIMEOUT: Duration = Duration::from_secs(5);
/// Longest a Mac waits for its hardware UUID, which ties the data folder to
/// the machine.
pub const MACHINE_ID_WAIT_SECS: i64 = 5;
/// Databases whose ledger check is remembered at once: the app's own and a
/// backup being merged or restored.
pub const LEDGER_CHECKS_REMEMBERED: usize = 4;
/// Most read-only connections that check session chains at once. Eight
/// checked a long history 2.3 times faster than one.
pub const CHAIN_CHECK_THREADS_MAX: usize = 8;
/// Fewest chains a reader is opened for, so a few unchecked sessions are
/// checked on the app's own connection.
pub const CHAIN_CHECKS_PER_THREAD_MIN: usize = 32;
/// Longest name a PC can have. Same as `DEVICE_NAME_MAX_CHARS` in
/// `lib/constants.ts`.
pub const DEVICE_NAME_MAX_CHARS: usize = 40;
/// Bytes a PC name is padded to with spaces before it is sealed, the most
/// its longest form takes in UTF-8, so the server cannot tell names apart by
/// their length. Sealed it comes to 400 hex characters, under the server's
/// `MAX_SEALED_NAME_CHARS`.
pub const SEALED_NAME_BYTES: usize = DEVICE_NAME_MAX_CHARS * 4;
/// Longest device id a server took in the clear, as earlier PCs went by
/// their computer name, in characters. A backup's sealed summary is padded
/// to hold one. Same as `MAX_DEVICE_FIELD_CHARS` in the API's
/// `constants.rs`.
pub const DEVICE_ID_MAX_CHARS: usize = 200;

// Window

/// Setting with the window size picked in Settings, the name of a preset or
/// [`FREE_WINDOW`]. Belongs to this PC, a restore keeps it.
pub const WINDOW_SIZE_SETTING: &str = "window_size";
/// Fixed window sizes as name, width and height of the page in logical
/// pixels, smallest first. All keep the 16:10 shape. The window in
/// `tauri.conf.json` is created at the smallest, because GTK never shrinks a
/// window that cannot be resized below the size it was created with. The
/// names are the `WindowSizeChoice` values in `lib/types.ts`.
pub const WINDOW_PRESETS: [(&str, u32, u32); 4] = [
    ("compact", 1024, 640),
    ("standard", 1280, 800),
    ("large", 1536, 960),
    ("extra_large", 1920, 1200),
];
/// The preset of a new install and the size a free window opens at.
pub const DEFAULT_WINDOW_PRESET: &str = "standard";
/// Window size choice that lets the player resize and maximize the window.
pub const FREE_WINDOW: &str = "free";
/// Narrowest page of a free window, in logical pixels. Same as `minWidth` in
/// `tauri.conf.json`.
pub const WINDOW_MIN_WIDTH_PX: f64 = 900.0;
/// Lowest page of a free window, in logical pixels. Same as `minHeight` in
/// `tauri.conf.json`.
pub const WINDOW_MIN_HEIGHT_PX: f64 = 600.0;
/// Height of the title bar in logical pixels, for when the system reports a
/// smaller frame, as before the window was first shown.
pub const WINDOW_TITLE_BAR_MIN_PX: f64 = 32.0;
/// The same on Linux, where GNOME's header bar takes about 37 to 46 pixels.
pub const WINDOW_TITLE_BAR_MIN_LINUX_PX: f64 = 48.0;
/// Room left for a top bar or dock on Wayland, where the work area is the
/// whole monitor, in logical pixels.
pub const WINDOW_WAYLAND_PANEL_PX: f64 = 64.0;
/// How long a window that leaves full screen, for a preset or to hide,
/// waits before it takes the preset's size or hides, past the animation of
/// macOS.
pub const WINDOW_FULL_SCREEN_EXIT_WAIT: Duration = Duration::from_millis(1200);
/// Event that tells the frontend to open Settings, as Settings in the app
/// menu of a Mac asks. Same as `OPEN_SETTINGS_EVENT` in `lib/constants.ts`.
pub const OPEN_SETTINGS_EVENT: &str = "open-settings";
/// Event that tells the frontend to show the games that wait for the
/// window, as the line of the tray menu that counts them was picked. Same
/// as `SHOW_FOUND_GAMES_EVENT` in `lib/constants.ts`.
pub const SHOW_FOUND_GAMES_EVENT: &str = "show-found-games";
/// Event that tells the frontend to ask again which show of the window it
/// paints for, as one took over the wait of a page awake out of sight for
/// its first frame. Same as `WINDOW_WAIT_EVENT` in `lib/constants.ts`.
pub const WINDOW_WAIT_EVENT: &str = "window-wait";

// Game Mode, which the docs for plugin authors name in
// docs/site/docs/game-mode-plugins.md

/// What starts Vaultime for the Steam Deck's Game Mode, without its window.
pub const GAME_MODE_ARG: &str = "--game-mode";
/// Exit code of a Game Mode start that failed for a reason its log names.
pub const GAME_MODE_EXIT_FAILED: i32 = 1;
/// Exit code of a Game Mode start that found no data folder, as Vaultime
/// never ran in Desktop Mode.
pub const GAME_MODE_EXIT_NO_DATA_FOLDER: i32 = 10;
/// Exit code of a Game Mode start whose database does not open, so a start
/// in Desktop Mode has to offer a restore.
pub const GAME_MODE_EXIT_NEEDS_RESTORE: i32 = 11;
/// Exit code of a Game Mode start without a session bus, which keeps a
/// second Vaultime out.
pub const GAME_MODE_EXIT_NO_SESSION_BUS: i32 = 12;
/// Exit code of a Game Mode start while another Vaultime runs.
pub const GAME_MODE_EXIT_ALREADY_RUNNING: i32 = 13;
/// Exit code of a Game Mode start whose `DISPLAY` is not gamescope's.
pub const GAME_MODE_EXIT_NO_GAMESCOPE: i32 = 14;
/// Exit code of a Game Mode start while another Vaultime still quits after
/// `CORE_LOCK_QUIT_WAIT_SECS`.
pub const GAME_MODE_EXIT_STILL_QUITTING: i32 = 15;
/// The version of what Game Mode's status socket speaks, which a request
/// names as `v` and every answer too.
pub const GAME_MODE_PROTOCOL_VERSION: u32 = 1;
/// The folder of Game Mode's status socket in `$XDG_RUNTIME_DIR`.
pub const GAME_MODE_SOCKET_FOLDER: &str = "vaultime";
/// The file of Game Mode's status socket in that folder.
pub const GAME_MODE_SOCKET_FILE: &str = "game-mode.sock";
/// How long the status socket waits for a whole request line and for its
/// answer to go out, so a reader that stalls holds up no other.
pub const GAME_MODE_STATUS_TIMEOUT: Duration = Duration::from_secs(2);
/// How long the status socket waits after a connection it could not take,
/// as while the process holds as many files as it may.
pub const GAME_MODE_STATUS_ACCEPT_PAUSE: Duration = Duration::from_millis(100);
/// How long a start in Desktop Mode that the player made waits for the
/// Vaultime of Game Mode to end, in seconds, past the backup it makes as it
/// quits at a switch of modes. One from the login item waits it out.
pub const GAME_MODE_HANDOVER_WAIT_SECS: u64 = 30;
/// How often that start looks whether it ended.
pub const GAME_MODE_HANDOVER_POLL: Duration = Duration::from_millis(250);

// The copy the AppImage runs from, see `appimage`

/// Folder in the app's data folder that holds the copies of the `AppImage`
/// it runs from.
pub const APPIMAGE_COPY_FOLDER: &str = "appimage";
/// File in that folder a start keeps locked while it makes, picks or
/// removes copies, so two starts never work on them at once.
pub const APPIMAGE_COPY_LOCK_FILE: &str = ".lock";
/// What the names of the files a start writes into a copy beside the image
/// start with, which no `AppImage` holds at its top.
pub const APPIMAGE_COPY_OWN_PREFIX: &str = ".vaultime-copy";
/// File in each copy that says what it holds, written last, so a copy
/// without it or with less never counts as whole.
pub const APPIMAGE_COPY_MANIFEST_FILE: &str = ".vaultime-copy.json";
/// File in each copy that every Vaultime running from it keeps a shared
/// lock on, so no start removes the copy meanwhile.
pub const APPIMAGE_COPY_USE_FILE: &str = ".vaultime-copy.lock";
/// What the name of the mark a start leaves in a copy before it runs it
/// starts with, followed by the id of its process, which the copy's
/// program removes as it ends, so one left tells of a crash or a kill.
pub const APPIMAGE_COPY_RUN_PREFIX: &str = ".vaultime-copy.run-";
/// How long a check of all of a copy holds, in seconds, before a Vaultime
/// that runs from it reads it again in the background: a week.
pub const APPIMAGE_COPY_CHECK_SECS: u64 = 7 * 24 * 60 * 60;
/// Bytes a copy or a check reads at a time while it hashes them.
pub const APPIMAGE_COPY_BUFFER_BYTES: usize = 1 << 20;
/// Bytes of the hash in a copy's name, enough that two `AppImage` files
/// never meet by chance.
pub const APPIMAGE_COPY_KEY_BYTES: usize = 8;
/// How long a start waits for another start to finish its copy, in
/// seconds, before it runs from the `AppImage`'s mount. A copy of about
/// 300 MB to a slow memory card takes about half a minute.
pub const APPIMAGE_COPY_WAIT_SECS: u64 = 120;
/// How often that wait looks whether the other start finished.
pub const APPIMAGE_COPY_POLL_MS: u64 = 100;
/// Space a copy leaves free on its disk at least, in bytes, so it never
/// takes the room the database and the backups need.
pub const APPIMAGE_COPY_SPARE_BYTES: u64 = 500_000_000;
/// Bytes a look up of an account or a group starts with for the names it
/// returns, doubled while they do not fit.
pub const APPIMAGE_ACCOUNT_LOOKUP_BYTES: usize = 1024;
/// The most bytes that look up takes.
pub const APPIMAGE_ACCOUNT_LOOKUP_MAX_BYTES: usize = 1 << 20;
/// The most steps on copies of other `AppImage` files a start hands to
/// the copy it runs, which notes how many more it left out.
pub const APPIMAGE_STEP_REMOVALS_MAX: usize = 4;
/// The most bytes of a step a start hands to the copy it runs beside the
/// paths in it: its words, its numbers and the system's message of an
/// error.
pub const APPIMAGE_STEP_TEXT_MAX_BYTES: usize = 512;
/// The most bytes of the tables of an `AppImage`'s squashfs a start reads
/// for the name of its copy, past which it runs from the mount. About
/// sixty times what the image takes, some 17 kB for its 546 entries, so a
/// start never reads much.
pub const APPIMAGE_KEY_TABLES_MAX_BYTES: u64 = 1 << 20;

// Logging

/// Size at which the log file is rotated.
pub const LOG_MAX_FILE_BYTES: u128 = 2_000_000;
/// The name of the log file without its extension, after the app, which the
/// log plugin, a phone and Game Mode write.
pub const LOG_FILE_STEM: &str = "Vaultime";
/// Folder of the log files in the data folder, where Tauri puts the app's
/// log folder on Linux and Android, so Game Mode and a phone's pass in the
/// background write the files the window does.
pub const LOG_FOLDER: &str = "logs";
/// Rotated log files kept on disk.
pub const LOG_FILES_KEPT: usize = 3;

// Discovery

/// Folder depth searched for game executables in a folder scan.
pub const DISCOVERY_SCAN_DEPTH: usize = 4;
/// Registry levels searched below a launcher key for the games it installed.
pub const REGISTRY_SEARCH_DEPTH: usize = 6;
/// Folder depth searched for the main executable of a launcher game.
pub const EXECUTABLE_SCAN_DEPTH: usize = 5;
/// Folder depth of the Wargaming.net Game Center's apps folder, a folder
/// per game with a file per install.
pub const WARGAMING_APPS_DEPTH: usize = 3;
/// Most threads that look up the programs of launcher games at once. The
/// lookups mostly wait on the disk.
pub const PROGRAM_LOOKUP_THREADS_MAX: usize = 8;
/// Size head start for executables in the top folder of a launcher game.
pub const TOP_LEVEL_BONUS_BYTES: u64 = 100_000_000;
/// Head start for an executable named like the game, bigger than any top
/// folder bonus but smaller than a whole game binary.
pub const TITLE_MATCH_BONUS_BYTES: u64 = 500_000_000;
/// Head start for an Unreal Engine `-Shipping` build, which is always the
/// game itself, so it wins against everything else.
pub const SHIPPING_BONUS_BYTES: u64 = 1_000_000_000_000;
/// Shortest title word that counts when matching executable names.
pub const TITLE_WORD_MIN_CHARS: usize = 3;
/// Launcher source of Steam games and of playtime read from Steam. Same as
/// `STEAM_LAUNCHER` in `lib/constants.ts`.
pub const STEAM_SOURCE: &str = "steam";
/// Launcher source of the games of a phone, whose launcher id is the app's
/// package name. Same as `ANDROID_LAUNCHER` in `lib/constants.ts`.
pub const ANDROID_SOURCE: &str = "android";
/// Platform of a stand-in device, one that sessions name but the library
/// lacked, see `db::dangling`, which no Vaultime runs on. Same as
/// `STAND_IN_PLATFORM` in `lib/constants.ts`.
pub const STAND_IN_PLATFORM: &str = "unknown";
/// What the play of a stand-in game counts for where play is split by
/// launcher, as it names none, see `db::dangling`. Same as
/// `STAND_IN_LAUNCHER` in `lib/constants.ts`.
pub const STAND_IN_LAUNCHER: &str = "stand_in";
/// Stretches of one game in front of a phone less than this apart make one
/// session. Same as `USAGE_JOIN_GAP_MS` in `lib/constants.ts`.
pub const USAGE_JOIN_GAP_MS: i64 = 10 * 60 * 1000;
/// Stretches of one app in front of a phone less than this apart, like a
/// move between two of its screens, are one stretch, the move counted as
/// play.
pub const USAGE_SEAMLESS_GAP_MS: i64 = 3_000;
/// Longest time after a screen of a phone app came back to the front
/// within which a stop still belongs to an earlier screen of the same kind
/// that paused before it, as Android stops the old screen only once the new
/// one settled, waiting up to ten seconds for that. A stop later than that
/// ends the app's stretch, as its screen went away while in front.
pub const USAGE_LATE_STOP_MS: i64 = 15_000;
/// Setting with the time, in milliseconds since 1970, up to which this
/// device read its usage history. A restore drops it, so the next read goes
/// back as far as Android keeps the history and brings in what the restored
/// sessions lack.
pub const USAGE_READ_UNTIL_SETTING: &str = "usage_read_until";
/// Setting with the packages the reads of the usage history read since
/// `USAGE_READ_UNTIL_SETTING` began, as JSON, so a game picked later is read
/// back as far as Android keeps the history. A restore drops it with the
/// place.
pub const USAGE_READ_PACKAGES_SETTING: &str = "usage_read_packages";
/// Setting with the phone's clock the read that set
/// `USAGE_READ_UNTIL_SETTING` counted in, so the next read follows a change
/// of the clock. A restore drops it with the place.
pub const USAGE_READ_CLOCK_SETTING: &str = "usage_read_clock";
/// Setting with where play lies that a phone wrote with times it could only
/// guess, as JSON, which Home names until the player hides it.
pub const USAGE_CLOCK_GUESS_SETTING: &str = "usage_clock_guess";
/// Largest change of a phone's clock that a read leaves alone, keeping the
/// clock it counted in before, as Android moves its stored usage history
/// only for a larger one. Same as `CLOCK_SET_MS` in `PhoneClock.kt`, which
/// the journal worker follows the clock with.
pub const USAGE_CLOCK_SET_MS: i64 = 2_000;
/// How far two read sessions of one app on one phone may overlap on the
/// phone's timeline and still be other play, see `usage::copies`, unless
/// half the shorter one is less. Sets of the clock no larger than
/// `USAGE_CLOCK_SET_MS`, which Android leaves alone, are what puts one play
/// at two places when two reads place it, and Android moves its history by
/// all of them together once they add up past that, so they part the two
/// by a few seconds in each start the clock log follows back. A minute holds
/// that for a dozen starts, and separate sessions of one app lie
/// `USAGE_JOIN_GAP_MS` apart, ten times as far.
pub const USAGE_TIMELINE_SLACK_MS: i64 = 60 * 1000;
/// File in the data folder where the phone notes its starts and the sets of
/// its clock. Same as `FILE` in `ClockLog.kt`.
pub const USAGE_CLOCK_LOG_FILE: &str = "clock-log";
/// The mark each line of the clock log ends with, so a line a write cut
/// short never reads. Same as `LINE_END` in `ClockLog.kt`, which a test
/// checks.
pub const USAGE_CLOCK_LOG_LINE_END: &str = ".";
/// The furthest from 1970 either way a clock of the clock log may lie, the
/// start of the year 3000, and the longest time since a start, so no sum of
/// them leaves the times a date holds and an absurd line cannot stop every
/// read. Same as `CLOCK_LIMIT_MS` in `ClockLog.kt`, which a test checks.
pub const USAGE_CLOCK_LIMIT_MS: i64 = 32_503_680_000_000;
/// Longest a read waits for the phone's clock log to note a set of the
/// clock that Android told the phone of a moment before, in milliseconds.
pub const USAGE_CLOCK_LOG_WAIT_MS: u64 = 2_000;
/// How often a read that waits for the clock log reads it again, in
/// milliseconds.
pub const USAGE_CLOCK_LOG_POLL_MS: u64 = 100;
/// How far before the place the last read stopped a read of the usage
/// history starts again when it cannot tell how far the phone's clock was
/// set since, as after a restart. Android moves its stored history by the
/// difference whenever the clock is set while the phone runs, so without it
/// a correction back would leave the start of the stretch that place waits
/// on before it.
pub const USAGE_REREAD_MARGIN_MS: i64 = 60 * 60 * 1000;
/// How far before the place the last read stopped, moved as the phone's
/// clock was set since, a read starts again: enough for the few seconds by
/// which Android and the read may count changes under `USAGE_CLOCK_SET_MS`
/// apart. More would read play from before the clock was set again, at
/// times the sessions stored then no longer match.
pub const USAGE_REREAD_FOLLOWED_MS: i64 = 60 * 1000;
/// How far back the first read of a phone's usage history goes, as far as
/// Android keeps it. The phone's journal worker copies as far back at most,
/// as `KEPT_DAYS` in `JournalCopy.kt`, which a test checks.
pub const USAGE_FIRST_READ_MS: i64 = 10 * 24 * 60 * 60 * 1000;
/// Key of the hash that makes a phone's id from the id Android gives the
/// app, which keeps the value Android gave on the phone.
pub const PHONE_ID_KEY: &[u8] = b"vaultime phone id 1";
/// Bytes of that hash a phone's id keeps, enough that two phones never
/// share one.
pub const PHONE_ID_BYTES: usize = 16;
/// Key of the hash that makes the key of a start of a PC from the name its
/// system gives that start, see `tracking::timeline::boot_key`, which keeps
/// the name on the PC.
pub const BOOT_KEY_KEY: &[u8] = b"vaultime boot key 1";
/// Key of the hash that makes the key of a machine from the id its system
/// gave it, see `tracking::timeline::machine_key`, which keeps the id on it.
pub const MACHINE_KEY_KEY: &[u8] = b"vaultime machine key 1";
/// Bytes of those hashes the key of a start and the key of a machine keep,
/// enough that two starts of one PC, or two machines, never share one.
pub const BOOT_KEY_BYTES: usize = 8;
/// Folder of the usage journal in the data folder, which the phone's copy
/// of the usage history writes. Same as `JOURNAL_DIR` in `JournalCopy.kt`.
pub const USAGE_JOURNAL_DIR: &str = "usage-journal";
/// Extension of the journal's files of one day each, JSON lines. Same as
/// `JOURNAL_EXTENSION` in `JournalCopy.kt`.
pub const USAGE_JOURNAL_EXTENSION: &str = "jsonl";
/// File in the usage journal with the packages the worker copies. Same as
/// `PACKAGES_FILE` in `JournalCopy.kt`.
pub const USAGE_PACKAGES_FILE: &str = "packages";
/// Folder in the data folder with the covers made from the icons of phone
/// games, the files their artwork came from.
pub const APP_ICONS_DIR: &str = "app-icons";
/// Source of a cover made from an app's icon, which the cover picker lists
/// with the images Vaultime found.
pub const APP_ICON_SOURCE: &str = "app_icon";
/// Width of the icon on a cover made from it, of `COVER_WIDTH_PX`.
pub const ICON_COVER_ICON_PX: u32 = 344;
/// Size the phone draws an app's icon at for its cover, a little more than
/// the cover shows.
pub const APP_ICON_DRAW_PX: u32 = 384;
/// Width the icon shrinks to before it fills the cover behind itself, so
/// the background is a soft wash of its colors.
pub const ICON_COVER_WASH_PX: u32 = 6;
/// How much light the wash behind the icon of such a cover keeps, in percent.
pub const ICON_COVER_DIM_PERCENT: u32 = 45;
/// Longest window manager name read from the X server, in the 32-bit words
/// X counts property lengths in.
pub const WINDOW_MANAGER_NAME_MAX_WORDS: u32 = 255;
/// Setting that turns the look for new games off with `false`, the one at
/// start and the one a program that runs asks for. Same as
/// `SETTINGS.autoDiscover` in `lib/settings.ts`.
pub const AUTO_DISCOVER_SETTING: &str = "auto_discover_on_start";
/// Setting that holds, as a JSON list, the ids of the games a look added
/// that the player did not answer about yet.
pub const FOUND_GAMES_ADDED_SETTING: &str = "found_games_added";
/// File in which a distribution package names what brings its updates, like
/// `the AUR`, below the folder above the program's own. The app then leaves
/// updates to it.
pub const PACKAGE_MANAGER_FILE: &str = "lib/vaultime/package-manager";
/// Longest name read from `PACKAGE_MANAGER_FILE`.
pub const PACKAGE_MANAGER_NAME_MAX_CHARS: usize = 40;
/// Where the website names its newest version, the updater's endpoint in
/// `tauri.conf.json`, which a test keeps the same.
pub const RELEASE_MANIFEST_URL: &str = "https://vaultime.org/downloads/latest.json";
/// Longest time asking the website for its newest version may take.
pub const RELEASE_CHECK_TIMEOUT: Duration = Duration::from_secs(15);
/// Longest time an update's check or download may go without a byte
/// before it fails, so a stalled connection never holds the install.
pub const UPDATE_STALL_TIMEOUT: Duration = Duration::from_secs(30);
/// File in the data folder that says why the installer of an update did
/// not start after Vaultime quit for it, which the next start shows once.
pub const UPDATE_FAILURE_FILE: &str = "update-failed.txt";
/// File in the data folder that names the version an update restarts into,
/// whose start then shows the window.
pub const UPDATE_RESTART_FILE: &str = "update-restart.txt";
/// Most of `UPDATE_FAILURE_FILE` and `UPDATE_RESTART_FILE` a start reads, as
/// a damaged file may be large.
pub const UPDATE_NOTE_MAX_BYTES: u64 = 4096;
/// Setting that keeps Steam screenshots out of the journal with `false`.
/// Same as `SETTINGS.journalScreenshots` in `lib/settings.ts`.
pub const JOURNAL_SCREENSHOTS_SETTING: &str = "journal_steam_screenshots";
/// Wait after start before looking for new games, so the window, the tracker
/// and the other start work go first.
pub const AUTO_DISCOVERY_DELAY: Duration = Duration::from_secs(10);
/// Wait before a look for new games that did not read every launcher runs
/// again, while a program that runs waits for it, doubled after each
/// further look that did not.
pub const LOOK_RETRY_INTERVAL: Duration = Duration::from_secs(60);
/// The longest wait between two looks for new games that did not read every
/// launcher.
pub const LOOK_RETRY_INTERVAL_MAX: Duration = Duration::from_hours(1);
/// An entry of Steam's app cache larger than this is taken as a broken
/// file. Real ones hold a few kilobytes.
pub const STEAM_APPINFO_ENTRY_MAX_BYTES: u32 = 16 * 1024 * 1024;
/// Strings in the key table of Steam's app cache past which it is taken as
/// a broken file. Real ones hold a few thousand.
pub const STEAM_APPINFO_STRINGS_MAX: u32 = 1_000_000;
/// Maps nested deeper than this in an entry of Steam's app cache are taken
/// as a broken file. Real ones nest a few levels.
pub const STEAM_APPINFO_DEPTH_MAX: usize = 32;

// Artwork

/// Folder depth searched for artwork below the install and executable folders.
pub const ASSET_SCAN_DEPTH: usize = 3;
/// Most artwork candidates cached per scan.
pub const MAX_SCANNED_ASSETS: usize = 10;
/// Most assets per game returned with a preview.
pub const MAX_LIBRARY_PREVIEWS: usize = 20;
/// Largest image file read as artwork, in bytes. Covers are far smaller, so
/// a huge file in a game folder cannot fill the memory.
pub const MAX_ARTWORK_SOURCE_BYTES: u64 = 64 * 1024 * 1024;
/// Widest and tallest image decoded as artwork, in pixels. A small file can
/// claim a huge image, and decoding it would fill the memory.
pub const ARTWORK_MAX_SIDE_PX: u32 = 16_384;
/// Memory the decoder may take for one image, in bytes.
pub const ARTWORK_DECODE_MAX_BYTES: u64 = 256 * 1024 * 1024;
/// Source of an image the player added or framed. Same as
/// `PLAYER_ARTWORK_SOURCE` in `lib/constants.ts`.
pub const PLAYER_ARTWORK_SOURCE: &str = "user_picked";
/// Score of the cover from Steam's own library cache, above anything a
/// folder scan finds.
pub const ARTWORK_SCORE_STEAM_COVER: i32 = 1_000;
/// Score for "cover" or "capsule" in the file name.
pub const ARTWORK_SCORE_COVER: i32 = 120;
/// Score for "poster" or "banner" in the file name.
pub const ARTWORK_SCORE_POSTER: i32 = 100;
/// Score for "hero" or "art" in the file name.
pub const ARTWORK_SCORE_HERO: i32 = 80;
/// Score for "logo" or "icon" in the file name.
pub const ARTWORK_SCORE_LOGO: i32 = 60;
/// Score for "screenshot" or "screen" in the file name.
pub const ARTWORK_SCORE_SCREENSHOT: i32 = 20;
/// Penalty for "screenshot" anywhere in the path.
pub const ARTWORK_PENALTY_SCREENSHOT_PATH: i32 = 20;
/// Width of a cached banner. Banners are cropped to fill.
pub const BANNER_WIDTH_PX: u32 = 1280;
/// Height of a cached banner.
pub const BANNER_HEIGHT_PX: u32 = 720;
/// Longest edge of a cached icon.
pub const ICON_MAX_SIZE_PX: u32 = 512;
/// Largest width of a cached screenshot. Screenshots keep their aspect ratio.
pub const SCREENSHOT_MAX_WIDTH_PX: u32 = 1280;
/// Largest height of a cached screenshot.
pub const SCREENSHOT_MAX_HEIGHT_PX: u32 = 720;
/// Setting that records which artwork backfill already ran.
pub const ARTWORK_BACKFILL_SETTING: &str = "artwork_backfill";
/// Raise it to scan Steam games for artwork once more after an artwork change.
pub const ARTWORK_BACKFILL_VERSION: &str = "1";
/// Setting that records which backfill of launcher ids already ran.
pub const LAUNCHER_IDS_BACKFILL_SETTING: &str = "launcher_ids_backfill";
/// Raise it to read the launcher ids of earlier imports once more.
pub const LAUNCHER_IDS_BACKFILL_VERSION: &str = "2";
/// Cached images no asset uses are removed at start once they are this old,
/// so an image a scan is writing right now stays.
pub const ARTWORK_SWEEP_MIN_AGE: Duration = Duration::from_hours(1);
/// Event that tells the frontend to reload the library. Same as
/// `LIBRARY_CHANGED_EVENT` in `lib/constants.ts`.
pub const LIBRARY_CHANGED_EVENT: &str = "library-changed";
/// Event the core sends when it noted how a sync with a paired device
/// went. Same as `PAIRING_CHANGED_EVENT` in `lib/constants.ts`.
pub const PAIRING_CHANGED_EVENT: &str = "pairing-changed";
/// Event the core sends once it read the cloud sign-in as the window came
/// in front. Same as `CLOUD_SIGN_IN_READ_EVENT` in `lib/constants.ts`.
pub const CLOUD_SIGN_IN_READ_EVENT: &str = "cloud-sign-in-read";
/// Event the core sends once a PC's play settled after a session ended, or
/// once its upload may go, so the pages run their cloud check. Same as
/// `AFTER_PLAY_EVENT` in `lib/constants.ts`.
pub const AFTER_PLAY_EVENT: &str = "after-play";
/// Event the core sends when the key of this device's ledger changed where
/// it stands, as once it read after waiting for the credential store. Same
/// as `LEDGER_KEY_CHANGED_EVENT` in `lib/constants.ts`.
pub const LEDGER_KEY_CHANGED_EVENT: &str = "ledger-key-changed";
/// How often a ledger key that waits for the credential store, or that it
/// did not take yet, is read again quietly, so a store another program
/// unlocks lets it through.
pub const LEDGER_KEY_RETRY_INTERVAL: Duration = Duration::from_secs(60);
/// JPEG quality of cached covers, banners and screenshots. Icons stay PNG
/// for their transparency.
pub const CACHED_JPEG_QUALITY: u8 = 85;
/// Width of a cached cover. Covers are cropped to fill. Same as
/// `COVER_WIDTH_PX` in `lib/constants.ts`, whose `COVER_ASPECT` is this width
/// over `COVER_HEIGHT_PX`.
pub const COVER_WIDTH_PX: u32 = 720;
/// Height of a cached cover.
pub const COVER_HEIGHT_PX: u32 = 960;
/// Scheme the window loads cached artwork from. The content security policy
/// in `tauri.conf.json` names it.
pub const ART_SCHEME: &str = "vaultime-art";
/// Largest width of the thumbnail that tiles and lists show of a cached
/// image. The game page shows the image itself.
pub const THUMBNAIL_WIDTH_PX: u32 = 360;
/// Largest height of that thumbnail.
pub const THUMBNAIL_HEIGHT_PX: u32 = 480;
/// Version of how the thumbnail and the colors of a cover are made. Raising
/// it makes them again for every cover.
pub const ART_RULES_VERSION: u32 = 2;
/// How long the window may keep an image of the art scheme. A cached image
/// never changes under its name, so a year.
pub const ART_CACHE_MAX_AGE_SECS: u64 = 365 * 24 * 60 * 60;
/// Most threads that write thumbnails and work out colors of covers at once.
pub const ART_THREADS_MAX: usize = 8;

// Colors of art. Each is the same as the constant of its name in
// `lib/constants.ts`, where the sample data of the preview reads them.

/// Art is scaled down to this many pixels square before reading colors.
pub const TINT_SAMPLE_PX: u32 = 32;
/// Pixels more transparent than this alpha byte are skipped.
pub const TINT_MIN_ALPHA: u8 = 128;
/// Pixels darker than this Oklab lightness are skipped as black.
pub const TINT_MIN_LIGHTNESS: f64 = 0.12;
/// Pixels lighter than this Oklab lightness are skipped as white.
pub const TINT_MAX_LIGHTNESS: f64 = 0.96;
/// Pixels with less Oklab chroma than this count as grey.
pub const TINT_COLORFUL_MIN_CHROMA: f64 = 0.04;
/// Art with a smaller share of colorful pixels is black, white or grey.
pub const TINT_COLORFUL_MIN_SHARE: f64 = 0.05;
/// A second main color of art is at least this far from the first around
/// the color wheel, in degrees.
pub const TINT_SECOND_MIN_GAP_DEG: f64 = 60.0;
/// A second main color of art counts when it has at least this share of the
/// colorfulness of the first.
pub const TINT_SECOND_MIN_SHARE: f64 = 0.4;
/// Bands the color wheel is cut into when looking for the main color of art.
pub const TINT_HUE_BINS: usize = 24;
/// Mean Oklab chroma of a typical colorful cover, it maps to full strength.
pub const TINT_TYPICAL_CHROMA: f64 = 0.09;
/// How far the tint of colorful art may fade towards grey. Black, white and
/// grey art goes all the way.
pub const TINT_MIN_STRENGTH: f64 = 0.2;
/// How far a tint may go past the default colorfulness.
pub const TINT_MAX_STRENGTH: f64 = 1.2;

// Artwork crop

/// Longest edge of the image the crop dialog shows.
pub const CROP_PREVIEW_MAX_PX: u32 = 1200;
/// Longest edge an SVG is drawn at before it is cropped.
pub const SVG_RENDER_MAX_PX: u32 = 2048;
/// An SVG that needs a smaller drawing than this to stay within
/// `SVG_MAX_LAYER_BYTES` is refused, in pixels on the longest edge.
pub const SVG_RENDER_MIN_PX: u32 = 256;
/// Memory the layers of nested see-through, clipped, masked or filtered
/// groups of an SVG may take at once, in bytes. resvg gives each such group a
/// layer of its own, up to five times the drawing each way.
pub const SVG_MAX_LAYER_BYTES: u64 = 256 * 1024 * 1024;
/// Deepest nesting of such groups an SVG may have.
pub const SVG_MAX_LAYER_DEPTH: usize = 8;
/// Most shapes and groups an SVG may have, so drawing it stays quick.
pub const SVG_MAX_NODES: usize = 20_000;
/// Most filters an SVG may use, as each one is drawn into layers of its own.
pub const SVG_MAX_FILTERS: usize = 32;
/// A crop frame may be this many times the frame that holds the whole image.
/// The dialog stops at `CROP_MIN_ZOOM_OF_FIT` in `lib/constants.ts`, well
/// before it, so rounding never refuses a crop the dialog made.
pub const CROP_MAX_FRAME_OF_FIT: f64 = 4.0;
/// Width of the backdrop behind a cropped cover before it is scaled up. The
/// height follows the cover.
pub const CROP_BACKDROP_WIDTH_PX: u32 = 90;
/// Blur of the backdrop, in its own small pixels.
pub const CROP_BACKDROP_BLUR_SIGMA_PX: f32 = 3.0;
/// Share of its brightness the blurred image keeps in the backdrop, so the
/// cover in front of it stands out.
pub const CROP_BACKDROP_BRIGHTNESS: f32 = 0.45;
/// Images are scaled down to this many pixels square to tell whether they
/// are see-through and to find the color of the plain behind them.
pub const CROP_BACKDROP_SAMPLE_PX: u32 = 32;
/// Art that covers less than this share of its area is see-through, like a
/// logo, and gets a plain backdrop instead of a blurred copy of itself.
pub const CROP_BACKDROP_OPAQUE_COVERAGE: f64 = 0.99;
/// Art at least this light, as sRGB luma from 0 to 1, gets a dark plain
/// behind it, darker art a light one.
pub const CROP_BACKDROP_LIGHT_ART_LUMA: f64 = 0.5;
/// Luma of the dark plain behind light art.
pub const CROP_BACKDROP_DARK_PLAIN_LUMA: f64 = 0.12;
/// Luma of the light plain behind dark art.
pub const CROP_BACKDROP_LIGHT_PLAIN_LUMA: f64 = 0.82;
/// Plain behind art without a single opaque pixel. Same as the default
/// `--surface` in `index.css`.
pub const CROP_BACKDROP_FALLBACK_RGB: [u8; 3] = [0x17, 0x18, 0x19];

// Backups

/// Format version written to backup manifests. A backup of a higher version
/// is refused. Raise it with every migration that adds or changes a table or
/// a column or changes what rows mean, so an install a few migrations behind
/// still reads backups whose newer migrations only touch indexes or clean up.
pub const BACKUP_VERSION: u32 = 9;
/// Entries shown in the backup history.
pub const BACKUP_HISTORY_LIMIT: usize = 8;
/// Folder in Vaultime's data folder for automatic backups, unless the user
/// picks another one.
pub const AUTO_BACKUP_DIR: &str = "backups";
/// File next to the database with what automatic backups keep outside it:
/// the place in line of the newest one made here, which orders them where
/// a clock that was set back cannot.
pub const AUTO_BACKUP_STATE_FILE: &str = "automatic-backups.json";

/// How many links Vaultime follows by their names to tell whether a folder
/// lies in one macOS guards, past which it counts as guarded, as a loop of
/// links would never end. The limit of the system's own path lookups.
pub const GUARDED_LINK_HOPS_MAX: usize = 32;
/// Setting with the idle threshold in seconds. Same as
/// `SETTINGS.idleThreshold` in `lib/settings.ts`.
pub const IDLE_THRESHOLD_SETTING: &str = "idle_threshold_seconds";
/// Setting that counts time in the background as active with `true`. Same as
/// `SETTINGS.backgroundActive` in `lib/settings.ts`.
pub const BACKGROUND_ACTIVE_SETTING: &str = "treat_background_as_active";
/// Setting that decides whether closing the window keeps Vaultime in the
/// tray. Same as `SETTINGS.closeToTray` in `lib/settings.ts`.
pub const CLOSE_TO_TRAY_SETTING: &str = "close_to_tray";
/// Setting that turns daily cloud backups off with `false`. Same as
/// `SETTINGS.cloudAutoBackup` in `lib/settings.ts`.
pub const CLOUD_AUTO_BACKUP_SETTING: &str = "cloud_auto_backup_enabled";
/// Age of this PC's newest cloud backup at which the automatic one is due.
pub const CLOUD_AUTO_BACKUP_INTERVAL_SECS: i64 = 24 * 60 * 60;
/// The same once play ended on a PC, see `backup::after_play`, so play
/// reaches the other devices soon while the 30 backups a server keeps of an
/// account still reach back a few days. Same as
/// `CLOUD_AFTER_PLAY_INTERVAL_MS` in `lib/constants.ts`.
pub const CLOUD_AFTER_PLAY_INTERVAL_SECS: i64 = 60 * 60;
/// The same on a phone, which syncs through its backups: past the server's
/// 15 minute floor between two backups of a device, with room for a clock
/// that runs ahead. Same as `PHONE_CLOUD_BACKUP_INTERVAL_MS` in the pages
/// and `AFTER_CLOSING_SECS` in `PhoneSyncWorker.kt`, which runs a pass in
/// the background that long after Vaultime closed, which a test checks.
pub const PHONE_CLOUD_BACKUP_INTERVAL_SECS: i64 = 20 * 60;
/// The longest wait for its next backup that this device takes from a
/// server, as a server may name any.
pub const CLOUD_PACE_MAX_SECS: i64 = 24 * 60 * 60;
/// Largest metadata of a cloud backup the server takes, as JSON, in bytes.
/// Same as `MAX_BACKUP_METADATA_BYTES` in the API's `constants.rs`.
pub const CLOUD_BACKUP_METADATA_MAX_BYTES: usize = 8_192;
/// Setting with the id and fingerprint of this PC's last cloud backup, as
/// JSON, so the automatic one waits until something changed.
pub const CLOUD_UPLOADED_SETTING: &str = "cloud_uploaded";
/// Setting with the keys of the PC that let this phone in, as JSON, noted
/// while its claim keeps the sign-in and until its ledger recorded them,
/// so a start records the ones a claim left.
pub const CLOUD_LINK_TRUST_SETTING: &str = "cloud_link_trust";
/// Setting with the images that cloud merges took in without their files,
/// as their download or its check failed, as JSON, so the next merge checks
/// fetch them again.
pub const CLOUD_MISSED_ARTWORK_SETTING: &str = "cloud_missed_artwork";
/// Setting that shows the Cloud page and lets this PC sign in with `true`.
/// Same as `SETTINGS.cloudBackup` in `lib/settings.ts`.
pub const CLOUD_BACKUP_SETTING: &str = "cloud_backup";
/// Setting with the address of the cloud server this PC connected to last.
/// Same as `SETTINGS.cloudServer` in `lib/settings.ts`.
pub const CLOUD_SERVER_SETTING: &str = "cloud_server";
/// Setting with how All games sorts the games, under its name from when the
/// rail listed them. Same as `SETTINGS.librarySort`
/// in `lib/settings.ts`.
pub const LIBRARY_SORT_SETTING: &str = "rail_sort";
/// Setting with how All games groups the games. Same as
/// `SETTINGS.libraryGroup` in `lib/settings.ts`.
pub const LIBRARY_GROUP_SETTING: &str = "library_group";
/// Setting with the folder the user picked for automatic backups. Same as
/// `SETTINGS.autoBackupFolder` in `lib/settings.ts`.
pub const AUTO_BACKUP_FOLDER_SETTING: &str = "auto_backup_folder";
/// Setting that turns automatic backups off with `false`. Same as
/// `SETTINGS.autoBackup` in `lib/settings.ts`.
pub const AUTO_BACKUP_ENABLED_SETTING: &str = "auto_backup_enabled";
/// Folder name prefix of automatic backups, so pruning never touches others.
pub const AUTO_BACKUP_PREFIX: &str = "vaultime-auto";
/// Automatic backups kept, older ones are deleted. Same as `AUTO_BACKUP_KEEP`
/// in `lib/constants.ts`.
pub const AUTO_BACKUP_KEEP: usize = 7;
/// Folder name prefix of the backups made before a merge, kept apart from
/// the daily ones.
pub const SAFETY_BACKUP_PREFIX: &str = "vaultime-safety";
/// Folder name prefix of the backup a data folder copied from another
/// machine is saved as before it goes on as a new device.
pub const COPIED_BACKUP_PREFIX: &str = "vaultime-copied";
/// Backups made before a merge that are kept, older ones are deleted.
pub const SAFETY_BACKUP_KEEP: usize = 3;
/// Folder name prefix of the backups made for paired devices, when the
/// newest automatic one no longer holds what the database holds.
pub const PAIRED_BACKUP_PREFIX: &str = "vaultime-paired";
/// Backups made for paired devices that are kept. The one before stays, as
/// a guest may still be fetching it while the next is made.
pub const PAIRED_BACKUP_KEEP: usize = 2;
/// Folder name prefix of the backups that hand play over to the sync
/// folder once it ended, see `backup::after_play`, kept apart from the daily
/// ones, so those stay the restore points of the days.
pub const AFTER_PLAY_BACKUP_PREFIX: &str = "vaultime-after-play";
/// Backups after play kept in the data folder. The one before stays, as a
/// copy into the sync folder may still read it while the next is made.
pub const AFTER_PLAY_BACKUP_KEEP: usize = 2;
/// Folder name prefix of the backup made on quit, which waits in the data
/// folder until the next daily check carries it over as a daily one.
pub const QUIT_BACKUP_PREFIX: &str = "vaultime-quit";
/// Folder name prefix of the backups made before a restore, kept apart from
/// the others, so merges never push them out.
pub const RESTORE_SAFETY_BACKUP_PREFIX: &str = "vaultime-before-restore";
/// Backups made before a restore that are kept, older ones are deleted.
pub const RESTORE_SAFETY_BACKUP_KEEP: usize = 3;
/// Age of the newest automatic backup at which the daily one is due.
pub const AUTO_BACKUP_INTERVAL: Duration = Duration::from_hours(24);
/// Quitting, and the check at the next start in its place, make a backup
/// only when the last one is at least this old.
pub const AUTO_BACKUP_ON_QUIT_MIN_AGE: Duration = Duration::from_hours(1);
/// Digits a hash has at least in the name of a folder an updater names by
/// the version, as `version-` with sixteen of them.
pub const VERSION_HASH_MIN_DIGITS: usize = 8;
/// Time a program from a game folder runs in front before Discover offers
/// it. Same as `SEEN_RUNNING_MIN_MS` in `lib/constants.ts`.
pub const SEEN_RUNNING_MIN: Duration = Duration::from_mins(10);
/// Time in front the tracker gathers for such a program before it writes it.
pub const SEEN_RUNNING_FLUSH: Duration = Duration::from_mins(1);
/// How often the tracker reads the game folders again.
pub const SEEN_ROOTS_REFRESH: Duration = Duration::from_hours(1);
/// How often the running app checks whether the daily backup is due.
pub const AUTO_BACKUP_CHECK_INTERVAL: Duration = Duration::from_hours(1);
/// How long after a session ended, with no other running, its play waits
/// before it goes to the other devices, so a game that restarts joins it.
pub const AFTER_PLAY_SETTLE: Duration = Duration::from_mins(2);
/// How late after the start of an hour the sync folder still takes the play
/// that settled before it, as after a slow tick of the tracker. Later, as
/// after the PC slept through it, the play waits for the next hour, so the
/// times its files change show the hour, never the minute.
pub const AFTER_PLAY_HOUR_GRACE: Duration = Duration::from_mins(5);
/// How long the core's own cloud check after play waits after one that
/// failed before it tries again, where no pages check every hour, as in
/// Game Mode. The pages' `CLOUD_AUTO_BACKUP_CHECK_MS` in `lib/constants.ts`.
pub const CLOUD_CORE_CHECK_RETRY: Duration = Duration::from_hours(1);
/// Setting with the folder the player picked to keep backups in sync between
/// PCs. A restore keeps this PC's own, and only a command that checks the
/// folder sets it.
pub const SYNC_FOLDER_SETTING: &str = "sync_folder";
/// Setting with the check of the newest key this PC keeps for its sync
/// folder and the folder as picked, written before the credential store
/// takes the key and again whenever it gives keys without it, and emptied
/// only once no key of the sync folder stays and it names another folder
/// than the one picked now, as after Stop, so a store that does not answer,
/// or that lost the key, never makes that folder plain.
pub const SYNC_FOLDER_SEALED_SETTING: &str = "sync_folder_sealed";
/// Folder Vaultime keeps in the picked sync folder, unless the picked one has
/// this name already.
pub const SYNC_DIR: &str = "Vaultime";
/// Folder in a PC's part of the sync folder with its images, each named by
/// its checksum.
pub const SYNC_ARTWORK_DIR: &str = "artwork";
/// Folder in the sync folder with the key file of each generation of an
/// encrypted folder's key.
pub const SYNC_KEYS_DIR: &str = "keys";
/// Largest key file of an encrypted sync folder Vaultime reads. One is a
/// few hundred bytes.
pub const SYNC_KEY_FILE_MAX_BYTES: u64 = 16 * 1024;
/// Largest head of a sealed backup in the sync folder Vaultime opens. One
/// is a few KiB and grows by about 120 bytes an image.
pub const SYNC_HEAD_MAX_BYTES: u64 = 16 * 1024 * 1024;
/// Images a pack of a sealed sync folder backup holds at most, but one
/// image larger than that gets a pack of its own.
pub const SYNC_PACK_MAX_BYTES: u64 = 32 * 1024 * 1024;
/// A pack of which less than one part in this many is listed by the kept
/// backups has those images go into the next backup's pack, so it ages out
/// with the backups that list it.
pub const SYNC_PACK_REPACK_SHARE: u64 = 4;
/// Folder in Vaultime's data folder where the database a sealed sync folder
/// backup takes is deflated, so nothing plain of it reaches the folder.
pub const SYNC_OUTGOING_DIR: &str = ".sync-outgoing";
/// Folder in the sync folder with the files a code to let a PC in runs its
/// handshake through.
pub const SYNC_JOIN_DIR: &str = "join";
/// Setting with the check of the sync folder's key whose recovery key
/// showed and that the player has not yet said they keep, so the section
/// offers a new key after a crash or a quit before the tick.
pub const SYNC_RECOVERY_UNCONFIRMED_SETTING: &str = "sync_folder_recovery_unconfirmed";
/// Longest a step of the player on the sync folder waits in all, from its
/// start, for backups still on their way into a sync folder and for
/// folders a pick left that may not answer: a pick with its own first
/// copy, Encrypt, a change of the key, a way in, Stop, or a copy the player
/// started. Past that it fails and says so, or leaves what it would remove
/// for a later settle. The folder the step works in is read as any folder.
/// Shared with the page's `SYNC_FOLDER_WAIT_MS`, past which the section
/// says a step still waits.
pub const SYNC_FOLDER_WAIT_SECS: u64 = 30;
/// Longest a look at a folder a pick left, or at the folder a step works
/// in, waits for an answer, as one on a share that dropped, before it counts
/// as away.
pub const SYNC_FOLDER_PROBE_SECS: u64 = 10;
/// How long a code that lets a PC into the sync folder works, twice
/// pairing's, as a sync service may take a minute each way. Same as
/// `SYNC_JOIN_CODE_MINUTES` in `lib/constants.ts`.
pub const SYNC_JOIN_CODE: Duration = Duration::from_mins(10);
/// Age at which a file of a code in the sync folder goes at any PC's next
/// look, as one a PC that went away left.
pub const SYNC_JOIN_STALE: Duration = Duration::from_hours(24);
/// The backup version of the signpost a PC that seals its backups leaves
/// in its plain folder of the sync folder for Vaultime 0.7, which no backup
/// ever takes, so 0.7 says to update and later versions skip it.
pub const SYNC_SIGNPOST_BACKUP_VERSION: u32 = u32::MAX;
/// Age at which a key file of the sync folder that no backup uses and no PC
/// keeps goes, as one of a change that lost to another made at once: long
/// enough for the first backups with its key to sync.
pub const SYNC_UNUSED_KEY_FILE: Duration = Duration::from_hours(7 * 24);
/// File in a PC's part of the sync folder that names the PC.
pub const SYNC_PC_FILE: &str = "pc.json";
/// File next to the database with the backups this copy of Vaultime put
/// into its PC's part of the sync folder, so one another copy put there as
/// this PC shows. No backup carries it.
pub const SYNC_PUBLISHED_FILE: &str = "sync-published.json";
/// Folder in Vaultime's data folder where backups from the sync folder are
/// put together for a merge or a restore.
pub const SYNC_STAGING_DIR: &str = ".sync-staging";
/// Folder in Vaultime's data folder with the newest backup each paired
/// device handed over, laid out as its folder in a sync folder. A
/// development build pairs apart from the installed app, so it keeps its
/// own.
pub const PAIRING_DIR: &str = if cfg!(debug_assertions) {
    "paired-backups-dev"
} else {
    "paired-backups"
};
/// Folder in Vaultime's data folder where those are put together.
pub const PAIRING_STAGING_DIR: &str = if cfg!(debug_assertions) {
    ".paired-staging-dev"
} else {
    ".paired-staging"
};
/// Backups of a PC kept in the sync folder, older ones are deleted. Same as
/// `SYNC_BACKUP_KEEP` in `lib/constants.ts`.
pub const SYNC_BACKUP_KEEP: usize = 3;
/// Backups after play of a PC kept in the sync folder beside those, see
/// `AFTER_PLAY_BACKUP_PREFIX`, so a backup still syncing there leaves the one
/// before it to read. Same as `SYNC_AFTER_PLAY_KEEP` in `lib/constants.ts`.
pub const SYNC_AFTER_PLAY_KEEP: usize = 2;
/// Smallest size a sealed head in an encrypted sync folder is padded to,
/// and from there to the next power of two, so heads tell nothing of how
/// many images a backup lists until it lists hundreds.
pub const SYNC_HEAD_MIN_BYTES: u64 = 16 * 1024;
/// How long a backup in the sync folder waits for images it lists that a
/// sync service has not brought yet, from when this PC first found them
/// missing. After that it merges or restores without them.
pub const SYNC_IMAGES_WAIT: Duration = Duration::from_hours(1);
/// An unfinished automatic backup that started this long ago is left over
/// from a crash, never one another PC is still writing or a sync service is
/// still bringing in.
pub const AUTO_BACKUP_UNFINISHED_AGE: Duration = Duration::from_hours(24);
/// Unix permissions of the files in a cloud backup archive.
pub const ARCHIVE_FILE_MODE: u32 = 0o644;
/// Largest file a backup archive unpacks, its database or an image.
pub const ARCHIVE_ENTRY_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Most bytes a backup archive unpacks in all.
pub const ARCHIVE_MAX_BYTES: u64 = 8 * 1024 * 1024 * 1024;
/// Most files a backup archive may hold.
pub const ARCHIVE_MAX_ENTRIES: usize = 100_000;
/// Folder in Vaultime's data folder where a backup file is packed or
/// unpacked, cleared at every start.
pub const BACKUP_FILE_STAGING_DIR: &str = ".backup-file-staging";
/// Folder in the phone app's cache where a file the player saves or opens
/// through Android's file picker waits for its copy, cleared at every start.
pub const DOCUMENTS_CACHE_DIR: &str = "documents";
/// Largest file the phone app copies in from Android's file picker, a
/// backup file.
pub const OPENED_DOCUMENT_MAX_BYTES: u64 = ARCHIVE_MAX_BYTES;
/// Largest picture the phone app copies in from Android's file picker, as
/// large as the core reads a cover.
pub const OPENED_PICTURE_MAX_BYTES: u64 = MAX_ARTWORK_SOURCE_BYTES;
/// Longest side of a photo the phone app turns into PNG for the core, like
/// one in HEIC, as long as the core keeps any picture the player picks: a
/// background.
pub const OPENED_PHOTO_MAX_SIDE_PX: u32 = BACKGROUND_MAX_SIDE_PX;
/// Read buffer size for hashing backup files.
pub const HASH_BUFFER_BYTES: usize = 64 * 1024;
/// Most of an image a backup reads at once through a link to the artwork,
/// while the artwork cannot swap, see `backup::files::LinkedRead`. Most
/// covers take one read.
pub const LINKED_READ_BYTES: usize = 1024 * 1024;
/// Plaintext size of one encrypted cloud backup chunk.
pub const ENCRYPTION_CHUNK_BYTES: usize = 256 * 1024;
/// The slowest the cloud server lets a body or an answer move once its
/// grace passed, in bytes per second, so a backup or an image may take as
/// long as its size takes at this pace. Same as
/// `LEAST_TRANSFER_BYTES_PER_SEC` in the API's `constants.rs`.
pub const CLOUD_LEAST_TRANSFER_BYTES_PER_SEC: u64 = 8 * 1024;
/// How long the cloud server gives a body or an answer before it has to
/// keep up with `CLOUD_LEAST_TRANSFER_BYTES_PER_SEC`. Same as
/// `TRANSFER_GRACE_SECS` in the API's `constants.rs`.
pub const CLOUD_TRANSFER_GRACE: Duration = Duration::from_secs(60);
/// Longest the cloud server lets an upload wait for another of its account
/// before its body counts. Same as `UPLOAD_LOCK_WAIT_SECS` in the API's
/// `constants.rs`.
pub const CLOUD_UPLOAD_LOCK_WAIT: Duration = Duration::from_secs(60);
/// Time a request to the cloud server may take for its answer, beside what
/// its body and the largest answer it may get take at
/// `CLOUD_LEAST_TRANSFER_BYTES_PER_SEC`.
pub const CLOUD_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a connection to the cloud server stays open for the next
/// request. Short, as one kept over a sleep or a network change fails or
/// hangs until `CLOUD_REQUEST_TIMEOUT`.
pub const CLOUD_IDLE_CONNECTION_TIMEOUT: Duration = Duration::from_secs(15);
/// Cloud backup key length, as `XChaCha20Poly1305` requires.
pub const BACKUP_KEY_BYTES: usize = 32;
/// How often the tray menu updates the running game and the recent play.
pub const TRAY_STATUS_INTERVAL: Duration = Duration::from_secs(20);
/// Less play than this reads as none in the tray menu, today or in the
/// recent days.
pub const TRAY_MIN_PLAYED_MS: i64 = 60_000;
/// Days the recent line of the tray menu covers, today included. Same as
/// `RECENT_DAYS` in `lib/constants.ts`, so it matches Home.
pub const TRAY_RECENT_DAYS: u32 = 7;
/// Screenshots of a session sent along in small. The rest are only counted.
pub const SCREENSHOTS_PER_SESSION: usize = 6;
/// Largest small copy of a Steam screenshot Vaultime reads.
pub const STEAM_THUMBNAIL_MAX_BYTES: u64 = 1024 * 1024;
/// Largest Steam screenshot Vaultime opens, so a broken file cannot fill the memory.
pub const STEAM_SCREENSHOT_MAX_BYTES: u64 = 64 * 1024 * 1024;
/// Name of the JSON session export, so tools can tell it apart.
pub const EXPORT_FORMAT_NAME: &str = "vaultime-sessions";
/// Version of the JSON session export, raised when its fields change.
pub const EXPORT_FORMAT_VERSION: u32 = 3;
/// Largest year card the page may hand over to be saved, in bytes.
pub const SHARE_IMAGE_MAX_BYTES: usize = 32 * 1024 * 1024;
/// Bytes of the key check stored with each cloud backup, enough to tell two
/// keys apart. Part of the backup format, changing it breaks the check.
pub const KEY_CHECK_BYTES: usize = 16;
/// Address of the website, where Vaultime is downloaded. Same as `VAULTIME_URL`
/// in `lib/constants.ts`.
pub const WEBSITE_URL: &str = "https://vaultime.org";

// Cloud accounts

/// Bytes of an account key and of the keys made from it.
pub const ACCOUNT_KEY_BYTES: usize = 32;
/// Random bytes in the salt a password is stretched with. Same as
/// `KDF_SALT_BYTES` in the API's `constants.rs`.
pub const KDF_SALT_BYTES: usize = 16;
/// Memory of Argon2id for a new password and the least taken from a server,
/// RFC 9106's second recommended setting. Same as `DEFAULT_KDF_MEMORY_KIB`
/// in the API's `constants.rs`.
pub const DEFAULT_KDF_MEMORY_KIB: u32 = 64 * 1024;
/// Passes of Argon2id over that memory, also the least taken. Same as
/// `DEFAULT_KDF_PASSES` in the API's `constants.rs`.
pub const DEFAULT_KDF_PASSES: u32 = 3;
/// Lanes of Argon2id for a new password. Same as `DEFAULT_KDF_LANES` in
/// the API's `constants.rs`.
pub const DEFAULT_KDF_LANES: u32 = 4;
/// Most memory of Argon2id taken from a server. Same as
/// `MAX_KDF_MEMORY_KIB` in the API's `constants.rs`.
pub const MAX_KDF_MEMORY_KIB: u32 = 1024 * 1024;
/// Most passes taken from a server. Same as `MAX_KDF_PASSES` in the API's
/// `constants.rs`.
pub const MAX_KDF_PASSES: u32 = 16;
/// Most lanes taken from a server. Same as `MAX_KDF_LANES` in the API's
/// `constants.rs`.
pub const MAX_KDF_LANES: u32 = 16;
/// Bytes of a stretched password, split into the login key and the key
/// that opens the account key.
pub const KDF_OUTPUT_BYTES: usize = 64;
/// Bytes of a login key. Same as `LOGIN_KEY_BYTES` in the API's
/// `constants.rs`.
pub const LOGIN_KEY_BYTES: usize = 32;
/// Bytes of an account key's id. Same as `KEY_ID_BYTES` in the API's
/// `constants.rs`.
pub const KEY_ID_BYTES: usize = 16;
/// Length of the tag a device names itself by to the server, in hex
/// characters: an HMAC-SHA256. Same as `DEVICE_TAG_HEX_CHARS` in the API's
/// `constants.rs`.
pub const DEVICE_TAG_HEX_CHARS: usize = 64;
/// Ledger keys a PC registers with a cloud server at most, the one it signs
/// with included, and that a phone's join or a PC's grant carries. Same as
/// `MAX_LEDGER_KEYS_PER_PC` in the API's `constants.rs`.
pub const MAX_LEDGER_KEYS_PER_PC: usize = 64;
/// Longest sealed request of a joining phone the server takes, as hex.
/// Same as `MAX_LINK_REQUEST_HEX_CHARS` in the API's `constants.rs`, worked
/// out there from the longest fields and `MAX_LEDGER_KEYS_PER_PC`.
pub const LINK_REQUEST_MAX_HEX_CHARS: usize = 42_360;
/// Bits of the largest key of RSA the TLS library checks a signature with,
/// fixed by its algorithms. Same as `RSA_KEY_MAX_BITS` in the API's
/// `constants.rs`.
pub const RSA_KEY_MAX_BITS: usize = 8192;
/// Bytes of the largest public exponent of RSA the TLS library takes: 33
/// bits, or 32 with the zero byte that keeps the top one positive, fixed by
/// it. Same as `RSA_EXPONENT_MAX_BYTES` in the API's `constants.rs`.
pub const RSA_EXPONENT_MAX_BYTES: usize = 5;
/// Bytes of the algorithm a public key info of RSA names, rsaEncryption
/// with its empty parameters, fixed by RFC 3279.
pub const RSA_ALGORITHM_BYTES: usize = 15;
/// Bytes of a DER value whose contents take `length` bytes: its tag, its
/// length in one byte below 128, else its bytes after one that counts them,
/// and the contents. Same as `der_bytes` in the API's `constants.rs`.
pub const fn der_bytes(length: usize) -> usize {
    let length_bytes = if length < 0x80 {
        1
    } else {
        1 + length.bit_width().div_ceil(u8::BITS) as usize
    };
    1 + length_bytes + length
}
/// Most bytes of the key of the authority a PC hands a phone and the phone
/// keeps for its server, the one its server's certificate ends in: its
/// public key info without its outer header, as webpki holds it, for a key
/// of RSA of `RSA_KEY_MAX_BITS` with the largest exponent, which takes more
/// than any key of elliptic curves. The phone's sign-in record names it by
/// its pin, and an entry of its own keeps it whole. Same as
/// `LINK_AUTHORITY_KEY_MAX_BYTES` in the API's `constants.rs`, worked out
/// the same way there.
pub const AUTHORITY_KEY_MAX_BYTES: usize = {
    // The modulus with the zero byte that keeps it positive and the
    // exponent, in a sequence in a bit string with its count of unused
    // bits, after the algorithm.
    let modulus = RSA_KEY_MAX_BITS / u8::BITS as usize + 1;
    let numbers = der_bytes(modulus) + der_bytes(RSA_EXPONENT_MAX_BYTES);
    RSA_ALGORITHM_BYTES + der_bytes(1 + der_bytes(numbers))
};
/// Characters of `bytes` in base64url without padding. Same as
/// `base64_chars` in the API's `constants.rs`.
pub const fn base64_chars(bytes: usize) -> usize {
    (bytes * 4).div_ceil(3)
}
/// A UUID in its text form, as a ledger names its device, fixed by its
/// format.
pub const UUID_CHARS: usize = 36;
/// Most digits of the end of a certificate in seconds since 1970: the end
/// of 9999, the latest a certificate names, fixed by RFC 5280. Same as
/// `CERTIFICATE_END_MAX_DIGITS` in the API's `constants.rs`.
pub const CERTIFICATE_END_MAX_DIGITS: usize = 12;
/// What sealing for a link adds to what it seals: the nonce and the tag of
/// XChaCha20-Poly1305, fixed by the format. Same as `SEAL_OVERHEAD_BYTES`
/// in the API's `constants.rs`.
pub const LINK_SEAL_OVERHEAD_BYTES: usize = 24 + 16;
/// Longest grant of a PC for a phone the server takes, as hex: the account
/// key with the key of 0.7 beside it, the PC's ledger id, the largest
/// authority and `MAX_LEDGER_KEYS_PER_PC` ledger keys with their proofs,
/// sealed, as long as the largest grant `largest_grant_fits_the_server`
/// builds. Same as `MAX_LINK_GRANT_HEX_CHARS` in the API's `constants.rs`,
/// worked out the same way there. A PC seals one this long only for a
/// phone of `LINK_GRANT_GROWN_SINCE` or later.
pub const LINK_GRANT_MAX_HEX_CHARS: usize = {
    // Both keys as hex.
    let fixed = r#"{"account_key":"","device_id":"","ledger_keys":[],"proofs":[]}"#.len()
        + 2 * 2 * ACCOUNT_KEY_BYTES
        + UUID_CHARS;
    let authority = r#","anchor":{"key":"","until":}"#.len()
        + base64_chars(AUTHORITY_KEY_MAX_BYTES)
        + CERTIFICATE_END_MAX_DIGITS;
    // Each key in its list and in its proof with its signature, the last
    // in each list without its comma.
    let key = r#""","#.len()
        + LEDGER_KEY_HEX_CHARS
        + r#"{"key":"","signature":""},"#.len()
        + LEDGER_KEY_HEX_CHARS
        + LEDGER_SIGNATURE_HEX_CHARS;
    let keys = MAX_LEDGER_KEYS_PER_PC * key - ",,".len();
    2 * (fixed + authority + keys + LINK_SEAL_OVERHEAD_BYTES)
};
/// Longest grant a phone before `LINK_GRANT_GROWN_SINCE` reads, as hex:
/// the most a server of 0.8 took, the longest fields and
/// `MAX_LEDGER_KEYS_PER_PC` without an authority. A grant for such a phone
/// carries the authority of its server only within it, so the answer to
/// its claim stays within what it reads.
pub const LINK_GRANT_OLD_MAX_HEX_CHARS: usize = 37_012;
/// The first version of Vaultime, its major and minor number, whose phones
/// read a grant up to `LINK_GRANT_MAX_HEX_CHARS`, as a phone's sealed
/// request names it.
pub const LINK_GRANT_GROWN_SINCE: (u64, u64) = (0, 9);
/// The id an image goes by on the cloud server, an HMAC-SHA256 as hex,
/// fixed by its format.
pub const CLOUD_IMAGE_ID_HEX_CHARS: usize = 64;
/// Largest backup the cloud server names in an answer, in bytes. Same as
/// `MAX_BACKUP_RECORD_BYTES` in the API's `constants.rs`, worked out there
/// from the caps of its fields.
pub const CLOUD_BACKUP_RECORD_MAX_BYTES: usize = 11_247;
/// Largest session of a device the cloud server hands out, in bytes. Same
/// as `MAX_SESSION_BYTES` in the API's `constants.rs`, worked out there
/// from the caps of its fields.
pub const CLOUD_SESSION_MAX_BYTES: usize = 7_549;
/// Largest answer of the cloud server that lists nothing, in bytes: a
/// phone's claim, with its session and the grant a PC sealed for it. Same
/// as `MAX_SINGLE_ANSWER_BYTES` in the API's `constants.rs`, worked out the
/// same way there.
pub const CLOUD_ANSWER_MAX_BYTES: usize =
    r#"{"session":,"grant":""}"#.len() + CLOUD_SESSION_MAX_BYTES + LINK_GRANT_MAX_HEX_CHARS;
/// Largest list of an account's backups the cloud server answers, in bytes.
/// Same as `MAX_BACKUP_LIST_BYTES` in the API's `constants.rs`, worked out
/// there from the caps of what it holds.
pub const CLOUD_BACKUP_LIST_MAX_BYTES: usize = 1_687_201;
/// Largest list of an account's devices the cloud server answers, in bytes.
/// Same as `MAX_DEVICE_LIST_BYTES` in the API's `constants.rs`, worked out
/// there from the caps of what it holds, the one device more an account of
/// 0.7 registers as it moves included.
pub const CLOUD_DEVICE_LIST_MAX_BYTES: usize = 276_931;
/// Largest list of the writers of an account's PCs the cloud server
/// answers, in bytes. Same as `MAX_WRITER_LIST_BYTES` in the API's
/// `constants.rs`, worked out there from the caps of what it holds.
pub const CLOUD_WRITER_LIST_MAX_BYTES: usize = 164_501;
/// Largest list of the ledger keys of an account's PCs the cloud server
/// answers, in bytes. Same as `MAX_LEDGER_KEY_LIST_BYTES` in the API's
/// `constants.rs`, worked out there from the caps of what it holds.
pub const CLOUD_LEDGER_KEY_LIST_MAX_BYTES: usize = 2_764_001;
/// Image ids the cloud server lists a page at a time. Same as
/// `BLOB_PAGE_IDS` in the API's `constants.rs`.
pub const CLOUD_IMAGE_PAGE_IDS: usize = 1_000;
/// Largest page of image ids the cloud server answers, in bytes. Same as
/// `MAX_BLOB_PAGE_BYTES` in the API's `constants.rs`, worked out there.
pub const CLOUD_IMAGE_PAGE_MAX_BYTES: usize = 67_001;
/// Backups an account holds at most on the cloud server. Same as
/// `MAX_LISTED_BACKUPS` in the API's `constants.rs`, worked out there.
pub const CLOUD_LISTED_BACKUPS_MAX: usize = 150;
/// Image ids one backup names at most on the cloud server. Same as
/// `MAX_BLOB_IDS_PER_BACKUP` in the API's `constants.rs`.
pub const CLOUD_BACKUP_IMAGES_MAX: usize = 100_000;
/// Pages of image ids Vaultime reads at most: every id the backups of an
/// account may name, so pages that never end still end.
pub const CLOUD_IMAGE_PAGES_MAX: usize =
    (CLOUD_LISTED_BACKUPS_MAX * CLOUD_BACKUP_IMAGES_MAX).div_ceil(CLOUD_IMAGE_PAGE_IDS);
/// Random bytes of a recovery key.
pub const RECOVERY_KEY_BYTES: usize = 16;
/// Characters of a recovery key between two dashes, as it is shown.
pub const RECOVERY_GROUP_CHARS: usize = 4;
/// Unix permissions of files only their owner may read: the note a recovery
/// key is saved in and the paired devices with their keys.
pub const PRIVATE_FILE_MODE: u32 = 0o600;
/// Least characters of a new cloud password, which the server never sees,
/// so only the app checks it. The page checks the same.
pub const MIN_PASSWORD_CHARS: usize = 15;
/// Least different characters of a new cloud password, which keeps out
/// long ones made of one short run. The page checks the same.
pub const MIN_PASSWORD_DISTINCT_CHARS: usize = 5;
/// The sign-in a server has to speak, from its health check. Same as
/// `SIGN_IN_VERSION` in the API's `constants.rs`.
pub const SIGN_IN_VERSION: u32 = 2;
/// The longest a refresh token lives on a server, in days. Same as
/// `REFRESH_TOKEN_TTL_DAYS` in the API's `constants.rs`.
pub const REFRESH_TOKEN_MAX_DAYS: i64 = 30;
/// How long a sign-out that did not reach the server is told again past the
/// end its server named, or past now for one of 0.7 whose sign-in names no
/// end, in days: the longest a refresh token lives, so a clock that runs
/// ahead of the server's drops none early.
pub const SIGN_OUT_RETRY_DAYS: i64 = REFRESH_TOKEN_MAX_DAYS;
/// The most days the end of a sign-out lies past the time it is kept: the
/// longest a refresh token lives, and `SIGN_OUT_RETRY_DAYS` for a clock
/// that runs behind the server's, so a server that names a later end holds
/// a slot no longer.
pub const SIGN_OUT_END_MAX_DAYS: i64 = REFRESH_TOKEN_MAX_DAYS + SIGN_OUT_RETRY_DAYS;
/// Slots of the credential store for sign-outs a server has not heard of
/// yet, each a whole entry. A new sign-in waits while every one is taken.
pub const SIGN_OUT_SLOTS: usize = 8;
/// How often a change goes again under its id to a server that replays,
/// once its answer got lost, the server failed it or another send of it
/// still ran there, and how often a change the server makes once is sent
/// again after that, once the server says it did not make it.
pub const LOST_ANSWER_RESENDS: usize = 1;
/// How long a change waits before it goes again after its answer got lost
/// or the server failed it, in milliseconds, so a connection that dropped
/// or a server that restarts has a moment.
pub const LOST_ANSWER_RESEND_PAUSE_MS: u64 = 500;
/// The longest a change waits before it goes again while another send of
/// it still runs on the server, in seconds, however long the server asks.
pub const REQUEST_IN_PROGRESS_WAIT_MAX_SECS: u64 = 5;
/// Random bytes in the id of a change, 128 bits, which the server reads as
/// 32 hex characters.
pub const REQUEST_ID_BYTES: usize = 16;
/// The replay a server has to speak for account changes and a phone's join,
/// from its health check: it keeps the answer of each change under its id
/// and answers a resend with it. Servers before 0.9 name none.
pub const REPLAY_VERSION: u32 = 1;
/// The layout of the sign-in record `cloud-sign-in`, which a build reads
/// only in the layout it writes.
pub const SIGN_IN_RECORD_VERSION: u32 = 1;
/// What one credential of Windows holds, in bytes, fixed by its format. The
/// sign-in record keeps to it on every system, so a sign-in kept on one
/// reads alike on all of them.
pub const CREDENTIAL_MAX_BYTES: usize = 2560;
/// Longest server address the core takes, in bytes, so the sign-in record
/// that names it fits one credential with every other part at its longest:
/// 256 plain characters, fewer with letters beyond ASCII.
pub const SERVER_ADDRESS_MAX_BYTES: usize = 256;

/// Longest sign-up code the app sends, in bytes, so a sign-up still fits
/// the sign-in record while its answer is pending. The server's
/// `MAX_SIGNUP_CODE_BYTES` caps the code it takes the same.
pub const SIGNUP_CODE_MAX_BYTES: usize = 256;
/// A cloud token that runs out sooner than this is renewed before a request.
pub const TOKEN_RENEWAL_MARGIN_SECS: i64 = 60;
/// Digits both screens show when a phone joins by QR code, for the player
/// to compare.
pub const LINK_CODE_DIGITS: u32 = 6;
/// The largest camera frame a phone reads a QR code in, in pixels. A frame
/// of the page is smaller, see `SCAN_FRAME_WIDTH_PX` in `constants.ts`.
pub const MAX_SCAN_FRAME_PIXELS: usize = 4_000_000;

/// How long a pairing code stays open.
pub const PAIRING_CODE_SECS: u64 = 5 * 60;
/// Failed handshakes from one address after which a pairing code takes no
/// more from it.
pub const PAIRING_CODE_TRIES: u32 = 5;
/// The most addresses of the host a pairing's QR code names.
pub const PAIRING_CODE_ADDRESSES: usize = 4;
/// Characters of a typed pairing code before its check character, five
/// bits each, so 130 bits.
pub const PAIRING_TYPED_SYMBOLS: usize = 26;
/// How long a pairing's handshake may take.
pub const PAIRING_HANDSHAKE_SECS: u64 = 10;
/// How long one side of a pairing waits for the next frame.
pub const PAIRING_IDLE_SECS: u64 = 30;
/// Tries of a sync with a host that is busy with other syncs, the first
/// included.
pub const PAIRING_BUSY_TRIES: u32 = 3;
/// How long a guest waits before it tries a busy host again.
pub const PAIRING_BUSY_RETRY_SECS: u64 = 10;
/// How long one connection between paired devices may last, and each half
/// of a sync, so a slow first half never leaves the second no time.
pub const PAIRING_CONNECTION_SECS: u64 = 10 * 60;
/// How long the host of a pairing may wait for its ledger before it pins
/// the device it pairs with, in seconds, well inside the time that device
/// waits for the answer, `PAIRING_IDLE_SECS`.
pub const PAIRING_KEEP_SECS: u64 = PAIRING_IDLE_SECS / 2;
/// How long the host waits for the player to let a device pair.
pub const PAIRING_APPROVE_SECS: u64 = 2 * 60;
/// The longest id of a pairing attempt the core takes, in bytes. The pages
/// make theirs from `ATTEMPT_TOKEN_BYTES` and a count, far shorter.
pub const PAIRING_ATTEMPT_ID_MAX_BYTES: usize = 64;
/// How many attempts cancelled before their join began a device keeps, so
/// a join that comes after its cancel still ends at once. The page cancels
/// only attempts whose join it sent, so every one but a join that ended
/// just before its cancel is spent at once.
pub const PAIRING_CANCELLED_ATTEMPTS: usize = 16;
/// Syncs a host serves at once.
pub const PAIRING_SYNCS_AT_ONCE: usize = 4;
/// How long a host lets a device's sync wait for the one before it,
/// like the sync after a phone's read right behind the one on coming to
/// the front. Half the time the device waits for an answer, which leaves
/// the rest for the backup it is handed.
pub const PAIRING_SYNC_QUEUE_SECS: u64 = PAIRING_IDLE_SECS / 2;
/// Connections a host takes at once that have not finished the handshake.
pub const PAIRING_HANDSHAKES_AT_ONCE: usize = 8;
/// Of those, the most one address holds, so one device never takes them
/// all.
pub const PAIRING_HANDSHAKES_PER_SENDER: usize = 2;
/// How far behind the clock of a guest may run for the probes it sends
/// right after a listener began to hear still to get answers.
pub const PAIRING_PROBE_SKEW_SECS: u64 = 120;
/// The largest manifest of a backup a paired device takes.
pub const PAIRING_MANIFEST_BYTES: u64 = 8 * 1024 * 1024;
/// The largest database of a backup a paired device takes.
pub const PAIRING_DATABASE_BYTES: u64 = 512 * 1024 * 1024;
/// The most bytes of images of a backup a paired device takes in one sync.
pub const PAIRING_ARTWORK_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// The most bytes of its own images a device takes back from its own files
/// in one sync, as the other side waits while they are read and copied,
/// within `PAIRING_IDLE_SECS` on slow storage. The rest come with the next.
pub const PAIRING_OWN_ARTWORK_BYTES: u64 = 256 * 1024 * 1024;
/// A host makes a backup for its guests again at most this often once its
/// play changed, so a guest gets the play of a minute ago while syncs close
/// together cost little. One that holds what the database holds is handed
/// over again in any case.
pub const PAIRING_BACKUP_MIN_AGE_SECS: u64 = 60;
/// How often a PC syncs with the PCs it paired with as a guest.
pub const PAIRING_GUEST_SYNC_SECS: u64 = 60 * 60;
/// How long a pin keeps a pairing that ended, for the other side to hear
/// it, before this device lets go of it by itself.
pub const PAIRING_REMOVAL_KEEP_SECS: i64 = 30 * 24 * 60 * 60;
/// Characters of a typed pairing code between two spaces.
pub const PAIRING_CODE_GROUP_CHARS: usize = 4;
/// The most an introduction of a device that pairs may take: its id, name
/// and platform at their longest, each character as long as JSON writes
/// one, a host's addresses as many as its code names, and as many ledger
/// keys with their proofs as a cloud server keeps for a PC, which an
/// introduction carries at most.
pub const PAIRING_INTRODUCTION_BYTES: usize =
    r#"{"device_id":"","name":"","platform":"","ledger_keys":[],"addresses":[],"proofs":[]}"#.len()
        + (DEVICE_ID_MAX_CHARS + DEVICE_NAME_MAX_CHARS + PAIRING_PLATFORM_MAX_CHARS)
            * JSON_CHAR_MAX_BYTES
        + PAIRING_CODE_ADDRESSES * r#""255.255.255.255","#.len()
        + MAX_LEDGER_KEYS_PER_PC * PAIRING_INTRODUCTION_KEY_BYTES;
/// Bytes each ledger key adds to an introduction: the key in the list and
/// its proof, the key with its signature.
pub const PAIRING_INTRODUCTION_KEY_BYTES: usize = r#""","#.len()
    + LEDGER_KEY_HEX_CHARS
    + r#"{"key":"","signature":""},"#.len()
    + LEDGER_KEY_HEX_CHARS
    + LEDGER_SIGNATURE_HEX_CHARS;
/// The longest platform a device names when it pairs, the
/// `std::env::consts::OS` of a system Vaultime runs on, as windows or
/// android.
pub const PAIRING_PLATFORM_MAX_CHARS: usize = 7;
/// An Ed25519 public key as hex, fixed by its format.
pub const LEDGER_KEY_HEX_CHARS: usize = 64;
/// An Ed25519 signature as hex, fixed by its format.
pub const LEDGER_SIGNATURE_HEX_CHARS: usize = 128;
/// The most bytes JSON writes for one character of a text, as `\u0001` for
/// a control character.
pub const JSON_CHAR_MAX_BYTES: usize = 6;
/// The most a greeting or a list of wanted files of a sync may take.
pub const PAIRING_MESSAGE_BYTES: usize = 1024 * 1024;
/// How often the listener for paired devices checks the code, the pins and
/// the epoch while a code is open, so it lets go soon after the code ends.
/// Connections and probes it takes as they come.
pub const PAIRING_LISTEN_TICK_MS: u64 = 250;
/// How often it checks them while only paired guests may call.
pub const PAIRING_GUEST_LISTEN_TICK_MS: u64 = 1_000;
/// The most events the listener and a device that looks for its PC take
/// from the system at once.
pub const PAIRING_EVENTS: usize = 64;
/// How often the listener checks whether the address at home changed.
pub const PAIRING_ADDRESS_CHECK_SECS: u64 = 30;
/// A connection the listener refused is logged at most this often.
pub const PAIRING_LOG_EVERY_SECS: u64 = 60;
/// How long the ports and tags a paired guest finds its host with last.
/// A guest sends in its own epoch alone and the host hears the one before
/// and the next too, so clocks less than this apart always meet.
pub const PAIRING_FIND_EPOCH_SECS: u64 = 15 * 60;
/// The lowest port of the dynamic range, which programs take for a while
/// and no service keeps, the ports paired devices find each other on.
pub const PAIRING_DYNAMIC_PORT_LOWEST: u16 = 49_152;
/// The highest port of that range.
pub const PAIRING_DYNAMIC_PORT_HIGHEST: u16 = 65_535;
/// The most answers a PC gives the devices that look for it in each
/// `PAIRING_FIND_WINDOW_SECS`, so no one can make it send much. A device
/// that looks sends a few rounds of probes and stops at the first answer.
pub const PAIRING_FIND_ANSWERS: u32 = 8;
/// The window those answers are counted in.
pub const PAIRING_FIND_WINDOW_SECS: u64 = 10;
/// How long a PC answers a paired device at one address only once, as one
/// round of its probes comes straight and by broadcast, so one round takes
/// one of the `PAIRING_FIND_ANSWERS`. Shorter than the time between two
/// rounds, so the next round still gets an answer when Wi-Fi lost one.
pub const PAIRING_FIND_REPEAT_MS: u64 = 500;
/// The most datagrams the PC reads at one port before it gets to its other
/// work, so a flood never keeps it from taking a connection.
pub const PAIRING_FIND_DATAGRAMS: usize = 64;
/// How long a device waits for its PC to answer when it looks for it before
/// a sync, less than the three seconds Windows lets answers to a broadcast
/// in.
pub const PAIRING_FIND_WAIT_MS: u64 = 2_000;
/// How many rounds of probes it sends in that time, as Wi-Fi may lose one.
pub const PAIRING_FIND_PROBES: u32 = 3;
/// The most networks at home a device keeps where it met its PC, the ones
/// it looks for the PC in.
pub const PAIRING_KNOWN_NETWORKS: usize = 4;
/// How long a guest waits for the router it sent a datagram so the system
/// learns the router's hardware address.
pub const PAIRING_ROUTER_WAIT_MS: u64 = 300;
/// How long an answer to a guest's look lets that guest's sync in, well
/// past its dial right after the answer.
pub const PAIRING_ANSWERED_SECS: u64 = 20;
/// The random ports of the dynamic range a host tries before it gives up
/// taking connections at an address, as Hyper-V and WSL reserve blocks of
/// that range on Windows.
pub const PAIRING_PORT_TRIES: u32 = 16;

// Appearance

/// Setting with dark, light or the system's mode. Same as
/// `SETTINGS.appearanceMode` in `lib/settings.ts`.
pub const APPEARANCE_MODE_SETTING: &str = "appearance_mode";
/// Setting with the ground tone. Same as `SETTINGS.appearanceGround` in
/// `lib/settings.ts`.
pub const APPEARANCE_GROUND_SETTING: &str = "appearance_ground";
/// Setting with the accent color. Same as `SETTINGS.appearanceAccent` in
/// `lib/settings.ts`.
pub const APPEARANCE_ACCENT_SETTING: &str = "appearance_accent";
/// Setting with how far the background picture is dimmed. Same as
/// `SETTINGS.backgroundDim` in `lib/settings.ts`.
pub const BACKGROUND_DIM_SETTING: &str = "background_dim";
/// Setting with how far the background picture is blurred. Same as
/// `SETTINGS.backgroundBlur` in `lib/settings.ts`.
pub const BACKGROUND_BLUR_SETTING: &str = "background_blur";
/// Setting with where the background comes from: the game in front, a
/// picture or none. Same as `SETTINGS.backgroundSource` in
/// `lib/settings.ts`.
pub const BACKGROUND_SOURCE_SETTING: &str = "background_source";
/// Setting with the game that lights the pages not about one, empty for the
/// one playing or played last. Same as `SETTINGS.appearanceGame` in
/// `lib/settings.ts`.
pub const APPEARANCE_GAME_SETTING: &str = "appearance_game";
/// Setting with the text size picked on a desktop, in percent. Same as
/// `SETTINGS.textSize` in `lib/settings.ts`.
pub const TEXT_SIZE_SETTING: &str = "text_size";
/// Setting with the version whose changes the player saw or set aside. Same
/// as `SETTINGS.whatsNewSeen` in `lib/settings.ts`.
pub const WHATS_NEW_SEEN_SETTING: &str = "whats_new_seen";
/// Setting that hides the line on a phone that Android may pause Vaultime,
/// as some phones never do. Same as `SETTINGS.pauseNoticeHidden` in
/// `lib/settings.ts`.
pub const PAUSE_NOTICE_HIDDEN_SETTING: &str = "pause_notice_hidden";
/// Setting with the month whose recap the player put away at the top of the
/// journal on this device, "2026-11", so the next month's comes again and
/// it never grows. Same as `SETTINGS.monthRecapPutAway` in
/// `lib/settings.ts`.
pub const MONTH_RECAP_PUT_AWAY_SETTING: &str = "month_recap_put_away";
/// Folder in Vaultime's data folder for the background picture. Backups
/// leave it out.
pub const APPEARANCE_DIR: &str = "appearance";
/// File name of the stored background picture.
pub const BACKGROUND_FILE: &str = "background.jpg";
/// Longest side of the stored background picture, enough for a large window
/// on a 4K screen.
pub const BACKGROUND_MAX_SIDE_PX: u32 = 2560;
/// JPEG quality of the stored background picture.
pub const BACKGROUND_JPEG_QUALITY: u8 = 86;
/// Largest picture file read as a background, in bytes.
pub const BACKGROUND_SOURCE_MAX_BYTES: u64 = 64 * 1024 * 1024;
/// Setting with the colors of the window around the page, as JSON. The core
/// keeps it, so the next start draws the icons and the title bar before the
/// page loads. Belongs to this PC, a restore keeps it.
pub const WINDOW_LOOK_SETTING: &str = "window_look";
/// Setting with when the newest merged backup of each PC was made, as JSON,
/// so automatic merges from the cloud wait for a newer one. Goes with the
/// history in backups and restores.
pub const MERGED_BACKUPS_SETTING: &str = "merged_backups";
/// Setting with the newest ledger entry of each PC whose cloud backup was
/// merged here, as JSON, so a server that hands out an older one shows.
/// Goes with the history in backups and restores.
pub const MERGED_HEADS_SETTING: &str = "merged_heads";
/// Setting with the id of the device the player changed the library on, by
/// a cover, a status, a note, a link, a title or a game added by hand, so
/// that device shares its backups. Goes with the library in backups and
/// restores, so a restored library names the device it was changed on.
pub const PLAYER_CHANGES_SETTING: &str = "player_changes";
/// How long after it ended an automatic merge leaves out a session that
/// came through another device's backup from a device this one trusts,
/// for that device's own backup to bring it vouched, past the day a PC
/// waits between two cloud backups.
pub const RELAYED_SESSION_WAIT_SECS: i64 = 2 * 24 * 60 * 60;
/// Longest a show of the main window waits for its page to say it painted
/// before the window shows anyway, in milliseconds. A page that wakes from
/// the tray paints within a few frames, so this bounds a page that loads,
/// as at start, or one that does not answer.
pub const WINDOW_PAINT_WAIT_MS: u64 = 1_000;
/// Longest the webview of a window that starts out of sight, as at login,
/// stays awake for the page to paint its first frame before it rests, in
/// seconds. A busy login holds that frame up for a minute or so, which the
/// first show would wait for otherwise.
pub const START_PAINT_WAIT_SECS: u64 = 60;
/// How often the page may load again after its process failed within
/// `PAGE_RELOAD_SPAN_SECS`. A page that fails again then waits until the
/// window opens, so one that fails at once never loads in a loop.
pub const PAGE_RELOADS_MAX: usize = 3;
/// The span in which `PAGE_RELOADS_MAX` counts the page's reloads, in
/// seconds.
pub const PAGE_RELOAD_SPAN_SECS: u64 = 600;
/// How long the page may leave a script unrun after `WebView2` reported its
/// process unresponsive before it loads again, in seconds. `WebView2`
/// reports that once the page left the player's input unanswered for about
/// 15 seconds: a system busy for a moment, as while a game loads, answers
/// within this, while a page stuck in a script does not answer again by
/// itself.
pub const PAGE_UNRESPONSIVE_RELOAD_SECS: u64 = 30;
/// How long a rebuild of the main window that failed while the window
/// showed waits before it tries once more, in milliseconds, time for a
/// `WebView2` runtime that ended or updated to start again. Later builds
/// wait for the next show.
pub const WINDOW_REBUILD_RETRY_MS: u64 = 5_000;
/// How long the watch on the window's thread waits after a probe ran there
/// before it sends the next, in seconds. A hold longer than this and
/// `MAIN_THREAD_STALL_WARN_MS` together always goes into the log.
pub const MAIN_THREAD_PROBE_SECS: u64 = 5;
/// How late a probe may run on the window's thread before the log says the
/// thread was held up, in milliseconds. A window and a tray that answer
/// nothing for two seconds are ones a person notices.
pub const MAIN_THREAD_STALL_WARN_MS: u64 = 2_000;
/// How often a command that waits for the window's thread looks whether a
/// quit began, in milliseconds, as the quit may wait on that thread for the
/// command lane. Short against `COMMAND_LANE_QUIT_WAIT_SECS`.
pub const MAIN_THREAD_QUIT_LOOK_MS: u64 = 50;
/// How long a quit waits for the commands of the core sent before it, in
/// seconds, as a change among them may wait for a merge, a restore or a
/// backup that holds the database for seconds, ten or more on a slow PC
/// with a long history. Well inside the `CORE_LOCK_QUIT_WAIT_SECS` a new
/// start gives a quitting Vaultime and the 90 seconds systemd gives a
/// stopping program, with room left to close the sessions and back up.
pub const COMMAND_LANE_QUIT_WAIT_SECS: u64 = 30;
/// How long a quit lets work of the commands still begin once the command
/// lane is through, in milliseconds. A command that is async counts only
/// once a worker of the async runtime begins it, and no worker waits on
/// anything, so it begins at once but where games load every core.
pub const COMMAND_BEGIN_WAIT_MS: u64 = 250;
/// How long a quit waits for the tracker to finish a tick and its thread to
/// end, in seconds, before it leaves the running sessions to the next
/// start, which recovers them. A tick may wait for the database while a
/// backup holds it, ten seconds or more on a slow PC, while one that waits
/// for an X server that stopped answering never ends. Together with
/// `COMMAND_LANE_QUIT_WAIT_SECS` it leaves room inside the 90 seconds
/// systemd gives a stopping program.
pub const TRACKER_QUIT_WAIT_SECS: u64 = 30;
/// How long a command of the page may hold the command lane, and so every
/// command the page sent after it, before the log names it, in
/// milliseconds. A page that waits half a second for an answer feels stuck.
pub const COMMAND_LANE_WARN_MS: u64 = 500;
/// Size the tray icon is drawn at, the size Tauri takes from `icons/icon.ico`.
pub const WINDOW_ICON_PX: u32 = 256;
/// Size the menu bar glyph of a Mac is drawn at: twice the 22 points of the
/// bar, for a Retina screen, which macOS shows 22 points high.
pub const MENU_BAR_ICON_PX: u32 = 44;
/// Name of this program's icon in the icon theme, as the desktop entry of the
/// Linux packages gives it.
pub const LAUNCHER_ICON_NAME: &str = "vaultime";
/// Sizes earlier versions wrote the launcher icon at in the user's icon
/// folder, in pixels and the display scale they are for, as the hicolor theme
/// names its folders.
pub const LAUNCHER_ICON_SIZES: [(u32, u32); 8] = [
    (32, 1),
    (48, 1),
    (64, 1),
    (128, 1),
    (256, 1),
    (512, 1),
    (128, 2),
    (256, 2),
];
/// How deep shortcuts are looked for in the Start menu, whose programs may
/// sit in a folder of their own, when their icons are put back.
pub const SHORTCUT_SEARCH_DEPTH: usize = 2;
/// Room for a path read from a shortcut, in UTF-16 units.
pub const SHORTCUT_PATH_UNITS: usize = 1024;
