// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The signals that ask Vaultime to quit on Linux and a Mac: SIGTERM, which
//! Linux sends at a shutdown and when it ends a login session, SIGHUP, which
//! it sends right after to the programs of a login session, and SIGINT from
//! a terminal. A Mac asks an app to quit by an event of its own at a logout
//! and from Activity Monitor, so there they come from a terminal or a
//! script. Left to their default, each one ends Vaultime at once, and the
//! next start closes the running sessions as Recovered. So a start catches
//! them first thing, see `watch`, and quits at one once it runs, see
//! `quit_with`.

use std::io::{self, Read};
use std::os::fd::IntoRawFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Mutex, PoisonError};
use std::thread;

use log::{info, warn};

/// The signals that ask Vaultime to quit.
pub const QUIT_SIGNALS: [libc::c_int; 3] = [libc::SIGTERM, libc::SIGHUP, libc::SIGINT];

/// The end of a socket pair the handler writes each signal to, which the
/// watcher reads.
static WAKE: AtomicI32 = AtomicI32::new(-1);

/// How the handler sends, so a watcher that ended raises no SIGPIPE. A Mac
/// has no such flag, and Rust ignores SIGPIPE in the whole process.
#[cfg(target_os = "linux")]
const SEND_FLAGS: libc::c_int = libc::MSG_NOSIGNAL;
#[cfg(target_os = "macos")]
const SEND_FLAGS: libc::c_int = 0;

/// Whether `watch` ran.
static WATCHING: AtomicBool = AtomicBool::new(false);

/// Whether `watch` caught the quit signals.
static CAUGHT: AtomicBool = AtomicBool::new(false);

/// The quit the first signal hands over to once Vaultime runs, see
/// `quit_with`.
static ON_QUIT: Mutex<Option<Box<dyn FnOnce() + Send>>> = Mutex::new(None);

/// Catches the quit signals on a thread of its own from now on, so none
/// ends Vaultime at once. The first one quits it as `quit_with` set, and
/// before that it calls `early` with the signal and ends Vaultime as the
/// signal does by default, so `early` does what an end Vaultime decides
/// does, as no sessions run yet. It waits for a `quit_with` under way.
/// From then on the others wait for the quit, and the same signal once more
/// insists, as a second Ctrl+C does, and ends Vaultime at once. A signal
/// the process started out ignoring, as under `nohup`, stays ignored. A
/// second call does nothing. Signals `hold_back` kept waiting come once they
/// are caught, also where that fails, then as by default.
pub fn watch(early: impl FnOnce(libc::c_int) + Send + 'static) -> io::Result<()> {
    if WATCHING.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    let caught = catch(early);
    let let_through = mask(libc::SIG_UNBLOCK);
    caught.and(let_through)
}

/// Keeps the signals to quit waiting on this thread, and through an exec
/// in the program it runs, until `watch` catches them there, as a start
/// does from the mark it leaves in its copy of the `AppImage` on, see
/// `appimage`. Calls only what a hook before an exec may call.
#[cfg(any(target_os = "linux", test))]
pub fn hold_back() -> io::Result<()> {
    mask(libc::SIG_BLOCK)
}

/// Blocks or lets through, by `how`, the signals to quit on this thread,
/// with what a hook before an exec may call alone.
fn mask(how: libc::c_int) -> io::Result<()> {
    // SAFETY: an all zero set is a valid one, which the calls fill and read
    // while it lives, and the calls are safe in a hook before an exec.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&raw mut set);
        for signal in QUIT_SIGNALS {
            libc::sigaddset(&raw mut set, signal);
        }
        match libc::pthread_sigmask(how, &raw const set, std::ptr::null_mut()) {
            0 => Ok(()),
            failed => Err(io::Error::from_raw_os_error(failed)),
        }
    }
}

