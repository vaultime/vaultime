// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The window in front as a Wayland compositor reports it, where one names
//! the process of a window: `KWin` through a script it runs for Vaultime, and
//! Hyprland, Sway and niri over their IPC sockets. One thread keeps what the
//! compositor last reported, the process alone and never a title.
//! GNOME, COSMIC, river and labwc name no process of a window to an app, so
//! there the X server of X11 apps answers alone, see `activity`.

mod hyprland;
mod kwin;
mod lines;
mod lock;
mod niri;
mod sway;

pub(crate) use lock::session_locked;

use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use log::{info, warn};

use crate::constants::{COMPOSITOR_RETRY_FIRST, COMPOSITOR_RETRY_MAX};
use crate::platform::activity::Focus;

/// The programs that serve X11 apps on Wayland, which some compositors name
/// as the process of every X11 window.
const X_SERVERS: [&str; 2] = ["Xwayland", "xwayland-satellite"];
/// What Linux adds to the program of a process whose file was replaced.
const REPLACED_SUFFIX: &str = " (deleted)";
/// The rights of others on a file.
const OTHERS_MODE: u32 = 0o077;

/// A compositor that names the process of the window in front.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Backend {
    KWin,
    Hyprland,
    Sway,
    Niri,
}

impl Backend {
    /// The compositor of this Wayland session, by the socket it named in the
    /// environment where that answers, as the environment may hold one of an
    /// earlier session, else `KWin` where it owns its name on the session bus.
    fn of_session() -> Option<Self> {
        std::env::var_os("WAYLAND_DISPLAY")?;
        let answers = |socket: io::Result<PathBuf>| {
            socket.is_ok_and(|socket| UnixStream::connect(socket).is_ok())
        };
        if answers(hyprland::folder().map(|folder| folder.join(hyprland::EVENTS))) {
            Some(Self::Hyprland)
        } else if answers(socket_in_runtime_dir(sway::SOCKET_VAR)) {
            Some(Self::Sway)
        } else if answers(socket_in_runtime_dir(niri::SOCKET_VAR)) {
            Some(Self::Niri)
        } else if kwin::runs() {
            Some(Self::KWin)
        } else {
            None
        }
    }

    /// Its label in diagnostics, `x11` telling that the X server answers
    /// for X11 windows besides.
    pub(crate) fn label(self, x11: bool) -> &'static str {
        match (self, x11) {
            (Self::KWin, true) => "x11+kwin_script",
            (Self::KWin, false) => "kwin_script",
            (Self::Hyprland, true) => "x11+hyprland_ipc",
            (Self::Hyprland, false) => "hyprland_ipc",
            (Self::Sway, true) => "x11+sway_ipc",
            (Self::Sway, false) => "sway_ipc",
            (Self::Niri, true) => "x11+niri_ipc",
            (Self::Niri, false) => "niri_ipc",
        }
    }

    /// Reads what the compositor reports into `shared` until the connection
    /// to it ends.
    fn read(self, shared: &Arc<Shared>) -> io::Result<()> {
        match self {
            Self::KWin => kwin::read(shared),
            Self::Hyprland => hyprland::read(&hyprland::folder()?, shared),
            Self::Sway => sway::read(&socket_in_runtime_dir(sway::SOCKET_VAR)?, shared),
            Self::Niri => niri::read(&socket_in_runtime_dir(niri::SOCKET_VAR)?, shared),
        }
    }
}

impl std::fmt::Display for Backend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::KWin => "KWin",
            Self::Hyprland => "Hyprland",
            Self::Sway => "Sway",
            Self::Niri => "niri",
        })
    }
}

