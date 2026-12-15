// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! One pass in the background while Vaultime is closed, which a worker of
//! `WorkManager` starts in the app's process once it copied the usage
//! journal. It takes the process's core, reads play from the journal,
//! uploads the cloud backup when due, syncs with the paired computers at
//! home, merges the newer backups of the other devices and makes the daily
//! local backup, in that order, as each later step carries what the read
//! wrote and other devices see the phone's play before a large merge takes
//! the time. Each step starts only while `WorkManager` did not stop the pass
//! and its budget lasts, well within the ten minutes Android gives a job.
//! It never asks the player, shows nothing and leaves whatever needs the
//! player to the app.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, TryLockError};
use std::time::{Duration, Instant};

use super::shared::{Holder, Opened, Unopened};
use super::side::{self, PhoneSide};
use crate::backup::remote::{Checked, Cloud, Floor};
use crate::cloud::session::Online;
use crate::constants::AUTO_BACKUP_INTERVAL;
use crate::error::VaultimeError;
use crate::{backup, integrity, pairing, playtime, secure_storage};

/// How a pass ended, as the worker hands it to `WorkManager`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Nothing is owed, or what is owed waits for the player, as a sign-in
    /// that ended or a locked credential store, which the app says.
    Done,
    /// A step failed in a way a pass soon after gets past: the network, a
    /// busy server or a backup due later, which `WorkManager` tries again.
    Owed,
}

/// When a pass starts no further step.
pub(crate) struct Limits<'a> {
    /// Set once `WorkManager` stopped the pass.
    stop: &'a AtomicBool,
    deadline: Instant,
}

impl<'a> Limits<'a> {
    pub(crate) fn new(stop: &'a AtomicBool, budget: Duration) -> Self {
        Self {
            stop,
            deadline: Instant::now() + budget,
        }
    }

    /// Whether the pass may start `step`, which the log says where not.
    fn may(&self, step: &str) -> bool {
        if self.stop.load(Ordering::Acquire) {
            log::info!("the pass in the background was stopped before {step}");
            return false;
        }
        if Instant::now() >= self.deadline {
            log::info!("the pass in the background spent its time before {step}");
            return false;
        }
        true
    }
}

/// Runs one pass on the data folder `app_dir` with the core of `holder`,
/// which it opens where nothing did yet, asking `side` about the phone.
pub(crate) fn pass(
    holder: &Holder,
    app_dir: &Path,
    side: &Arc<dyn PhoneSide>,
    limits: &Limits,
) -> Outcome {
    // A second pass, as the hourly one beside the one after Vaultime
    // closed, ends at once.
    let _pass = match holder.pass.try_lock() {
        Ok(pass) => pass,
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(TryLockError::WouldBlock) => {
            log::info!("a pass in the background runs already");
            return Outcome::Done;
        }
    };
    let began = Instant::now();
    log::info!("the pass in the background began");
    // Nothing in the background lets the credential store ask.
    let outcome = secure_storage::quietly(|| run(holder, app_dir, side, limits));
    log::info!(
        "the pass in the background ended after {} ms{}",
        began.elapsed().as_millis(),
        if outcome == Outcome::Owed {
            ", with work owed"
        } else {
            ""
        }
    );
    outcome
}

fn run(holder: &Holder, app_dir: &Path, side: &Arc<dyn PhoneSide>, limits: &Limits) -> Outcome {
    if !limits.may("the data folder opened") {
        return Outcome::Done;
    }
    let core = match holder.open_quietly(app_dir) {
        Ok(Some(core)) => core,
        Ok(None) => {
            log::info!("the data folder waits for Vaultime's start, so the pass leaves it");
            return Outcome::Done;
        }
        Err(Unopened::Elsewhere) => {
            log::warn!("another process holds the data folder, so the pass tries again later");
            return Outcome::Owed;
        }
        Err(Unopened::Failed(message)) => {
            log::warn!("the pass in the background did not open the data folder: {message}");
            return Outcome::Done;
        }
    };
    if limits.may("the read") {
        let window_runs = || core.window_runs();
        match side::read_unless_window(side.as_ref(), &core.database, &core.context, window_runs) {
            Ok(Some(read)) => log::info!(
                "the pass read the usage history, {} sessions",
                read.sessions
            ),
            Ok(None) => log::info!("the window runs and reads the usage history itself"),
            Err(error) => log::warn!("the pass did not read the usage history: {error}"),
        }
    }
    let mut owed = false;
    if integrity::ledger::may_share().unwrap_or(false) {
        owed |= upload(&core, limits);
        sync_paired(&core, side, limits);
        owed |= merge(&core, limits);
    } else {
        log::info!("play stays on this device until its ledger key reads, so the pass shares none");
    }
    upkeep(&core, limits);
    if owed { Outcome::Owed } else { Outcome::Done }
}

