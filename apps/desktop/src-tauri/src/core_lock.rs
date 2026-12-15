// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! One Vaultime on a data folder. The process that runs on it holds a lock
//! on `CORE_LOCK_FILE` there for as long as it runs, and the system lets go
//! of it once the process ends, however it ends. A second start, which the
//! single instance plugin does not keep out without a session bus, finds
//! the lock held and ends, so no game counts twice and no two processes
//! write one database. A desktop Vaultime that quits marks itself with a
//! lock on `CORE_QUIT_FILE` from the start of its quit until it ends, see
//! `mark_quit`, so a desktop start, with a session bus or without, waits
//! up to `CORE_LOCK_QUIT_WAIT_SECS` for one that quits and ends at once
//! beside one that runs, see `hold`. A look holds a shared lock on
//! `CORE_QUIT_FILE` for a moment, so a quit tries to mark itself for up to
//! `CORE_QUIT_MARK_WAIT_MS`. On Linux a desktop start takes the lock before
//! Tauri builds, unless a desktop Vaultime owns the bus name, as the plugin
//! hands a start to that one but fails on the name of a Vaultime of Game
//! Mode, and one that waits for the lock goes on as the plugin has it once
//! a desktop Vaultime took the name meanwhile. A phone's holder takes the
//! same lock, see `phone::shared`, and waits `CORE_LOCK_WAIT_SECS` for any
//! holder, as Android ends a process without a quit of its own. The files
//! stay once made, as a file taken away while held would let another
//! process lock a new one beside it.

use std::fs::{File, TryLockError};
use std::io;
use std::path::Path;
#[cfg(desktop)]
use std::sync::{Once, OnceLock};
use std::time::{Duration, Instant};

use crate::constants::{CORE_LOCK_FILE, CORE_LOCK_POLL_MS};
#[cfg(desktop)]
use crate::constants::{CORE_LOCK_QUIT_WAIT_SECS, CORE_QUIT_FILE, CORE_QUIT_MARK_WAIT_MS};

/// Why a phone did not take the lock, see `take`.
#[cfg(any(mobile, test))]
#[derive(Debug)]
pub(crate) enum Refused {
    /// Another process holds it after the wait.
    Elsewhere,
    /// It could not be taken at all.
    Failed(io::Error),
}

/// Why a desktop start did not take the lock, see `hold`.
#[cfg(desktop)]
#[derive(Debug)]
pub(crate) enum Beside {
    /// Another process holds it, which runs, or which the start stopped
    /// waiting for.
    Runs,
    /// Another process holds it, which still quits after the wait.
    Quits,
    /// It could not be taken at all.
    Failed(io::Error),
}

/// What a desktop process holds on its data folder, kept until it ends.
#[cfg(desktop)]
struct Held {
    /// Locked while the process runs.
    _lock: File,
    /// Locked once it quits, see `mark_quit`.
    quit: File,
    /// Passed once the quit is marked.
    marked: Once,
}

/// The lock this process holds, kept until it ends.
#[cfg(desktop)]
static HELD: OnceLock<Held> = OnceLock::new();

/// Takes the lock on the data folder `app_dir` for as long as this process
/// runs. While another process holds it, a start waits up to
/// `CORE_LOCK_QUIT_WAIT_SECS` for one that quits, see `mark_quit`, but no
/// longer once `gives_up` says so, and ends at once beside one that runs.
/// A process takes it once, and a later call finds it held already.
#[cfg(desktop)]
pub(crate) fn hold(app_dir: &Path, gives_up: impl FnMut() -> bool) -> Result<(), Beside> {
    if HELD.get().is_some() {
        return Ok(());
    }
    let held = take_beside(
        app_dir,
        Duration::from_secs(CORE_LOCK_QUIT_WAIT_SECS),
        gives_up,
    )?;
    let _ = HELD.set(held);
    Ok(())
}

/// The lock on the data folder `app_dir` as `hold` takes it, waiting up to
/// `wait` while its holder quits.
#[cfg(desktop)]
fn take_beside(
    app_dir: &Path,
    wait: Duration,
    mut gives_up: impl FnMut() -> bool,
) -> Result<Held, Beside> {
    let lock = open(app_dir, CORE_LOCK_FILE, true).map_err(Beside::Failed)?;
    let quit = open(app_dir, CORE_QUIT_FILE, true).map_err(Beside::Failed)?;
    let began = Instant::now();
    loop {
        if taken(&lock).map_err(Beside::Failed)? {
            return Ok(Held::new(lock, quit));
        }
        if gives_up() {
            return Err(Beside::Runs);
        }
        if !quits(&quit).map_err(Beside::Failed)? {
            // Its holder may have ended since.
            if taken(&lock).map_err(Beside::Failed)? {
                return Ok(Held::new(lock, quit));
            }
            return Err(Beside::Runs);
        }
        if began.elapsed() >= wait {
            return Err(Beside::Quits);
        }
        std::thread::sleep(Duration::from_millis(CORE_LOCK_POLL_MS));
    }
}

