Rules for `apps/desktop/src-tauri/src/platform/`, activity on each platform, the window in front, quit signals and the end of a login session. They add to `apps/desktop/src-tauri/AGENTS.md`, `apps/desktop/AGENTS.md` and the root `AGENTS.md`.

## Activity

- Windows reads the window in front and idle time through Win32, macOS
  through AppKit and Quartz, which ask for no permission, and Linux through
  x11rb (XWayland included, which sees only X11 windows and their input),
  idle time by XInput2 raw events or else the screensaver extension. On
  Wayland idle time comes from GNOME's idle monitor over D-Bus, else from
  the input idle notifications of `ext-idle-notify` on other desktops, and
  only where neither answers from XWayland, which then only bounds it. A
  CPU heuristic is the fallback.
- Controllers count as activity: XInput and Raw Input HID reports of
  Generic Desktop's controller usages on Windows, evdev on Linux, and
  GameController's extended gamepads on macOS, read on the main queue only
  (`platform/controller/`). Never open keyboards or mice directly.
- The process list leaves out what other people run on the PC: on Windows
  the programs of another login session, whose id only the whole list tells
  without opening them, and elsewhere those of another user but root.

## Window in front

- On Wayland the compositor names the window in front where it can
  (`platform/front/`), over the IPC sockets of Hyprland 0.40 and later,
  Sway and niri. Only the pid is kept. Sockets come from
  `$XDG_RUNTIME_DIR` only, never `/tmp`, which has to be the user's alone.
  The compositor decides, as `_NET_ACTIVE_WINDOW` stays stale on several
  of them, and the X server only for X11 windows whose process the
  compositor does not name itself, as niri names xwayland-satellite.
  Before its first report the focus is unknown (`Focus::Pending`), not the
  X server's window, which the compositor may have left, unless readers
  keep ending without a report. The engine's rules are the same for every
  source.
- KWin names it through a script loaded at runtime over D-Bus that calls
  back with the pid. The script lies in `$XDG_RUNTIME_DIR` until it
  reported. A call counts only from the owner of `org.kde.KWin` and with
  the token of the script the reader wrote, as every KWin script calls
  from that name. KWin before Plasma 6.4 names an X11 window's own claim of
  its process, so the X server goes first for it.
- On Wayland the X server's window in front counts only where the window
  manager lists it as a client (`_NET_CLIENT_LIST`), as KWin since 6.5 and
  wlroots since 0.20 point it at a window of their own while a Wayland
  window has the focus.
- On Linux a session whose lock screen is up, by logind's `LockedHint`
  (`front/lock.rs`), shows nothing in front, as the window manager may
  still name the window before the lock screen.

## gamescope

- Where gamescope runs the session, as in the Steam Deck's Game Mode, its
  atoms on the root of `DISPLAY` name what has the focus
  (`platform/gamescope.rs`): the focus window, the display it lives on and
  the Steam app ids of the window with input focus and of the one shown. A
  game counts in front only while both app ids agree, so Steam's menus over
  a game count as a switch away, and a native Wayland window leaves the
  focus unknown. Idle time comes from `XInput2` raw events on the displays
  gamescope focused and stays `AtMost` until a Steam Deck shows they see
  every input.

## Quit and session end

- On Linux and a Mac SIGTERM, SIGHUP and SIGINT quit Vaultime as the
  tray's Quit does (`platform/quit_signals.rs`), so a logout or a shutdown
  of Linux and a `kill` close the running sessions. A start catches them
  first thing, on Linux right after `run_from_copy`, Game Mode's too
  (`desktop::catch_quit_signals`), and a start that execs
  its copy holds them back from its mark on through the exec
  (`quit_signals::hold_back`) until the copy's program catches them. One
  that comes before the core is up, as during the wait for Game Mode or
  for the lock or the boot, ends it as an end decided before the core
  opens: `copy_works`, then the signal's own end. Once the core is up the
  setup hands them the quit (`quit_signals::quit_with`), the desktop's as
  it starts the tracker and manages it, so a signal meanwhile waits and the
  quit closes what it tracks, and Game Mode's runner first thing. The same
  signal again ends it at once.
- On Linux Vaultime hears the end of the login session before it comes
  (`platform/session_end/`), silently: no inhibitor, nothing shown and no
  interaction asked for. On gnome-session's client interface on the
  session bus Vaultime registers, answers `QueryEndSession` within
  `SESSION_END_CHECKPOINT_WAIT` after a fresh checkpoint
  (`TrackingEngine::checkpoint`), as a logout called off must not split a
  session and gnome-session lists a client that answers after a second as
  not responding, and at `EndSession` closes the sessions and holds
  tracking (`close_sessions`), also through a restore that ends after, so
  no tick opens a session before the quit, answers within
  `SESSION_END_CLOSE_WAIT` and quits. Only a notice of the owner of
  gnome-session's name counts, on the client's path, MATE's sent to the
  client's name alone.
- Where no gnome-session takes Vaultime, it speaks the X session
  management protocol of `SESSION_MANAGER` through libSM and libICE loaded
  at runtime (`dlopen`, no link dependency): nothing ever asks to interact,
  and the restart style hint is `SmRestartNever`, so a restored session
  never starts a second Vaultime. libICE and libSM end the process on a
  failed connection or an error of the protocol unless a handler of the
  app's own takes their place, which Vaultime sets before it connects, and
  only one thread uses them.
- Every shutdown through logind, from any desktop and from Game Mode,
  waits for the close: Vaultime holds logind's delay lock on the system
  bus (`session_end/logind.rs`, `Inhibit("shutdown", ..., "delay")`, never
  a block lock), closes the sessions and holds tracking at
  `PrepareForShutdown(true)`, which comes before systemd's SIGTERM, then
  lets go of the lock, and at `PrepareForShutdown(false)` after it, a
  shutdown that did not happen, takes a new lock and lets go of the hold
  (`TrackingEngine::go_on`), so tracking goes on unless a restore pauses
  it. Only a signal of the owner of logind's name counts.

## Tests

- Tests run the compositor readers against fake sockets and never reach
  the desktop's compositor but in the one run by hand (`REACH_DESKTOP`).
- The tests run a fake KWin, gnome-session and logind, each on a
  `dbus-daemon` of its own.
- gamescope's tests start X servers of their own (Xvfb), and a fake X
  session manager runs through libSM's own side. Both are ignored tests,
  which the Linux check runs with `--ignored`.
