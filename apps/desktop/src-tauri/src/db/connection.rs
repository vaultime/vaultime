// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! `SQLite` connection management.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use log::warn;
use rusqlite::{Connection, ErrorCode, MAIN_DB, OpenFlags};

use crate::constants::{
    DATABASE_BUSY_TIMEOUT, DATABASE_HELD_RETRY, DATABASE_LOCK_LATE, DATABASE_LOCK_SLICE,
    WAL_SIZE_LIMIT_BYTES,
};
use crate::db::repo::{busy, is_busy};
use crate::error::{Result, VaultimeError};

use super::migrate;

thread_local! {
    /// Set while this thread writes what only the live views show.
    static LIVE_WRITES: Cell<bool> = const { Cell::new(false) };
    /// How long this thread waited for the connection in all.
    static LOCK_WAITED: Cell<Duration> = const { Cell::new(Duration::ZERO) };
}

/// Thread-safe wrapper around a `SQLite` connection.
pub struct Database {
    conn: parking_lot::Mutex<Connection>,
    /// The file, none for a database in memory.
    path: Option<PathBuf>,
    /// Moves with every write the library loads, so the page reloads only
    /// when it did.
    revision: AtomicU64,
    /// The data version `notice_outside_writes` saw last, `i64::MIN` before
    /// the first look.
    data_version: AtomicI64,
    /// Held while the ledger moves, see `backup::ledger_moves`.
    ledger_moves: parking_lot::Mutex<()>,
    /// Held by a full listing of the sessions, see
    /// `sessions::list_sessions_checked` and the page's own,
    /// `commands::sessions::session_list`.
    full_listing: Mutex<()>,
    /// Whether a write may have moved what decides which copy of phone play
    /// counts since the upkeep looked last, see `ask_look`.
    look_asked: (Mutex<bool>, std::sync::Condvar),
    /// Threads waiting for the connection another one holds, for tests of
    /// what a transaction keeps out meanwhile.
    #[cfg(test)]
    waiting: std::sync::atomic::AtomicUsize,
    /// How often a thread took the connection, for tests of what reads in
    /// one go.
    #[cfg(test)]
    takes: std::sync::atomic::AtomicUsize,
}

impl Database {
    /// Creates the database when it is missing and runs pending migrations.
    /// Waits up to `DATABASE_BUSY_TIMEOUT` for a program that holds it.
    pub fn open(path: &Path) -> Result<Self> {
        // Tests wait only briefly, so one that holds the lock on purpose stays fast.
        let busy_wait = if cfg!(test) {
            Duration::from_millis(100)
        } else {
            DATABASE_BUSY_TIMEOUT
        };
        let began = Instant::now();
        loop {
            match Self::open_once(path, busy_wait) {
                Err(VaultimeError::Busy(_)) if began.elapsed() < busy_wait => {
                    std::thread::sleep(DATABASE_HELD_RETRY);
                }
                opened => return opened,
            }
        }
    }

    /// `open` without a wait for a program that holds the file itself, as a
    /// virus scanner does, rather than a lock in it. That fails as busy too,
    /// as nothing is wrong with the database.
    fn open_once(path: &Path, busy_wait: Duration) -> Result<Self> {
        let failed = |what: &str, error: rusqlite::Error| {
            let held = error.sqlite_error_code() == Some(ErrorCode::CannotOpen) && path.exists();
            if held || is_busy(&error) {
                busy()
            } else {
                VaultimeError::Database(format!("failed to {what}: {error}"))
            }
        };
        let conn = Connection::open(path).map_err(|error| failed("open database", error))?;
        // SQLite opens a file it may only read without a word.
        if conn
            .is_readonly(MAIN_DB)
            .map_err(|error| failed("ask for write access", error))?
        {
            return Err(busy());
        }
        conn.busy_timeout(busy_wait)
            .map_err(|error| failed("set the busy timeout", error))?;

        // WAL suits the tracker's frequent small writes. Every commit still
        // waits for the disk, so a power cut never takes back a checkpoint, a
        // ledger pin or a takeover whose key files are already written.
        conn.execute_batch(&format!(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;
             PRAGMA journal_size_limit={WAL_SIZE_LIMIT_BYTES};"
        ))
        .map_err(|error| failed("set pragmas", error))?;
        // Test databases never have to outlast a power cut, so their commits
        // skip waiting for the disk, which halves the time of the merge tests.
        #[cfg(test)]
        conn.execute_batch("PRAGMA synchronous=OFF;")
            .map_err(|error| VaultimeError::Database(format!("failed to set pragmas: {error}")))?;

        let db = Self {
            conn: parking_lot::Mutex::new(conn),
            path: Some(path.to_path_buf()),
            revision: AtomicU64::new(0),
            data_version: AtomicI64::new(i64::MIN),
            ledger_moves: parking_lot::Mutex::new(()),
            full_listing: Mutex::new(()),
            look_asked: (Mutex::new(false), std::sync::Condvar::new()),
            #[cfg(test)]
            waiting: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            takes: std::sync::atomic::AtomicUsize::new(0),
        };

        migrate::run_migrations(&db)?;

        Ok(db)
    }