/// Whether a pass soon after may get past `error`.
fn owed_by(error: &VaultimeError) -> bool {
    matches!(error, VaultimeError::Offline(_) | VaultimeError::Busy(_))
}

/// Uploads the automatic cloud backup when it is due, as the page's check
/// does. Says whether work is owed.
fn upload(core: &Opened, limits: &Limits) -> bool {
    if !limits.may("the cloud backup") {
        return false;
    }
    let checked = Online::open().and_then(|online| {
        backup::remote::back_up_if_due(
            &core.database,
            &core.assets(),
            &core.context,
            &online,
            Floor::Usual,
        )
    });
    match checked {
        Ok(Checked::Uploaded(result)) => {
            backup::remote::note_upload(&core.database, &result);
            log::info!("the pass uploaded the cloud backup");
            false
        }
        // Signed out, which the Cloud page says.
        Ok(Checked::Unneeded) | Err(VaultimeError::SignedOut(_)) => false,
        Ok(Checked::Later(_)) => {
            log::info!("the cloud backup is due later");
            true
        }
        Err(error) => {
            log::warn!("the pass did not back up to the cloud: {error}");
            owed_by(&error)
        }
    }
}

/// Syncs with the computers this phone paired with, in a network at home
/// alone, as a phone elsewhere has no network to look for one in.
fn sync_paired(core: &Opened, side: &Arc<dyn PhoneSide>, limits: &Limits) {
    if side.home_networks().is_empty() || !limits.may("the syncs with the paired computers") {
        return;
    }
    let local = core.local(Arc::clone(side), Box::new(|| {}), Box::new(|| {}));
    match pairing::device::sync_all(&local) {
        Ok(synced) if !synced.is_empty() => {
            log::info!("the pass synced with {} paired computers", synced.len());
        }
        Ok(_) => {}
        Err(error) => log::warn!("the pass did not sync with the paired computers: {error}"),
    }
}

/// Merges the newer cloud backups of the devices merged before, then the
/// artwork that came without its images, while the pass may go on. Says
/// whether work is owed.
fn merge(core: &Opened, limits: &Limits) -> bool {
    if !limits.may("the merges") {
        return false;
    }
    let assets = core.assets();
    let merged = Online::open().and_then(|online| {
        let cloud = Cloud(&online);
        let more = || limits.may("the next merge");
        let done = backup::cloud_merge::merge_due_cloud_backups(
            &core.database,
            &assets,
            &core.context,
            &cloud,
            &more,
        )?;
        if limits.may("the missing artwork") {
            backup::remote::fill_in_artwork(&core.database, &assets, &core.context.app_dir, &cloud);
        }
        Ok(done)
    });
    match merged {
        Ok(done) if !done.is_empty() => {
            log::info!("the pass merged the backups of {} devices", done.len());
            false
        }
        Ok(_) | Err(VaultimeError::SignedOut(_)) => false,
        Err(error) => {
            log::warn!("the pass did not merge the cloud backups: {error}");
            owed_by(&error)
        }
    }
}

