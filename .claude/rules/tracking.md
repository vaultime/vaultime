---
paths:
  - "apps/desktop/src-tauri/src/tracking/**"
  - "apps/desktop/src-tauri/src/platform/**"
  - "apps/desktop/src-tauri/src/discovery/**"
  - "apps/desktop/src-tauri/src/desktop.rs"
  - "apps/desktop/src-tauri/src/game_mode/**"
  - "apps/desktop/src-tauri/src/appimage/**"
  - "packaging/linux/**"
  - "apps/desktop/src-tauri/src/logs/**"
  - "packaging/macos/**"
  - "apps/desktop/src-tauri/src/integrity/clock_steps.rs"
  - "apps/desktop/src-tauri/src/db/repo/session_events.rs"
  - "apps/desktop/src-tauri/src/updates.rs"
  - "scripts/publish-downloads.sh"
  - ".github/workflows/release.yml"
---

# Tracking

The tracker, activity on each platform, the Mac app and its release, the
clock and the timeline. The docs of `tracking/`, `platform/`,
`integrity/clock_steps.rs` and the scripts in `packaging/macos` hold how
each step works.

## Activity and macOS

- Windows reads the window in front and idle time through Win32, macOS
  through AppKit and Quartz, which ask for no permission, and Linux through
  x11rb (XWayland included, which sees only X11 windows and their input),
  idle time by XInput2 raw events or else the screensaver extension. On
  Wayland idle time comes from GNOME's idle monitor over D-Bus, else from
  the input idle notifications of `ext-idle-notify` on other desktops, and
  only where neither answers from XWayland, which then only bounds it. A
  CPU heuristic is the fallback. Controllers count as activity: XInput and
  Raw Input HID reports of Generic Desktop's controller usages on Windows,
  evdev on Linux, and GameController's extended gamepads on macOS, read on
  the main queue only (`platform/controller/`). Never open keyboards or
  mice directly.
- On Wayland the compositor names the window in front where it can
  (`platform/front/`), over the IPC sockets of Hyprland 0.40 and later,
  Sway and niri. Only the pid is kept. Sockets come from
  `$XDG_RUNTIME_DIR` only, never `/tmp`, which has to be the user's alone.
  The compositor decides, as `_NET_ACTIVE_WINDOW` stays stale on several
  of them, and the X server only for X11 windows whose process the
  compositor does not name itself, as niri names xwayland-satellite.
  `foreground_known` is true while a reader reports. Before its first
  report the focus is unknown (`Focus::Pending`), not the X server's
  window, which the compositor may have left, unless readers keep ending
  without a report. Those start again after a growing wait
  (`COMPOSITOR_RETRY_FIRST` up to `COMPOSITOR_RETRY_MAX`) while the X
  server answers alone. The engine's rules are the same for every source.
  Tests run the readers against fake sockets and never reach the desktop's
  compositor but in the one run by hand (`REACH_DESKTOP`).
- KWin names it through a script loaded at runtime over D-Bus that calls
  back with the pid. The script lies in `$XDG_RUNTIME_DIR` until it
  reported. A call counts only from the owner of `org.kde.KWin` and with
  the token of the script the reader wrote, as every KWin script calls
  from that name. KWin numbers scripts by how many it holds, so another
  may hold the path of the script's id, and when the script does not
  report after its run, the reader starts all scripts, once while
  Vaultime runs, as that rereads KWin's settings on its main thread and
  runs scripts the player left stopped. It checks every tick that KWin
  still holds the script. KWin before Plasma 6.4 names an
  X11 window's own claim of its process, so the X server goes first for
  it. The tests run a fake KWin on a `dbus-daemon` of their own.
- On Wayland the X server's window in front counts only where the window
  manager lists it as a client (`_NET_CLIENT_LIST`), as KWin since 6.5 and
  wlroots since 0.20 point it at a window of their own while a Wayland
  window has the focus.
