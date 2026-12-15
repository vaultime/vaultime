// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The signals that ask Vaultime to quit on Linux: SIGTERM, which the
//! system sends at a shutdown and when it ends a login session, SIGHUP,
//! which it sends right after to the programs of a login session, and
//! SIGINT from a terminal. Left to their default, each one ends Vaultime at
//! once, and the next start closes the running sessions as Recovered.

use std::io::{self, Read};
use std::os::fd::IntoRawFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::thread;

use log::{info, warn};

/// The signals that ask Vaultime to quit.
pub const QUIT_SIGNALS: [libc::c_int; 3] = [libc::SIGTERM, libc::SIGHUP, libc::SIGINT];

/// The end of a socket pair the handler writes each signal to, which the
/// watcher reads.
static WAKE: AtomicI32 = AtomicI32::new(-1);

/// Whether `watch` ran.
static WATCHING: AtomicBool = AtomicBool::new(false);

/// Calls `on_quit` on a thread of its own once one of `QUIT_SIGNALS` comes,
/// and from then on keeps the others from ending Vaultime, so it quits as
/// `on_quit` makes it. The same signal once more insists, as a second
/// Ctrl+C does, and ends Vaultime at once. A signal the process started out
/// ignoring, as under `nohup`, stays ignored. A second call does nothing.
pub fn watch(on_quit: impl FnOnce() + Send + 'static) -> io::Result<()> {
    if WATCHING.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    let (mut reader, writer) = UnixStream::pair()?;
    // The handler never waits on a full buffer, which drops a signal instead.
    writer.set_nonblocking(true)?;
    WAKE.store(writer.into_raw_fd(), Ordering::SeqCst);
    thread::Builder::new()
        .name("vaultime-quit-signal".into())
        .spawn(move || {
            let mut on_quit = Some(on_quit);
            let mut first = None;
            let mut signal = [0_u8; 1];
            while reader.read_exact(&mut signal).is_ok() {
                match first {
                    None => {
                        info!("signal {} asks Vaultime to quit", signal[0]);
                        first = Some(signal[0]);
                        if let Some(on_quit) = on_quit.take() {
                            on_quit();
                        }
                    }
                    Some(first) if first == signal[0] => end_at_once(signal[0].into()),
                    // Another one, as SIGHUP right after SIGTERM, waits for
                    // the quit.
                    Some(_) => {}
                }
            }
        })?;
    for signal in QUIT_SIGNALS {
        handle(signal)?;
    }
    Ok(())
}

/// Ends Vaultime as `signal` does by default, without closing its sessions.
fn end_at_once(signal: libc::c_int) {
    warn!("signal {signal} came again, so Vaultime ends at once");
    // SAFETY: puts back the default of a quit signal, which ends the process.
    unsafe {
        libc::signal(signal, libc::SIG_DFL);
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
        let errno = libc::__errno_location();
        let before = *errno;
        libc::send(
            WAKE.load(Ordering::Relaxed),
            (&raw const byte).cast(),
            1,
            libc::MSG_NOSIGNAL,
        );
        *errno = before;
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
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
    /// What that copy prints once its quit began.
    const QUITTING: &str = "quitting";
    /// What a copy prints once it waits for signals.
    const READY: &str = "session runs";
    /// How that copy ends when its session did not close as a quit closes it.
    const NOT_CLOSED: i32 = 2;
    /// The PC tests act as.
    const PC: &str = "test-pc";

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
        watch(move || {
            quitting.shutdown();
            let closed = sessions::list_all_sessions(&closing).unwrap();
            let clean = closed.len() == 1
                && closed[0].closed_cleanly
                && closed[0].integrity_status == crate::integrity::STATUS_LOCAL;
            std::process::exit(if clean { 0 } else { NOT_CLOSED });
        })
        .unwrap();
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
        watch(|| println!("{QUITTING}")).unwrap();
        println!("{READY}");
        thread::sleep(POLL_INTERVAL * 4);
        panic!("no signal ended it");
    }

    /// A copy of the test `name` of this binary, with `variable` set to
    /// `value`.
    fn copy_of(name: &str, variable: &str, value: &std::ffi::OsStr) -> std::process::Child {
        let name = format!("{}::{name}", module_path!());
        let name = name.split_once("::").unwrap().1;
        Command::new(std::env::current_exe().unwrap())
            .args([name, "--exact", "--nocapture", "--test-threads=1"])
            .env(variable, value)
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