/// The daily local backup when due, as a phone opened seldom gets none
/// otherwise, then the play slices where no window's upkeep builds them.
fn upkeep(core: &Opened, limits: &Limits) {
    if limits.may("the local backup")
        && let Err(error) = backup::auto::back_up_if_due(
            &core.database,
            &core.assets(),
            &core.context,
            AUTO_BACKUP_INTERVAL,
        )
    {
        log::warn!("the pass made no local backup: {error}");
    }
    if !core.window_runs() && limits.may("the play slices") {
        match playtime::slices::ensure_current(&core.database) {
            Ok(0) => {}
            Ok(count) => log::info!("the pass worked out the play slices of {count} sessions"),
            Err(error) => log::warn!("the pass did not build the play slices: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::constants::{
        ANDROID_SOURCE, CORE_LOCK_FILE, DATABASE_FILE, USAGE_JOURNAL_DIR, USAGE_JOURNAL_EXTENSION,
    };
    use crate::db::connection::Database;
    use crate::db::models::CreateGame;
    use crate::db::repo::games;
    use crate::integrity::ledger;
    use crate::tracking::usage::testing::{paused, resumed};

    const GAME: &str = "com.example.game";
    const MINUTE: i64 = 60_000;
    /// What a pass gets in tests, far more than they take.
    const BUDGET: Duration = Duration::from_mins(1);

    /// A phone's data folder that the app's start settled, with one game
    /// played an hour ago in its journal, and the moment the journal was
    /// copied up to.
    fn settled(name: &str) -> (crate::test_support::Scratch, i64) {
        let dir = crate::test_support::scratch(name);
        let holder = Holder::new();
        let (core, _) = holder.open_asking(&dir, false).unwrap();
        let game = games::create_game(
            &core.database,
            &CreateGame {
                title: "Game".into(),
                executable_path: None,
                install_folder: None,
                launcher_source: Some(ANDROID_SOURCE.into()),
            },
        )
        .unwrap();
        games::set_launcher_id(&core.database, &game.id, GAME).unwrap();
        let now_ms = chrono::Utc::now().timestamp_millis();
        let journal = dir.join(USAGE_JOURNAL_DIR);
        fs::create_dir_all(&journal).unwrap();
        let lines: String = [
            resumed(now_ms - 60 * MINUTE, GAME),
            paused(now_ms - 30 * MINUTE, GAME),
        ]
        .iter()
        .map(|event| serde_json::to_string(event).unwrap() + "\n")
        .collect();
        fs::write(
            journal.join(format!("2026-12-01.{USAGE_JOURNAL_EXTENSION}")),
            lines,
        )
        .unwrap();
        (dir, now_ms)
    }

    /// What the worker hands over after the copy up to `now_ms`, away from
    /// home.
    fn snapshot(now_ms: i64) -> Arc<dyn PhoneSide> {
        Arc::new(
            serde_json::from_value::<side::Snapshot>(serde_json::json!({
                "access": true,
                "nowMs": now_ms,
                "homeAllowed": true,
            }))
            .unwrap(),
        )
    }

    fn sessions_in(db: &Database) -> usize {
        crate::db::repo::sessions::list_all_sessions(db)
            .unwrap()
            .len()
    }

    fn signed_in(address: &str) {
        let key = crate::cloud::keys::AccountKey::new().unwrap();
        crate::cloud::fake::signed_in(address, "account", &key);
    }

    #[test]
    fn empty_folder_creates_nothing() {
        let root = crate::test_support::scratch("pass-empty");
        let stop = AtomicBool::new(false);
        let holder = Holder::waiting(Duration::ZERO);
        fs::create_dir_all(&*root).unwrap();
        let missing = root.join("data");
        let side = snapshot(0);
        assert_eq!(
            pass(&holder, &missing, &side, &Limits::new(&stop, BUDGET)),
            Outcome::Done
        );
        assert!(!missing.exists());
        assert_eq!(
            pass(&holder, &root, &side, &Limits::new(&stop, BUDGET)),
            Outcome::Done
        );
        assert_eq!(fs::read_dir(&*root).unwrap().count(), 0);
    }

    #[test]
    fn asking_start_opens_nothing() {
        // A database that does not open, with a backup to start from.
        let (dir, _) = settled("pass-asks");
        let first = Holder::new();
        let (core, _) = first.open_asking(&dir, false).unwrap();
        backup::auto::back_up_now(&core.database, &core.assets(), &core.context).unwrap();
        drop((core, first));
        fs::write(dir.join(DATABASE_FILE), "this is no database").unwrap();
        let holder = Holder::new();
        assert!(matches!(holder.open_quietly(&dir), Ok(None)));
        assert_eq!(
            fs::read_to_string(dir.join(DATABASE_FILE)).unwrap(),
            "this is no database",
            "nothing restored"
        );
        // The app's start still asks.
        assert!(matches!(
            holder.open_asking(&dir, false),
            Err(crate::boot::StartNotice::Asks { .. })
        ));
    }

    #[test]
    fn lost_key_left_to_app() {
        // A store that lost the key would make a start take a new one.
        let (dir, _) = settled("pass-lost-key");
        let binding = fs::read(dir.join(crate::constants::DEVICE_KEY_BINDING_FILE)).unwrap();
        secure_storage::clear_ledger_key(&ledger::key_id().unwrap()).unwrap();
        let holder = Holder::new();
        assert!(matches!(
            holder.open_quietly(&dir),
            Err(Unopened::Failed(_))
        ));
        assert_eq!(
            fs::read(dir.join(crate::constants::DEVICE_KEY_BINDING_FILE)).unwrap(),
            binding
        );
    }

    #[test]
    fn folder_without_lock_left() {
        // An install whose app did not start since this version.
        let (dir, now_ms) = settled("pass-no-lock");
        fs::remove_file(dir.join(CORE_LOCK_FILE)).unwrap();
        let holder = Holder::waiting(Duration::ZERO);
        let stop = AtomicBool::new(false);
        let side = snapshot(now_ms);
        assert_eq!(
            pass(&holder, &dir, &side, &Limits::new(&stop, BUDGET)),
            Outcome::Done
        );
        assert!(!dir.join(CORE_LOCK_FILE).exists());
    }

    #[test]
    fn reads_before_upload() {
        let (dir, now_ms) = settled("pass-order");
        let db_path = dir.join(DATABASE_FILE);
        // The backups listed twice, for the upload and for the merges.
        let (address, served) = crate::cloud::fake::serve_with(
            vec![
                ("500 Internal Server Error", "{}".into()),
                ("500 Internal Server Error", "{}".into()),
            ],
            move |request| {
                if request == 0 {
                    let read = rusqlite::Connection::open_with_flags(
                        &db_path,
                        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
                    )
                    .unwrap();
                    let count: i64 = read
                        .query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get(0))
                        .unwrap();
                    assert_eq!(count, 1, "the read came first");
                }
            },
        );
        signed_in(&address);
        let holder = Holder::waiting(Duration::ZERO);
        let stop = AtomicBool::new(false);
        let side = snapshot(now_ms);
        assert_eq!(
            pass(&holder, &dir, &side, &Limits::new(&stop, BUDGET)),
            Outcome::Done
        );
        let requests = served.join().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(
            requests[0].head.starts_with("GET /v2/backups "),
            "{}",
            requests[0].head
        );
        let core = holder.open_quietly(&dir).unwrap().unwrap();
        assert_eq!(sessions_in(&core.database), 1);
    }

    #[test]
    fn stopped_pass_does_nothing() {
        let (dir, now_ms) = settled("pass-stopped");
        let (address, served) = crate::cloud::fake::serve(Vec::new());
        signed_in(&address);
        let holder = Holder::waiting(Duration::ZERO);
        let side = snapshot(now_ms);
        let stop = AtomicBool::new(true);
        assert_eq!(
            pass(&holder, &dir, &side, &Limits::new(&stop, BUDGET)),
            Outcome::Done
        );
        // Nor does a pass whose budget is spent.
        let go = AtomicBool::new(false);
        assert_eq!(
            pass(&holder, &dir, &side, &Limits::new(&go, Duration::ZERO)),
            Outcome::Done
        );
        assert!(served.join().unwrap().is_empty());
        let core = holder.open_quietly(&dir).unwrap().unwrap();
        assert_eq!(sessions_in(&core.database), 0);
    }

    #[test]
    fn waiting_key_shares_nothing() {
        let (dir, now_ms) = settled("pass-waiting");
        let (address, served) = crate::cloud::fake::serve(Vec::new());
        signed_in(&address);
        let holder = Holder::waiting(Duration::ZERO);
        let core = holder.open_quietly(&dir).unwrap().unwrap();
        ledger::let_key_wait();
        let stop = AtomicBool::new(false);
        let side = snapshot(now_ms);
        assert_eq!(
            pass(&holder, &dir, &side, &Limits::new(&stop, BUDGET)),
            Outcome::Done
        );
        assert!(served.join().unwrap().is_empty());
        // The read went on, its pins owed.
        assert_eq!(sessions_in(&core.database), 1);
    }

    #[test]
    fn unreachable_server_owes() {
        let (dir, now_ms) = settled("pass-offline");
        let closed = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        signed_in(&format!("http://{closed}"));
        let holder = Holder::waiting(Duration::ZERO);
        let stop = AtomicBool::new(false);
        let side = snapshot(now_ms);
        assert_eq!(
            pass(&holder, &dir, &side, &Limits::new(&stop, BUDGET)),
            Outcome::Owed
        );
    }

    #[test]
    fn window_reads_itself() {
        let (dir, now_ms) = settled("pass-window");
        let holder = Holder::waiting(Duration::ZERO);
        let core = holder.open_quietly(&dir).unwrap().unwrap();
        core.window.store(true, Ordering::Release);
        let stop = AtomicBool::new(false);
        let side = snapshot(now_ms);
        assert_eq!(
            pass(&holder, &dir, &side, &Limits::new(&stop, BUDGET)),
            Outcome::Done
        );
        assert_eq!(sessions_in(&core.database), 0);
    }

    #[test]
    fn signed_out_pass_done() {
        let (dir, now_ms) = settled("pass-signed-out");
        let holder = Holder::waiting(Duration::ZERO);
        let stop = AtomicBool::new(false);
        let side = snapshot(now_ms);
        assert_eq!(
            pass(&holder, &dir, &side, &Limits::new(&stop, BUDGET)),
            Outcome::Done
        );
        let core = holder.open_quietly(&dir).unwrap().unwrap();
        assert_eq!(sessions_in(&core.database), 1);
        assert!(!core.window_runs());
    }
}