    /// An in-memory database, for tests and as the schema a backup has to match.
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().map_err(|error| {
            VaultimeError::Database(format!("failed to open in-memory db: {error}"))
        })?;

        conn.execute_batch("PRAGMA foreign_keys=ON;")
            .map_err(|error| VaultimeError::Database(format!("failed to set pragmas: {error}")))?;

        let db = Self {
            conn: parking_lot::Mutex::new(conn),
            path: None,
            revision: AtomicU64::new(0),
            data_version: AtomicI64::new(i64::MIN),
            ledger_moves: parking_lot::Mutex::new(()),
            full_listing: Mutex::new(()),
            look_asked: (Mutex::new(false), std::sync::Condvar::new()),
            #[cfg(test)]
            waiting: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            takes: std::sync::atomic::AtomicUsize::new(0),
        };

        migrate::run_migrations(&db)?;

        Ok(db)
    }

    /// The database file, none for a database in memory.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// The lock `backup::ledger_moves` takes. The app opens its database
    /// once, in the folder that holds the ledger's key files, so this is one
    /// lock for that folder.
    pub(crate) fn ledger_lock(&self) -> &parking_lot::Mutex<()> {
        &self.ledger_moves
    }

    /// The lock a full listing of the sessions takes.
    pub(crate) fn listing_lock(&self) -> &Mutex<()> {
        &self.full_listing
    }

    /// A read-only connection to the database file, for reads beside the
    /// app's own connection. None for a database in memory.
    pub fn reader(&self) -> Result<Option<Connection>> {
        let Some(path) = &self.path else {
            return Ok(None);
        };
        let failed = |error: rusqlite::Error| {
            VaultimeError::Database(format!("failed to open a reader: {error}"))
        };
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_URI,
        )
        .map_err(failed)?;
        conn.busy_timeout(DATABASE_BUSY_TIMEOUT).map_err(failed)?;
        Ok(Some(conn))
    }

    pub fn with_conn<F, T>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&Connection) -> Result<T>,
    {
        #[cfg(test)]
        let held = self.conn.is_locked();
        #[cfg(test)]
        if held {
            self.waiting.fetch_add(1, Ordering::SeqCst);
        }
        let (conn, waited) = take_in_slices(|slice| self.conn.try_lock_for(slice), Instant::now);
        #[cfg(test)]
        if held {
            self.waiting.fetch_sub(1, Ordering::SeqCst);
        }
        LOCK_WAITED.set(LOCK_WAITED.get() + waited);
        #[cfg(test)]
        self.takes.fetch_add(1, Ordering::SeqCst);
        // Nothing uses the connection between two calls, so a transaction
        // still open was left by a write that failed or panicked halfway,
        // and every later one would fail for it.
        if !conn.is_autocommit() {
            let _ = conn.execute_batch("ROLLBACK");
            warn!("the database connection held an unfinished transaction, rolled it back");
        }
        let before = conn.total_changes();
        let result = f(&conn);
        crate::integrity::ledger::confirm_owed(&conn);
        if conn.total_changes() != before && !LIVE_WRITES.get() {
            self.bump_revision();
        }
        // Hands the connection to a thread that waits for it, as parking_lot
        // lets this one take it again first, which would keep a waiting
        // tracker out of a loop that takes it once a round.
        parking_lot::MutexGuard::unlock_fair(conn);
        result
    }

    /// How many threads wait for the connection another one holds.
    #[cfg(test)]
    pub(crate) fn waiting(&self) -> usize {
        self.waiting.load(Ordering::SeqCst)
    }

    /// How often a thread took the connection so far.
    #[cfg(test)]
    pub(crate) fn takes(&self) -> usize {
        self.takes.load(Ordering::SeqCst)
    }

    /// How long this thread waited for the connection in all, as while
    /// another one held it for a long merge. The tracker tells that wait
    /// apart from a standby that froze it.
    pub fn lock_waited() -> Duration {
        LOCK_WAITED.get()
    }

    /// The revision of the library. It moves with every write the library
    /// loads and stays while only the counters of running sessions or a
    /// setting change, except the settings the tracker keeps.
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    /// Moves the revision when another program wrote to the database since
    /// the last look, like a database tool, which the app's own writes do not
    /// count, and tells whether one did. `PRAGMA data_version` moves only
    /// with commits of other connections. The pages and the tracker look
    /// through `playtime::slices::notice_outside_writes`.
    pub fn notice_outside_writes(&self) -> Result<bool> {
        self.with_conn(|conn| self.notice_outside_writes_in(conn))
    }

    /// `notice_outside_writes` on `conn`, the app's own connection, as in
    /// the transaction of the page that looks.
    pub fn notice_outside_writes_in(&self, conn: &Connection) -> Result<bool> {
        let version: i64 = conn
            .query_row("PRAGMA data_version", [], |row| row.get(0))
            .map_err(|error| {
                VaultimeError::Database(format!("failed to read the data version: {error}"))
            })?;
        let seen = self.data_version.swap(version, Ordering::AcqRel);
        let written = seen != i64::MIN && seen != version;
        if written {
            self.bump_revision();
        }
        Ok(written)
    }

    /// Asks the upkeep to look whether the play slices still follow what
    /// decides which copy of phone play counts, see
    /// `playtime::slices::ensure_current`, after a write that may have moved
    /// it: trust in a key, the ledgers a merge brought, or a write of
    /// another program. The pages keep the slices as they are until the
    /// look built them again.
    pub fn ask_look(&self) {
        let (asked, wake) = &self.look_asked;
        *asked.lock().unwrap_or_else(PoisonError::into_inner) = true;
        wake.notify_all();
    }

    /// Whether a look is asked and not yet taken, see `ask_look`.
    #[cfg(test)]
    pub fn look_asked(&self) -> bool {
        *self
            .look_asked
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits until a look is asked, see `ask_look`, or `timeout` passed,
    /// and takes the ask.
    pub fn wait_for_look(&self, timeout: Option<Duration>) {
        let (asked, wake) = &self.look_asked;
        let mut held = asked.lock().unwrap_or_else(PoisonError::into_inner);
        let deadline = timeout.map(|timeout| Instant::now() + timeout);
        while !*held {
            match deadline {
                None => held = wake.wait(held).unwrap_or_else(PoisonError::into_inner),
                Some(deadline) => {
                    let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                        break;
                    };
                    held = wake
                        .wait_timeout(held, left)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0;
                }
            }
        }
        *held = false;
    }

    /// Moves the revision for a change in `live_writes` that the library
    /// shows, like a running session found suspicious.
    pub fn bump_revision(&self) {
        self.revision.fetch_add(1, Ordering::AcqRel);
    }

    /// Runs `f` with the writes of this thread left out of the revision, for
    /// what the library does not load, like the checkpoints of running
    /// sessions or a setting.
    pub fn live_writes<T>(f: impl FnOnce() -> T) -> T {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) {
                LIVE_WRITES.set(self.0);
            }
        }
        let _restore = Restore(LIVE_WRITES.replace(true));
        f()
    }

    /// Like `with_conn`, in one transaction, so a session row and the event
    /// that records its change are stored together or not at all.
    pub fn with_transaction<F, T>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&Connection) -> Result<T>,
    {
        self.with_conn(|conn| {
            let failed = |error: rusqlite::Error| {
                VaultimeError::Database(format!("transaction failed: {error}"))
            };
            let transaction = conn.unchecked_transaction().map_err(failed)?;
            let value = f(&transaction)?;
            transaction.commit().map_err(failed)?;
            Ok(value)
        })
    }
}