/// Whether the holder of the data folder marked its quit on `quit`, see
/// `mark_quit`. The look holds a shared lock for a moment, which only the
/// mark keeps out.
#[cfg(desktop)]
fn quits(quit: &File) -> io::Result<bool> {
    match quit.try_lock_shared() {
        Ok(()) => quit.unlock().map(|()| false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// Marks this process as one that quits, until it ends, a crash included,
/// so a start from then on waits for it, see `hold`. A quit marks itself
/// before it lets go of the single instance plugin's name, so a start the
/// plugin lets through finds the mark. A process that holds no lock has
/// nothing to mark, and a second call marks nothing more.
#[cfg(desktop)]
pub(crate) fn mark_quit() {
    if let Some(held) = HELD.get() {
        held.mark_quit();
    }
}

#[cfg(desktop)]
impl Held {
    fn new(lock: File, quit: File) -> Self {
        Self {
            _lock: lock,
            quit,
            marked: Once::new(),
        }
    }

    /// See `mark_quit`.
    fn mark_quit(&self) {
        self.marked.call_once(|| {
            let began = Instant::now();
            let wait = Duration::from_millis(CORE_QUIT_MARK_WAIT_MS);
            loop {
                match self.quit.try_lock() {
                    Ok(()) => return,
                    // A start looks at the mark for a moment.
                    Err(TryLockError::WouldBlock) if began.elapsed() < wait => {
                        std::thread::sleep(Duration::from_millis(CORE_LOCK_POLL_MS));
                    }
                    Err(error) => {
                        log::warn!(
                            "this quit is not marked, so a start meanwhile ends as beside a Vaultime that runs: {error}"
                        );
                        return;
                    }
                }
            }
        });
    }
}

/// The lock on the data folder `app_dir`, once no other holder has it,
/// waiting at most `wait`, as a phone takes it, whose last process Android
/// ends without a quit of its own. With `create` the folder and the file
/// are made where missing, without it a folder with no lock file is left
/// as it is.
#[cfg(any(mobile, test))]
pub(crate) fn take(app_dir: &Path, create: bool, wait: Duration) -> Result<File, Refused> {
    take_while(app_dir, create, |waited| waited < wait)
}

/// The same, waiting while `waits` says so by the time waited.
#[cfg(any(mobile, test))]
fn take_while(
    app_dir: &Path,
    create: bool,
    mut waits: impl FnMut(Duration) -> bool,
) -> Result<File, Refused> {
    let file = open(app_dir, CORE_LOCK_FILE, create).map_err(Refused::Failed)?;
    let began = Instant::now();
    loop {
        if taken(&file).map_err(Refused::Failed)? {
            return Ok(file);
        }
        if !waits(began.elapsed()) {
            return Err(Refused::Elsewhere);
        }
        std::thread::sleep(Duration::from_millis(CORE_LOCK_POLL_MS));
    }
}

/// The file `name` in the data folder `app_dir`, opened to write, which a
/// lock on NFS needs, and with `create` made with its folder where missing.
fn open(app_dir: &Path, name: &str, create: bool) -> io::Result<File> {
    if create {
        std::fs::create_dir_all(app_dir)?;
    }
    File::options()
        .create(create)
        .truncate(false)
        .write(true)
        .open(app_dir.join(name))
}

/// Whether the lock on `file` was taken, false while another holder has it.
fn taken(file: &File) -> io::Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_holder_is_refused() {
        // Two handles on the lock conflict within one process too, as they
        // do between two processes.
        let folder = crate::test_support::scratch("core-lock");
        let first = take(&folder, true, Duration::ZERO).unwrap();
        assert!(folder.join(CORE_LOCK_FILE).is_file());
        assert!(matches!(
            take(&folder, true, Duration::ZERO),
            Err(Refused::Elsewhere)
        ));
        drop(first);
        // Once the first let go, as when its process ended.
        take(&folder, true, Duration::ZERO).unwrap();
    }

    #[test]
    fn waits_for_ending_holder() {
        let folder = crate::test_support::scratch("core-lock-wait");
        let first = take(&folder, true, Duration::ZERO).unwrap();
        let ending = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(CORE_LOCK_POLL_MS * 2));
            drop(first);
        });
        let waited = Instant::now();
        take(&folder, true, Duration::from_secs(5)).unwrap();
        assert!(waited.elapsed() < Duration::from_secs(5));
        ending.join().unwrap();
    }

    #[test]
    fn stops_waiting_when_told() {
        let folder = crate::test_support::scratch("core-lock-told");
        let _first = take(&folder, true, Duration::ZERO).unwrap();
        let mut asked = 0;
        let refused = take_while(&folder, true, |_| {
            asked += 1;
            asked < 3
        });
        assert!(matches!(refused, Err(Refused::Elsewhere)));
        assert_eq!(asked, 3, "asked at each look");
    }

    /// A desktop Vaultime that holds the data folder `folder` and runs.
    #[cfg(desktop)]
    fn running(folder: &Path) -> Held {
        take_beside(folder, Duration::ZERO, || false).unwrap()
    }

    #[cfg(desktop)]
    #[test]
    fn waits_for_quitting_holder() {
        let folder = crate::test_support::scratch("core-lock-quits");
        let first = running(&folder);
        first.mark_quit();
        // A second call, as the quit's end after a notice, marks it still.
        first.mark_quit();
        let ending = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(CORE_LOCK_POLL_MS * 2));
            drop(first);
        });
        let waited = Instant::now();
        take_beside(&folder, Duration::from_secs(5), || false).unwrap();
        assert!(waited.elapsed() >= Duration::from_millis(CORE_LOCK_POLL_MS));
        ending.join().unwrap();
    }

    #[cfg(desktop)]
    #[test]
    fn ends_beside_running_holder() {
        let folder = crate::test_support::scratch("core-lock-runs");
        let _first = running(&folder);
        let waited = Instant::now();
        let refused = take_beside(&folder, Duration::from_secs(5), || false);
        assert!(matches!(refused, Err(Beside::Runs)));
        assert!(waited.elapsed() < Duration::from_millis(CORE_LOCK_POLL_MS));
    }

    #[cfg(desktop)]
    #[test]
    fn long_quit_outlasts_wait() {
        let folder = crate::test_support::scratch("core-lock-long-quit");
        let first = running(&folder);
        first.mark_quit();
        let wait = Duration::from_millis(CORE_LOCK_POLL_MS * 2);
        let refused = take_beside(&folder, wait, || false);
        assert!(matches!(refused, Err(Beside::Quits)));
        // Told to stop, as where the start goes to a Vaultime that took the
        // single instance plugin's name meanwhile.
        let refused = take_beside(&folder, Duration::from_secs(5), || true);
        assert!(matches!(refused, Err(Beside::Runs)));
    }

    #[cfg(desktop)]
    #[test]
    fn mark_waits_for_look() {
        // A start that looks at the mark that moment.
        let folder = crate::test_support::scratch("core-lock-look");
        let first = running(&folder);
        let look = open(&folder, CORE_QUIT_FILE, false).unwrap();
        look.try_lock_shared().unwrap();
        let looked = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(CORE_LOCK_POLL_MS));
            look.unlock().unwrap();
        });
        first.mark_quit();
        looked.join().unwrap();
        let start = open(&folder, CORE_QUIT_FILE, false).unwrap();
        assert!(quits(&start).unwrap());
    }

    #[cfg(desktop)]
    #[test]
    fn docs_name_the_waits() {
        let quit = format!("up to {CORE_LOCK_QUIT_WAIT_SECS} seconds");
        assert!(include_str!("../../../../docs/site/docs/troubleshooting.md").contains(&quit));
        assert!(include_str!("../../../../docs/site/docs/game-mode-plugins.md").contains(&quit));
        // A phone's, for a process Android still ends.
        let phone = format!("up to {} seconds", crate::constants::CORE_LOCK_WAIT_SECS);
        assert!(include_str!("../../../../docs/site/docs/troubleshooting.md").contains(&phone));
    }

    #[test]
    fn makes_missing_folder() {
        let root = crate::test_support::scratch("core-lock-new");
        let folder = root.join("com.vaultime.app");
        take(&folder, true, Duration::ZERO).unwrap();
        assert!(folder.join(CORE_LOCK_FILE).is_file());
    }

    #[test]
    fn missing_file_left_alone() {
        // As for a pass on a folder its app never started.
        let folder = crate::test_support::scratch("core-lock-none");
        std::fs::create_dir_all(&folder).unwrap();
        assert!(matches!(
            take(&folder, false, Duration::ZERO),
            Err(Refused::Failed(_))
        ));
        assert!(!folder.join(CORE_LOCK_FILE).exists());
    }
}