/// What `watch` does on its first call.
fn catch(early: impl FnOnce(libc::c_int) + Send + 'static) -> io::Result<()> {
    let (mut reader, writer) = UnixStream::pair()?;
    // The handler never waits on a full buffer, which drops a signal instead.
    writer.set_nonblocking(true)?;
    WAKE.store(writer.into_raw_fd(), Ordering::SeqCst);
    thread::Builder::new()
        .name("vaultime-quit-signal".into())
        .spawn(move || {
            let mut early = Some(early);
            let mut first = None;
            let mut signal = [0_u8; 1];
            while reader.read_exact(&mut signal).is_ok() {
                let number = libc::c_int::from(signal[0]);
                match first {
                    None => {
                        first = Some(signal[0]);
                        // Held to the end before Vaultime runs, so nothing
                        // starts that a quit would have to close.
                        let mut handed = ON_QUIT.lock().unwrap_or_else(PoisonError::into_inner);
                        if let Some(on_quit) = handed.take() {
                            drop(handed);
                            info!("signal {number} asks Vaultime to quit");
                            on_quit();
                        } else {
                            if let Some(early) = early.take() {
                                early(number);
                            }
                            end_as(number);
                        }
                    }
                    Some(first) if first == signal[0] => end_at_once(number),
                    // Another one, as SIGHUP right after SIGTERM, waits for
                    // the quit.
                    Some(_) => {}
                }
            }
        })?;
    for signal in QUIT_SIGNALS {
        handle(signal)?;
    }
    CAUGHT.store(true, Ordering::SeqCst);
    Ok(())
}

/// Runs `up`, which starts what a quit has to close, and hands the first
/// quit signal from then on to `on_quit`, which quits Vaultime, see
/// `watch`. A signal that comes while `up` runs waits for it, so `on_quit`
/// reaches all it started. Returns what `up` returns.
pub fn quit_with<T>(up: impl FnOnce() -> T, on_quit: impl FnOnce() + Send + 'static) -> T {
    let mut handed = ON_QUIT.lock().unwrap_or_else(PoisonError::into_inner);
    let started = up();
    *handed = Some(Box::new(on_quit));
    drop(handed);
    if !CAUGHT.load(Ordering::SeqCst) {
        warn!(
            "the signals to quit are not caught, so a logout or a shutdown would leave the running sessions to recover"
        );
    }
    started
}

/// Ends Vaultime as `signal` does by default, without closing its sessions,
/// as it came again.
fn end_at_once(signal: libc::c_int) {
    warn!("signal {signal} came again, so Vaultime ends at once");
    end_as(signal);
}

/// Ends Vaultime as `signal` does by default, also on a thread that holds
/// it back, as the watcher does that started while `hold_back` held.
fn end_as(signal: libc::c_int) {
    // SAFETY: puts back the default of a quit signal, which ends the process
    // once this thread lets it through, on a set that lives through the
    // calls.
    unsafe {
        libc::signal(signal, libc::SIG_DFL);
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&raw mut set);
        libc::sigaddset(&raw mut set, signal);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &raw const set, std::ptr::null_mut());
        libc::raise(signal);
    }
}

