Rules for `apps/desktop/src-tauri/`, the core. They add to `apps/desktop/AGENTS.md` and the root `AGENTS.md`.

## Shape of the core

- Code that only a desktop has, like the tray, window sizes, dialogs, the
  updater and the login item, sits behind `cfg(desktop)`, with its crates
  and its capability in `desktop.json`.

## Invariants of the core

Rules that span the core. They add to the invariants of the root.

- Session events are append-only and hash-chained, written only through
  `append_session_event`, which pins them. A session row's totals match its
  newest timing event, and after the first closing event only corrections
  follow. The tracker writes a checkpoint on every change between active
  and idle and at least every `CHECKPOINT_INTERVAL`, so the time between
  two checkpoints is all of one kind.
- Games are linked, never merged. `game_links` maps a game to the game it
  counts as, another install on this PC (still tracked) or a game of another
  PC. The map stays flat: a linked game is never a target, and linking a
  target moves its links along. Linked games show as the game they count as,
  while launcher rules, like Steam's earlier playtime, read the game that
  recorded a session. Only Android packages link by themselves, never a PC
  game or a title.
- Every edit of the player notes itself with `settings::note_player_change`,
  as a device shares its backups by itself, to the cloud and the sync
  folder, only once it holds something of the player's own
  (`backup::holds_own`): play it recorded or such a change. Discovery, phone
  app picks, automatic merges and restores add rows without it.
- One Vaultime runs on a data folder: its process holds the lock on
  `core.lock` there while it runs (`core_lock`), and a second start ends.
- Never close or recover a session another PC recorded, never extend a
  merged PC's chain, and keep foreign games out of the tracker. A session
  of another PC that still runs stays open, out of the live views, and
  counts up to its last event until a merge brings its end.
- Nothing is shared or merged by itself while a pin is owed or the ledger
  key is held in memory alone (`ledger::may_share`).
- A write that may move how a copy of phone play stands with its check
  (`copies::trust_fingerprint`), as trust in a key by a pairing or a
  phone's link, a merge or a ledger key read late, calls
  `Database::ask_look`, so the upkeep builds the slices again.
- Work in the background calls the credential store only through
  `secure_storage::quietly`, which never lets it ask the player.
- Match games conservatively by executable path, install folder and
  fingerprints. Expect suspend and resume, crashes and unclear process
  exits, and keep debug visibility high, as tracking correctness is the
  biggest product risk.

## Start, lock and quit

- The single instance plugin stays, as it shows the first window. A
  desktop quit, Game Mode's too, marks itself first with a lock on
  `core.quit`, held until the process ends, a crash included
  (`core_lock::mark_quit`), and only then lets go of the plugin's name
  (`tauri_plugin_single_instance::destroy`), so a start meanwhile waits
  for the lock instead of being handed to a Vaultime that ends. A start
  that finds the lock held looks at that mark (`core_lock::hold`), with a
  session bus or without: it waits up to `CORE_LOCK_QUIT_WAIT_SECS` for a
  Vaultime that quits and ends at once beside one that runs, in front with
  a message that says which, from the login item silently. The setup takes
  the lock before anything shows.
- Every quit runs one set of steps (`desktop::wind_down`, whose order
  `in_quit_order` and its test hold), never a copy of them: it marks the
  quit and lets go of the single instance name first, so a start meanwhile
  waits for the lock instead of being handed to the Vaultime that quits,
  waits for the command lane, closes the running sessions, each end with its
  pin in one write, and then takes its own last step. A notice to quit or a
  signal runs them on the thread that got it, the tray's Quit on a thread of
  its own (`desktop::quit_apart`), and then hands the quit to the event loop
  (`desktop::quit`), which on Linux may never get to it, as GTK ends the
  process once the display goes. `RunEvent::Exit` runs them with the backup
  on quit last (`desktop::before_end`), and so does an update on Windows
  before its installer ends the process, see the updates in Window, updates
  and bundle. The tracker's state sits behind the lock every tick holds, so
  any thread closes, and each step does its part once, so `RunEvent::Exit`
  after a notice finds nothing to close and backs up. A tick that holds the
  tracker past `TRACKER_QUIT_WAIT_SECS`, as one that waits for an X server
  that stopped answering, leaves the sessions to the next start.
- Quit signals on Linux follow the Quit and session end of
  `apps/desktop/src-tauri/src/platform/AGENTS.md`, Game Mode's start and
  quit `apps/desktop/src-tauri/src/game_mode/AGENTS.md`.

