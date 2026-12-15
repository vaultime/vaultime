// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The core of the phone's data folder, opened once in the process by
//! whichever needs it first and kept until the process ends. Android runs
//! the app's work in the background in the process its window runs in, so
//! both share one database, one ledger key and the locks that keep their
//! writes apart. A lock on `CORE_LOCK_FILE` makes one process a checked
//! fact: a second process on the folder, as one Android starts while it
//! still ends the first, waits `CORE_LOCK_WAIT_SECS` and then opens
//! nothing.

use std::fs::{self, File, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::side::PhoneSide;
use crate::AppContext;
use crate::assets::AssetManager;
use crate::boot::{self, Core, StartNotice};
use crate::constants::{CORE_LOCK_FILE, CORE_LOCK_POLL_MS};
use crate::db::connection::Database;
use crate::pairing::Pairing;
use crate::pairing::device::Local;

/// The core of the data folder, as this process opened it.
pub(crate) struct Opened {
    pub(crate) database: Arc<Database>,
    pub(crate) context: AppContext,
    pub(crate) asset_cache_dir: PathBuf,
    pub(crate) appearance_dir: PathBuf,
    /// The pairing's turns, tickets and joins, so syncs with a paired
    /// computer take turns whoever starts them.
    pub(crate) pairing: Arc<Pairing>,
    /// Whether the window started on this core, with the upkeep, the
    /// automatic backups and the reads of the ledger key it starts, which
    /// go on in the process after the window left the front.
    pub(super) window: AtomicBool,
    /// The data folder as the system names it, see `same_folder`.
    folder: PathBuf,
    /// Locked for as long as the process runs. The system lets it go when
    /// the process ends, also when Android kills it.
    _lock: File,
}

impl Opened {
    fn new(core: Core, lock: File) -> Self {
        let folder = fs::canonicalize(&core.context.app_dir)
            .unwrap_or_else(|_| core.context.app_dir.clone());
        Self {
            database: core.database,
            context: core.context,
            asset_cache_dir: core.asset_cache_dir,
            appearance_dir: core.appearance_dir,
            pairing: Arc::default(),
            window: AtomicBool::new(false),
            folder,
            _lock: lock,
        }
    }

    pub(crate) fn assets(&self) -> AssetManager {
        AssetManager::new(self.asset_cache_dir.clone())
    }

    /// Notes that the window runs on this core from now on.
    #[cfg(mobile)]
    pub(crate) fn note_window(&self) {
        self.window.store(true, Ordering::Release);
    }

    /// Whether the window started on this core, whose upkeep then builds
    /// the play slices, also after the window left the front.
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn window_runs(&self) -> bool {
        self.window.load(Ordering::Acquire)
    }

    /// The pairing of this core, which asks `side` for the network at home
    /// and calls `merged` once a merge brought play in and `noted` once a
    /// sync was noted on its pin.
    pub(crate) fn local(
        &self,
        side: Arc<dyn PhoneSide>,
        merged: Box<dyn Fn() + Send + Sync>,
        noted: Box<dyn Fn() + Send + Sync>,
    ) -> Arc<Local> {
        let networks = Arc::clone(&side);
        Arc::new(Local {
            db: Arc::clone(&self.database),
            assets: self.assets(),
            app: self.context.clone(),
            merged,
            noted,
            home: Box::new(move || side.home_allowed()),
            networks: Box::new(move || networks.home_networks()),
            pairing: Arc::clone(&self.pairing),
        })
    }
}

/// The core a caller took, with what to tell the player after a start
/// from a backup, which only the call that opened it says.
pub(crate) type Taken = (Arc<Opened>, Option<String>);

/// Takes the lock on the data folder for an open, once it is ready to.
type TakeLock<'a, E> = &'a dyn Fn() -> Result<File, E>;

/// Why a holder opened no core.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Unopened {
    /// Another process holds the data folder, as while Android ends the
    /// last one.
    Elsewhere,
    /// The data folder did not open, for this reason.
    Failed(String),
}

impl Unopened {
    fn message(self) -> String {
        match self {
            Self::Elsewhere => HELD_ELSEWHERE.into(),
            Self::Failed(message) => message,
        }
    }
}

/// Holds the core of one data folder once it opened.
pub(crate) struct Holder {
    held: Mutex<Option<Arc<Opened>>>,
    /// Held while a pass in the background runs on the core.
    #[cfg(any(target_os = "android", test))]
    pub(crate) pass: Mutex<()>,
    /// How long an open waits for another process to let go of the folder.
    lock_wait: Duration,
}

/// The core of this process.
#[cfg(mobile)]
pub(crate) static CORE: Holder = Holder::new();