/// Hands `signal` to `on_signal` unless the process ignores it.
fn handle(signal: libc::c_int) -> io::Result<()> {
    // SAFETY: an all zero `sigaction` is a valid one, which the call fills.
    let mut before: libc::sigaction = unsafe { std::mem::zeroed() };
    // SAFETY: only reads how the signal is handled, into `before`.
    if unsafe { libc::sigaction(signal, std::ptr::null(), &raw mut before) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if before.sa_sigaction == libc::SIG_IGN {
        return Ok(());
    }
    // SAFETY: as above.
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
    // A call the signal interrupts in another thread goes on, so none of
    // them fails for it.
    action.sa_flags = libc::SA_RESTART;
    // SAFETY: empties the mask of `action`, which lives through the calls,
    // and `on_signal` does only what a handler may.
    unsafe {
        libc::sigemptyset(&raw mut action.sa_mask);
        if libc::sigaction(signal, &raw const action, std::ptr::null_mut()) != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Passes the signal to the watcher, with what a handler may call alone.
extern "C" fn on_signal(signal: libc::c_int) {
    let byte = u8::try_from(signal).unwrap_or(u8::MAX);
    // SAFETY: `send` is safe in a handler and raises no SIGPIPE, and errno
    // goes back as it was for the code the signal interrupted. A send that
    // fails drops the signal.
    unsafe {
        #[cfg(target_os = "linux")]
        let errno = libc::__errno_location();
        #[cfg(target_os = "macos")]
        let errno = libc::__error();
        let before = *errno;
        libc::send(
            WAKE.load(Ordering::Relaxed),
            (&raw const byte).cast(),
            1,
            SEND_FLAGS,
        );
        *errno = before;
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::process::ExitStatusExt;
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::constants::POLL_INTERVAL;
    use crate::db::connection::Database;
    use crate::db::models::CreateGame;
    use crate::db::repo::{devices, games, sessions};
    use crate::test_support::scratch;
    use crate::tracking::engine::TrackingEngine;

    /// The database of a copy of this test that tracks until a signal.
    const CHILD_DATABASE: &str = "VAULTIME_QUIT_SIGNAL_DATABASE";
    /// Set in a copy of this test whose quit never ends.
    const CHILD_STUCK: &str = "VAULTIME_QUIT_SIGNAL_STUCK";
    /// Set in a copy of this test that catches the signals and never runs.
    const CHILD_EARLY: &str = "VAULTIME_QUIT_SIGNAL_EARLY";
    /// What a copy prints as a signal ends it before it runs, with the
    /// signal after it.
    const ENDING: &str = "ends before it runs:";
    /// Set in a copy of this test that gets a signal while it holds the
    /// signals back, as a start through the exec of its copy.
    const CHILD_HELD: &str = "VAULTIME_QUIT_SIGNAL_HELD";
    /// What that copy prints once the signal waits.
    const WAITS: &str = "the signal waits";
    /// Set in a copy of this test that gets a signal while its setup starts
    /// what a quit closes.
    const CHILD_SETUP: &str = "VAULTIME_QUIT_SIGNAL_SETUP";
    /// What that copy prints once what it started is in place.
    const STARTED: &str = "started";
    /// What it prints once its quit came.
    const QUIT: &str = "quit";
    /// How long that copy gives the signal to reach its watcher.
    const SIGNAL_SETTLES: Duration = Duration::from_millis(100);
    /// What that copy prints once its quit began.
    const QUITTING: &str = "quitting";
    /// What a copy prints once it waits for signals.
    const READY: &str = "session runs";
    /// How that copy ends when its session did not close as a quit closes it.
    const NOT_CLOSED: i32 = 2;
    /// The PC tests act as.
    const PC: &str = "test-pc";

    /// Catches the signals as a start does first thing and hands them
    /// `on_quit` once it runs, as the setup does.
    fn quit_at_signal(on_quit: impl FnOnce() + Send + 'static) {
        watch(|signal| println!("{ENDING} {signal}")).unwrap();
        quit_with(|| (), on_quit);
    }

    /// Tracks this test binary as a game, as the app does, and once a
    /// signal comes, stops the tracker and ends, with `NOT_CLOSED` when its
    /// session did not close cleanly and Local. Only this copy holds the key
    /// that signed it, which its trust label needs.
    fn track_until_signal(path: &Path) -> ! {
        let db = Arc::new(Database::open(path).unwrap());
        let engine = Arc::new(TrackingEngine::start(
            Arc::clone(&db),
            Arc::default(),
            Arc::default(),
            Arc::default(),
        ));
        let (quitting, closing) = (Arc::clone(&engine), Arc::clone(&db));
        quit_at_signal(move || {
            quitting.shutdown();
            let closed = sessions::list_all_sessions(&closing).unwrap();
            let clean = closed.len() == 1
                && closed[0].closed_cleanly
                && closed[0].integrity_status == crate::integrity::STATUS_LOCAL;
            std::process::exit(if clean { 0 } else { NOT_CLOSED });
        });
        let deadline = Instant::now() + POLL_INTERVAL;
        while sessions::get_active_sessions(&db, PC).unwrap().is_empty() {
            assert!(Instant::now() < deadline, "no session started");
            thread::sleep(Duration::from_millis(20));
        }
        println!("{READY}");
        thread::sleep(POLL_INTERVAL * 4);
        panic!("no signal came");
    }

    /// Waits for signals with a quit that never ends, as one that hangs.
    fn quit_without_end() -> ! {
        quit_at_signal(|| println!("{QUITTING}"));
        println!("{READY}");
        thread::sleep(POLL_INTERVAL * 4);
        panic!("no signal ended it");
    }

    /// Catches the signals as a start does first thing, then starts what a
    /// quit closes once the test says a signal came, as one in the middle of
    /// the setup. Its quit ends with `NOT_CLOSED` when it found nothing
    /// started.
    fn signal_in_setup() -> ! {
        watch(|signal| println!("{ENDING} {signal}")).unwrap();
        let started = Arc::new(AtomicBool::new(false));
        let reached = Arc::clone(&started);
        quit_with(
            || {
                println!("{READY}");
                let mut line = String::new();
                std::io::stdin().read_line(&mut line).unwrap();
                thread::sleep(SIGNAL_SETTLES);
                started.store(true, Ordering::SeqCst);
                println!("{STARTED}");
            },
            move || {
                println!("{QUIT}");
                let found = reached.load(Ordering::SeqCst);
                std::process::exit(if found { 0 } else { NOT_CLOSED });
            },
        );
        thread::sleep(POLL_INTERVAL * 4);
        panic!("no signal quit it");
    }

    /// A copy of the test `name` of this binary, with `variable` set to
    /// `value`.
    fn copy_of(name: &str, variable: &str, value: &std::ffi::OsStr) -> std::process::Child {
        let name = format!("{}::{name}", module_path!());
        let name = name.split_once("::").unwrap().1;
        Command::new(std::env::current_exe().unwrap())
            .args([name, "--exact", "--nocapture", "--test-threads=1"])
            .env(variable, value)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap()
    }

    /// Reads `lines` until one ends in `wanted`.
    fn wait_for_line(lines: &mut impl Iterator<Item = String>, wanted: &str) {
        assert!(
            lines.any(|line| line.ends_with(wanted)),
            "the copy never printed {wanted}"
        );
    }

    #[test]
    fn same_signal_twice_ends() {
        if std::env::var_os(CHILD_STUCK).is_some() {
            quit_without_end();
        }
        let mut child = copy_of("same_signal_twice_ends", CHILD_STUCK, "1".as_ref());
        let mut lines = BufReader::new(child.stdout.take().unwrap())
            .lines()
            .map_while(Result::ok);
        wait_for_line(&mut lines, READY);
        let pid = libc::pid_t::try_from(child.id()).unwrap();
        // SAFETY: signals a child of this test, which runs until it is reaped.
        let signal = |signal| assert_eq!(unsafe { libc::kill(pid, signal) }, 0);
        signal(libc::SIGTERM);
        wait_for_line(&mut lines, QUITTING);
        // SIGHUP right after SIGTERM, as the system sends at a logout, waits.
        signal(libc::SIGHUP);
        signal(libc::SIGTERM);
        let status = child.wait().unwrap();
        assert_eq!(status.signal(), Some(libc::SIGTERM));
    }

    /// Catches the signals as a start does first thing and waits, as for
    /// another Vaultime to end, never up.
    fn wait_before_up() -> ! {
        watch(|signal| println!("{ENDING} {signal}")).unwrap();
        println!("{READY}");
        thread::sleep(POLL_INTERVAL * 4);
        panic!("no signal ended it");
    }

    /// Holds the signals back, gets one, as a start may through the exec of
    /// its copy, and catches them.
    fn catch_held_back() -> ! {
        hold_back().unwrap();
        // SAFETY: signals this thread, which holds it back.
        assert_eq!(unsafe { libc::raise(libc::SIGTERM) }, 0);
        println!("{WAITS}");
        watch(|signal| println!("{ENDING} {signal}")).unwrap();
        thread::sleep(POLL_INTERVAL * 4);
        panic!("the signal never came");
    }

    #[test]
    fn held_back_signal_waits() {
        if std::env::var_os(CHILD_HELD).is_some() {
            catch_held_back();
        }
        let mut child = copy_of("held_back_signal_waits", CHILD_HELD, "1".as_ref());
        let mut lines = BufReader::new(child.stdout.take().unwrap())
            .lines()
            .map_while(Result::ok);
        wait_for_line(&mut lines, WAITS);
        // Once caught, as one that came before the start is up.
        wait_for_line(&mut lines, &format!("{ENDING} {}", libc::SIGTERM));
        let status = child.wait().unwrap();
        assert_eq!(status.signal(), Some(libc::SIGTERM));
    }

    #[test]
    fn early_signal_ends_start() {
        if std::env::var_os(CHILD_EARLY).is_some() {
            wait_before_up();
        }
        for signal in QUIT_SIGNALS {
            let mut child = copy_of("early_signal_ends_start", CHILD_EARLY, "1".as_ref());
            let mut lines = BufReader::new(child.stdout.take().unwrap())
                .lines()
                .map_while(Result::ok);
            wait_for_line(&mut lines, READY);
            let pid = libc::pid_t::try_from(child.id()).unwrap();
            // SAFETY: signals a child of this test, which runs until it is reaped.
            assert_eq!(unsafe { libc::kill(pid, signal) }, 0);
            // What an end it decides does, then the end the signal asked for.
            wait_for_line(&mut lines, &format!("{ENDING} {signal}"));
            let status = child.wait().unwrap();
            assert_eq!(status.signal(), Some(signal));
        }
    }

    #[test]
    fn signal_in_setup_waits() {
        if std::env::var_os(CHILD_SETUP).is_some() {
            signal_in_setup();
        }
        let mut child = copy_of("signal_in_setup_waits", CHILD_SETUP, "1".as_ref());
        let mut lines = BufReader::new(child.stdout.take().unwrap())
            .lines()
            .map_while(Result::ok);
        wait_for_line(&mut lines, READY);
        let pid = libc::pid_t::try_from(child.id()).unwrap();
        // SAFETY: signals a child of this test, which runs until it is reaped.
        assert_eq!(unsafe { libc::kill(pid, libc::SIGTERM) }, 0);
        writeln!(child.stdin.as_mut().unwrap()).unwrap();
        // The quit comes once the setup started all, and reaches it.
        wait_for_line(&mut lines, STARTED);
        wait_for_line(&mut lines, QUIT);
        let status = child.wait().unwrap();
        assert_eq!(status.signal(), None, "the signal ended it");
        assert!(status.success(), "{status}");
    }

    #[test]
    fn signals_close_sessions_cleanly() {
        if let Some(path) = std::env::var_os(CHILD_DATABASE) {
            track_until_signal(Path::new(&path));
        }
        let exe = std::env::current_exe().unwrap();
        let folders: Vec<_> = QUIT_SIGNALS.iter().map(|_| scratch("quit")).collect();
        let children: Vec<_> = folders
            .iter()
            .map(|folder| {
                std::fs::create_dir_all(folder).unwrap();
                let path = folder.join("vaultime.db");
                let db = Database::open(&path).unwrap();
                devices::ensure_device(&db, PC, "test", "0.1.0").unwrap();
                games::create_game(
                    &db,
                    &CreateGame {
                        title: "This test".into(),
                        executable_path: Some(exe.to_string_lossy().into_owned()),
                        install_folder: None,
                        launcher_source: None,
                    },
                )
                .unwrap();
                let child = copy_of(
                    "signals_close_sessions_cleanly",
                    CHILD_DATABASE,
                    path.as_os_str(),
                );
                (child, path)
            })
            .collect();
        for ((mut child, path), signal) in children.into_iter().zip(QUIT_SIGNALS) {
            let mut lines = BufReader::new(child.stdout.take().unwrap())
                .lines()
                .map_while(Result::ok);
            wait_for_line(&mut lines, READY);
            let pid = libc::pid_t::try_from(child.id()).unwrap();
            // SAFETY: signals a child of this test, which runs until it is reaped.
            assert_eq!(unsafe { libc::kill(pid, signal) }, 0);
            let status = child.wait().unwrap();
            assert_eq!(status.signal(), None, "signal {signal} ended it");
            assert!(status.success(), "signal {signal}: {status}");
            let db = Database::open(&path).unwrap();
            assert!(sessions::get_active_sessions(&db, PC).unwrap().is_empty());
        }
    }
}
