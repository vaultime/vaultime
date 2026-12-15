// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! One Vaultime on a data folder. The process that runs on it holds a lock
//! on `CORE_LOCK_FILE` there for as long as it runs, and the system lets go
//! of it once the process ends, however it ends. A second start, which the
//! single instance plugin does not keep out without a session bus, finds
//! the lock held and ends, so no game counts twice and no two processes
//! write one database. A phone's holder takes the same lock, see
//! `phone::shared`. The file stays once made, as a file taken away while
//! held would let another process lock a new one beside it.

use std::fs::{File, TryLockError};
use std::io;
use std::path::Path;
#[cfg(desktop)]
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::constants::{CORE_LOCK_FILE, CORE_LOCK_POLL_MS};
#[cfg(desktop)]
use crate::constants::{CORE_LOCK_QUIT_WAIT_SECS, CORE_LOCK_WAIT_SECS};

/// Why the lock was not taken.
#[derive(Debug)]
pub(crate) enum Refused {
    /// Another process holds it after the wait.
    Elsewhere,
    /// It could not be taken at all.
    Failed(io::Error),
}

/// The lock this process holds, kept until it ends.
#[cfg(desktop)]
static HELD: OnceLock<File> = OnceLock::new();

/// Takes the lock on the data folder `app_dir` for as long as this process
/// runs, waiting for another process to let go of it, as one that still
/// ends, while `waits` says so by the time waited. A process takes it once,
/// and a later call finds it held already.
#[cfg(desktop)]
pub(crate) fn hold(app_dir: &Path, waits: impl FnMut(Duration) -> bool) -> Result<(), Refused> {
    if HELD.get().is_some() {
        return Ok(());
    }
    let _ = HELD.set(take_while(app_dir, true, waits)?);
    Ok(())
}

/// How long a desktop start waits for the lock: longer where the single
/// instance plugin's name is `free`, as a Vaultime that holds the lock
/// without it quits, since a desktop quit lets go of the name first, and
/// else as long as an end takes that does not wait for a backup.
#[cfg(desktop)]
pub(crate) fn wait_for(free: bool) -> Duration {
    Duration::from_secs(if free {
        CORE_LOCK_QUIT_WAIT_SECS
    } else {
        CORE_LOCK_WAIT_SECS
    })
}

/// The lock on the data folder `app_dir`, once no other holder has it,
/// waiting at most `wait`. With `create` the folder and the file are made
/// where missing, without it a folder with no lock file is left as it is.
#[cfg(any(mobile, test))]
pub(crate) fn take(app_dir: &Path, create: bool, wait: Duration) -> Result<File, Refused> {
    take_while(app_dir, create, |waited| waited < wait)
}

/// The same, waiting while `waits` says so by the time waited.
fn take_while(
    app_dir: &Path,
    create: bool,
    mut waits: impl FnMut(Duration) -> bool,
) -> Result<File, Refused> {
    if create {
        std::fs::create_dir_all(app_dir).map_err(Refused::Failed)?;
    }
    let file = File::options()
        .create(create)
        .truncate(false)
        .write(true)
        .open(app_dir.join(CORE_LOCK_FILE))
        .map_err(Refused::Failed)?;
    let began = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if waits(began.elapsed()) => {
                std::thread::sleep(Duration::from_millis(CORE_LOCK_POLL_MS));
            }
            Err(TryLockError::WouldBlock) => return Err(Refused::Elsewhere),
            Err(TryLockError::Error(error)) => return Err(Refused::Failed(error)),
        }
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

    #[cfg(desktop)]
    #[test]
    fn docs_name_the_waits() {
        assert!(wait_for(true) > wait_for(false));
        for wait in [wait_for(true), wait_for(false)] {
            let wait = format!("up to {} seconds", wait.as_secs());
            assert!(include_str!("../../../../docs/site/docs/troubleshooting.md").contains(&wait));
            assert!(
                include_str!("../../../../docs/site/docs/game-mode-plugins.md").contains(&wait)
            );
        }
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