/// What a start says that finds another process on its data folder.
const HELD_ELSEWHERE: &str = "Another run of Vaultime still holds its data folder, as when Android has not ended the last one yet.";

impl Holder {
    /// A holder whose opens wait `CORE_LOCK_WAIT_SECS` for another process.
    /// The wait also covers a lock let go while another thread started a
    /// process, which holds the lock's file until it runs its program, so
    /// tests open with it too.
    pub(crate) const fn new() -> Self {
        Self::waiting(Duration::from_secs(crate::constants::CORE_LOCK_WAIT_SECS))
    }

    /// A holder whose opens wait `lock_wait` for another process.
    pub(crate) const fn waiting(lock_wait: Duration) -> Self {
        Self {
            held: Mutex::new(None),
            #[cfg(any(target_os = "android", test))]
            pass: Mutex::new(()),
            lock_wait,
        }
    }

    /// The core open on `app_dir`, opened as the window's start opens it
    /// where none is, see `boot::boot_asking_in_page`, with what to tell
    /// the player after a start from a backup.
    pub(crate) fn open_asking(&self, app_dir: &Path, restore: bool) -> Result<Taken, StartNotice> {
        let stopped = |message| StartNotice::Stopped { message };
        let refused = |unopened: Unopened| stopped(unopened.message());
        let opened = self.take(app_dir, true, refused, |lock| {
            fs::create_dir_all(app_dir).map_err(|error| {
                stopped(format!(
                    "Vaultime could not create its data folder {}. {error}",
                    app_dir.display()
                ))
            })?;
            let lock = lock()?;
            boot::boot_asking_in_page(app_dir.to_owned(), restore).map(|core| Some((core, lock)))
        })?;
        opened.ok_or_else(|| stopped("Vaultime did not open its data folder.".into()))
    }

    /// The core open on `app_dir`, opened as a pass in the background opens
    /// it where none is: only on a data folder that the app's start settled,
    /// see `settled`, never letting the credential store ask, never from a
    /// backup and never making a database, a device id or a ledger key, see
    /// `boot::boot_in_background`. None where a start needs any of that,
    /// which the app's start does.
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn open_quietly(&self, app_dir: &Path) -> Result<Option<Arc<Opened>>, Unopened> {
        let opened = self.take(
            app_dir,
            false,
            |unopened| unopened,
            |lock| {
                if !settled(app_dir).map_err(Unopened::Failed)? {
                    return Ok(None);
                }
                let lock = lock()?;
                let core =
                    boot::boot_in_background(app_dir.to_owned()).map_err(Unopened::Failed)?;
                Ok(core.map(|core| (core, lock)))
            },
        )?;
        Ok(opened.map(|(core, _)| core))
    }

    /// The core open on `app_dir`, or the one `open` opens with the lock
    /// it takes from its first argument, whose file it makes with
    /// `create_lock`. An open that fails or opens nothing leaves nothing
    /// held and lets go of the lock.
    fn take<E>(
        &self,
        app_dir: &Path,
        create_lock: bool,
        refused: impl Fn(Unopened) -> E,
        open: impl FnOnce(TakeLock<'_, E>) -> Result<Option<(Core, File)>, E>,
    ) -> Result<Option<Taken>, E> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(core) = held.as_ref() {
            if !same_folder(&core.folder, app_dir) {
                return Err(refused(Unopened::Failed(format!(
                    "Vaultime opened {} in this run and opens no other data folder.",
                    core.context.app_dir.display()
                ))));
            }
            return Ok(Some((Arc::clone(core), None)));
        }
        let lock = || take_lock(app_dir, create_lock, self.lock_wait).map_err(&refused);
        let began = Instant::now();
        let Some((core, lock)) = open(&lock)? else {
            return Ok(None);
        };
        log::info!("the core opened in {} ms", began.elapsed().as_millis());
        let restored = core.restored.clone();
        let opened = Arc::new(Opened::new(core, lock));
        *held = Some(Arc::clone(&opened));
        Ok(Some((opened, restored)))
    }
}

/// Whether `asked` is the folder `held` names, by the name the system gives
/// it, as two callers may name one folder by different paths.
fn same_folder(held: &Path, asked: &Path) -> bool {
    held == asked || fs::canonicalize(asked).is_ok_and(|asked| asked == held)
}

/// Whether the app's start settled the data folder `app_dir`: it made the
/// lock's file, the database and the device id, and the ledger key goes on
/// as it left it, see `integrity::ledger::settled`. Reads only.
#[cfg(any(target_os = "android", test))]
fn settled(app_dir: &Path) -> Result<bool, String> {
    use crate::constants::{DATABASE_FILE, DEVICE_ID_FILE};

    let made = [CORE_LOCK_FILE, DATABASE_FILE, DEVICE_ID_FILE]
        .iter()
        .all(|name| app_dir.join(name).is_file());
    if !made {
        return Ok(false);
    }
    crate::integrity::ledger::settled(app_dir).map_err(|error| error.user_message())
}

