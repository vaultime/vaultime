---
paths:
  - "apps/desktop/src-tauri/src/tracking/**"
  - "apps/desktop/src-tauri/src/platform/**"
  - "apps/desktop/src-tauri/src/discovery/**"
  - "apps/desktop/src-tauri/src/desktop.rs"
  - "apps/desktop/src-tauri/src/game_mode/**"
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
  window. The setup takes the lock before anything shows, waiting up to
  `CORE_LOCK_QUIT_WAIT_SECS` (`core_lock::wait_for`), as the plugin let the
  start through, so a Vaultime that holds the lock quits, and a second
  start ends, in front with a message, from the login item silently. On
  Linux a desktop start takes it before Tauri builds, unless a desktop
  Vaultime owns the bus name, as the plugin hands a start to that one but
  fails on the name of a Vaultime of Game Mode, and one that waits for the
  lock goes on as the plugin has it once a desktop Vaultime took the name
  meanwhile. Game Mode takes it in `game_mode::run` before the bus name,
  so a desktop start that holds it finds no Vaultime of Game Mode there,
  and ends with `GAME_MODE_EXIT_ALREADY_RUNNING`. A desktop quit lets go
  of the plugin's name first (`tauri_plugin_single_instance::destroy`),
  so a start meanwhile waits for the lock instead of being handed to a
  Vaultime that ends. On Linux a start waits up to
  `CORE_LOCK_QUIT_WAIT_SECS` while the lock is held and the name free on
  the session bus, and `CORE_LOCK_WAIT_SECS` without one
  (`game_mode::lock_wait`). A debug build shares the identifier, so the
  plugin hands its start to an installed Vaultime that runs, and the other
  way round. The phone takes the same lock through `core_lock::take`.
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
  own mount, as any program started from another AppImage inherits both.
  Any program of the account may change the file, so the docs for plugin
  authors forbid a plugin that runs as root.
- A notice to quit, the tray's Quit or a signal, first lets go of the
  single instance name, as `RunEvent::Exit` does, so a start meanwhile
  waits for the lock instead of being handed to the Vaultime that quits
  (`in_quit_order` and its test hold the order). Then it closes the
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
  running sessions. The same signal again ends it at once. The AppImage's
  runtime unmounts its squashfs on the same SIGTERM, which systemd sends
  to the whole scope, so there a quit may fault on code not yet read in.
  Accepted and said in the docs: only the runtime could keep the mount.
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