## Mac

- A Mac holds an `NSProcessInfo` activity while Vaultime runs, so App Nap
  never slows the tracker's ticks. A start from the login item launches as
  a background app and turns into a regular app first thing in `setup`,
  before anything shows. Vaultime takes macOS 13.3 or later
  (`minimumSystemVersion`), the first whose WebKit draws Tailwind 4, and a
  test keeps the platforms page the same.

## Credential store

- Every write to the credential store is read back and compared, and on
  Android an empty commit of the store's file says whether the disk took
  it, as the store keeps no answer of its own (`secure_storage.rs`). So a
  sign-in a full disk dropped fails at once instead of going missing at
  the next start. A Mac reads nothing back, as the keychain says itself
  when a write fails and a read would ask a player who allowed Vaultime
  only once a second time.
- A Mac's keychain names the build that wrote an entry by its code hash,
  so after an update a quiet read finds the entry locked: `would_ask` in
  `secure_storage.rs` counts that answer as locked, as it does a locked
  keychain's.
- Work in the background reads the static key of pairing without asking
  and never makes one (`credentials.rs`).

## Window, updates and bundle

- macOS asks before pairing or a server at home reach the network at home,
  and `src-tauri/Info.plist` says why.
- `tauri.android.conf.json` holds what a phone build changes. The phone app
  is `org.vaultime.app`, which never changes once published. The desktop
  keeps `com.vaultime.app`, the name of its data folders and keyring
  entries.
- A build for an app store never offers updates from the website, which
  stores forbid.
- The core installs an update (`update_install`), never the page, so
  Vaultime quits as at every quit, and the updater keeps its checks of the
  release's target and version and of the download's signature, which has to
  name that version (`requireSignedVersion` in `tauri.conf.json`, which the
  release checks before it publishes, so an older signed release never
  passes for a newer one). A check or download that goes
  `UPDATE_STALL_TIMEOUT` without a byte fails. On Windows the updater starts
  the installer and ends the process at once, without `RunEvent::Exit`, so
  its `on_before_exit` runs `desktop::before_end` and then Tauri's
  `cleanup_before_exit`, as its own hook did. Only the first of the
  installer's quit and any other quit ends the process: a notice to quit
  asks first (`update_install::quit_ends`), and so does `RunEvent::Exit`
  (`update_install::at_exit`), which the window's last close and the end of
  a Windows session reach without a notice, and which waits for the
  installer where that one came first. An installer that does not start
  after that leaves a Vaultime that tracks nothing more, so it starts again
  at once in the version it has, and that start says why from
  `UPDATE_FAILURE_FILE` on a thread of its own once tracking runs. macOS and
  Linux restart through `RunEvent::Exit` once the app is replaced.
  `install_update` is async and installs on the blocking pool, as the quit
  waits for the command lane and the install on macOS posts to the window's
  thread. A program a package manager brings takes no install
  (`updates::managed_by`), one install runs at a time, also once one
  installed and waits for its restart, and the page hears how far the
  download is through a channel and may only check for updates
  (`updater:allow-check`).
- The tray icon takes the window's accent, and the window's own icon stays
  the bundled logo.
- The window and its webview take the window tone of the page from the
  first frame: `backgroundColor` in the config holds the default look's,
  which a test keeps, and `window_look` paints the look the page tells the
  core, so no window shows white before its page drew.
- While the window waits in the tray its webview is hidden too, so the page
  draws and polls nothing. Every show the player asks for goes through
  `tray::show_main_window` with its `ShowCause`, which the log names, so a
  window that opened by itself says what opened it. It wakes the webview
  first and, on Windows, shows the window once the page said it painted
  (`usePaintReport`, `window_paint`), at most `WINDOW_PAINT_WAIT_MS`. A page
  that paints later still answers, and the log keeps how long it took, as a
  warning after the run's first show, which loads the page. WebKit draws
  nothing in a hidden window, so macOS and Linux show it at once.
- A window that starts out of sight on Windows, at a start in the tray or
  built again there, keeps its webview awake at the normal memory target
  until the page said it painted its first frame, at most
  `START_PAINT_WAIT_SECS`, and only then rests
  (`tray::rest_after_first_paint`, `Way::Away`), so a show after a page that
  drew in that time never waits for the first frame of a run, which a busy
  login holds up. One that did not rests without it, and the next show waits
  for that frame as ever. The log says how long the first frame took or that
  the wait ran out. How the page holds itself out of sight meanwhile is in
  The window of `apps/desktop/src/AGENTS.md`.