- gamescope shows the game it runs inside its own window, so its window in
  front counts for a game whose process runs below it (`observe::fronts`),
  gamescope known by its program, or by its name where file capabilities
  hide the program. With a launcher or another game below the same
  gamescope, its own root tells which of them it shows
  (`gamescope::shown_inside`), on the display the game's processes name in
  their `DISPLAY`, and where that root does not tell, the focus inside it
  stays unknown (`Front::Unknown`), so input decides as without a known
  focus. Launchers start games too and never count so.
- On Linux a session whose lock screen is up, by logind's `LockedHint`
  (`front/lock.rs`), shows nothing in front, as the window manager may
  still name the window before the lock screen. KDE Plasma's and GNOME's
  lock screens set it, those of Sway, Hyprland and niri do not.
- Where gamescope runs the session, as in the Steam Deck's Game Mode, its
  atoms on the root of `DISPLAY` name what has the focus
  (`platform/gamescope.rs`): the focus window, the display it lives on and
  the Steam app ids of the window with input focus and of the one shown.
  The resource extension of that display names the window's process, never
  gamescope itself. A game counts in front only while both app ids agree,
  so Steam's menus over a game count as a switch away, and a native Wayland
  window leaves the focus unknown. gamescope writes the display's name
  with format 32, one item per byte, so only an X display's name up to
  `:99` reads. Idle time comes from `XInput2` raw events on the displays
  gamescope focused and stays `AtMost` until a Steam Deck shows they see
  every input. Its readers take any display by name, and its tests start
  X servers of their own (Xvfb), run with `--ignored` in the Linux check.
- `--game-mode` starts Vaultime on Linux for the Steam Deck's Game Mode
  (`game_mode/`): the core, the tracker, discovery, backups and pairing
  without Tauri (`game_mode/runner.rs`), so without the window, the tray,
  the updater, the login item, a dialog or a prompt of the credential
  store (`secure_storage::never_ask`). Tauri opens the display through
  GTK, and Xlib or GDK end the process once gamescope's display goes,
  before any quit, so Game Mode opens no window system at all, and the
  core's work that tells the pages takes `boot::Nobody` there. It checks
  the data folder and `DISPLAY` and owns the single instance plugin's name
  on the session bus itself, and each refusal ends with its
  `GAME_MODE_EXIT_*` code, which the docs for plugin authors list. It quits
  as the tray's Quit does, closing the sessions and backing up, at a
  signal and once gamescope's display stops answering
  (`gamescope::watch`), which an ignored test proves on Xvfb, and a
  shutdown waits for its sessions to close through logind's delay lock, as
  on the desktop. It logs to
  the standard error and into the desktop's log files, by their name,
  lines and rotation, through the logger a phone takes (`logs/`), so a
  change there is checked for both.
- Game Mode serves its status read only at
  `$XDG_RUNTIME_DIR/vaultime/game-mode.sock` (`game_mode/socket.rs`): the
  folder 0700 and refused where another user holds it, the socket 0600,
  every connection whose `SO_PEERCRED` names another user closed
  unanswered, one JSON line each way, the request capped by
  `status::game_mode::request_max_bytes`, worked out from the largest
  request, and `GAME_MODE_STATUS_TIMEOUT`. The answer comes from
  `status::read`, as the tray's lines do, and its types reach plugin
  authors through ts-rs (`GameModeAnswer`).