/// What one reader thread heard, which the tracker reads.
pub(super) struct Shared {
    backend: Backend,
    /// How many readers before this one ended in a row without a report.
    failures: u32,
    /// When the thread ended.
    ended_at: OnceLock<Instant>,
    /// What the compositor reported last, None before its first report.
    focus: Mutex<Option<Focus>>,
    /// False once the thread ended.
    running: AtomicBool,
    /// Undoes what the reader set up in the compositor, once Vaultime quits.
    undo: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Shared {
    fn new(backend: Backend) -> Self {
        Self {
            backend,
            failures: 0,
            ended_at: OnceLock::new(),
            focus: Mutex::new(None),
            running: AtomicBool::new(true),
            undo: Mutex::new(None),
        }
    }

    /// Notes what the compositor reports now.
    pub(super) fn report(&self, focus: Focus) {
        let first = self
            .focus
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(focus)
            .is_none();
        if first {
            info!("reading the window in front from {}", self.backend);
            REPORTED.store(true, Ordering::Relaxed);
            STARTS_FAILING.store(false, Ordering::Relaxed);
        }
    }

    /// What the compositor reported last, None before its first report and
    /// once the reader ended.
    pub(super) fn focus(&self) -> Option<Focus> {
        if !self.running.load(Ordering::SeqCst) {
            return None;
        }
        *self.focus.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A reader of `backend` that follows `before`, which ended.
    fn after(backend: Backend, before: Option<&Self>) -> Self {
        let failures = before
            .filter(|before| !before.has_reported())
            .map_or(0, |before| before.failures.saturating_add(1));
        Self {
            failures,
            ..Self::new(backend)
        }
    }

    /// Whether a reader may follow this one, which ended: at once after
    /// one that reported, else once the wait for those that ended in a row
    /// without a report ran out by `now`.
    fn may_restart(&self, now: Instant) -> bool {
        self.has_reported()
            || self
                .ended_at
                .get()
                .is_none_or(|&ended| now >= ended + retry_wait(self.failures.saturating_add(1)))
    }

    fn has_reported(&self) -> bool {
        self.focus
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// Keeps `undo` for when Vaultime quits.
    pub(super) fn undo_on_quit(&self, undo: impl FnOnce() + Send + 'static) {
        *self.undo.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(undo));
    }

    /// Notes that the thread ended.
    pub(super) fn end(&self) {
        let _ = self.ended_at.set(Instant::now());
        self.running.store(false, Ordering::SeqCst);
    }
}

/// Whether a reader of this session reported once.
static REPORTED: AtomicBool = AtomicBool::new(false);
/// Whether a reader ended without a report since one last reported, so a
/// compositor that keeps refusing is logged once, and the X server answers
/// alone while it refuses.
static STARTS_FAILING: AtomicBool = AtomicBool::new(false);
/// The reader of this session.
static READER: Mutex<Option<Arc<Shared>>> = Mutex::new(None);

/// Whether tests reach the compositor of the desktop they run on, which only
/// a test run by hand there asks for, so no other test talks to it or
/// changes what a Vaultime running there reads.
#[cfg(test)]
pub(crate) static REACH_DESKTOP: AtomicBool = AtomicBool::new(false);

fn backend() -> Option<Backend> {
    static BACKEND: OnceLock<Option<Backend>> = OnceLock::new();
    #[cfg(test)]
    if !REACH_DESKTOP.load(Ordering::SeqCst) {
        return None;
    }
    *BACKEND.get_or_init(Backend::of_session)
}

/// What the compositor of this session reported last, `Pending` before a
/// reader's first report, and None where no reader fits and while the
/// compositor refuses one. A reader that ended is started anew, as after the
/// compositor dropped the connection, after a growing wait where the ones
/// before ended without a report.
pub(crate) fn focus() -> Option<Focus> {
    let backend = backend()?;
    let mut reader = READER.lock().unwrap_or_else(PoisonError::into_inner);
    let restart = reader.as_ref().is_none_or(|current| {
        !current.running.load(Ordering::SeqCst) && current.may_restart(Instant::now())
    });
    if restart {
        let next = start(backend, reader.as_deref());
        *reader = Some(next);
    }
    let current = reader.as_ref()?;
    current.focus().or_else(|| {
        (current.running.load(Ordering::SeqCst) && !STARTS_FAILING.load(Ordering::Relaxed))
            .then_some(Focus::Pending)
    })
}

/// The wait before a reader starts after `failed` readers ended in a row
/// without a report.
fn retry_wait(failed: u32) -> Duration {
    let doublings = failed.saturating_sub(1).min(u32::BITS - 1);
    COMPOSITOR_RETRY_FIRST
        .saturating_mul(1 << doublings)
        .min(COMPOSITOR_RETRY_MAX)
}

/// The compositor whose reader reported once in this session.
pub(crate) fn reporting() -> Option<Backend> {
    REPORTED.load(Ordering::Relaxed).then(backend).flatten()
}

/// Undoes what the reader set up in the compositor, as Vaultime quits.
pub(crate) fn stop() {
    let reader = READER.lock().unwrap_or_else(PoisonError::into_inner).take();
    let undo = reader.and_then(|reader| {
        reader
            .undo
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    });
    if let Some(undo) = undo {
        undo();
    }
}

/// Starts a thread that reads what `backend` reports, after `before`.
fn start(backend: Backend, before: Option<&Shared>) -> Arc<Shared> {
    let shared = Arc::new(Shared::after(backend, before));
    let reader = Arc::clone(&shared);
    let started = thread::Builder::new()
        .name("vaultime-front".into())
        .spawn(move || {
            let ended = reader.read_until_end();
            // Noted before the end, so no tick takes a refusing compositor
            // for one that is about to report.
            if reader.has_reported() {
                warn!("lost the window in front from {backend}: {ended}");
            } else if !STARTS_FAILING.swap(true, Ordering::Relaxed) {
                info!("{backend} reports no window in front: {ended}");
            }
            reader.end();
        });
    if started.is_err() {
        shared.end();
    }
    shared
}

impl Shared {
    /// Reads until the connection ends, and why it did.
    fn read_until_end(self: &Arc<Self>) -> io::Error {
        match self.backend.read(self) {
            Ok(()) => io::Error::new(io::ErrorKind::UnexpectedEof, "the connection ended"),
            Err(error) => error,
        }
    }
}

/// Whether process `pid` serves X11 apps on Wayland.
pub(crate) fn is_x_server(pid: u32) -> bool {
    std::fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|program| {
        program.file_name().is_some_and(|name| {
            let name = name.to_string_lossy();
            let name = name.strip_suffix(REPLACED_SUFFIX).unwrap_or(&name);
            X_SERVERS.contains(&name)
        })
    })
}

/// The folder of the session's sockets, which only its user may enter.
fn runtime_dir() -> io::Result<PathBuf> {
    let folder = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|folder| folder.is_absolute())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "XDG_RUNTIME_DIR is not set"))?;
    own_folder(&folder)?;
    Ok(folder)
}