/// The lock on the core of the data folder `app_dir`, once no other
/// process holds it, waiting at most `wait`, on a file it makes with
/// `create`.
fn take_lock(app_dir: &Path, create: bool, wait: Duration) -> Result<File, Unopened> {
    let path = app_dir.join(CORE_LOCK_FILE);
    let failed = |error: std::io::Error| {
        Unopened::Failed(format!(
            "Vaultime could not lock its data folder at {}. {error}",
            path.display()
        ))
    };
    let file = File::options()
        .create(create)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(failed)?;
    let deadline = Instant::now() + wait;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(CORE_LOCK_POLL_MS));
            }
            Err(TryLockError::WouldBlock) => return Err(Unopened::Elsewhere),
            Err(TryLockError::Error(error)) => return Err(failed(error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constants::DATABASE_FILE;

    #[test]
    fn callers_share_one_core() {
        let dir = crate::test_support::scratch("shared-core");
        let holder = Holder::new();
        let (window, restored) = holder.open_asking(&dir, false).unwrap();
        assert!(restored.is_none());
        let (again, _) = holder.open_asking(&dir, false).unwrap();
        assert!(Arc::ptr_eq(&window.database, &again.database));
        assert!(Arc::ptr_eq(&window.pairing, &again.pairing));
        assert!(dir.join(CORE_LOCK_FILE).is_file());
        assert_eq!(window.assets().cache_dir(), window.asset_cache_dir);
        assert!(window.appearance_dir.starts_with(&*dir));
    }

    #[test]
    fn pairing_asks_side() {
        let dir = crate::test_support::scratch("shared-local");
        let holder = Holder::new();
        let (core, _) = holder.open_asking(&dir, false).unwrap();
        let snapshot: crate::phone::side::Snapshot = serde_json::from_value(serde_json::json!({
            "access": true,
            "nowMs": 1,
            "homeNetworks": [{ "address": "192.168.1.20", "prefix": 24 }],
            "homeAllowed": false,
        }))
        .unwrap();
        let local = core.local(Arc::new(snapshot), Box::new(|| {}), Box::new(|| {}));
        assert!(!(local.home)().unwrap());
        assert_eq!((local.networks)().len(), 1);
        assert!(Arc::ptr_eq(&local.pairing, &core.pairing));
        assert!(Arc::ptr_eq(&local.db, &core.database));
    }

    #[test]
    fn second_process_finds_lock() {
        // Two handles on the lock conflict within one process too.
        let dir = crate::test_support::scratch("shared-lock");
        let first = Holder::new();
        let (core, _) = first.open_asking(&dir, false).unwrap();
        let second = Holder::waiting(Duration::from_millis(CORE_LOCK_POLL_MS));
        let Err(StartNotice::Stopped { message }) = second.open_asking(&dir, false) else {
            panic!("a second holder opens nothing");
        };
        assert_eq!(message, HELD_ELSEWHERE);
        assert!(second.held.lock().unwrap().is_none());
        drop((core, first));
        // Once the first let go, as when its process ended.
        assert!(Holder::new().open_asking(&dir, false).is_ok());
    }

    #[test]
    fn opens_no_other_folder() {
        let root = crate::test_support::scratch("shared-other");
        let holder = Holder::new();
        holder.open_asking(&root.join("one"), false).unwrap();
        assert!(matches!(
            holder.open_asking(&root.join("two"), false),
            Err(StartNotice::Stopped { .. })
        ));
        assert!(!root.join("two").join(DATABASE_FILE).exists());
    }

    #[test]
    fn question_holds_nothing() {
        // A database that does not open asks, and the lock goes with it.
        let dir = crate::test_support::scratch("shared-asks");
        let first = boot::boot(dir.to_path_buf(), |_, _| unreachable!()).unwrap();
        crate::backup::auto::back_up_now(&first.database, &first.assets(), &first.context).unwrap();
        drop(first);
        fs::write(dir.join(DATABASE_FILE), "this is no database").unwrap();
        let holder = Holder::new();
        assert!(matches!(
            holder.open_asking(&dir, false),
            Err(StartNotice::Asks { .. })
        ));
        assert!(holder.held.lock().unwrap().is_none());
        let other = Holder::new();
        let (_, restored) = other.open_asking(&dir, true).unwrap();
        assert!(restored.is_some());
    }
}
