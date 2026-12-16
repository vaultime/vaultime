// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! One pass in the background while Vaultime is closed, which a worker of
//! `WorkManager`, `PhoneSyncWorker`, starts in the app's process once it
//! copied the usage journal: hourly and once
//! `PHONE_CLOUD_BACKUP_INTERVAL_SECS` after Vaultime left the screen, with
//! a network and a battery that is not low, while play a journal copy
//! brought waits, after closing or while work is owed. It takes the
//! process's core, reads a ledger key that waits, quietly, reads play from
//! the journal up to where the copy ended, uploads the cloud backup when
//! due, syncs with the paired computers at home, merges the newer backups
//! of the other devices and makes the daily local backup, in that order, as
//! each later step carries what the read wrote and other devices see the
//! phone's play before a large merge takes the time. Each step starts only
//! while `WorkManager` did not stop the pass and its budget lasts, well
//! within the ten minutes Android gives a job. It never asks the player,
//! shows nothing and leaves whatever needs the player to the app.

use std::cell::Cell;
use std::path::Path;
use std::sync::{Arc, TryLockError};
use std::time::{Duration, Instant};

use super::shared::{Holder, Opened, Unopened};
use super::side::{self, PhoneSide};
use crate::backup::remote::{Checked, Cloud, Floor};
use crate::cloud::home;
use crate::cloud::session::{self, Online};
use crate::constants::AUTO_BACKUP_INTERVAL;
use crate::error::VaultimeError;
use crate::{backup, boot, integrity, pairing, playtime, secure_storage};

/// How a pass ended, as the worker hands it to `WorkManager`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Nothing is owed, or what is owed waits for the player, as a sign-in
    /// that ended or a locked credential store, which the app says.
    Done,
    /// A step failed in a way a pass soon after gets past: the network, a
    /// busy server or a backup due later, which `WorkManager` tries again.
    Owed,
    /// The play its worker copied still waits, and trying again soon gets no
    /// further: no paired computer took it, as while the phone is away from
    /// home, the ledger may not share it yet, the data folder did not open,
    /// the pass was cut short, or another pass ran, which read only up to its
    /// own copy. The next hourly run tries again.
    Waits,
}

/// When a pass starts no further step.
pub(crate) struct Limits<'a> {
    /// Whether `WorkManager` stopped the worker of this pass, its own flag,
    /// so no stop of another run reaches it or gets lost to it.
    stopped: &'a dyn Fn() -> bool,
    deadline: Instant,
    /// Whether a step was left out, so the pass did not do all it was to.
    cut: Cell<bool>,
}

impl<'a> Limits<'a> {
    pub(crate) fn new(stopped: &'a dyn Fn() -> bool, budget: Duration) -> Self {
        Self {
            stopped,
            deadline: Instant::now() + budget,
            cut: Cell::new(false),
        }
    }

    /// Whether the pass may start `step`, which the log says where not.
    fn may(&self, step: &str) -> bool {
        if (self.stopped)() {
            log::info!("the pass in the background was stopped before {step}");
        } else if Instant::now() >= self.deadline {
            log::info!("the pass in the background spent its time before {step}");
        } else {
            return true;
        }
        self.cut.set(true);
        false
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
            return Outcome::Waits;
        }
    };
    let began = Instant::now();
    log::info!("the pass in the background began");
    // Nothing in the background lets the credential store ask.
    let outcome = match secure_storage::quietly(|| run(holder, app_dir, side, limits)) {
        Outcome::Done if limits.cut.get() => Outcome::Waits,
        outcome => outcome,
    };
    log::info!(
        "the pass in the background ended after {} ms{}",
        began.elapsed().as_millis(),
        match outcome {
            Outcome::Done => "",
            Outcome::Owed => ", with work owed",
            Outcome::Waits => ", with play that still waits",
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
            return Outcome::Waits;
        }
        Err(Unopened::Elsewhere) => {
            log::warn!("another process holds the data folder, so the pass tries again later");
            return Outcome::Owed;
        }
        Err(Unopened::Failed(message)) => {
            log::warn!("the pass in the background did not open the data folder: {message}");
            return Outcome::Waits;
        }
    };
    // No window reads a key that waits since a start in the background,
    // and a lost one stays for the app to replace.
    if !integrity::ledger::may_share().unwrap_or(true) && limits.may("the ledger key") {
        integrity::ledger::without_new_keys(|| boot::read_key_again(&core.database));
    }
    let mut waits = false;
    if limits.may("the read") {
        match side::read_in_background(side.as_ref(), &core.database, &core.context) {
            Ok(Some(read)) => log::info!(
                "the pass read the usage history, {} sessions",
                read.sessions
            ),
            Ok(None) => log::info!("an earlier read went past the journal, so the pass reads none"),
            Err(error) => {
                log::warn!("the pass did not read the usage history: {error}");
                waits = true;
            }
        }
    }
    let mut owed = false;
    if integrity::ledger::may_share().unwrap_or(false) {
        let cloud = cloud_reachable(side.as_ref(), limits);
        if cloud {
            owed |= upload(&core, limits);
        }
        waits |= sync_paired(&core, side, limits);
        if cloud {
            owed |= merge(&core, limits);
        }
    } else {
        log::info!("play stays on this device until its ledger may share, so the pass shares none");
        waits = true;
    }
    upkeep(&core, limits);
    match (owed, waits) {
        (true, _) => Outcome::Owed,
        (false, true) => Outcome::Waits,
        (false, false) => Outcome::Done,
    }
}