- A page whose process ended loads again (`webview_process`), on a Mac
  through Tauri's `on_web_content_process_terminate`, without showing a
  window that was in the tray. On Windows one that stopped answering does
  when it has not run a script `PAGE_UNRESPONSIVE_RELOAD_SECS` after
  `WebView2`'s report, which may come only once. After `PAGE_RELOADS_MAX`
  reloads in `PAGE_RELOAD_SPAN_SECS` it waits for the next show.
- A WebView2 whose main process failed gets the window built again
  (`window_rebuild`, Windows only) as it stood, at its place and size: in
  the tray, minimized, or shown once painted behind the window in use
  without the focus (`show_in_place`), in front only when the player opened
  it meanwhile or it was opening. A maximized one comes back maximized:
  shown minimized without the focus first, it takes its maximized place
  again without the focus too, where Tauri's later maximize finds it. Behind
  a window of an app that runs as administrator, one that stays on top or
  the desktop it goes to `HWND_TOP`, which Windows keeps behind the window
  in use. The look is painted on the build thread, as `window_look::redraw`
  never runs on the main thread once the page runs: a redraw the page asked
  for holds the look while drawing the tray icon waits for that thread. One
  build runs at a time, rebuilds count with the reloads (`may_rebuild`), a
  failure of the old window that goes counts nothing, a new window is
  watched as soon as it is built and goes again when it fails before it came
  back, a show or a put-away of the player meanwhile wins, and a close that
  quits is never held up (`note_quit`).
- On a desktop every command of the core, which the app's own handler
  takes, runs on the command lane (`command_lane`), a thread of its own,
  in the order the commands reach the core, while the commands of plugins
  go to their own handlers: the invoke handler, which Tauri calls on the
  window's thread, only hands each over, a command that is not async runs
  on the lane and an async one starts from it. So a command sent once
  another answered, or in a later event of the page, never overtakes it,
  and one that comes after a command that is not async starts once that
  one finished. Calls sent together may reach the core in either order, so
  the page chains those whose order matters. Never mark such a command
  async to get it off the window's thread, as that lets calls swap. A
  command whose answer says that the window changed, or that reads the
  window as a change left it, does that part through
  `main_thread::run_waiting` and waits, never while it holds the
  database's connection or a lock the window's thread may wait for.
  Nothing on the window's thread waits for the lane but a quit: every way
  of quitting waits once, at most `COMMAND_LANE_QUIT_WAIT_SECS`, for the
  commands that reached the core before it (`command_lane::wait_at_quit`),
  so a change still waiting for the database is stored, and from its start
  `run_waiting` answers at once and a task it posted before changes
  nothing. The lane answers every command that comes after that wait with
  an error at once, so none runs beside the quit's last steps or is cut
  off unanswered as the process ends. A panic in a command that is not
  async answers it with an error and the lane goes on, a command sent to a
  lane that ended is answered at once, and `desktop_handler_takes_lane`
  keeps the desktop's handler on the lane. Android runs the commands on the
  webview's thread for requests and keeps the plain handler.
- `main_thread` watches the window's thread on a desktop: a probe every
  `MAIN_THREAD_PROBE_SECS` that ran past `MAIN_THREAD_STALL_WARN_MS` goes
  into the log with how long and from when, and while it lasts. A command
  that held the lane, and so every command after it, past
  `COMMAND_LANE_WARN_MS` goes in by its name and time, never its arguments
  or answer. Both leave out time the PC slept.

## Logs

- Game Mode logs through the logger a phone takes, with the desktop's
  lines (`logs/`), so a change there is checked for both. On a phone the
  window and the pass log through one logger of the process, which
  whichever starts first sets (`logs::attach`), and the plugin is built
  without a logger.

## Schema and migrations

- A shipped migration never changes. A test makes a migration that changes
  a table raise `BACKUP_VERSION`, and one that writes rows raise it or say
  why their meaning stays.
- A migration that copies rows into a table made anew takes only rows
  whose parents are there, as `0026` does, since a start migrates before
  it gives rows that point at nothing their stand-ins (`db::dangling`).
  One that makes `sessions` or `earlier_playtime` anew adds the stand-ins
  of their games and devices first, so no play goes.