/// Takes a lock by `try_for`, which waits for it at most the time it is
/// given, and tells how long that took. Each slice of the wait counts at
/// most a little past its length, as a standby that froze the process
/// meanwhile was no wait, and the tracker has to see it as a sleep.
fn take_in_slices<G>(
    mut try_for: impl FnMut(Duration) -> Option<G>,
    mut now: impl FnMut() -> Instant,
) -> (G, Duration) {
    let mut waited = Duration::ZERO;
    loop {
        let asked = now();
        let taken = try_for(DATABASE_LOCK_SLICE);
        waited += now()
            .saturating_duration_since(asked)
            .min(DATABASE_LOCK_SLICE + DATABASE_LOCK_LATE);
        if let Some(guard) = taken {
            return (guard, waited);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::repo::map_db;

    #[test]
    fn standby_during_wait_not_counted() {
        // The machine slept while a thread waited for the connection.
        let clock = Cell::new(Instant::now());
        let mut tries = 0;
        let ((), waited) = take_in_slices(
            |slice| {
                tries += 1;
                // The first slice froze for a night, the next one took it.
                let took = if tries == 1 {
                    Duration::from_hours(8)
                } else {
                    slice / 2
                };
                clock.set(clock.get() + took);
                (tries == 2).then_some(())
            },
            || clock.get(),
        );
        assert_eq!(
            waited,
            DATABASE_LOCK_SLICE + DATABASE_LOCK_LATE + DATABASE_LOCK_SLICE / 2
        );
    }

    #[test]
    fn thread_counts_its_connection_wait() {
        let db = Database::open_in_memory().unwrap();
        let (held, holding) = std::sync::mpsc::channel();
        let held_for = Duration::from_millis(150);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                db.with_conn(|_| {
                    held.send(()).unwrap();
                    std::thread::sleep(held_for);
                    Ok(())
                })
                .unwrap();
            });
            holding.recv().unwrap();
            let before = Database::lock_waited();
            db.with_conn(|_| Ok(())).unwrap();
            let waited = Database::lock_waited().saturating_sub(before);
            // Timer resolution can shorten the wait a little.
            assert!(waited >= held_for / 2, "{waited:?}");
        });
        // Another thread's wait is its own.
        let other = std::thread::spawn(Database::lock_waited).join().unwrap();
        assert!(other < held_for / 2, "{other:?}");
    }

    /// Whether a thread waits parked for the connection. A thread that
    /// waits for it spins and yields first, which a busy PC can draw out.
    fn waiter_parked(db: &Database) -> bool {
        // SAFETY: only the address of the lock is read, the key parking_lot
        // parks its waiters under.
        let key = std::ptr::from_ref(unsafe { db.conn.raw() }).addr();
        // SAFETY: the filter and the callback unpark nothing, call nothing
        // of parking_lot and cannot unwind.
        unsafe {
            parking_lot_core::unpark_filter(
                key,
                |_| parking_lot_core::FilterOp::Stop,
                |_| parking_lot_core::DEFAULT_UNPARK_TOKEN,
            )
        }
        .have_more_threads
    }

    #[test]
    fn waiter_gets_in_between_takes() {
        // A waiter that a plain unlock wakes races the loop for the
        // connection and mostly loses, so it wins every try only by chance.
        const TRIES: usize = 20;
        let patience = Duration::from_secs(10);
        let db = Database::open_in_memory().unwrap();
        for attempt in 0..TRIES {
            let takes = std::sync::atomic::AtomicUsize::new(0);
            let (held, holding) = std::sync::mpsc::channel();
            let got_in_after = std::thread::scope(|scope| {
                scope.spawn(|| {
                    for take in 0..2 {
                        db.with_conn(|_| {
                            if take == 0 {
                                held.send(()).unwrap();
                                let since = Instant::now();
                                while !waiter_parked(&db) {
                                    assert!(since.elapsed() < patience, "no waiter parked");
                                    std::thread::yield_now();
                                }
                            }
                            takes.fetch_add(1, Ordering::SeqCst);
                            Ok(())
                        })
                        .unwrap();
                    }
                });
                holding.recv().unwrap();
                let waiter =
                    scope.spawn(|| db.with_conn(|_| Ok(takes.load(Ordering::SeqCst))).unwrap());
                waiter.join().unwrap()
            });
            assert_eq!(got_in_after, 1, "try {attempt} of {TRIES}");
        }
    }

    #[test]
    fn asked_look_wakes_upkeep() {
        let db = std::sync::Arc::new(Database::open_in_memory().unwrap());
        // An ask before the wait is kept for it.
        db.ask_look();
        db.wait_for_look(None);
        // Nothing asked, so a wait with a time ends with it.
        let started = Instant::now();
        db.wait_for_look(Some(Duration::from_millis(20)));
        assert!(started.elapsed() >= Duration::from_millis(20));
        // An ask while it waits wakes it.
        let asking = std::sync::Arc::clone(&db);
        let ask = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            asking.ask_look();
        });
        db.wait_for_look(None);
        ask.join().unwrap();
    }

    #[test]
    fn revision_moves_only_with_writes() {
        // Neither reads nor the tracker's live writes move it.
        let db = Database::open_in_memory().unwrap();
        let write = || {
            db.with_conn(|conn| {
                conn.execute(
                    "INSERT INTO settings (key, value) VALUES ('probe', 'x')
                     ON CONFLICT(key) DO UPDATE SET value = value || 'x'",
                    [],
                )
                .map_err(map_db)
            })
            .unwrap();
        };
        let start = db.revision();
        db.with_conn(|conn| {
            conn.query_row("SELECT COUNT(*) FROM settings", [], |row| {
                row.get::<_, i64>(0)
            })
            .map_err(map_db)
        })
        .unwrap();
        assert_eq!(db.revision(), start);

        write();
        assert_eq!(db.revision(), start + 1);
        db.with_transaction(|conn| {
            conn.execute("DELETE FROM settings WHERE key = 'probe'", [])
                .map_err(map_db)
        })
        .unwrap();
        assert_eq!(db.revision(), start + 2);

        Database::live_writes(write);
        assert_eq!(db.revision(), start + 2);
        // A panic in live writes leaves the thread counting again.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            Database::live_writes(|| panic!("a tick that fails"))
        }));
        write();
        assert_eq!(db.revision(), start + 3);
    }

    #[test]
    fn outside_write_moves_revision() {
        // Another program writes the database, seen at the next look.
        let folder = crate::test_support::scratch("outside");
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("vaultime.db");
        let db = Database::open(&path).unwrap();
        db.notice_outside_writes().unwrap();
        let start = db.revision();
        db.notice_outside_writes().unwrap();
        crate::db::repo::settings::put_setting(&db.conn.lock(), "own", "x").unwrap();
        db.notice_outside_writes().unwrap();
        assert_eq!(db.revision(), start);

        let tool = Connection::open(&path).unwrap();
        tool.execute(
            "INSERT INTO settings (key, value) VALUES ('edited', 'x')",
            [],
        )
        .unwrap();
        drop(tool);
        db.notice_outside_writes().unwrap();
        assert_eq!(db.revision(), start + 1);
        db.notice_outside_writes().unwrap();
        assert_eq!(db.revision(), start + 1);
        drop(db);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn stored_setting_leaves_revision() {
        let db = Database::open_in_memory().unwrap();
        let start = db.revision();
        crate::db::repo::settings::set_setting(&db, "probe", "a").unwrap();
        crate::db::repo::settings::set_setting(&db, "probe", "b").unwrap();
        assert_eq!(db.revision(), start);
        // A setting written with other rows, like by a merge, moves it with them.
        db.with_transaction(|conn| crate::db::repo::settings::put_setting(conn, "probe", "c"))
            .unwrap();
        assert_eq!(db.revision(), start + 1);
    }

    #[test]
    fn connection_survives_transaction_panic() {
        let db = Database::open_in_memory().unwrap();
        let write = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            db.with_transaction(|conn| -> Result<()> {
                conn.execute(
                    "INSERT INTO settings (key, value) VALUES ('probe', 'half')",
                    [],
                )?;
                panic!("in the middle of a write");
            })
        }));
        assert!(write.is_err());

        // The write was rolled back and the next ones go through.
        let count = |db: &Database| -> i64 {
            db.with_conn(|conn| {
                conn.query_row(
                    "SELECT COUNT(*) FROM settings WHERE key = 'probe'",
                    [],
                    |row| row.get(0),
                )
                .map_err(map_db)
            })
            .unwrap()
        };
        assert_eq!(count(&db), 0);
        db.with_transaction(|conn| {
            conn.execute(
                "INSERT INTO settings (key, value) VALUES ('probe', 'whole')",
                [],
            )
            .map_err(map_db)
        })
        .unwrap();
        assert_eq!(count(&db), 1);
    }
}