/// Fails unless `folder` is a folder of this user's that others may not
/// enter, and no link to one.
fn own_folder(folder: &Path) -> io::Result<()> {
    let held = std::fs::symlink_metadata(folder)?;
    // SAFETY: getuid has no preconditions and cannot fail.
    let me = unsafe { libc::getuid() };
    if !held.is_dir() || held.uid() != me || held.permissions().mode() & OTHERS_MODE != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} is not this user's alone", folder.display()),
        ));
    }
    Ok(())
}

/// The socket the environment variable `name` names, which has to lie in
/// the session's own folder, never in a shared one like `/tmp`.
fn socket_in_runtime_dir(name: &str) -> io::Result<PathBuf> {
    let socket =
        PathBuf::from(std::env::var_os(name).ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, format!("{name} is not set"))
        })?);
    let runtime = runtime_dir()?;
    if !within(&socket, &runtime) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{name} names a socket outside XDG_RUNTIME_DIR"),
        ));
    }
    Ok(socket)
}

/// Whether `path` lies in `folder` without stepping out of it.
fn within(path: &Path, folder: &Path) -> bool {
    path.strip_prefix(folder).is_ok_and(|rest| {
        rest.components().next().is_some()
            && rest
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
    })
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use zbus::blocking::Connection;

    use super::*;
    use crate::test_support::{Scratch, scratch};

    /// How long a test waits for a reader to take in what it was sent.
    const WAIT: Duration = Duration::from_secs(5);
    /// How long a call on a test's bus may take.
    const CALL_TIMEOUT: Duration = Duration::from_secs(2);

    /// A bus of the test's own, as the session's or the system's would let
    /// the test reach the desktop it runs on.
    pub(super) struct Bus {
        daemon: Child,
        address: String,
        _folder: Scratch,
    }

    impl Bus {
        pub(super) fn start() -> Self {
            let folder = scratch("bus");
            std::fs::create_dir_all(&folder).unwrap();
            let mut daemon = Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address=1"])
                .arg(format!(
                    "--address=unix:path={}",
                    folder.join("bus").display()
                ))
                .stdout(Stdio::piped())
                .spawn()
                .expect("dbus-daemon runs the test's bus");
            let mut address = String::new();
            BufReader::new(daemon.stdout.take().unwrap())
                .read_line(&mut address)
                .unwrap();
            Self {
                daemon,
                address: address.trim().to_owned(),
                _folder: folder,
            }
        }

        pub(super) fn address(&self) -> &str {
            &self.address
        }

        pub(super) fn connect(&self) -> Connection {
            zbus::blocking::connection::Builder::address(self.address())
                .unwrap()
                .method_timeout(CALL_TIMEOUT)
                .build()
                .unwrap()
        }
    }

    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.daemon.kill();
            let _ = self.daemon.wait();
        }
    }

    /// Waits until `done` holds, failing after `WAIT`.
    pub(super) fn wait_for(done: impl Fn() -> bool) {
        let deadline = Instant::now() + WAIT;
        while !done() {
            assert!(Instant::now() < deadline, "the reader did not take it in");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn sockets_stay_in_runtime_dir() {
        let runtime = Path::new("/run/user/1000");
        assert!(within(Path::new("/run/user/1000/sway-ipc.sock"), runtime));
        assert!(within(
            Path::new("/run/user/1000/hypr/abc/.socket.sock"),
            runtime
        ));
        assert!(!within(Path::new("/tmp/sway-ipc.sock"), runtime));
        assert!(!within(
            Path::new("/run/user/1000/../1001/sway.sock"),
            runtime
        ));
        assert!(!within(runtime, runtime));
        assert!(!within(Path::new("/run/user/10000/sway.sock"), runtime));
    }

    #[test]
    fn shared_folders_are_refused() {
        // The temporary folder of the system is everyone's.
        assert!(own_folder(Path::new("/tmp")).is_err());
        let folder = crate::test_support::scratch("own");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        own_folder(&folder).unwrap();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(own_folder(&folder).is_err());
    }

    #[test]
    fn spots_x_server_process() {
        // This test's own process serves no X11 apps, and pid 0 is none.
        assert!(!is_x_server(std::process::id()));
        assert!(!is_x_server(0));
    }

    #[test]
    fn ended_reader_tells_nothing() {
        let shared = Shared::new(Backend::Sway);
        assert_eq!(shared.focus(), None, "nothing before the first report");
        shared.report(Focus::Nothing);
        assert_eq!(shared.focus(), Some(Focus::Nothing));
        shared.end();
        assert_eq!(shared.focus(), None);
    }

    #[test]
    fn failing_readers_back_off() {
        assert_eq!(retry_wait(1), COMPOSITOR_RETRY_FIRST);
        assert_eq!(retry_wait(2), COMPOSITOR_RETRY_FIRST * 2);
        assert_eq!(retry_wait(u32::MAX), COMPOSITOR_RETRY_MAX);
        let failed = Shared::new(Backend::Sway);
        failed.end();
        let now = Instant::now();
        assert!(!failed.may_restart(now));
        assert!(failed.may_restart(now + COMPOSITOR_RETRY_FIRST));
        let again = Shared::after(Backend::Sway, Some(&failed));
        again.end();
        let now = Instant::now();
        assert!(!again.may_restart(now + COMPOSITOR_RETRY_FIRST));
        assert!(again.may_restart(now + COMPOSITOR_RETRY_FIRST * 2));
        // One that reported is followed at once, and counts afresh.
        let reported = Shared::after(Backend::Sway, Some(&again));
        reported.report(Focus::Nothing);
        reported.end();
        assert!(reported.may_restart(Instant::now()));
        assert_eq!(Shared::after(Backend::Sway, Some(&reported)).failures, 0);
    }

    #[test]
    fn labels_name_both_sources() {
        assert_eq!(Backend::KWin.label(true), "x11+kwin_script");
        assert_eq!(Backend::Niri.label(false), "niri_ipc");
    }
}