/// Whether the pass may reach the cloud server this phone is signed in to:
/// not while it stands in the network at home, by the look the Cloud page
/// takes, and the player did not allow Nearby devices, as Android 17 lets a
/// connection there only time out. The Cloud page asks for it, so the pass
/// owes nothing for the cloud meanwhile. The look at a name waits for its
/// lookup, so it starts only while `limits` let the pass go on, as no step
/// that reaches the cloud would start after it either.
fn cloud_reachable(side: &dyn PhoneSide, limits: &Limits) -> bool {
    if matches!(side.home_allowed(), Ok(true)) {
        return true;
    }
    // Signed out, or a sign-in that does not read, which the steps say.
    let Ok(Some(kept)) = session::kept() else {
        return true;
    };
    if !limits.may("the look at the cloud server's address") {
        return false;
    }
    if !home::at_home(&kept.server, &side.on_link()) {
        return true;
    }
    log::info!(
        "the cloud server stands in the network at home, which Android keeps Vaultime from until the player allows Nearby devices, so the pass leaves the cloud to the app"
    );
    false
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
/// alone, as a phone elsewhere has no network to look for one in. Says
/// whether play waits for them, as none took it.
fn sync_paired(core: &Opened, side: &Arc<dyn PhoneSide>, limits: &Limits) -> bool {
    let paired = match pairing::pins::load(&core.context.app_dir) {
        Ok(pins) => pins.hosts().any(|host| host.removed().is_none()),
        Err(error) => {
            log::warn!("the pass did not read the paired computers: {error}");
            return true;
        }
    };
    if side.home_networks().is_empty() || !limits.may("the syncs with the paired computers") {
        return paired;
    }
    let local = core.local(Arc::clone(side), Box::new(|| {}), Box::new(|| {}));
    match pairing::device::sync_all(&local) {
        Ok(synced) if !synced.is_empty() => {
            log::info!("the pass synced with {} paired computers", synced.len());
            false
        }
        Ok(_) => paired,
        Err(error) => {
            log::warn!("the pass did not sync with the paired computers: {error}");
            paired
        }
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
    use std::sync::atomic::{AtomicBool, Ordering};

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

    /// A worker that `WorkManager` never stops.
    fn never() -> bool {
        false
    }

    fn signed_in(address: &str) {
        let key = crate::cloud::keys::AccountKey::new().unwrap();
        crate::cloud::fake::signed_in(address, "account", &key);
    }

    #[test]
    fn worker_matches_entry() {
        // The class and its constants, which build for Android only.
        let kotlin = fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("gen/android/app/src/main/java/org/vaultime/app/PhoneSync.kt"),
        )
        .unwrap();
        for (name, value) in [
            ("DONE", crate::constants::PHONE_PASS_DONE),
            ("OWED", crate::constants::PHONE_PASS_OWED),
            ("WAITS", crate::constants::PHONE_PASS_WAITS),
        ] {
            assert!(
                kotlin.contains(&format!("const val {name} = {value}")),
                "{name}"
            );
        }
        // The names the entry's functions in `worker.rs` are found by.
        assert!(kotlin.contains("class PhoneSync {") && kotlin.contains("companion object {"));
        let entry = "external fun pass(context: Context, dataDir: String, snapshot: String, stopped: AtomicBoolean): Int";
        assert!(kotlin.contains(entry), "{entry}");
        let rules = fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("gen/android/app/proguard-rules.pro"),
        )
        .unwrap();
        assert!(rules.contains("class org.vaultime.app.PhoneSync$Companion"));
    }

    #[test]
    fn closing_waits_backup_interval() {
        // The pass after closing finds a backup made just before it due.
        let worker = fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("gen/android/app/src/main/java/org/vaultime/app/PhoneSyncWorker.kt"),
        )
        .unwrap();
        let secs = crate::constants::PHONE_CLOUD_BACKUP_INTERVAL_SECS;
        assert!(worker.contains(&format!("const val AFTER_CLOSING_SECS = {secs}L")));
    }

    #[test]
    fn budget_ends_before_android() {
        // Android may stop a job after ten minutes, and a step that started
        // before the budget ran out still ends.
        let budget = Duration::from_secs(crate::constants::PHONE_PASS_BUDGET_SECS);
        assert!(budget + Duration::from_mins(2) <= Duration::from_mins(10));
    }

    #[test]
    fn empty_folder_creates_nothing() {
        let root = crate::test_support::scratch("pass-empty");
        let holder = Holder::new();
        fs::create_dir_all(&*root).unwrap();
        let missing = root.join("data");
        let side = snapshot(0);
        assert_eq!(
            pass(&holder, &missing, &side, &Limits::new(&never, BUDGET)),
            Outcome::Waits
        );
        assert!(!missing.exists());
        assert_eq!(
            pass(&holder, &root, &side, &Limits::new(&never, BUDGET)),
            Outcome::Waits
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
        // The play its copy brought waits for that start.
        assert_eq!(
            pass(&holder, &dir, &snapshot(0), &Limits::new(&never, BUDGET)),
            Outcome::Waits
        );
    }

    #[test]
    fn folder_without_lock_left() {
        // An install whose app did not start since this version.
        let (dir, now_ms) = settled("pass-no-lock");
        fs::remove_file(dir.join(CORE_LOCK_FILE)).unwrap();
        let holder = Holder::new();
        let side = snapshot(now_ms);
        assert_eq!(
            pass(&holder, &dir, &side, &Limits::new(&never, BUDGET)),
            Outcome::Waits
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
        let holder = Holder::new();
        let side = snapshot(now_ms);
        assert_eq!(
            pass(&holder, &dir, &side, &Limits::new(&never, BUDGET)),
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
    fn stop_ends_after_step() {
        // Stopped while the upload asks the server, so no merge follows.
        let (dir, now_ms) = settled("pass-stopped");
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = Arc::clone(&stop);
        let (address, served) = crate::cloud::fake::serve_with(
            vec![("500 Internal Server Error", "{}".into())],
            move |_| stopping.store(true, Ordering::Release),
        );
        signed_in(&address);
        let holder = Holder::new();
        let side = snapshot(now_ms);
        let stopped = || stop.load(Ordering::Acquire);
        assert_eq!(
            pass(&holder, &dir, &side, &Limits::new(&stopped, BUDGET)),
            Outcome::Waits
        );
        assert_eq!(served.join().unwrap().len(), 1);
    }

    #[test]
    fn second_pass_leaves_play_waiting() {
        // As the hourly worker's beside the one after closing, whose copy
        // came later.
        let (dir, now_ms) = settled("pass-second");
        let holder = Holder::new();
        let side = snapshot(now_ms);
        let running = holder.pass.lock().unwrap();
        assert_eq!(
            pass(&holder, &dir, &side, &Limits::new(&never, BUDGET)),
            Outcome::Waits
        );
        drop(running);
        let core = holder.open_quietly(&dir).unwrap().unwrap();
        assert_eq!(sessions_in(&core.database), 0);
    }

    #[test]
    fn play_waits_for_paired_computer() {
        let (dir, now_ms) = settled("pass-paired");
        let mut host: pairing::pins::Pin = serde_json::from_value(serde_json::json!({
            "role": "host",
            "device_id": "desktop",
            "name": "Desktop",
            "platform": "windows",
            "key": "",
            "paired_at": "2026-12-03T01:00:00Z",
        }))
        .unwrap();
        pairing::pins::update(&dir, |pins| pins.pin(host.clone())).unwrap();
        let holder = Holder::new();
        // Away from home, as a game on the way.
        let side = snapshot(now_ms);
        assert_eq!(
            pass(&holder, &dir, &side, &Limits::new(&never, BUDGET)),
            Outcome::Waits
        );
        // The read went on.
        let core = holder.open_quietly(&dir).unwrap().unwrap();
        assert_eq!(sessions_in(&core.database), 1);
        // Nothing waits for a computer that removed this phone.
        host.note_removed(pairing::pins::Removed::There);
        pairing::pins::update(&dir, |pins| pins.pin(host)).unwrap();
        assert_eq!(
            pass(&holder, &dir, &side, &Limits::new(&never, BUDGET)),
            Outcome::Done
        );
        // Pairings that do not read may hold one that waits.
        fs::write(dir.join(pairing::pins::PINS_FILE), "no pairings").unwrap();
        assert_eq!(
            pass(&holder, &dir, &side, &Limits::new(&never, BUDGET)),
            Outcome::Waits
        );
    }

    #[test]
    fn spent_budget_does_nothing() {
        let (dir, now_ms) = settled("pass-spent");
        let (address, served) = crate::cloud::fake::serve(Vec::new());
        signed_in(&address);
        let holder = Holder::new();
        let side = snapshot(now_ms);
        assert_eq!(
            pass(&holder, &dir, &side, &Limits::new(&never, Duration::ZERO)),
            Outcome::Waits
        );
        assert!(served.join().unwrap().is_empty());
        let core = holder.open_quietly(&dir).unwrap().unwrap();
        assert_eq!(sessions_in(&core.database), 0);
    }

    #[test]
    fn stop_before_start_kept() {
        // As when WorkManager stopped the worker while it copied the journal.
        let (dir, now_ms) = settled("pass-stopped-early");
        let (address, served) = crate::cloud::fake::serve(Vec::new());
        signed_in(&address);
        let holder = Holder::new();
        let side = snapshot(now_ms);
        let stopped = || true;
        assert_eq!(
            pass(&holder, &dir, &side, &Limits::new(&stopped, BUDGET)),
            Outcome::Waits
        );
        assert!(served.join().unwrap().is_empty());
        let core = holder.open_quietly(&dir).unwrap().unwrap();
        assert_eq!(sessions_in(&core.database), 0);
    }

    #[test]
    fn waiting_key_read_quietly() {
        // As after a start in the background while the store was locked.
        let (dir, now_ms) = settled("pass-key-read");
        let (address, served) = crate::cloud::fake::serve(vec![
            ("500 Internal Server Error", "{}".into()),
            ("500 Internal Server Error", "{}".into()),
        ]);
        signed_in(&address);
        let holder = Holder::new();
        holder.open_quietly(&dir).unwrap().unwrap();
        ledger::let_key_wait();
        let side = snapshot(now_ms);
        pass(&holder, &dir, &side, &Limits::new(&never, BUDGET));
        assert!(ledger::may_share().unwrap());
        assert_eq!(served.join().unwrap().len(), 2);
    }

    #[test]
    fn waiting_key_fills_first() {
        let (dir, now_ms) = settled("pass-repairs");
        let db_path = dir.join(DATABASE_FILE);
        let stray = "SELECT COUNT(*) FROM game_assets WHERE id = 'stray'";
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
                    let left: i64 = read.query_row(stray, [], |row| row.get(0)).unwrap();
                    assert_eq!(left, 0, "the fill came first");
                }
            },
        );
        signed_in(&address);
        let holder = Holder::new();
        let core = holder.open_quietly(&dir).unwrap().unwrap();
        // An image of a game the library lacks, as a restore of an older
        // version left it, which the fill removes before anything goes out.
        core.database
            .with_conn(|conn| {
                conn.execute_batch(
                    "PRAGMA foreign_keys=OFF;
                     INSERT INTO game_assets (id, game_id, asset_type, source, file_path)
                         VALUES ('stray', 'gone', 'cover', 'local_import', 'cover.png');
                     PRAGMA foreign_keys=ON;",
                )
                .map_err(crate::db::repo::map_db)
            })
            .unwrap();
        ledger::let_key_wait();
        let side = snapshot(now_ms);
        pass(&holder, &dir, &side, &Limits::new(&never, BUDGET));
        assert!(ledger::may_share().unwrap());
        assert_eq!(served.join().unwrap().len(), 2);
    }

    #[test]
    fn waiting_key_shares_nothing() {
        let (dir, now_ms) = settled("pass-waiting");
        let (address, served) = crate::cloud::fake::serve(Vec::new());
        signed_in(&address);
        let holder = Holder::new();
        let core = holder.open_quietly(&dir).unwrap().unwrap();
        ledger::let_key_wait();
        crate::secure_storage::lock_quietly(true);
        let side = snapshot(now_ms);
        assert_eq!(
            pass(&holder, &dir, &side, &Limits::new(&never, BUDGET)),
            Outcome::Waits
        );
        assert!(served.join().unwrap().is_empty());
        // The read went on, its pins owed.
        assert_eq!(sessions_in(&core.database), 1);
    }

    /// What the worker hands over after the copy up to `now_ms` in a
    /// network at home that holds the address of the fake server, with
    /// Nearby devices `allowed` or not.
    fn at_home(now_ms: i64, allowed: bool) -> Arc<dyn PhoneSide> {
        Arc::new(
            serde_json::from_value::<side::Snapshot>(serde_json::json!({
                "access": true,
                "nowMs": now_ms,
                "onLink": [{"address": "127.0.0.0", "prefix": 8}],
                "homeAllowed": allowed,
            }))
            .unwrap(),
        )
    }

    #[test]
    fn home_server_waits_for_nearby() {
        let (dir, now_ms) = settled("pass-home-server");
        let (address, served) = crate::cloud::fake::serve(Vec::new());
        signed_in(&address);
        let holder = Holder::new();
        let side = at_home(now_ms, false);
        assert_eq!(
            pass(&holder, &dir, &side, &Limits::new(&never, BUDGET)),
            Outcome::Done
        );
        assert!(served.join().unwrap().is_empty());
        // The read went on.
        let core = holder.open_quietly(&dir).unwrap().unwrap();
        assert_eq!(sessions_in(&core.database), 1);

        // Once the player allowed it, the backups are listed again.
        let (address, served) = crate::cloud::fake::serve(vec![
            ("500 Internal Server Error", "{}".into()),
            ("500 Internal Server Error", "{}".into()),
        ]);
        signed_in(&address);
        let side = at_home(now_ms, true);
        pass(&holder, &dir, &side, &Limits::new(&never, BUDGET));
        assert_eq!(served.join().unwrap().len(), 2);
    }

    #[test]
    fn unreachable_server_owes() {
        let (dir, now_ms) = settled("pass-offline");
        let closed = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        signed_in(&format!("http://{closed}"));
        let holder = Holder::new();
        let side = snapshot(now_ms);
        assert_eq!(
            pass(&holder, &dir, &side, &Limits::new(&never, BUDGET)),
            Outcome::Owed
        );
    }

    #[test]
    fn left_window_still_reads() {
        // The process the window ran in, which Android keeps after it left.
        let (dir, now_ms) = settled("pass-window-left");
        let holder = Holder::new();
        let core = holder.open_quietly(&dir).unwrap().unwrap();
        core.window.store(true, Ordering::Release);
        let side = snapshot(now_ms);
        assert_eq!(
            pass(&holder, &dir, &side, &Limits::new(&never, BUDGET)),
            Outcome::Done
        );
        assert_eq!(sessions_in(&core.database), 1);
    }

    #[test]
    fn later_read_left_alone() {
        // The window read up to a minute after the copy the pass got.
        let (dir, now_ms) = settled("pass-later-read");
        let holder = Holder::new();
        let core = holder.open_quietly(&dir).unwrap().unwrap();
        side::read_now(
            snapshot(now_ms + MINUTE).as_ref(),
            &core.database,
            &core.context,
        )
        .unwrap();
        let read_until = crate::tracking::usage::read_until(&core.database).unwrap();
        let side = snapshot(now_ms);
        assert_eq!(
            pass(&holder, &dir, &side, &Limits::new(&never, BUDGET)),
            Outcome::Done
        );
        assert_eq!(
            crate::tracking::usage::read_until(&core.database).unwrap(),
            read_until
        );
        assert_eq!(sessions_in(&core.database), 1);
    }

    #[test]
    fn signed_out_pass_done() {
        let (dir, now_ms) = settled("pass-signed-out");
        let holder = Holder::new();
        let side = snapshot(now_ms);
        assert_eq!(
            pass(&holder, &dir, &side, &Limits::new(&never, BUDGET)),
            Outcome::Done
        );
        let core = holder.open_quietly(&dir).unwrap().unwrap();
        assert_eq!(sessions_in(&core.database), 1);
        assert!(!core.window_runs());
    }
}