- Every foreign key needs its fix in the stand-in fill of `db::dangling`,
  which a test asks for.
- Run `scripts/cloud-e2e.sh` after a migration that raises
  `BACKUP_VERSION`, as it changes what a backup holds.

## Stand-ins

- The staged copy of every backup, and at every start, with or without
  the ledger key, a library that took in rows pointing at nothing before
  the foreign key check of Checks in
  `apps/desktop/src-tauri/src/backup/AGENTS.md`, give them stand-ins
  (`db::dangling`): a game for each game id that sessions name, with the
  same id, a fixed title, no program, folder or launcher and `stand_in` in
  its metadata, and a device for each device id that sessions name, of the
  platform `unknown` and merged. A session's check reads neither row, so
  its hashes and pins stay, and nothing is signed, removed or noted as the
  player's. Only rows that still point at nothing go, unsigned: the events,
  notes, slices and spans of a session not rebuilt and the images,
  statuses and links of a game nothing names, and the history of backups
  names no device the library lacks.
- Rows that point at nothing get their stand-ins at every start, with or
  without the ledger key, as that signs nothing (`db::dangling`). A fill
  that fails keeps `owes` set, also in the binding, so the next read or
  start tries again, and until then nothing is shared, backed up or
  merged: while a library's fill fails, `may_share` waits, and so do its
  automatic and saved backups and the merges the player starts. A backup
  or merge tries the fill again first (`dangling::ensure_none`). Only the
  backup before a restore goes, as the restore is the way out.
- A staged stand-in game is the backup's own where its device played it,
  else it comes from the device of its first session, and a restore or
  merge places it as any game of the backup. A stand-in matches no title
  in a merge's suggestions or discovery. Renaming a stand-in or pointing it
  at a program clears its flag, so what the player chose stays.
- Before the stand-ins, earlier playtime of a game the library lacks goes,
  as the launcher's next import brings it again and a stand-in's would
  count beside the game. Then a session whose row is gone comes back from
  its events where they reach and match every pin of it in an entry that
  holds and no such entry notes it removed
  (`integrity::session_from_events`), so no pinned play goes and none that
  lost its end comes back. One of this PC that comes back open, also from
  a fill after the start, is closed as Recovered by the tracker, which
  looks for sessions it does not run each time the library changed
  (`Tracker::tick`), as at a start.
- A stand-in gets its title or name when it is made, in the order of its
  first session, numbered from the second on after the highest number in
  use (`dangling::number_stand_ins`), so several are told apart and none
  changes its name later. A merge names the stand-ins it brings the same
  way after those here.

## Commands

- In `src-tauri`, `cargo test` writes the TypeScript types of what the core
  sends to `src/lib/bindings` (ts-rs, types marked
  `#[cfg_attr(test, derive(ts_rs::TS), ts(export))]`), which `lib/types.ts`
  re-exports. Commit them as written.
- `bash scripts/mac-clippy.sh`, from anywhere in the repo, runs clippy on
  the core for macOS on Windows or Linux. It links nothing, so only CI's Mac
  runner builds and tests the Mac code.
- App logs: `%LOCALAPPDATA%\com.vaultime.app\logs` on Windows,
  `~/.local/share/com.vaultime.app/logs` on Linux.

## Rules of other folders

- `boot.rs` follows the Keys, the Pins and the waiting key, the Starts and
  breaks and the Takeovers of `apps/desktop/src-tauri/src/integrity/AGENTS.md`
  and the Copied data folders of
  `apps/desktop/src-tauri/src/backup/AGENTS.md`, and `recovery.rs` the
  Starts and breaks and the Keys of the first.
- `db/repo/games.rs`, `db/repo/choices.rs` and `db/repo/clock.rs` follow
  the Merges of `apps/desktop/src-tauri/src/backup/AGENTS.md`, where a
  restore and a merge put known rows in place of stand-ins and links and a
  game's choices travel.
- `db/repo/sessions.rs` follows `apps/desktop/src-tauri/src/playtime/AGENTS.md`,
  and `db/repo/corrections.rs` the trim in its Slices and spans and the
  Copies of a phone's play of `apps/desktop/src-tauri/src/tracking/AGENTS.md`.
- `db/repo/session_events.rs` follows the Clock of
  `apps/desktop/src-tauri/src/tracking/AGENTS.md`.