- Every desktop start holds the lock on `core.lock` in the data folder
  for the life of the process (`core_lock.rs`, std's `File::try_lock`),
  which keeps a second Vaultime out where the single instance plugin does
  not, as without a session bus. The plugin stays, as it shows the first
  window. A desktop quit, Game Mode's too, marks itself first with a lock
  on `core.quit`, held until the process ends, a crash included
  (`core_lock::mark_quit`), and only then lets go of the plugin's name
  (`tauri_plugin_single_instance::destroy`), so a start meanwhile waits
  for the lock instead of being handed to a Vaultime that ends. A start
  that finds the lock held looks at that mark (`core_lock::hold`), with a
  session bus or without: it waits up to `CORE_LOCK_QUIT_WAIT_SECS` for a
  Vaultime that quits and ends at once beside one that runs, in front
  with a message that says which, from the login item silently. A look
  holds a shared lock on `core.quit` for a moment, so a quit tries to mark
  itself for up to `CORE_QUIT_MARK_WAIT_MS`. The setup takes the lock
  before anything shows. On Linux a desktop start takes it before Tauri
  builds, unless a desktop Vaultime owns the bus name, as the plugin hands
  a start to that one but fails on the name of a Vaultime of Game Mode,
  and one that waits for the lock goes on as the plugin has it once a
  desktop Vaultime took the name meanwhile. Game Mode takes it in
  `game_mode::run` before the bus name, so a desktop start that holds it
  finds no Vaultime of Game Mode there, and ends with
  `GAME_MODE_EXIT_ALREADY_RUNNING`, or `GAME_MODE_EXIT_STILL_QUITTING`
  once a quit outlasts the wait. A debug build shares the identifier, so
  the plugin hands its start to an installed Vaultime that runs, and the
  other way round. The phone takes the same lock through
  `core_lock::take` and waits `CORE_LOCK_WAIT_SECS` for any holder, as
  Android ends a process without a quit of its own, so it never marks one.
- A desktop start on Linux that finds the single instance name owned by a
  process started with `--game-mode` waits for it to end
  (`game_mode/handover.rs`), as the plugin would hand the start to it: one
  from the login item as long as it takes, as it shows no message, any
  other up to `GAME_MODE_HANDOVER_WAIT_SECS`, and then names how to end it,
  by its service of the account's systemd where the plugin started it
  there, and quits.
- Each desktop start on Linux but a development build writes `launch.json`
  in the data folder whole (`game_mode/launch.rs`): its program and
  version, which the plugin starts. For the AppImage that is `$APPIMAGE`,
  taken only while the running program lies in `$APPDIR`, the AppImage's
  own mount or its copy, as any program started from another AppImage
  inherits both (`appimage::appimage_of`).
  Any program of the account may change the file, so the docs for plugin
  authors forbid a plugin that runs as root.
- A notice to quit, the tray's Quit or a signal, first marks the quit
  and lets go of the single instance name, as `RunEvent::Exit` does, so a
  start meanwhile waits for the lock instead of being handed to the
  Vaultime that quits (`in_quit_order` and its test hold the order). Then it closes the
  running sessions on the thread that got the notice, each end with its
  pin in one write,
  before the quit goes to GTK's main loop (`desktop::quit`), which may never
  get to it, as GTK ends the process once the display goes. The tracker's
  state sits behind the lock every tick holds, so any thread closes, and
  `shutdown` is safe to call twice: `RunEvent::Exit` then finds nothing to
  close and backs up. A backup cut short costs only itself, as a backup
  counts once its manifest is in place. Game Mode's runner closes on its
  main thread before its backup too, and holds logind's delay lock as the
  desktop does, see below.
- On Linux SIGTERM, SIGHUP and SIGINT quit Vaultime as the tray's Quit
  does (`platform/quit_signals.rs`), so a logout or a shutdown closes the
  running sessions. A start catches them right after `run_from_copy`,
  Game Mode's too (`desktop::catch_quit_signals`), and a start that
  execs its copy holds them back from its mark on through the exec
  (`quit_signals::hold_back`) until the copy's program catches them. One
  that comes before the core is up, as during the wait for Game Mode or
  for the lock or the boot, ends it as an end decided before the core
  opens:
  `copy_works`, then the signal's own end. Once the core is up the setup
  hands them the quit (`quit_signals::quit_with`), the desktop's as it
  starts the tracker and manages it, so a signal meanwhile waits and the
  quit closes what it tracks, and Game Mode's runner first thing. The
  same signal again ends it at once. The AppImage's
  runtime unmounts its squashfs on the same SIGTERM, which systemd sends
  to the whole scope, and offers no way to keep the mount, so the
  AppImage runs from a copy, which also covers its quit where the system
  asks it to quit before the display goes and no notice came, see below.
- On Linux Vaultime hears the end of the login session before it comes
  (`platform/session_end/`), silently: no inhibitor, nothing shown and no
  interaction asked for. gnome-session's client interface on the session
  bus, which GNOME, Budgie, Cinnamon and MATE serve: Vaultime registers,
  answers `QueryEndSession` within `SESSION_END_CHECKPOINT_WAIT` after a
  fresh checkpoint (`TrackingEngine::checkpoint`), as a logout called off
  must not split a session and gnome-session lists a client that answers
  after a second as not responding, and at `EndSession` closes the
  sessions and holds tracking (`close_sessions`), also through a restore
  that ends after, so no tick opens a session before the quit, answers within
  `SESSION_END_CLOSE_WAIT` and quits. Only a notice of the owner of
  gnome-session's name counts, on the client's path, MATE's sent to the
  client's name alone. Where no gnome-session takes Vaultime, the X
  session management protocol of `SESSION_MANAGER`, which ksmserver of KDE
  Plasma speaks on X11 and Wayland and xfce4-session too, through libSM and
  libICE loaded at runtime (`dlopen`, no link dependency): `SaveYourself`
  of a logout gets the checkpoint and `SaveYourselfDone` at once, `Die`
  closes the sessions, leaves the manager and quits, nothing ever asks to
  interact, and the restart style hint is `SmRestartNever`, so a restored
  session never starts a second Vaultime. The older gnome-session, Cinnamon
  and MATE speak both, and a client registers once. libICE and libSM end
  the process on a failed connection or an error of the protocol unless a
  handler of the app's own takes their place, which Vaultime sets before
  it connects, and only one thread uses them. tao leaves GtkApplication's
  `register-session` off and GTK 3 speaks no X session protocol, so
  nothing registers on the app's behalf. The tests run a fake
  gnome-session on a `dbus-daemon` of their own, and a fake X session
  manager through libSM's own side, which an ignored test runs in the Linux
  check.
- Every shutdown through logind, from any desktop and from Game Mode,
  waits for the close: Vaultime holds logind's delay lock on the system
  bus (`session_end/logind.rs`, `Inhibit("shutdown", ..., "delay")`, never
  a block lock), closes the sessions and holds tracking at
  `PrepareForShutdown(true)`, which comes before systemd's SIGTERM, then
  lets go of the lock, and at `PrepareForShutdown(false)` after it, a
  shutdown that did not happen, takes a new lock and lets go of the hold
  (`TrackingEngine::go_on`), so tracking goes on unless a restore pauses
  it. A logind that left the bus took its locks along, so Vaultime waits
  for the next one and takes a new lock from it. gnome-session never
  starts again in the same login session (its unit ends the session when
  it fails), and an X session manager that starts again names another
  address than the `SESSION_MANAGER` Vaultime started with, so neither is
  waited for. logind waits up
  to its `InhibitDelayMaxSec`, 5 seconds by default. Only a signal
  of the owner of logind's name counts, and the tests run a fake logind on
  a `dbus-daemon` of their own. A logout on Sway, Hyprland or niri started
  from a console has no notice at all, so it still ends Vaultime with the
  display, and the only answer to it would be a core that opens no
  display, as Game Mode's runner, with the window as its client. The
  portal's session monitor was left out, as it gives GNOME's clients about
  60 ms and comes from KDE only after the X session protocol.
- An AppImage start copies the image once for each AppImage file into
  `<data folder>/appimage/<version>-<hash>` and execs the copy's
  `AppRun` first thing in `before_tauri`, Game Mode's start included
  (`appimage.rs`). It copies only the runtime's FUSE mount, a `fuse`
  type on top at `APPDIR` in `/proc/self/mountinfo` whose options hold the
  player's `user_id`, which `fusermount3` sets to the user who mounts, so
  another user's mount on the public folder the runtime extracts to is
  never copied. Under
  `APPIMAGE_EXTRACT_AND_RUN` Vaultime runs in place: the runtime waits for
  it and removes the folder it extracted to only after it, a logout's
  SIGTERM ends the runtime before that, and the runtime reuses a folder it
  finds, keeping each file of the same size, so a copy would keep what
  another program put there. The data folder, not the cache, as what can
  write the data folder can change the database already, and cache
  cleaners empty the cache. The hash covers the file's path, size, the
  time its content changed and the squashfs after the runtime's ELF: its
  superblock, whose time the build leaves at 0, and its tables from the
  inodes on, about 17 kB, which hold each file's time and block sizes,
  so another build gets another copy also with its size and times kept.
  Tables past `APPIMAGE_KEY_TABLES_MAX_BYTES` send the start to the
  mount. Never the whole content, which a start would read whole, and
  not the time its inode changed, which a `chmod` moves. `APPIMAGE` keeps naming the file, which the updater replaces and
  the login item starts, `APPDIR` names the copy, and the entries of the
  environment in the mount, by either of its paths, or the copies' folder
  go, but in `APPIMAGE`, `ARGV0` and `OWD`, as `AppRun` adds its own
  again and moves into the copy's `usr`, where the patched WebKit finds
  its helpers by a path relative to the folder it runs in.
- Every folder from `/` down to the copies' folder, links followed and
  read only in a folder checked already, belongs to root or the player
  and lets no one else write in it, so no one else can swap one once
  checked and the later steps go by path. A sticky folder counts as
  shared. Group write counts as the player's only for the player's own
  group, named as the player and listing no one else, which no other
  account the system lists has as its group, and only without
  an access list, whose mask then stands in the group bits, as Ubuntu's
  `pam_umask` lets that group write the player's files. The copies'
  folder is the player's alone and refused, never narrowed, where it is
  wider, each entry of a copy is the player's and each entry of the image
  root's or the player's. A path of the copies' folder with a `:`, a `;`,
  a `$` or a control character is refused, as the lists of paths
  `AppRun` hands on split there and the loader replaces names after `$`.
  These checks see the accounts the system lists and POSIX access lists
  alone.
- A start holds the copies' folder's lock while it makes, picks and
  removes copies, a Vaultime holds a shared lock on its copy's
  `APPIMAGE_COPY_USE_FILE`, taken before the exec and kept through it,
  and a start removes every other folder it made, by its name, that no
  Vaultime holds, releasing its lock once the folder is renamed, as NFS keeps an open file that is
  removed as another one. Every lock goes on a regular file opened to
  read and write, as NFS emulates `flock` with byte-range locks, which
  need a file opened to write and refuse a folder. A copy is made under a
  staging name with its manifest last, its file system synced once, then
  moved in place, and runs only while it holds what its manifest says:
  its entries, bytes and a hash of each entry's path, kind, rights, size
  and link. The manifest holds a hash of the content too, made while the
  copy reads the image, which a start reads the copy for only after a
  start that never got up: each start leaves `APPIMAGE_COPY_RUN_PREFIX`
  and its process id in the copy before the exec, holding the signals to
  quit back from then on, which the copy's program removes once it shows
  that the copy works
  (`appimage::copy_works`): at the end of the desktop's setup, once Game
  Mode's core runs, or at any end it decides and says why, as a hand-off
  to the Vaultime that runs, a lock another one holds, a refusal of Game
  Mode, Quit at the question to restore, an error it shows (`fatal`) or a
  signal to quit before it is up, none of which says anything of the
  copy. A crash, a kill, a panic or a
  failed exec before leaves it, and a crash after, as at a quit, says
  nothing of the copy. A start that finds one while no Vaultime holds the
  copy reads all of it and makes it anew where it differs or cannot be
  read, so damage on the disk never traps the player in crashes at each
  start. Where the copy reads whole, that start's mark holds `again` and
  the boot id (`/proc/sys/kernel/random/boot_id`), and a start that finds
  such a mark of this boot left runs from the mount until the AppImage
  changes or the system starts again, so a copy that never gets up for
  another reason costs no more than two starts in a boot.
  A Vaultime that runs from a copy reads it in the background at the
  lowest priority once `APPIMAGE_COPY_CHECK_SECS` passed since the time
  of its manifest, which a passed check sets, and removes the manifest
  only where the copy differs, an entry gone, of another kind, another
  user's or unreadable, never for an error that says nothing of it, as no
  file handle left, for damage that crashes no start. The copy's program
  removes its mark or a manifest only where `copies_folder` passes the
  copies' folder again, as it may run without a start before it. Where
  none can be made, as without room for it and
  `APPIMAGE_COPY_SPARE_BYTES`, Vaultime runs from the mount and logs why.
  The steps a start took reach the copy's program in
  `VAULTIME_APPIMAGE_STEPS`, which it takes out of its environment and
  logs once a logger runs, marked as handed over, as any program may set
  it, without control characters, separators of lines or paragraphs and
  marks that turn the text's direction, in whole lines up to a cap worked
  out from the longest steps a start writes, by `PATH_MAX`, `NAME_MAX`,
  `APPIMAGE_STEP_TEXT_MAX_BYTES` and `APPIMAGE_STEP_REMOVALS_MAX`, the
  most steps on removed copies it hands on, so no step of a start is cut.
  Nothing is ever removed outside the copies' folder, and in it only the
  names a start makes. The package test checks that the
  AppImage runs from its copy, that a second AppImage started meanwhile
  leaves that copy in place, sends SIGTERM to every process of its scope
  and checks that it quit as the tray's Quit does, and that a copies'
  folder another user holds sends a start to the mount with its log
  line. `scripts/linux-package.sh` and the release's smoke test give the
  AppImage's containers FUSE, so the mount goes there too, and one more
  start there has the runtime extract the AppImage, which has to run in
  place. `linux-package.sh` stops before its build on a Docker host that
  gives containers no FUSE, unless `VAULTIME_PACKAGE_WITHOUT_FUSE=1` asks
  to check the AppImage extracted alone.
- A Mac holds an `NSProcessInfo` activity while Vaultime runs, so App Nap
  never slows the tracker's ticks, and an observer of AppKit's activation
  reports keeps the front app for the tracker. A start from the login item
  launches as a background app and turns into a regular app first thing in
  `setup`, before anything shows. Vaultime takes macOS 13.3 or later
  (`minimumSystemVersion`), the first whose WebKit draws Tailwind 4, and a
  test keeps the platforms page the same. The menu bar is Tauri's own with
  Settings added to the app menu (`app_menu` in `desktop.rs`).
- The release signs the Mac app and its disk image with a certificate of
  Vaultime's own (`packaging/macos/make-certificate.sh`), as Apple signs
  only the apps of its paid program. The secrets `MACOS_CERTIFICATE_BASE64`
  and `MACOS_CERTIFICATE_PASSWORD` keep it and a tag needs them, the bundler
  signs with the identity `APPLE_SIGNING_IDENTITY` names from a keychain of
  the runner (`signing-keychain.sh`), and a local build stays ad hoc. The
  app's designated requirement names the certificate, and macOS would take
  an app signed by another for another app, so the certificate never
  changes and `check-signer.sh` refuses a Mac app signed by any other than
  the one pinned in `release-certificate-sha256.txt`. A manual run without
  the secrets signs with a throwaway certificate, which only that run's
  check takes.
- A Mac updates itself as the other desktops do, from the updater's
  archive of the universal app, which `latest.json` names for both kinds
  of Mac (`scripts/publish-downloads.sh`).

## Clock and timeline

- Count durations by the monotonic clock and place them by the wall clock.
  A step of the wall clock past `CLOCK_STEP_RECORD_MS` and
  `CLOCK_DRIFT_PPM` of the tick, or small ones that add up past that, goes
  into the session as a `clock_step`, in one write with the checkpoint
  before it, and one during a pause into its `tracking_gap`. A session ends
  by the clock that counts, so no step no event notes reaches its end.
- A session stays `Local` while its noted steps move its clock by
  `CLOCK_OFFSET_MAX_MS` or less in all, a limit its start names, and a
  monotonic clock that runs ahead of the clock that counts through sleep
  flags it. The chain check repeats that judgement from the events of a
  session whose start names the limit (`integrity/clock_steps.rs`). A flag
  of an older clock check stays (`EarlierClockCheck`).
- A PC session pins where it began on the PC's own timeline in its start
  (`timeline::Place`), and its checkpoints, `clock_step` and
  `tracking_gap` events carry the reading too, none where the clock or the
  id of the machine does not read. The start and the machine are keyed
  hashes (`timeline::boot_key`, `timeline::machine_key`), so the name the
  system gives a start never leaves the PC.
