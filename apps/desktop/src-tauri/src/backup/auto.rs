// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Automatic local backups, once a day while Vaultime runs and when it quits,
//! before each merge, and once play ended for the sync folder, see
//! `hand_over_after_play`. Each sort gets its own folder name prefix, so only
//! the newest few of each are kept, merges never push out the daily ones,
//! and backups made by hand are never touched. A PC counts only the backups
//! its manifests name, so several PCs can share a folder. The daily ones go
//! to the folder the player picked, the others stay in the data folder, so
//! a drive that is away or slow never holds up a merge, a paired device or
//! quitting, whose backup the next daily one carries over. Which backup is
//! newer goes by the history it holds and then its place in line, see
//! `Place`, never by a clock that can be set back,
//! and how old one is by the clock that counts through sleep where it can. A
//! folder macOS asks about waits until the window showed, see `guarded`.

use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, SystemTime};

use chrono::{NaiveDateTime, Utc};
use log::{info, warn};

use super::guarded;
use super::taken::Taken;
use super::{BACKUP_MANIFEST_FILE, DATABASE_FILE, LocalBackupSummary, export_backup_to};
use crate::AppContext;
use crate::assets::AssetManager;
use crate::constants::{
    AFTER_PLAY_BACKUP_KEEP, AFTER_PLAY_BACKUP_PREFIX, AUTO_BACKUP_DIR, AUTO_BACKUP_ENABLED_SETTING,
    AUTO_BACKUP_FOLDER_SETTING, AUTO_BACKUP_INTERVAL, AUTO_BACKUP_KEEP,
    AUTO_BACKUP_ON_QUIT_MIN_AGE, AUTO_BACKUP_PREFIX, AUTO_BACKUP_STATE_FILE,
    AUTO_BACKUP_UNFINISHED_AGE, PAIRED_BACKUP_KEEP, PAIRED_BACKUP_PREFIX, QUIT_BACKUP_PREFIX,
    RESTORE_SAFETY_BACKUP_KEEP, RESTORE_SAFETY_BACKUP_PREFIX, SAFETY_BACKUP_KEEP,
    SAFETY_BACKUP_PREFIX,
};
use crate::db::connection::Database;
use crate::db::models::BackupSnapshot;
use crate::db::repo::{backup_snapshots, settings};
use crate::error::{Result, VaultimeError};
use crate::integrity;
use crate::platform::clock::SinceBoot;

/// A sort of automatic backup: its folder name prefix, how many are kept
/// and its label in the backup history, none for a sort the history leaves
/// out.
struct Kind {
    prefix: &'static str,
    keep: usize,
    label: Option<&'static str>,
}

/// The label of the daily backups in the backup history.
const DAILY_LABEL: &str = "Automatic";

const DAILY: Kind = Kind {
    prefix: AUTO_BACKUP_PREFIX,
    keep: AUTO_BACKUP_KEEP,
    label: Some(DAILY_LABEL),
};

const BEFORE_MERGE: Kind = Kind {
    prefix: SAFETY_BACKUP_PREFIX,
    keep: SAFETY_BACKUP_KEEP,
    label: Some("Before a merge"),
};

const PAIRED: Kind = Kind {
    prefix: PAIRED_BACKUP_PREFIX,
    keep: PAIRED_BACKUP_KEEP,
    label: Some("For paired devices"),
};

const BEFORE_RESTORE: Kind = Kind {
    prefix: RESTORE_SAFETY_BACKUP_PREFIX,
    keep: RESTORE_SAFETY_BACKUP_KEEP,
    label: Some("Before a restore"),
};

/// The backup on quit, which waits in the data folder until the next daily
/// check carries it into the folder of the daily ones, see `carry_over`.
const QUIT: Kind = Kind {
    prefix: QUIT_BACKUP_PREFIX,
    keep: AUTO_BACKUP_KEEP,
    label: DAILY.label,
};

/// The backup that hands play over to the sync folder, see
/// `hand_over_after_play`. The history leaves it out, as up to one an hour
/// would push the daily ones out of it.
const AFTER_PLAY: Kind = Kind {
    prefix: AFTER_PLAY_BACKUP_PREFIX,
    keep: AFTER_PLAY_BACKUP_KEEP,
    label: None,
};

/// Every sort, to read the time a backup's name ends in.
const KINDS: [&Kind; 6] = [
    &DAILY,
    &QUIT,
    &BEFORE_MERGE,
    &PAIRED,
    &BEFORE_RESTORE,
    &AFTER_PLAY,
];

/// Where automatic backups go: the folder picked in Settings, otherwise a
/// folder in Vaultime's data folder. A setting that does not read fails, so
/// no backup goes to another folder than the one picked.
pub fn folder(db: &Database, app_dir: &Path) -> Result<PathBuf> {
    Ok(settings::get_setting(db, AUTO_BACKUP_FOLDER_SETTING)
        .map_err(unread)?
        .filter(|folder| !folder.trim().is_empty())
        .map_or_else(|| app_dir.join(AUTO_BACKUP_DIR), PathBuf::from))
}

/// On unless the setting says `false`. A setting that does not read fails,
/// so backups the player turned off never come back on by themselves.
pub fn enabled(db: &Database) -> Result<bool> {
    Ok(settings::get_setting(db, AUTO_BACKUP_ENABLED_SETTING)
        .map_err(unread)?
        .is_none_or(|value| value != "false"))
}

/// Why automatic backups stop when their settings do not read.
fn unread(error: VaultimeError) -> VaultimeError {
    VaultimeError::Backup(format!(
        "the settings of automatic backups did not read: {}",
        error.user_message().trim_end_matches('.')
    ))
}

/// A lock for each folder daily backups go to, held while one is written
/// there: the daily check, the backup on quit and the one for a new sync
/// folder, which prune the folder and would take a backup another is still
/// writing. Taken before the ledger lock of `ledger_moves`, never after it,
/// as a daily backup holds that lock only while it takes what it holds and
/// to look before and after its manifest goes in place, see `write_daily`.
/// The backups before a merge, for paired devices and before a restore take
/// none: they hold the ledger lock throughout, which keeps them apart, stay
/// in the data folder and prune only their own sort, so none of them waits
/// for a folder the player picked. Each lock lives as long as the app, and
/// there are only as many as folders were picked.
static RUNNING: FolderLocks = LazyLock::new(Mutex::default);

/// A lock for each folder of automatic backups that pruning, putting a
/// sound image back into older backups and deleting one that turned out
/// damaged or was left out take, so none of them works on a backup another
/// deletes, which would leave a folder without a manifest. Every backup
/// takes it whatever else it holds, last and only for those steps, so it
/// waits for nothing else.
static TIDYING: FolderLocks = LazyLock::new(Mutex::default);

/// A lock for each folder, made the first time, see `lock_of`.
type FolderLocks = LazyLock<Mutex<HashMap<PathBuf, &'static Mutex<()>>>>;

#[cfg(test)]
thread_local! {
    /// Runs on this thread once a daily backup is written but for its
    /// manifest, outside the ledger lock, for tests of what goes on meanwhile.
    static WRITING: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
    /// Runs on this thread when it finds the lock that tidies a folder taken
    /// and is about to wait for it, for tests of what that lock keeps apart.
    pub(super) static TIDY_WAITING: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
    /// Runs on this thread once a backup on quit is renamed to a daily one.
    static RENAMED: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
    /// Runs on this thread once a daily backup put its manifest in place,
    /// before it looks again under the ledger lock that no restore came, for
    /// tests of what goes on meanwhile.
    static PLACED: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// When the last daily check failed and why, by the data folder of the
/// app, until a later one gets through, for the backup history to show.
static FAILED: LazyLock<Mutex<HashMap<PathBuf, Failed>>> = LazyLock::new(Mutex::default);

/// When a daily check failed, why, and whether macOS refused its folder.
type Failed = (String, String, bool);

/// When each automatic backup written in this run finished, by its folder,
/// so how old it is goes by the clock that counts from the start of the
/// device through sleep and never jumps. One from an earlier run, or from a
/// system without that clock, goes by the time of its manifest, see
/// `finished_ago`.
static FINISHED: LazyLock<Mutex<HashMap<PathBuf, SinceBoot>>> = LazyLock::new(Mutex::default);

/// When the newest daily backup or backup on quit of this run finished,
/// with the PC it names, by the data folder of the app, for quitting, which
/// reads no folder the player picked. A restore forgets it, as the backup
/// history then is that of the backup it restored.
static DAILY_FINISHED: LazyLock<Mutex<HashMap<PathBuf, (String, SinceBoot)>>> =
    LazyLock::new(Mutex::default);

/// Held while a new automatic backup takes its place in line.
static IN_LINE: Mutex<()> = Mutex::new(());

/// What automatic backups keep beside the database, see
/// `AUTO_BACKUP_STATE_FILE`.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Kept {
    /// The place in line of the newest automatic backup made here.
    #[serde(default)]
    sequence: u64,
}

/// Makes an automatic backup when the newest one is at least `min_age` old
/// and holds less than this one would, then deletes all but the newest few,
/// and copies it into the sync folder. Returns the new backup, if any. A
/// failure is kept for `failed_check`.
pub fn back_up_if_due(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    min_age: Duration,
) -> Result<Option<LocalBackupSummary>> {
    let done = back_up(db, asset_manager, app_context, min_age, false);
    // Looked at once here, so the history never waits on the folder.
    let refused =
        done.is_err() && folder(db, &app_context.app_dir).is_ok_and(|picked| refused_now(&picked));
    let mut failed = FAILED.lock().unwrap_or_else(PoisonError::into_inner);
    match &done {
        Ok(_) => failed.remove(&app_context.app_dir),
        Err(error) => failed.insert(
            app_context.app_dir.clone(),
            (
                Utc::now().format(HISTORY_TIME_FORMAT).to_string(),
                error.user_message(),
                refused,
            ),
        ),
    };
    done
}

/// How the backup history writes a time, as SQLite's `datetime` does.
const HISTORY_TIME_FORMAT: &str = "%Y-%m-%d %H:%M:%S";

/// The entry the backup history shows first while the daily checks of the
/// app at `app_dir` fail: when the last one did, why and what to do.
pub fn failed_check(db: &Database, app_dir: &Path) -> Option<BackupSnapshot> {
    let (at, problem, refused) = FAILED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(app_dir)
        .cloned()?;
    let next = if crate::db::dangling::waits_for_repair(&problem) {
        // Another folder takes no backup of rows that point at nothing, and
        // the problem says itself what to do.
        ""
    } else if cfg!(desktop) {
        " Vaultime tries again within the hour, or pick another folder with Change."
    } else {
        " Vaultime tries again within the hour."
    };
    Some(BackupSnapshot {
        id: format!("failed-{at}"),
        created_at: at,
        source_device_id: None,
        checksum: String::new(),
        remote_path: folder(db, app_dir)
            .ok()
            .map(|folder| folder.to_string_lossy().into_owned()),
        restore_point_label: Some(format!(
            "Automatic backup failed: {}.{next}",
            problem.trim_end_matches('.')
        )),
        refused_by_system: refused.then_some(true),
    })
}

/// Whether macOS refuses Vaultime `folder` now, one it guards until the
/// player allows it. Looked at only while work Vaultime does by itself may
/// reach it.
fn refused_now(folder: &Path) -> bool {
    guarded::asks_about(folder)
        && guarded::may_reach(folder)
        && fs::read_dir(folder).is_err_and(|error| error.kind() == ErrorKind::PermissionDenied)
}

/// The check when the app starts. On a desktop it backs up as quitting would
/// have, once the newest is `AUTO_BACKUP_ON_QUIT_MIN_AGE` old and something
/// changed since, so the play of a session whose backup on quit was skipped,
/// or that ended in a crash or a power cut, gets one now. A phone, which
/// makes no backup on quit, keeps to the daily one, as its seven backups
/// would otherwise cover only the last few starts.
pub fn back_up_at_start(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
) -> Result<Option<LocalBackupSummary>> {
    let min_age = if cfg!(mobile) {
        AUTO_BACKUP_INTERVAL
    } else {
        AUTO_BACKUP_ON_QUIT_MIN_AGE
    };
    back_up_if_due(db, asset_manager, app_context, min_age)
}

/// The backup on quit, which goes to the data folder, so a folder the
/// player picked or a sync folder that is away, like a NAS that is off, or
/// a share that does not answer cannot hold up quitting. The next backup
/// carries it there, see `carry_over`, and copies it into the sync folder.
/// A merge or an upload that runs meanwhile leaves it to the next start.
pub fn back_up_on_quit(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
) -> Result<Option<LocalBackupSummary>> {
    back_up(
        db,
        asset_manager,
        app_context,
        AUTO_BACKUP_ON_QUIT_MIN_AGE,
        true,
    )
}

fn back_up(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    min_age: Duration,
    quitting: bool,
) -> Result<Option<LocalBackupSummary>> {
    // Quitting never waits: not for another daily backup into the data
    // folder, and not for a merge or an upload, which hold the ledger lock
    // for long, and a merge the database too, which reading a setting would
    // wait for.
    let skipped = || {
        info!("another backup, a merge or an upload runs, so the backup waits for the next start");
        Ok(None)
    };
    let device = this_pc()?;
    let data = app_context.app_dir.join(AUTO_BACKUP_DIR);
    // Quitting reads no folder the player picked, and neither does a check
    // while that is one macOS asks about and the window never showed. The
    // backup then waits in the data folder as a backup on quit, which the
    // next check that reaches the folder carries there, and this run, else
    // the history, says when the newest daily backup was made.
    let (enabled, picked, made_lately, stand_in) = if quitting {
        let Some(_ledger) = free_ledger(db) else {
            return skipped();
        };
        let made_lately = daily_made_within(db, &app_context.app_dir, &device, min_age);
        (enabled(db)?, data.clone(), made_lately, true)
    } else {
        let picked = folder(db, &app_context.app_dir)?;
        if guarded::may_reach(&picked) {
            (enabled(db)?, picked, false, false)
        } else {
            info!("the folder for automatic backups waits until the window showed");
            let made_lately = daily_made_within(db, &app_context.app_dir, &device, min_age);
            (enabled(db)?, data.clone(), made_lately, true)
        }
    };
    if !enabled {
        return Ok(None);
    }
    let Some(running) = running_for(&picked, quitting) else {
        return skipped();
    };
    // Made and read outside the ledger lock, as a folder that is away or a
    // share that stops answering may take long to say so.
    let Some(folder) = made_folder(&picked, app_context)? else {
        return Err(away(&picked));
    };
    if !stand_in {
        carry_over(db, app_context, &folder, &device);
        for kind in KINDS {
            clear_unfinished(&data, kind);
        }
    }
    // The data folder standing in also holds the daily ones, unless the
    // player picked another folder.
    let (kinds, kind): (&[&Kind], _) = if stand_in {
        (&[&DAILY, &QUIT], &QUIT)
    } else {
        (&[&DAILY], &DAILY)
    };
    let fresh = made_lately || newest_age(&folder, &device, kinds).is_some_and(|age| age < min_age);
    let newest = newest_among(&folder, &device, kinds);
    let noted = newest.as_deref().and_then(fingerprint_of);
    let seen = newest_in_line(&[&folder, &data], &device);
    let due = {
        let Some(_ledger) = ledger_for(db, quitting) else {
            return skipped();
        };
        take_if_due(
            db,
            asset_manager,
            app_context,
            &device,
            Looked {
                fresh,
                noted: noted.as_deref(),
                seen,
            },
        )?
    };
    // The backup the sync folder gets: the new one, or the newest when it
    // holds what a new one would, as a sync folder that was away gets it
    // once it is back.
    let (made, copied) = match &due {
        Due::Taken(taken) => {
            let made = write_daily(db, app_context, &folder, taken, kind, quitting)?;
            let copied = made
                .as_ref()
                .map(|summary| PathBuf::from(&summary.backup_path));
            (made, copied)
        }
        Due::Unchanged => {
            if let Some(newest) = &newest {
                info!("nothing changed since the backup {}", newest.display());
            }
            (None, newest)
        }
        Due::Fresh => (None, newest),
    };
    drop(due);
    if !stand_in {
        drop_left_behind(&folder, app_context, &device);
    }
    // A sync folder that does not answer must hold up no other backup.
    drop(running);
    // A backup on quit that waits for its folder goes to the sync folder as
    // the daily one it becomes.
    if !quitting && let Some(copied) = copied {
        copy_to_sync_folder(db, &copied);
    }
    Ok(made)
}

/// Whether this run, else the backup history, says the newest daily backup
/// of `device` was made less than `min_age` ago, see `daily_finished_within`
/// and `noted_within`.
fn daily_made_within(db: &Database, app_dir: &Path, device: &str, min_age: Duration) -> bool {
    daily_finished_within(app_dir, device, min_age)
        .unwrap_or_else(|| noted_within(db, device, min_age))
}

/// What a daily backup starts from, see `take_if_due`.
enum Due {
    /// The newest is younger than asked for.
    Fresh,
    /// The newest holds what a new one would.
    Unchanged,
    /// A new one, taken.
    Taken(Box<Taken>),
}

/// What the backups of a PC in the folder of its daily ones said, read
/// before the ledger lock, see `take_if_due`.
struct Looked<'a> {
    /// The newest is younger than asked for.
    fresh: bool,
    /// What the newest holds.
    noted: Option<&'a str>,
    /// The newest place in line among them and those of the data folder.
    seen: u64,
}

/// Whether a daily backup of `device` is due, from what its backups said,
/// `looked`, read before the ledger lock, which the caller holds now, and if
/// so takes it as the next in line. A restore meanwhile may have made this
/// PC another one, whose backups were not looked at, so a new one is taken
/// then.
fn take_if_due(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    device: &str,
    looked: Looked<'_>,
) -> Result<Due> {
    let same_pc = this_pc()? == device;
    if same_pc && looked.fresh {
        return Ok(Due::Fresh);
    }
    let fingerprint = super::fingerprint::of_backup(db, asset_manager.cache_dir())?;
    if same_pc && looked.noted == Some(fingerprint.as_str()) {
        return Ok(Due::Unchanged);
    }
    crate::db::dangling::ensure_none(db)?;
    let sequence = next_in_line(&app_context.app_dir, looked.seen)?;
    Taken::take(db, asset_manager, app_context, fingerprint, sequence)
        .map(|taken| Due::Taken(Box::new(taken)))
}

/// Writes the daily backup `taken` holds into `folder` and puts its
/// manifest in place outside the ledger lock, as a folder the player picked
/// may be slow or away, and notes it under the lock, unless a restore came
/// between, whose new key or takeover makes it the backup of a PC this one
/// no longer is. The lock is taken only to look, before the manifest goes
/// in place and after, and such a backup is deleted once it is let go. A
/// crash between leaves a true backup of what this PC held before the
/// restore. Play since it was taken goes into the next one. The lock of the
/// folder, see `running_in`, is held. It is a backup of `kind`, the daily
/// sort or one on quit, and quitting never waits for the ledger lock.
fn write_daily(
    db: &Database,
    app_context: &AppContext,
    folder: &Path,
    taken: &Taken,
    kind: &Kind,
    quitting: bool,
) -> Result<Option<LocalBackupSummary>> {
    let device = taken.device_id();
    let previous = newest_among(folder, device, &KINDS);
    let written = taken.write(folder, kind.prefix, previous.as_deref())?;
    #[cfg(test)]
    if let Some(meanwhile) = WRITING.with(std::cell::RefCell::take) {
        meanwhile();
    }
    let still_this_pc = || ledger_for(db, quitting).map(|_ledger| taken.still_this_pc());
    if let Some(why) = left_out(still_this_pc()) {
        info!("{why}");
        written.discard();
        return Ok(None);
    }
    let summary = written.finish()?;
    #[cfg(test)]
    if let Some(meanwhile) = PLACED.with(std::cell::RefCell::take) {
        meanwhile();
    }
    let noted = ledger_for(db, quitting).map(|_ledger| {
        let same = taken.still_this_pc();
        if same {
            note(db, &summary, kind);
        }
        same
    });
    let backup = PathBuf::from(&summary.backup_path);
    if let Some(why) = left_out(noted) {
        info!("{why}");
        super::remove_backup_dir(&backup);
        return Ok(None);
    }
    if let Some(now) = SinceBoot::now() {
        note_finished(&backup, now.clone());
        lock(&DAILY_FINISHED).insert(app_context.app_dir.clone(), (device.to_owned(), now));
    }
    prune(folder, kind, device, &backup);
    info!("automatic backup written to {}", summary.backup_path);
    Ok(Some(summary))
}

/// Why a daily backup is left out, from whether this PC is still the PC it
/// was taken as, none when quitting found the ledger lock busy.
fn left_out(still_this_pc: Option<bool>) -> Option<&'static str> {
    match still_this_pc {
        Some(true) => None,
        Some(false) => Some("a restore came while the backup was written, so it is left out"),
        None => Some("a merge or an upload came, so the backup waits for the next start"),
    }
}

/// Carries the backups on quit of `device`, which wait in the data folder,
/// into `folder`, the one daily backups go to, as daily ones, oldest first,
/// each unless that holds a newer one or one that holds the same, then
/// deletes the backups on quit. Several wait after checks that kept out of
/// a folder macOS asks about. In the data folder itself each is renamed,
/// into another folder copied and checked, and the history follows it. One
/// that could not be carried waits with the rest for the next check. The
/// lock of `folder` is held, and the data folder is tidied to delete them,
/// see `TIDYING`.
fn carry_over(db: &Database, app_context: &AppContext, folder: &Path, device: &str) {
    let data = app_context.app_dir.join(AUTO_BACKUP_DIR);
    let quits: Vec<PathBuf> = backups_of(&data, &QUIT)
        .into_iter()
        .filter(|backup| made_by(backup, device))
        .collect();
    if quits.is_empty() {
        return;
    }
    let mut newest = newest_of(folder, device, &DAILY);
    let mut carried_any = false;
    for quit in &quits {
        let newer_there = newest
            .as_deref()
            .is_some_and(|newest| place_of(newest) >= place_of(quit));
        let held_there = fingerprint_of(quit)
            .is_some_and(|holds| newest.as_deref().and_then(fingerprint_of) == Some(holds));
        if newer_there || held_there {
            continue;
        }
        match carry_one(db, &data, folder, quit, newest.as_deref()) {
            Ok(carried) => {
                newest = Some(carried);
                carried_any = true;
            }
            Err(error) => {
                warn!(
                    "could not carry the backup {} over to {}: {error}",
                    quit.display(),
                    folder.display()
                );
                return;
            }
        }
    }
    if carried_any {
        prune_to(folder, &DAILY, device, DAILY.keep, newest.as_deref());
    }
    for quit in &quits {
        super::remove_backup_dir(quit);
    }
}

/// Carries the backup on quit `quit` into `folder` as a daily one, linking
/// the images it shares with `previous`, and points the history at it.
fn carry_one(
    db: &Database,
    data: &Path,
    folder: &Path,
    quit: &Path,
    previous: Option<&Path>,
) -> Result<PathBuf> {
    let carried = if same_folder(folder, data) {
        // A repair of the data folder never meets it halfway renamed.
        let _tidying = tidying(data);
        renamed_daily(quit)
    } else {
        super::carry(quit, folder, DAILY.prefix, previous)
    }?;
    info!("carried the backup on quit to {}", carried.display());
    let finished = lock(&FINISHED).get(quit).cloned();
    if let Some(at) = finished {
        note_finished(&carried, at);
    }
    if let Err(error) =
        backup_snapshots::repoint(db, &quit.to_string_lossy(), &carried.to_string_lossy())
    {
        warn!("the backup history still names the backup on quit: {error}");
    }
    Ok(carried)
}

/// Renames the backup on quit `quit` to a daily one in its folder.
fn renamed_daily(quit: &Path) -> Result<PathBuf> {
    let name =
        daily_name(quit).ok_or_else(|| VaultimeError::Backup("not a backup on quit".into()))?;
    let daily = quit.with_file_name(name);
    fs::rename(quit, &daily).map_err(|error| {
        VaultimeError::Backup(format!("could not rename the backup on quit: {error}"))
    })?;
    #[cfg(test)]
    if let Some(renamed) = RENAMED.with(std::cell::RefCell::take) {
        renamed();
    }
    Ok(daily)
}

/// Deletes the backups before a merge and for paired devices that older
/// versions kept in `folder`, the one the player picked, as the data folder
/// gets newer ones in their place: those of this PC that are not among the
/// newest few of their sort in both folders, by their place in line. Done
/// with the daily backup, which reaches that folder anyway, so a merge never
/// waits for it.
fn drop_left_behind(folder: &Path, app_context: &AppContext, device: &str) {
    let data = app_context.app_dir.join(AUTO_BACKUP_DIR);
    if same_folder(folder, &data) {
        return;
    }
    for kind in [&BEFORE_MERGE, &PAIRED] {
        let places = |folder: &Path| -> Vec<Place> {
            backups_of(folder, kind)
                .iter()
                .filter(|backup| made_by(backup, device))
                .map(|backup| place_of(backup))
                .collect()
        };
        let mut both: Vec<(Place, bool)> = places(folder)
            .into_iter()
            .map(|place| (place, true))
            .chain(places(&data).into_iter().map(|place| (place, false)))
            .collect();
        both.sort_by(|(one, _), (other, _)| other.cmp(one));
        let kept_here = both
            .iter()
            .take(kind.keep)
            .filter(|(_, here)| *here)
            .count();
        prune_to(folder, kind, device, kept_here, None);
    }
}

/// Whether two paths name one folder, also when spelled another way, as
/// with other capitals or through a link.
fn same_folder(a: &Path, b: &Path) -> bool {
    a == b || matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

/// The lock of `folder` in `locks`, made the first time, by its canonical
/// path, so two spellings of one folder, as through a link or a mapped
/// drive, share one lock.
fn lock_of(locks: &FolderLocks, folder: &Path) -> &'static Mutex<()> {
    locks
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(canonical(folder))
        .or_insert_with(|| Box::leak(Box::new(Mutex::new(()))))
}

/// `folder` as `fs::canonicalize` spells it, one not there yet by its
/// parent's, else as it is. Only folders the caller reads anyway come here,
/// never one the player picked while quitting.
pub(super) fn canonical(folder: &Path) -> PathBuf {
    fs::canonicalize(folder)
        .ok()
        .or_else(|| {
            Some(
                fs::canonicalize(folder.parent()?)
                    .ok()?
                    .join(folder.file_name()?),
            )
        })
        .unwrap_or_else(|| folder.to_path_buf())
}

/// The lock held while a daily backup is written into `folder`.
fn running_in(folder: &Path) -> MutexGuard<'static, ()> {
    lock_of(&RUNNING, folder)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// The lock held while backups in `folder` are pruned, repaired or deleted,
/// see `TIDYING`.
pub(super) fn tidying(folder: &Path) -> MutexGuard<'static, ()> {
    let lock = lock_of(&TIDYING, folder);
    match lock.try_lock() {
        Ok(guard) => return guard,
        Err(TryLockError::Poisoned(poisoned)) => return poisoned.into_inner(),
        Err(TryLockError::WouldBlock) => {}
    }
    #[cfg(test)]
    if let Some(waiting) = TIDY_WAITING.with(std::cell::RefCell::take) {
        waiting();
    }
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `running_in`, which quitting takes only while it is free.
fn running_for(folder: &Path, quitting: bool) -> Option<MutexGuard<'static, ()>> {
    if !quitting {
        return Some(running_in(folder));
    }
    match lock_of(&RUNNING, folder).try_lock() {
        Ok(guard) => Some(guard),
        Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

/// The ledger lock of `ledger_moves`, which quitting takes only while it is
/// free.
fn ledger_for(db: &Database, quitting: bool) -> Option<super::LedgerMoves<'_>> {
    if quitting {
        free_ledger(db)
    } else {
        Some(super::ledger_moves(db))
    }
}

/// The ledger lock of `ledger_moves`, when it is free now.
fn free_ledger(db: &Database) -> Option<super::LedgerMoves<'_>> {
    db.ledger_lock().try_lock()
}

/// Copies an automatic backup into the sync folder, if one is set. One that
/// is away, like a NAS that is off, or one macOS asks about while the window
/// never showed, gets a backup at a later check.
fn copy_to_sync_folder(db: &Database, backup: &Path) {
    if super::folder::waits(db) {
        info!("the sync folder waits until the window showed");
        return;
    }
    let as_daily = daily_name(backup);
    let published = match &as_daily {
        Some(name) => super::folder::publish_as(db, backup, name),
        None => super::folder::publish(db, backup),
    };
    if let Err(error) = published {
        warn!("could not copy the backup into the sync folder: {error}");
    }
}

/// The name of the daily backup the backup on quit `backup` becomes once
/// carried, none for another sort.
fn daily_name(backup: &Path) -> Option<String> {
    let stamp = backup.file_name()?.to_str()?.strip_prefix(QUIT.prefix)?;
    Some(format!("{}{stamp}", DAILY.prefix))
}

/// Saves a backup before a merge in the data folder, also when daily backups
/// are off, so a restore can undo the merge. It never goes to the sync folder.
/// The merge holds the ledger lock already.
pub fn back_up_before_merge(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
) -> Result<LocalBackupSummary> {
    let folder = made_data_folder(app_context)?;
    write_backup(db, asset_manager, app_context, &folder, &BEFORE_MERGE)
}

/// Saves a backup before a restore in the data folder, also when daily
/// backups are off, so restoring it undoes the restore. Merges never push it
/// out, and neither do restores that fail and are tried again, as the newest
/// one is taken again while it holds what this one would. The oldest of its
/// sort goes only once the restore went through, see `note_before_restore`,
/// as it may be the backup the restore restores. A database without games
/// and sessions, like a new one, has nothing to keep. Rows that point at
/// nothing do not stop it, see `db::dangling::ensure_none`, as the restore
/// is the way out of a fill that keeps failing, and a restore of it gives
/// them stand-ins. The restore holds the ledger lock already.
pub(crate) fn back_up_before_restore(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
) -> Result<Option<LocalBackupSummary>> {
    let empty = db.with_conn(|conn| {
        conn.query_row(
            "SELECT NOT EXISTS (SELECT 1 FROM games) AND NOT EXISTS (SELECT 1 FROM sessions)",
            [],
            |row| row.get::<_, bool>(0),
        )
        .map_err(crate::db::repo::map_db)
    })?;
    if empty {
        return Ok(None);
    }
    let folder = made_data_folder(app_context)?;
    let fingerprint = super::fingerprint::of_backup(db, asset_manager.cache_dir())?;
    if let Some(newest) = newest_of(&folder, &this_pc()?, &BEFORE_RESTORE)
        && fingerprint_of(&newest).as_ref() == Some(&fingerprint)
    {
        let summary = super::summary_from_manifest(&super::read_manifest(&newest)?, &newest);
        return Ok(Some(summary));
    }
    write_unpruned(db, asset_manager, app_context, &folder, &BEFORE_RESTORE).map(Some)
}

/// Notes the backup saved before a restore in the history of the restored
/// database, which replaced the one that noted it, and deletes the oldest of
/// its sort past the newest few now that the restore went through. The
/// daily backup this run made counts no more for quitting, as the history
/// does not either, see `noted_within`.
pub(crate) fn note_before_restore(
    db: &Database,
    app_context: &AppContext,
    before: &LocalBackupSummary,
) {
    note(db, before, &BEFORE_RESTORE);
    lock(&DAILY_FINISHED).remove(&app_context.app_dir);
    prune(
        &app_context.app_dir.join(AUTO_BACKUP_DIR),
        &BEFORE_RESTORE,
        &before.source_device_id,
        Path::new(&before.backup_path),
    );
}

/// The backup to hand a paired device, from the data folder alone, as the
/// guest fetches it once this returned and a folder the player picked may
/// be slow, away or changed by a sync service by then: the newest one made
/// for paired devices or the newest daily one there while it holds what
/// the database holds, else a new one for paired devices, also while
/// automatic backups are off. That is made again at most every `min_age`,
/// and until then the newest one is handed over. A daily one counts once
/// the history notes it, which it does only after it looked that no
/// restore came while its manifest went in place.
pub fn for_paired(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    min_age: Duration,
) -> Result<PathBuf> {
    // A restore moves the ledger, which a backup must not read halfway.
    let _ledger = super::ledger_moves(db);
    let folder = made_data_folder(app_context)?;
    let device = this_pc()?;
    let paired = newest_of(&folder, &device, &PAIRED);
    let daily = newest_of(&folder, &device, &DAILY)
        .filter(|daily| backup_snapshots::notes(db, &daily.to_string_lossy()).unwrap_or(false));
    let fingerprint = super::fingerprint::of_backup(db, asset_manager.cache_dir())?;
    if let Some(same) = [&paired, &daily]
        .into_iter()
        .flatten()
        .find(|backup| fingerprint_of(backup).as_ref() == Some(&fingerprint))
    {
        return Ok(same.clone());
    }
    let made_lately = paired
        .as_deref()
        .and_then(age_of)
        .is_some_and(|age| age < min_age);
    let newest = [paired, daily]
        .into_iter()
        .flatten()
        .max_by_key(|backup| place_of(backup));
    if made_lately && let Some(newest) = newest {
        return Ok(newest);
    }
    let summary = write_backup(db, asset_manager, app_context, &folder, &PAIRED)?;
    Ok(PathBuf::from(summary.backup_path))
}

/// Hands this PC's play over to the sync folder once it settled, see
/// `after_play`: the newest daily backup while it holds what the database
/// holds, else the newest backup after play in the data folder while that
/// does, else a new one there. Nothing goes while automatic backups are
/// off, no sync folder is set, or this PC holds nothing of the player's own.
/// The copy goes as every copy into the sync folder does, see
/// `folder::publish`, which reads the folder again under its lock and seals
/// what goes into an encrypted one. Says whether the play is handed over,
/// or need not be: not while the folder waits until the window showed, or
/// a restore came between, so the next hour tries again, as it does after a
/// failure, also while this PC may not share, see `ledger::may_share`.
pub fn hand_over_after_play(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
) -> Result<bool> {
    if !enabled(db)? || super::folder::root(db).is_none() {
        return Ok(true);
    }
    if super::folder::waits(db) {
        info!("the sync folder waits until the window showed, so play goes there later");
        return Ok(false);
    }
    if !super::holds_own(db)? {
        return Ok(true);
    }
    // Checked before a backup is made for it, and again as it goes in.
    crate::integrity::ledger::ensure_shareable()?;
    let device = this_pc()?;
    // Read outside the ledger lock, as the folder of the daily ones may be
    // slow, and macOS may ask about it until the window showed.
    let picked = folder(db, &app_context.app_dir)?;
    let daily = guarded::may_reach(&picked)
        .then(|| newest_of(&picked, &device, &DAILY))
        .flatten();
    let noted = daily.as_deref().and_then(fingerprint_of);
    let backup = {
        // A restore moves the ledger, which a backup must not read halfway.
        let _ledger = super::ledger_moves(db);
        if this_pc()? != device {
            info!("a restore came before play was handed over, so the next hour tries again");
            return Ok(false);
        }
        let fingerprint = super::fingerprint::of_backup(db, asset_manager.cache_dir())?;
        // A daily one counts once the history notes it, as one a restore
        // came between goes, see `write_daily`.
        let daily = daily.filter(|daily| {
            noted.as_ref() == Some(&fingerprint)
                && backup_snapshots::notes(db, &daily.to_string_lossy()).unwrap_or(false)
        });
        let data = made_data_folder(app_context)?;
        let after_play = newest_of(&data, &device, &AFTER_PLAY)
            .filter(|after_play| fingerprint_of(after_play).as_ref() == Some(&fingerprint));
        if let Some(backup) = daily.or(after_play) {
            backup
        } else {
            let made = write_backup(db, asset_manager, app_context, &data, &AFTER_PLAY)?;
            PathBuf::from(made.backup_path)
        }
    };
    super::folder::publish(db, &backup)?;
    Ok(true)
}

/// A daily automatic backup now, for tests.
#[cfg(test)]
pub(crate) fn back_up_now(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
) -> Result<LocalBackupSummary> {
    let picked = folder(db, &app_context.app_dir)?;
    let folder = made_folder(&picked, app_context)?.ok_or_else(|| away(&picked))?;
    let _running = running_in(&folder);
    let seen = newest_in_line(
        &[&folder, &app_context.app_dir.join(AUTO_BACKUP_DIR)],
        &this_pc()?,
    );
    let taken = {
        let _ledger = super::ledger_moves(db);
        let fingerprint = super::fingerprint::of_backup(db, asset_manager.cache_dir())?;
        let sequence = next_in_line(&app_context.app_dir, seen)?;
        Taken::take(db, asset_manager, app_context, fingerprint, sequence)?
    };
    write_daily(db, app_context, &folder, &taken, &DAILY, false)?.ok_or_else(restored_meanwhile)
}

/// What a daily backup that had to be made says when a restore came while
/// it was written.
fn restored_meanwhile() -> VaultimeError {
    VaultimeError::Backup(
        "a restore came while the backup was written, so it was left out. Try again".into(),
    )
}

/// Copies an automatic backup into the sync folder now, as when the player
/// picks one, so the other PCs find this one right away: the newest while it
/// holds what the database holds, else a new one. This PC's folder there
/// becomes this copy's again, see `folder::take_and_publish`. Returns the one
/// copied, none while the folder of automatic backups is on a drive that is
/// away, which leaves the copy to the next check that reaches it, while the
/// folder there becomes this copy's again now and the Sync folder section
/// says the copy waits.
pub fn back_up_to_sync_folder(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
) -> Result<Option<PathBuf>> {
    let picked = folder(db, &app_context.app_dir)?;
    let running = running_in(&picked);
    // Made and read outside the ledger lock, as a folder that is away or a
    // share that stops answering may take long to say so.
    let Some(folder) = made_folder(&picked, app_context)? else {
        let why = format!(
            "it waits until the folder for automatic backups, {}, is there again",
            picked.display()
        );
        info!("{why}");
        super::folder::take_while_waiting(db, &why)?;
        return Ok(None);
    };
    let device = this_pc()?;
    let newest = newest_of(&folder, &device, &DAILY);
    let noted = newest.as_deref().and_then(fingerprint_of);
    let seen = newest_in_line(
        &[&folder, &app_context.app_dir.join(AUTO_BACKUP_DIR)],
        &device,
    );
    let due = {
        // A restore moves the ledger, which a backup must not read halfway.
        let _ledger = super::ledger_moves(db);
        take_if_due(
            db,
            asset_manager,
            app_context,
            &device,
            Looked {
                fresh: false,
                noted: noted.as_deref(),
                seen,
            },
        )?
    };
    let backup = match &due {
        Due::Taken(taken) => write_daily(db, app_context, &folder, taken, &DAILY, false)?
            .map(|summary| PathBuf::from(summary.backup_path))
            .ok_or_else(restored_meanwhile)?,
        Due::Unchanged | Due::Fresh => newest.ok_or_else(restored_meanwhile)?,
    };
    drop(due);
    // The copy goes outside the lock, as a sync folder that does not answer
    // must hold up no other backup.
    drop(running);
    super::folder::take_and_publish(db, &backup)?;
    Ok(Some(backup))
}

/// `folder`, the one daily backups go to, made when it is the one in the
/// data folder, none for one the player picked that is not there. One the
/// player picked is never made, so a drive that is away does not fill up
/// the system disk instead, as a Mac would under `/Volumes`. One the system
/// refuses Vaultime fails with where to allow it.
fn made_folder(folder: &Path, app_context: &AppContext) -> Result<Option<PathBuf>> {
    if folder != app_context.app_dir.join(AUTO_BACKUP_DIR) {
        match fs::metadata(folder) {
            Ok(meta) if meta.is_dir() => {}
            Err(error) if error.kind() == ErrorKind::PermissionDenied => {
                return Err(refused(folder, &error));
            }
            _ => return Ok(None),
        }
    }
    made(folder.to_path_buf()).map(Some)
}

/// Why daily backups cannot go to `folder`, which the system refuses
/// Vaultime, on a Mac with where to allow it.
fn refused(folder: &Path, error: &std::io::Error) -> VaultimeError {
    VaultimeError::Backup(if cfg!(target_os = "macos") {
        format!(
            "macOS does not let Vaultime open the folder for automatic backups, {}. Allow it in System Settings, Privacy & Security, Files and Folders",
            folder.display()
        )
    } else {
        format!(
            "Vaultime may not open the folder for automatic backups, {}: {error}",
            folder.display()
        )
    })
}

/// Why daily backups cannot go to `folder`, one the player picked that is
/// not there.
fn away(folder: &Path) -> VaultimeError {
    VaultimeError::Backup(format!(
        "the folder for automatic backups, {}, is not there, as when its drive is away",
        folder.display()
    ))
}

/// The folder in Vaultime's data folder for the backups that stay with this
/// device, made when it is not there yet.
fn made_data_folder(app_context: &AppContext) -> Result<PathBuf> {
    made(app_context.app_dir.join(AUTO_BACKUP_DIR))
}

fn made(folder: PathBuf) -> Result<PathBuf> {
    fs::create_dir_all(&folder).map_err(|error| {
        VaultimeError::Backup(format!(
            "could not create the backup folder {}: {error}",
            folder.display()
        ))
    })?;
    Ok(folder)
}

fn write_backup(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    folder: &Path,
    kind: &Kind,
) -> Result<LocalBackupSummary> {
    let summary = write_unpruned(db, asset_manager, app_context, folder, kind)?;
    prune(
        folder,
        kind,
        &summary.source_device_id,
        Path::new(&summary.backup_path),
    );
    Ok(summary)
}

/// `write_backup` that leaves the older backups of its sort in place. The
/// caller holds the ledger lock, so the backup takes its place in line with
/// what it holds.
fn write_unpruned(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    folder: &Path,
    kind: &Kind,
) -> Result<LocalBackupSummary> {
    let device = this_pc()?;
    let previous = newest_among(folder, &device, &KINDS);
    let sequence = next_in_line(&app_context.app_dir, newest_in_line(&[folder], &device))?;
    let summary = export_backup_to(
        db,
        asset_manager,
        app_context,
        folder,
        kind.prefix,
        previous.as_deref(),
        Some(sequence),
    )?;
    if let Some(now) = SinceBoot::now() {
        note_finished(Path::new(&summary.backup_path), now);
    }
    note(db, &summary, kind);
    info!("automatic backup written to {}", summary.backup_path);
    Ok(summary)
}

/// Notes an automatic backup in the backup history, unless its sort stays
/// out of it.
fn note(db: &Database, summary: &LocalBackupSummary, kind: &Kind) {
    let Some(label) = kind.label else {
        return;
    };
    if let Err(error) = backup_snapshots::create_snapshot(
        db,
        Some(&summary.source_device_id),
        &summary.overall_checksum,
        Some(&summary.backup_path),
        Some(label),
    ) {
        warn!("failed to record the automatic backup: {error}");
    }
}

/// Whether the backup history noted a daily backup of `device` less than
/// `min_age` ago and after the newest restore here, which brought the
/// history of its backup, maybe of a PC this one took over.
fn noted_within(db: &Database, device: &str, min_age: Duration) -> bool {
    let Ok(restored) = db.with_conn(integrity::ledger::restored_at) else {
        return false;
    };
    backup_snapshots::newest_noted(db, device, DAILY_LABEL)
        .ok()
        .flatten()
        .and_then(|at| NaiveDateTime::parse_from_str(&at, HISTORY_TIME_FORMAT).ok())
        .filter(|at| restored.is_none_or(|restored| *at > restored.naive_utc()))
        .and_then(|at| (Utc::now().naive_utc() - at).to_std().ok())
        .is_some_and(|age| age < min_age)
}

/// The PC automatic backups made here name, as `export_backup_to` writes it.
fn this_pc() -> Result<String> {
    integrity::ledger::this_device()
}

/// The place in line of a new automatic backup of the data folder at
/// `app_dir`: past the newest one made there, which the file beside the
/// database notes, and past `seen`, the newest of those the caller read, so
/// a file that went never sets the line back. Noted before the backup is
/// written, so no two share a place, and taken while the ledger lock is
/// held, so the line follows what each one holds. A file that does not read
/// fails the backup, one that is damaged gives way to `seen`.
pub(super) fn next_in_line(app_dir: &Path, seen: u64) -> Result<u64> {
    let _in_line = lock(&IN_LINE);
    let path = app_dir.join(AUTO_BACKUP_STATE_FILE);
    let failed = |error: &dyn std::fmt::Display| {
        VaultimeError::Backup(format!(
            "could not note the place of the backup in {}: {error}",
            path.display()
        ))
    };
    let kept = match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<Kept>(&bytes).unwrap_or_else(|error| {
            warn!(
                "{} is damaged, so backups go on from the newest one there is: {error}",
                path.display()
            );
            Kept::default()
        }),
        Err(error) if error.kind() == ErrorKind::NotFound => Kept::default(),
        Err(error) => return Err(failed(&error)),
    };
    let next = Kept {
        sequence: kept
            .sequence
            .max(seen)
            .checked_add(1)
            .ok_or_else(|| failed(&"the line is full"))?,
    };
    let json = serde_json::to_string(&next).map_err(|error| failed(&error))?;
    integrity::ledger::replace_file(&path, &json).map_err(|error| failed(&error))?;
    Ok(next.sequence)
}

/// The newest place in line of the automatic backups of `device` in
/// `folders`, of every sort.
fn newest_in_line(folders: &[&Path], device: &str) -> u64 {
    folders
        .iter()
        .flat_map(|folder| KINDS.iter().flat_map(|kind| backups_of(folder, kind)))
        .filter(|backup| made_by(backup, device))
        .filter_map(|backup| sequence_of(&backup))
        .max()
        .unwrap_or_default()
}

/// Where a backup stands among its PC's automatic backups. First by the
/// history it holds: the newest entry of this PC's ledger its manifest
/// notes, its key ranked along the keys this PC signed with one after
/// another, as a ledger only grows. Then, for backups of the same history,
/// by the place in line its manifest notes, and for one of an older version
/// with neither, which comes before all that note them, by the time its
/// name ends in. So a line that went back, as after its file was lost,
/// never puts an older history after a newer one.
type Place = (Option<(usize, i64)>, Option<u64>, Option<NaiveDateTime>);

fn place_of(backup: &Path) -> Place {
    let noted = noted_of(backup);
    let head = noted
        .as_ref()
        .and_then(|noted| noted.ledger_heads.as_ref()?.last())
        .and_then(|head| {
            let line = integrity::ledger::key_line().ok()?;
            Some((line.iter().position(|key| *key == head.key)?, head.sequence))
        });
    (
        head,
        noted.and_then(|noted| noted.sequence),
        started_at(backup),
    )
}

/// What a backup's manifest notes of where it stands, see `Place`.
#[derive(serde::Deserialize)]
struct Noted {
    sequence: Option<u64>,
    /// The newest entry of each ledger it holds, its PC's own at the end.
    ledger_heads: Option<Vec<NotedHead>>,
}

#[derive(serde::Deserialize)]
struct NotedHead {
    key: String,
    sequence: i64,
}

fn noted_of(backup: &Path) -> Option<Noted> {
    let manifest = fs::read_to_string(backup.join(BACKUP_MANIFEST_FILE)).ok()?;
    serde_json::from_str(&manifest).ok()
}

/// The place in line `backup`'s manifest notes, see `next_in_line`.
fn sequence_of(backup: &Path) -> Option<u64> {
    noted_of(backup).and_then(|noted| noted.sequence)
}

/// `mutex`, also one a thread panicked while holding.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Notes that `backup` finished at `at` in this run, see `FINISHED`.
fn note_finished(backup: &Path, at: SinceBoot) {
    lock(&FINISHED).insert(backup.to_path_buf(), at);
}

/// Whether the newest daily backup or backup on quit of `device` that this
/// run made since the newest restore here finished less than `min_age` ago,
/// none when it made none, see `DAILY_FINISHED`.
fn daily_finished_within(app_dir: &Path, device: &str, min_age: Duration) -> Option<bool> {
    let finished = lock(&DAILY_FINISHED)
        .get(app_dir)
        .filter(|(made_by, _)| made_by == device)
        .map(|(_, at)| at.clone());
    finished.as_ref().and_then(since).map(|age| age < min_age)
}

/// How long ago the clock of `FINISHED` read `at`, None where it cannot
/// tell.
fn since(at: &SinceBoot) -> Option<Duration> {
    let ms = SinceBoot::now()?.since(at)?;
    u64::try_from(ms).ok().map(Duration::from_millis)
}

/// Age of the newest complete backup of `device` of the sorts `kinds`, see
/// `age_of`.
fn newest_age(folder: &Path, device: &str, kinds: &[&Kind]) -> Option<Duration> {
    newest_among(folder, device, kinds)
        .as_deref()
        .and_then(age_of)
}

/// How long ago `backup` finished: by the clock of `FINISHED` for
/// one this run wrote, else by its manifest, see `finished_ago`.
fn age_of(backup: &Path) -> Option<Duration> {
    let finished = lock(&FINISHED).get(backup).cloned();
    finished
        .as_ref()
        .and_then(since)
        .or_else(|| finished_ago(backup))
}

/// How long ago `backup` finished, by its manifest, which is written last.
/// Unknown for a time ahead of the clock, as after the clock was set back
/// or a sync service wrote the file, so the backup is due rather than never.
fn finished_ago(backup: &Path) -> Option<Duration> {
    let finished = fs::metadata(backup.join(BACKUP_MANIFEST_FILE))
        .ok()?
        .modified()
        .ok()?;
    SystemTime::now().duration_since(finished).ok()
}

/// The newest automatic backup of `device` in `folder` that finished, of
/// the sorts a start whose database does not open starts from, as tests
/// look for them.
#[cfg(test)]
pub(crate) fn newest_complete(folder: &Path, device: &str) -> Option<PathBuf> {
    newest_among(folder, device, &RECOVERED_FROM)
}

/// The sorts a start whose database does not open starts from, see
/// `newest_to_recover`. One saved before a restore is left out, as it holds
/// what the restore replaced.
const RECOVERED_FROM: [&Kind; 5] = [&DAILY, &QUIT, &BEFORE_MERGE, &PAIRED, &AFTER_PLAY];

/// The newest backup of `device` in `folder` that finished, of the sorts
/// `kinds`. A new backup links unchanged artwork from the newest of any.
fn newest_among(folder: &Path, device: &str, kinds: &[&Kind]) -> Option<PathBuf> {
    kinds
        .iter()
        .filter_map(|kind| newest_of(folder, device, kind))
        .max_by_key(|backup| place_of(backup))
}

/// The newest automatic backup of `device` to start from when the database
/// does not open, of the sorts `RECOVERED_FROM` names, in `folder`, where
/// the daily ones go, and in the data folder at `app_dir`, where the others
/// stay, so a folder that is away still leaves those. One that does not
/// check out, as one a power cut or a disk damaged, gives way to the next
/// older one.
pub fn newest_to_recover(app_dir: &Path, folder: &Path, device: &str) -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = [folder.to_path_buf(), app_dir.join(AUTO_BACKUP_DIR)]
        .iter()
        .flat_map(|folder| {
            RECOVERED_FROM
                .into_iter()
                .flat_map(|kind| backups_of(folder, kind))
        })
        .filter(|backup| made_by(backup, device))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    found.sort_by_cached_key(|backup| std::cmp::Reverse(place_of(backup)));
    found.into_iter().find(|backup| super::checks_out(backup))
}

/// The newest backup of one sort of `device` in `folder` that finished.
fn newest_of(folder: &Path, device: &str, kind: &Kind) -> Option<PathBuf> {
    backups_of(folder, kind)
        .into_iter()
        .rev()
        .find(|backup| made_by(backup, device))
}

/// Whether `backup` finished and its manifest names `device` as its PC.
fn made_by(backup: &Path, device: &str) -> bool {
    #[derive(serde::Deserialize)]
    struct Source {
        source_device_id: String,
    }
    fs::read_to_string(backup.join(BACKUP_MANIFEST_FILE))
        .ok()
        .and_then(|manifest| serde_json::from_str::<Source>(&manifest).ok())
        .is_some_and(|source| source.source_device_id == device)
}

/// What `backup` holds, as its manifest notes it. Older versions noted
/// nothing.
fn fingerprint_of(backup: &Path) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Noted {
        fingerprint: Option<String>,
        files: Vec<NotedFile>,
    }
    #[derive(serde::Deserialize)]
    struct NotedFile {
        path: String,
        bytes: u64,
    }
    let manifest = fs::read_to_string(backup.join(BACKUP_MANIFEST_FILE)).ok()?;
    let noted: Noted = serde_json::from_str(&manifest).ok()?;
    // A backup whose database or images went missing or changed size since
    // is made again, as a copy of it would come without them.
    noted.files.iter().find(|file| file.path == DATABASE_FILE)?;
    let whole = noted.files.iter().all(|file| {
        fs::symlink_metadata(backup.join(&file.path))
            .is_ok_and(|meta| meta.is_file() && meta.len() == file.bytes)
    });
    noted.fingerprint.filter(|_| whole)
}

/// When an automatic backup started, from the timestamp its name ends in:
/// to the millisecond, as two backups may start within a second, else to
/// the second, as in names of older versions.
pub(super) fn started_at(backup: &Path) -> Option<NaiveDateTime> {
    let name = backup.file_name()?.to_str()?;
    let stamp = KINDS
        .into_iter()
        .find_map(|kind| name.strip_prefix(&format!("{}-", kind.prefix)))?;
    stamp
        .get(..STAMP_MS_LEN)
        .and_then(|stamp| NaiveDateTime::parse_from_str(stamp, "%Y%m%dT%H%M%S%3f").ok())
        .or_else(|| NaiveDateTime::parse_from_str(stamp.get(..STAMP_LEN)?, "%Y%m%dT%H%M%S").ok())
}

/// Length of a backup name's timestamp to the second, `20261207T120000`.
const STAMP_LEN: usize = 15;
/// Length of a backup name's timestamp to the millisecond.
const STAMP_MS_LEN: usize = STAMP_LEN + 3;

/// The backup folders of one sort, oldest first, by their place in line.
fn backups_of(folder: &Path, kind: &Kind) -> Vec<PathBuf> {
    let prefix = format!("{}-", kind.prefix);
    let mut backups: Vec<PathBuf> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
        .filter(|entry| {
            entry.file_type().is_ok_and(|kind| kind.is_dir())
                && entry.file_name().to_string_lossy().starts_with(&prefix)
        })
        .map(|entry| entry.path())
        .collect();
    backups.sort_by_cached_key(|backup| (place_of(backup), backup.clone()));
    backups
}

/// Deletes all but the newest few backups of one sort of `device`, never
/// `written`, the one just written, and unfinished ones that started long
/// enough ago to be left over. Another PC's backups stay, also one it is
/// writing into the same folder now.
fn prune(folder: &Path, kind: &Kind, device: &str, written: &Path) {
    prune_to(folder, kind, device, kind.keep, Some(written));
}

/// Deletes the unfinished backups of one sort that are left over, as of a
/// PC whose shutdowns cut every backup on quit short, so none of them ever
/// prunes the rest.
fn clear_unfinished(folder: &Path, kind: &Kind) {
    let _tidying = tidying(folder);
    for backup in backups_of(folder, kind).iter().filter(|it| left_over(it)) {
        delete_old(backup);
    }
}

/// Whether a backup is unfinished and started long enough ago to be left
/// over.
fn left_over(backup: &Path) -> bool {
    !backup.join(BACKUP_MANIFEST_FILE).is_file()
        && started_at(backup).is_some_and(|started| {
            (Utc::now().naive_utc() - started)
                .to_std()
                .is_ok_and(|age| age > AUTO_BACKUP_UNFINISHED_AGE)
        })
}

/// Deletes a backup and what is known of it.
fn delete_old(backup: &Path) {
    lock(&FINISHED).remove(backup);
    if let Err(error) = fs::remove_dir_all(backup) {
        warn!(
            "could not delete the old backup {}: {error}",
            backup.display()
        );
    }
}

/// `prune` that keeps the newest `keep`.
fn prune_to(folder: &Path, kind: &Kind, device: &str, keep: usize, written: Option<&Path>) {
    let _tidying = tidying(folder);
    let backups = backups_of(folder, kind);
    let unfinished = backups.iter().filter(|backup| left_over(backup));
    let mine: Vec<&PathBuf> = backups
        .iter()
        .filter(|backup| made_by(backup, device))
        .collect();
    let surplus = mine.len().saturating_sub(keep);
    let oldest = mine
        .into_iter()
        .filter(|backup| Some(backup.as_path()) != written)
        .take(surplus);
    for backup in unfinished.chain(oldest) {
        delete_old(backup);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;
    use crate::constants::ASSET_CACHE_DIR;

    fn backup(folder: &Path, name: &str, device: Option<&str>) -> PathBuf {
        let path = folder.join(name);
        fs::create_dir_all(&path).unwrap();
        if let Some(device) = device {
            let manifest = serde_json::json!({ "source_device_id": device }).to_string();
            fs::write(path.join(BACKUP_MANIFEST_FILE), manifest).unwrap();
        }
        path
    }

    #[test]
    fn backs_up_once_until_due() {
        // It also follows the picked folder and the switch in the settings.
        let root = crate::test_support::scratch("auto-run");
        fs::create_dir_all(root.join("asset-cache")).unwrap();
        let context = AppContext {
            app_dir: root.to_path_buf(),
            device_id: "test-device".into(),
            app_version: "0.1.0".into(),
        };
        let db = Database::open(&root.join("vaultime.db")).unwrap();
        let assets = AssetManager::new(root.join("asset-cache"));
        let hour = Duration::from_hours(1);

        let first = back_up_if_due(&db, &assets, &context, hour).unwrap();
        assert!(first.is_some(), "the first backup is always due");
        assert!(
            back_up_if_due(&db, &assets, &context, hour)
                .unwrap()
                .is_none()
        );
        assert_eq!(backups_of(&root.join(AUTO_BACKUP_DIR), &DAILY).len(), 1);

        let elsewhere = root.join("elsewhere");
        settings::set_setting(
            &db,
            AUTO_BACKUP_FOLDER_SETTING,
            &elsewhere.to_string_lossy(),
        )
        .unwrap();
        // A picked folder that is away is never made.
        let away = back_up_if_due(&db, &assets, &context, hour).unwrap_err();
        assert!(away.to_string().contains("is not there"), "{away}");
        assert!(!elsewhere.exists());
        fs::create_dir_all(&elsewhere).unwrap();
        assert!(
            back_up_if_due(&db, &assets, &context, hour)
                .unwrap()
                .is_some()
        );
        assert_eq!(backups_of(&elsewhere, &DAILY).len(), 1);

        settings::set_setting(&db, AUTO_BACKUP_ENABLED_SETTING, "false").unwrap();
        assert!(
            back_up_if_due(&db, &assets, &context, Duration::ZERO)
                .unwrap()
                .is_none()
        );
        drop(db);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unchanged_day_adds_no_backup() {
        let root = crate::test_support::scratch("auto-same");
        let cache = root.join("asset-cache");
        fs::create_dir_all(cache.join("game")).unwrap();
        fs::write(cache.join("game").join("cover.jpg"), b"cover").unwrap();
        let context = AppContext {
            app_dir: root.to_path_buf(),
            device_id: "test-device".into(),
            app_version: "0.1.0".into(),
        };
        let db = Database::open(&root.join("vaultime.db")).unwrap();
        let assets = AssetManager::new(cache.clone());
        let daily = || backups_of(&root.join(AUTO_BACKUP_DIR), &DAILY);

        assert!(
            back_up_if_due(&db, &assets, &context, Duration::ZERO)
                .unwrap()
                .is_some()
        );
        assert!(
            back_up_if_due(&db, &assets, &context, Duration::ZERO)
                .unwrap()
                .is_none(),
            "nothing changed"
        );
        assert_eq!(daily().len(), 1);
        let first = daily().into_iter().next().unwrap();
        fs::remove_file(first.join(ASSET_CACHE_DIR).join("game").join("cover.jpg")).unwrap();
        std::thread::sleep(Duration::from_millis(5));
        assert!(
            back_up_if_due(&db, &assets, &context, Duration::ZERO)
                .unwrap()
                .is_some(),
            "the newest backup lost an image"
        );
        fs::remove_dir_all(&first).unwrap();
        let newest = daily().into_iter().next().unwrap();
        let database = fs::read(newest.join(DATABASE_FILE)).unwrap();
        fs::write(newest.join(DATABASE_FILE), &database[..database.len() / 2]).unwrap();
        std::thread::sleep(Duration::from_millis(5));
        assert!(
            back_up_if_due(&db, &assets, &context, Duration::ZERO)
                .unwrap()
                .is_some(),
            "the newest backup lost half its database"
        );
        fs::remove_dir_all(&newest).unwrap();
        assert_eq!(daily().len(), 1);

        settings::set_setting(&db, AUTO_BACKUP_ENABLED_SETTING, "true").unwrap();
        std::thread::sleep(Duration::from_millis(5));
        assert!(
            back_up_if_due(&db, &assets, &context, Duration::ZERO)
                .unwrap()
                .is_some()
        );
        assert_eq!(daily().len(), 2);

        // A newest backup that notes nothing, as older versions wrote them.
        let newest = daily().pop().unwrap();
        let manifest = newest.join(BACKUP_MANIFEST_FILE);
        let mut noted: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&manifest).unwrap()).unwrap();
        noted.as_object_mut().unwrap().remove("fingerprint");
        fs::write(&manifest, noted.to_string()).unwrap();
        std::thread::sleep(Duration::from_millis(5));
        assert!(
            back_up_if_due(&db, &assets, &context, Duration::ZERO)
                .unwrap()
                .is_some()
        );
        drop(db);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unchanged_artwork_is_stored_once() {
        let root = crate::test_support::scratch("auto-link");
        let cache = root.join("asset-cache");
        fs::create_dir_all(cache.join("game")).unwrap();
        fs::write(cache.join("game/cover.jpg"), b"cover").unwrap();
        fs::write(cache.join("game/banner.jpg"), b"banner").unwrap();
        let context = AppContext {
            app_dir: root.to_path_buf(),
            device_id: "test-device".into(),
            app_version: "0.1.0".into(),
        };
        let db = Database::open(&root.join("vaultime.db")).unwrap();
        let assets = AssetManager::new(cache.clone());
        let artwork = |backup: &LocalBackupSummary, name: &str| {
            PathBuf::from(&backup.backup_path)
                .join(ASSET_CACHE_DIR)
                .join("game")
                .join(name)
        };

        let first = back_up_if_due(&db, &assets, &context, Duration::ZERO)
            .unwrap()
            .unwrap();
        fs::write(cache.join("game/banner.jpg"), b"new banner").unwrap();
        std::thread::sleep(Duration::from_millis(5));
        let second = back_up_if_due(&db, &assets, &context, Duration::ZERO)
            .unwrap()
            .unwrap();

        // A write through the first backup shows in the second when both are one file.
        fs::write(artwork(&first, "cover.jpg"), b"one file").unwrap();
        assert_eq!(
            fs::read(artwork(&second, "cover.jpg")).unwrap(),
            b"one file"
        );
        assert_eq!(fs::read(artwork(&first, "banner.jpg")).unwrap(), b"banner");
        assert_eq!(
            fs::read(artwork(&second, "banner.jpg")).unwrap(),
            b"new banner"
        );
        drop(db);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn backups_cut_at_quit_go() {
        let root = crate::test_support::scratch("auto-cut");
        fs::create_dir_all(root.join("asset-cache")).unwrap();
        let context = AppContext {
            app_dir: root.to_path_buf(),
            device_id: "test-device".into(),
            app_version: "0.1.0".into(),
        };
        let db = Database::open(&root.join("vaultime.db")).unwrap();
        let assets = AssetManager::new(root.join("asset-cache"));
        let data = root.join(AUTO_BACKUP_DIR);
        let cut = backup(&data, "vaultime-quit-20260904T010000Z", None);
        let now = Utc::now().format("%Y%m%dT%H%M%SZ");
        let running = backup(&data, &format!("vaultime-quit-{now}"), None);

        back_up_if_due(&db, &assets, &context, Duration::from_hours(1)).unwrap();
        assert!(!cut.exists());
        assert!(running.exists(), "one that may still be written stays");
    }

    #[test]
    fn keeps_newest_spares_other_backups() {
        // Pruning the daily backups beside ones made by hand or unfinished.
        let folder = crate::test_support::scratch("auto-test");
        let me = Some("desktop");
        let oldest = backup(&folder, "vaultime-auto-20260901T010000Z", me);
        let middle = backup(&folder, "vaultime-auto-20260902T010000Z", me);
        let newest = backup(&folder, "vaultime-auto-20260903T010000Z", me);
        let unfinished = backup(&folder, "vaultime-auto-20260904T010000Z", None);
        let by_hand = backup(&folder, "vaultime-backup-20250101T010000Z", me);

        prune_to(&folder, &DAILY, "desktop", 2, None);
        assert!(!oldest.exists());
        assert!(middle.exists() && newest.exists());
        assert!(!unfinished.exists(), "an unfinished backup is removed");
        assert!(by_hand.exists(), "backups made by hand stay");
        assert!(
            newest_age(&folder, "desktop", &[&DAILY])
                .is_some_and(|age| age < Duration::from_secs(60))
        );
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn merge_backups_spare_daily_ones() {
        // Pruning the backups made before a merge in a folder with a daily one.
        let folder = crate::test_support::scratch("auto-merges");
        let me = Some("desktop");
        let daily = backup(&folder, "vaultime-auto-20260901T010000Z", me);
        for day in 2..=6 {
            backup(
                &folder,
                &format!("vaultime-safety-202609{day:02}T010000Z"),
                me,
            );
        }

        prune_to(&folder, &BEFORE_MERGE, "desktop", BEFORE_MERGE.keep, None);
        assert!(daily.exists());
        assert_eq!(backups_of(&folder, &BEFORE_MERGE).len(), SAFETY_BACKUP_KEEP);
        assert_eq!(newest_of(&folder, "desktop", &DAILY), Some(daily));
        assert_eq!(
            newest_complete(&folder, "desktop"),
            Some(folder.join("vaultime-safety-20260906T010000Z")),
            "a recovery starts from the newest of either sort"
        );
        fs::remove_dir_all(folder).unwrap();
    }

    /// Points the daily backups of `pc` at a folder of its own and returns it.
    /// Forgets what this run knows of the backups of `pc`, as a restart does.
    fn restart(pc: &crate::backup::testing::Pc) {
        lock(&FINISHED).retain(|backup, _| !backup.starts_with(&pc.context.app_dir));
        lock(&DAILY_FINISHED).remove(&pc.context.app_dir);
    }

    /// A finished backup of `device` at `sequence` in line.
    fn in_line(folder: &Path, name: &str, device: &str, sequence: u64) -> PathBuf {
        let path = folder.join(name);
        fs::create_dir_all(&path).unwrap();
        let manifest = serde_json::json!({ "source_device_id": device, "sequence": sequence });
        fs::write(path.join(BACKUP_MANIFEST_FILE), manifest.to_string()).unwrap();
        path
    }

    /// Sets when the manifest of `backup` counts as written.
    fn finished_at(backup: &Path, at: SystemTime) {
        fs::File::options()
            .write(true)
            .open(backup.join(BACKUP_MANIFEST_FILE))
            .unwrap()
            .set_modified(at)
            .unwrap();
    }

    fn picked_folder(pc: &crate::backup::testing::Pc) -> PathBuf {
        let picked = pc.context.app_dir.join("nas");
        fs::create_dir_all(&picked).unwrap();
        settings::set_setting(
            &pc.db,
            AUTO_BACKUP_FOLDER_SETTING,
            &picked.to_string_lossy(),
        )
        .unwrap();
        picked
    }

    /// A place in `write_daily` where tests stall a backup.
    type Stop = std::thread::LocalKey<std::cell::RefCell<Option<Box<dyn FnOnce()>>>>;

    /// Makes the next daily backup on this thread stall once it is written
    /// but for its manifest: it says so on the first channel and goes on once
    /// the second sends the PC to act as from then on, or drops.
    fn stall_daily_backup() -> (
        mpsc::Receiver<()>,
        mpsc::Sender<(ed25519_dalek::SigningKey, String)>,
        impl FnOnce(),
    ) {
        stall_daily_backup_at(&WRITING)
    }

    /// `stall_daily_backup` at `stop`.
    fn stall_daily_backup_at(
        stop: &'static Stop,
    ) -> (
        mpsc::Receiver<()>,
        mpsc::Sender<(ed25519_dalek::SigningKey, String)>,
        impl FnOnce(),
    ) {
        let (stalled, stall) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let arm = move || {
            stop.with(|hook| {
                *hook.borrow_mut() = Some(Box::new(move || {
                    let _ = stalled.send(());
                    if let Ok(pc) = released.recv() {
                        integrity::ledger::act_as(Some(&pc));
                    }
                }));
            });
        };
        (stall, release, arm)
    }

    #[test]
    fn merge_passes_stalled_daily_backup() {
        // A daily backup writes into a picked folder that stalls meanwhile.
        let laptop = crate::backup::testing::Pc::new("laptop");
        let theirs = laptop.game("Celeste", None);
        laptop.play(&theirs, 20);
        let backup = laptop.back_up();
        let desktop = crate::backup::testing::Pc::new("desktop");
        let picked = picked_folder(&desktop);
        let game = desktop.game("Hades", None);
        desktop.play(&game, 30);
        let (stall, release, arm) = stall_daily_backup();
        std::thread::scope(|scope| {
            let desktop = &desktop;
            let daily = scope.spawn(move || {
                desktop.act();
                arm();
                back_up_if_due(
                    &desktop.db,
                    &desktop.assets,
                    &desktop.context,
                    Duration::ZERO,
                )
            });
            stall.recv().unwrap();
            // The merge saves its backup in the data folder meanwhile.
            let (done, merged) = mpsc::channel();
            let backup = &backup;
            scope.spawn(move || {
                let _ = done.send(desktop.merge(backup, &[]).safety_backup_path);
            });
            let merged = merged.recv_timeout(Duration::from_secs(10));
            drop(release);
            let before = merged.expect("the merge waited for the folder").unwrap();
            assert!(Path::new(&before).starts_with(desktop.context.app_dir.join(AUTO_BACKUP_DIR)));
            let made = daily.join().unwrap().unwrap().unwrap();
            assert!(Path::new(&made.backup_path).starts_with(&picked));
        });
    }

    #[test]
    fn restore_midway_drops_daily_backup() {
        // A restore runs while the daily backup writes.
        // Before the backup looks under the ledger lock, and after, while its
        // manifest goes in place.
        for stop in [&WRITING, &PLACED] {
            let pc = crate::backup::testing::Pc::new("desktop");
            let picked = picked_folder(&pc);
            let game = pc.game("Hades", None);
            pc.play(&game, 30);
            let restored = pc.back_up();
            pc.play(&game, 10);
            let (stall, release, arm) = stall_daily_backup_at(stop);
            std::thread::scope(|scope| {
                let pc = &pc;
                let daily = scope.spawn(move || {
                    pc.act();
                    arm();
                    back_up_if_due(&pc.db, &pc.assets, &pc.context, Duration::ZERO)
                });
                stall.recv().unwrap();
                assert!(
                    pc.db.ledger_lock().try_lock().is_some(),
                    "the backup holds the ledger lock while it writes"
                );
                // The restore swaps the artwork and starts a new key meanwhile.
                super::super::import_local_backup(
                    &pc.db,
                    &pc.assets,
                    &pc.context,
                    &restored,
                    false,
                )
                .unwrap();
                release.send(integrity::ledger::acting_as()).unwrap();
                assert!(daily.join().unwrap().unwrap().is_none());
            });
            assert!(fs::read_dir(&picked).unwrap().next().is_none());
        }
    }

    #[test]
    fn carried_quit_backup_keeps_repair() {
        // A merge repairs the backup on quit while the start carries it over.
        let pc = crate::backup::testing::Pc::new("desktop");
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let art = pc.assets.cache_dir().join(&game);
        fs::create_dir_all(&art).unwrap();
        fs::write(art.join("cover.jpg"), b"cover").unwrap();
        let quit = back_up_on_quit(&pc.db, &pc.assets, &pc.context)
            .unwrap()
            .unwrap();
        let cover = Path::new(&quit.backup_path)
            .join(ASSET_CACHE_DIR)
            .join(&game)
            .join("cover.jpg");
        fs::write(&cover, b"c0ver").unwrap();
        let (go, gone) = mpsc::channel::<()>();
        let (events, event) = mpsc::channel::<()>();
        // The backup before a merge puts a sound cover back into the backup
        // on quit once the start check's carry waits for the lock, or once
        // it went ahead without.
        super::super::files::REPAIRING.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move || {
                go.send(()).unwrap();
                let _ = event.recv();
            }));
        });
        std::thread::scope(|scope| {
            let pc = &pc;
            scope.spawn(move || {
                gone.recv().unwrap();
                pc.act();
                let renamed = events.clone();
                TIDY_WAITING.with(|hook| {
                    *hook.borrow_mut() = Some(Box::new(move || {
                        let _ = events.send(());
                    }));
                });
                RENAMED.with(|hook| {
                    *hook.borrow_mut() = Some(Box::new(move || {
                        let _ = renamed.send(());
                    }));
                });
                back_up_at_start(&pc.db, &pc.assets, &pc.context).unwrap();
            });
            let _merging = super::super::ledger_moves(&pc.db);
            back_up_before_merge(&pc.db, &pc.assets, &pc.context).unwrap();
        });
        let data = pc.context.app_dir.join(AUTO_BACKUP_DIR);
        assert!(backups_of(&data, &QUIT).is_empty());
        let daily = backups_of(&data, &DAILY);
        assert_eq!(daily.len(), 1);
        let carried = daily[0].join(ASSET_CACHE_DIR).join(&game).join("cover.jpg");
        assert_eq!(fs::read(carried).unwrap(), b"cover");
        assert!(super::super::checks_out(&daily[0]));
    }

    #[test]
    fn two_spellings_share_one_lock() {
        // One folder reached through two spellings of its path.
        let root = crate::test_support::scratch("two-spellings");
        fs::create_dir_all(root.join("backups")).unwrap();
        fs::create_dir_all(root.join("other")).unwrap();
        let through = root.join("other").join("..");
        let _running = running_in(&root.join("backups"));
        assert!(
            lock_of(&RUNNING, &through.join("backups"))
                .try_lock()
                .is_err()
        );
        let _tidying = tidying(&through.join("backups"));
        assert!(lock_of(&TIDYING, &root.join("backups")).try_lock().is_err());
        // A folder not there yet goes by the spelling of its parent.
        let _later = running_in(&through.join("later"));
        assert!(lock_of(&RUNNING, &root.join("later")).try_lock().is_err());
    }

    #[test]
    fn delete_waits_for_tidy_lock() {
        // Deleting a backup takes the lock that tidies its folder.
        let root = crate::test_support::scratch("deleted-tidily");
        let backup = root.join("vaultime-auto-20260901T010000000Z");
        fs::create_dir_all(&backup).unwrap();
        fs::write(backup.join(BACKUP_MANIFEST_FILE), b"{}").unwrap();
        let (events, event) = mpsc::channel::<&str>();
        std::thread::scope(|scope| {
            let held = tidying(&root);
            let backup = &backup;
            let deleted = events.clone();
            let deleting = scope.spawn(move || {
                TIDY_WAITING.with(|hook| {
                    *hook.borrow_mut() = Some(Box::new(move || {
                        let _ = events.send("waiting");
                    }));
                });
                super::super::remove_backup_dir(backup);
                let _ = deleted.send("deleted");
            });
            let first = event.recv().unwrap();
            drop(held);
            deleting.join().unwrap();
            assert_eq!(first, "waiting");
        });
        assert!(!backup.exists());
    }

    #[test]
    fn prune_waits_for_repair() {
        // The repair is of a backup in the folder the prune tidies.
        let pc = crate::backup::testing::Pc::new("desktop");
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let art = pc.assets.cache_dir().join(&game);
        fs::create_dir_all(&art).unwrap();
        fs::write(art.join("cover.jpg"), b"cover").unwrap();
        back_up_now(&pc.db, &pc.assets, &pc.context).unwrap();
        pc.play(&game, 10);
        let newest = back_up_now(&pc.db, &pc.assets, &pc.context).unwrap();
        // Both share one copy of the cover, which goes bad.
        let shared = Path::new(&newest.backup_path)
            .join(ASSET_CACHE_DIR)
            .join(&game)
            .join("cover.jpg");
        fs::write(&shared, b"c0ver").unwrap();
        let data = pc.context.app_dir.join(AUTO_BACKUP_DIR);
        let (repairing, repair) = mpsc::channel::<()>();
        let (events, event) = mpsc::channel::<()>();
        // The repair goes on once the prune waits for the lock, or once it
        // deleted the older backups without.
        super::super::files::REPAIRING.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move || {
                repairing.send(()).unwrap();
                let _ = event.recv();
            }));
        });
        std::thread::scope(|scope| {
            let data = &data;
            scope.spawn(move || {
                repair.recv().unwrap();
                let pruned = events.clone();
                TIDY_WAITING.with(|hook| {
                    *hook.borrow_mut() = Some(Box::new(move || {
                        let _ = events.send(());
                    }));
                });
                prune_to(data, &DAILY, "desktop", 0, None);
                let _ = pruned.send(());
            });
            pc.play(&game, 10);
            back_up_now(&pc.db, &pc.assets, &pc.context).unwrap();
        });
        let left: Vec<PathBuf> = fs::read_dir(&data)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(left.len(), 1, "{left:?}");
        assert!(super::super::checks_out(&left[0]));
    }

    #[test]
    fn sync_pick_waits_for_drive() {
        // The sync folder is picked again while the backup drive is away.
        let pc = crate::backup::testing::Pc::new("desktop");
        let picked = picked_folder(&pc);
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let sync = pc.context.app_dir.join("Dropbox");
        fs::create_dir_all(&sync).unwrap();
        settings::set_setting(
            &pc.db,
            crate::constants::SYNC_FOLDER_SETTING,
            &sync.to_string_lossy(),
        )
        .unwrap();
        let copied = back_up_to_sync_folder(&pc.db, &pc.assets, &pc.context)
            .unwrap()
            .unwrap();
        let mine = super::super::folder::root(&pc.db).unwrap().join("desktop");
        // Another copy that runs as this PC put a backup there since.
        let theirs = mine.join("vaultime-auto-29991231T000000000Z");
        fs::create_dir_all(&theirs).unwrap();
        fs::write(theirs.join(BACKUP_MANIFEST_FILE), b"{}").unwrap();

        // The player picks the folder again while the backup drive is away.
        let away = picked.with_file_name("nas-away");
        fs::rename(&picked, &away).unwrap();
        let copied_away = back_up_to_sync_folder(&pc.db, &pc.assets, &pc.context).unwrap();
        assert_eq!(copied_away, None);
        let problem = super::super::folder::publish_problem(&pc.db).unwrap();
        assert!(problem.contains("waits until"), "{problem}");

        fs::rename(&away, &picked).unwrap();
        pc.play(&game, 10);
        let made = back_up_if_due(&pc.db, &pc.assets, &pc.context, Duration::ZERO)
            .unwrap()
            .unwrap();
        assert_eq!(super::super::folder::publish_problem(&pc.db), None);
        let made = Path::new(&made.backup_path).file_name().unwrap();
        assert!(mine.join(made).is_dir());
        assert_ne!(Path::new(made), copied.file_name().map(Path::new).unwrap());
    }

    #[test]
    fn manifest_placed_outside_ledger_lock() {
        // The daily backup goes into a picked folder.
        let pc = crate::backup::testing::Pc::new("desktop");
        picked_folder(&pc);
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let (finishing, finish) = mpsc::channel::<()>();
        let (looked, go_on) = mpsc::channel::<()>();
        std::thread::scope(|scope| {
            let pc = &pc;
            let daily = scope.spawn(move || {
                pc.act();
                super::super::taken::FINISHING.with(|hook| {
                    *hook.borrow_mut() = Some(Box::new(move || {
                        finishing.send(()).unwrap();
                        let _ = go_on.recv();
                    }));
                });
                back_up_if_due(&pc.db, &pc.assets, &pc.context, Duration::ZERO)
            });
            finish.recv().unwrap();
            let free = pc.db.ledger_lock().try_lock().is_some();
            drop(looked);
            assert!(free, "the manifest goes in place under the ledger lock");
            assert!(daily.join().unwrap().unwrap().is_some());
        });
    }

    #[test]
    fn paired_gets_only_noted_daily() {
        // A paired device asks while the daily backup is in place but not noted.
        let pc = crate::backup::testing::Pc::new("desktop");
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let (stall, release, arm) = stall_daily_backup_at(&PLACED);
        let (handed, daily) = std::thread::scope(|scope| {
            let pc = &pc;
            let daily = scope.spawn(move || {
                pc.act();
                arm();
                back_up_if_due(&pc.db, &pc.assets, &pc.context, Duration::ZERO)
            });
            stall.recv().unwrap();
            // The daily one is in place but not yet looked at again.
            let handed = for_paired(&pc.db, &pc.assets, &pc.context, Duration::ZERO).unwrap();
            drop(release);
            (handed, daily.join().unwrap().unwrap().unwrap())
        });
        assert_ne!(handed, PathBuf::from(&daily.backup_path));
    }

    #[test]
    fn quit_backup_yields_to_merge() {
        // A merge takes the ledger while the backup on quit is written.
        let pc = crate::backup::testing::Pc::new("desktop");
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let (go, gone) = mpsc::channel::<()>();
        let (busy, taken) = mpsc::channel::<()>();
        let (release, released) = mpsc::channel::<()>();
        std::thread::scope(|scope| {
            let db = &pc.db;
            scope.spawn(move || {
                gone.recv().unwrap();
                let _merging = super::super::ledger_moves(db);
                busy.send(()).unwrap();
                let _ = released.recv();
            });
            // The merge comes once the manifest is in place.
            PLACED.with(|hook| {
                *hook.borrow_mut() = Some(Box::new(move || {
                    go.send(()).unwrap();
                    taken.recv().unwrap();
                }));
            });
            let quit = back_up_on_quit(&pc.db, &pc.assets, &pc.context).unwrap();
            drop(release);
            assert!(quit.is_none());
        });
        let data = pc.context.app_dir.join(AUTO_BACKUP_DIR);
        assert!(backups_of(&data, &QUIT).is_empty());
    }

    #[test]
    fn quit_uses_data_folder() {
        // The picked folder stalls under a daily backup meanwhile.
        let pc = crate::backup::testing::Pc::new("desktop");
        picked_folder(&pc);
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let (stall, release, arm) = stall_daily_backup();
        std::thread::scope(|scope| {
            let pc = &pc;
            let daily = scope.spawn(move || {
                pc.act();
                arm();
                back_up_if_due(&pc.db, &pc.assets, &pc.context, Duration::ZERO)
            });
            stall.recv().unwrap();
            let (done, quit) = mpsc::channel();
            scope.spawn(move || {
                pc.act();
                let _ = done.send(back_up_on_quit(&pc.db, &pc.assets, &pc.context).unwrap());
            });
            let quit = quit.recv_timeout(Duration::from_secs(10));
            drop(release);
            let quit = quit
                .expect("quitting waited for the picked folder")
                .expect("quitting made no backup");
            let data = pc.context.app_dir.join(AUTO_BACKUP_DIR);
            assert!(Path::new(&quit.backup_path).starts_with(data));
            assert!(daily.join().unwrap().unwrap().is_some());
        });
    }

    #[test]
    fn next_start_carries_quit_backup() {
        // It carries the backup on quit into the picked folder.
        let pc = crate::backup::testing::Pc::new("desktop");
        let picked = picked_folder(&pc);
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        // Its drive is away as Vaultime quits.
        let away = picked.with_file_name("nas-away");
        fs::rename(&picked, &away).unwrap();
        let quit = back_up_on_quit(&pc.db, &pc.assets, &pc.context)
            .unwrap()
            .unwrap();
        let in_data = PathBuf::from(&quit.backup_path);
        let finished = fs::metadata(in_data.join(BACKUP_MANIFEST_FILE))
            .and_then(|meta| meta.modified())
            .unwrap();
        fs::rename(&away, &picked).unwrap();

        let start = back_up_at_start(&pc.db, &pc.assets, &pc.context).unwrap();
        assert!(
            start.is_none(),
            "the backup on quit holds what a new one would"
        );
        let name = in_data.file_name().unwrap().to_string_lossy();
        let carried = picked.join(name.replacen(QUIT.prefix, DAILY.prefix, 1));
        assert!(super::super::checks_out(&carried));
        let manifest = super::super::read_manifest(&carried).unwrap();
        assert_eq!(manifest.backup_id, quit.backup_id);
        let carried_finished = fs::metadata(carried.join(BACKUP_MANIFEST_FILE))
            .and_then(|meta| meta.modified())
            .unwrap();
        assert_eq!(carried_finished, finished);
        assert!(!in_data.exists());
        let noted = backup_snapshots::list_snapshots(&pc.db, 1).unwrap();
        assert_eq!(noted[0].remote_path.as_deref(), carried.to_str());
    }

    #[test]
    fn changed_quit_backup_never_carried() {
        // It goes once a newer backup is in the picked folder.
        let pc = crate::backup::testing::Pc::new("desktop");
        let picked = picked_folder(&pc);
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let art = pc.assets.cache_dir().join(&game);
        fs::create_dir_all(&art).unwrap();
        fs::write(art.join("cover.jpg"), b"cover").unwrap();
        let away = picked.with_file_name("nas-away");
        fs::rename(&picked, &away).unwrap();
        let quit = back_up_on_quit(&pc.db, &pc.assets, &pc.context)
            .unwrap()
            .unwrap();
        fs::rename(&away, &picked).unwrap();
        let in_data = PathBuf::from(&quit.backup_path);
        let cover = in_data.join(ASSET_CACHE_DIR).join(&game).join("cover.jpg");
        fs::write(cover, b"COVER").unwrap();

        let start = back_up_at_start(&pc.db, &pc.assets, &pc.context).unwrap();
        let made = start.expect("a new backup takes the place of the damaged one");
        assert_ne!(made.backup_id, quit.backup_id);
        assert_eq!(backups_of(&picked, &DAILY).len(), 1);
        back_up_at_start(&pc.db, &pc.assets, &pc.context).unwrap();
        assert!(!in_data.exists());
        assert_eq!(backups_of(&picked, &DAILY).len(), 1);
    }

    #[test]
    fn quit_backup_becomes_daily_one() {
        // The backup on quit in the data folder turns daily at the next start.
        let pc = crate::backup::testing::Pc::new("desktop");
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let quit = back_up_on_quit(&pc.db, &pc.assets, &pc.context)
            .unwrap()
            .unwrap();
        let data = pc.context.app_dir.join(AUTO_BACKUP_DIR);
        assert_eq!(backups_of(&data, &QUIT).len(), 1);
        assert!(
            back_up_on_quit(&pc.db, &pc.assets, &pc.context)
                .unwrap()
                .is_none()
        );

        let start = back_up_at_start(&pc.db, &pc.assets, &pc.context).unwrap();
        assert!(
            start.is_none(),
            "the backup on quit holds what a new one would"
        );
        assert!(backups_of(&data, &QUIT).is_empty());
        let daily = backups_of(&data, &DAILY);
        assert_eq!(daily.len(), 1);
        let manifest = super::super::read_manifest(&daily[0]).unwrap();
        assert_eq!(manifest.backup_id, quit.backup_id);
    }

    #[test]
    fn quit_backup_goes_without_copy() {
        // The picked folder already holds what the backup on quit holds.
        let pc = crate::backup::testing::Pc::new("desktop");
        let picked = picked_folder(&pc);
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        back_up_now(&pc.db, &pc.assets, &pc.context).unwrap();
        // A quit with no time limit, as the history only knows of the one
        // the picked folder holds.
        let quit = back_up(&pc.db, &pc.assets, &pc.context, Duration::ZERO, true)
            .unwrap()
            .unwrap();
        back_up_if_due(&pc.db, &pc.assets, &pc.context, AUTO_BACKUP_INTERVAL).unwrap();
        assert_eq!(backups_of(&picked, &DAILY).len(), 1);
        assert!(!Path::new(&quit.backup_path).exists());
    }

    #[test]
    fn quit_goes_by_history() {
        // A backup made lately in the picked folder is noted in the history.
        let pc = crate::backup::testing::Pc::new("desktop");
        picked_folder(&pc);
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        back_up_now(&pc.db, &pc.assets, &pc.context).unwrap();
        restart(&pc);
        pc.play(&game, 10);
        assert!(
            back_up_on_quit(&pc.db, &pc.assets, &pc.context)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn quit_counts_daily_this_run() {
        let pc = crate::backup::testing::Pc::new("desktop");
        picked_folder(&pc);
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        back_up_now(&pc.db, &pc.assets, &pc.context).unwrap();
        // The clock jumps two hours ahead, so the history says it is old.
        pc.db
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE backup_snapshots SET created_at = datetime(created_at, '-2 hours')",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
        pc.play(&game, 10);
        assert!(
            back_up_on_quit(&pc.db, &pc.assets, &pc.context)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn quit_ignores_daily_before_takeover() {
        // A restore took over a PC, and the daily backup is from before it.
        use crate::backup::testing::MINUTE;
        use crate::db::repo::sessions;
        use crate::integrity::STATUS_LOCAL;

        let desktop = crate::backup::testing::Pc::new("desktop");
        let game = desktop.game("Hades", None);
        desktop.play(&game, 30);
        back_up_now(&desktop.db, &desktop.assets, &desktop.context).unwrap();
        // Its history notes that daily backup, made on the old machine.
        let backup = desktop.back_up();

        // The desktop set up again continues as the desktop, of which this
        // machine holds no backup yet.
        let fresh = crate::backup::testing::Pc::new("reinstalled");
        fresh.act();
        crate::backup::import_local_backup(&fresh.db, &fresh.assets, &fresh.context, &backup, true)
            .unwrap();
        fresh.act();
        assert_eq!(integrity::ledger::this_device().unwrap(), "desktop");
        let quit = || back_up_on_quit(&fresh.db, &fresh.assets, &fresh.context).unwrap();
        picked_folder(&fresh);
        assert!(quit().is_some());

        // A daily backup in the picked folder since that restore, an hour
        // ago, counts.
        let hour_ago = integrity::format_timestamp(Utc::now() - chrono::TimeDelta::hours(1));
        fresh
            .db
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE ledger_entries SET recorded_at = ?1 WHERE entry_type = 'restored'",
                    [&hour_ago],
                )?;
                Ok(())
            })
            .unwrap();
        let play = || {
            let session = sessions::create_session(&fresh.db, &game, "desktop").unwrap();
            sessions::end_session(&fresh.db, &session.id, MINUTE, MINUTE, 0, STATUS_LOCAL).unwrap();
        };
        play();
        back_up_if_due(&fresh.db, &fresh.assets, &fresh.context, Duration::ZERO)
            .unwrap()
            .unwrap();
        play();
        assert!(quit().is_none());
    }

    #[test]
    fn quit_never_waits_for_merge() {
        let pc = crate::backup::testing::Pc::new("desktop");
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        std::thread::scope(|scope| {
            // A merge holds the ledger and copies into the database.
            let merging = super::super::ledger_moves(&pc.db);
            let (copying, copied) = mpsc::channel::<()>();
            let (started, start) = mpsc::channel();
            let db = &pc.db;
            scope.spawn(move || {
                db.with_conn(|_| {
                    started.send(()).unwrap();
                    let _ = copied.recv();
                    Ok(())
                })
            });
            start.recv().unwrap();
            let (done, quit) = mpsc::channel();
            let pc = &pc;
            scope.spawn(move || {
                pc.act();
                let _ = done.send(
                    back_up_on_quit(&pc.db, &pc.assets, &pc.context)
                        .is_ok_and(|made| made.is_none()),
                );
            });
            let skipped = quit
                .recv_timeout(Duration::from_secs(5))
                .expect("quitting waited for the merge");
            assert!(skipped, "the backup waits for the next start");
            drop(copying);
            drop(merging);
        });
        assert!(
            back_up_on_quit(&pc.db, &pc.assets, &pc.context)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn same_second_orders_by_name() {
        // Two backups started within one second of each other.
        let at = |name: &str| started_at(Path::new(name)).unwrap();
        assert!(
            at("vaultime-paired-20261207T120000571Z") > at("vaultime-auto-20261207T120000212Z")
        );
        assert_eq!(
            at("vaultime-auto-20260901T010000Z"),
            NaiveDateTime::parse_from_str("20260901T010000", "%Y%m%dT%H%M%S").unwrap()
        );
    }

    #[test]
    fn future_backup_makes_next_due() {
        // A backup that finished ahead of the clock, as one a sync service wrote.
        let pc = crate::backup::testing::Pc::new("desktop");
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let made = back_up_if_due(&pc.db, &pc.assets, &pc.context, AUTO_BACKUP_INTERVAL)
            .unwrap()
            .unwrap();
        // Made before this run, as one a sync service wrote.
        restart(&pc);
        finished_at(
            Path::new(&made.backup_path),
            SystemTime::now() + Duration::from_hours(48),
        );
        pc.play(&game, 10);
        assert!(
            back_up_if_due(&pc.db, &pc.assets, &pc.context, AUTO_BACKUP_INTERVAL)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn run_ages_ignore_clock_jumps() {
        let pc = crate::backup::testing::Pc::new("desktop");
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let made = back_up_if_due(&pc.db, &pc.assets, &pc.context, AUTO_BACKUP_INTERVAL)
            .unwrap()
            .unwrap();
        // The clock jumps two days ahead, so its manifest looks two days old.
        let made = PathBuf::from(made.backup_path);
        let jumped = SystemTime::now() - Duration::from_hours(48);
        finished_at(&made, jumped);
        pc.play(&game, 10);
        assert!(
            back_up_if_due(&pc.db, &pc.assets, &pc.context, AUTO_BACKUP_INTERVAL)
                .unwrap()
                .is_none(),
            "it was made a moment ago"
        );

        // So is one for paired devices.
        let hour = Duration::from_hours(1);
        let handed = for_paired(&pc.db, &pc.assets, &pc.context, hour).unwrap();
        finished_at(&handed, jumped);
        pc.play(&game, 10);
        assert_eq!(
            for_paired(&pc.db, &pc.assets, &pc.context, hour).unwrap(),
            handed
        );

        // A restart goes by the manifest again.
        restart(&pc);
        assert!(
            back_up_if_due(&pc.db, &pc.assets, &pc.context, AUTO_BACKUP_INTERVAL)
                .unwrap()
                .is_some()
        );
        assert_ne!(
            for_paired(&pc.db, &pc.assets, &pc.context, hour).unwrap(),
            handed
        );
    }

    #[test]
    fn place_in_line_orders_backups() {
        let folder = crate::test_support::scratch("auto-line");
        // Written before the clock was set back, so their names lie ahead.
        let first = in_line(&folder, "vaultime-auto-29990101T000000000Z", "desktop", 1);
        let second = in_line(&folder, "vaultime-auto-29990102T000000000Z", "desktop", 2);
        let third = in_line(&folder, "vaultime-auto-29990103T000000000Z", "desktop", 3);
        // Written after it, so its name is the oldest.
        let newest = in_line(&folder, "vaultime-auto-20261208T120000000Z", "desktop", 4);
        // One of an older version notes no place and comes first.
        let older = backup(&folder, "vaultime-auto-29991231T000000Z", Some("desktop"));
        assert_eq!(newest_complete(&folder, "desktop"), Some(newest.clone()));
        assert_eq!(newest_in_line(&[&folder], "desktop"), 4);
        assert_eq!(newest_in_line(&[&folder], "laptop"), 0);

        prune(&folder, &Kind { keep: 2, ..DAILY }, "desktop", &newest);
        assert!(newest.exists() && third.exists());
        assert!(!first.exists() && !second.exists() && !older.exists());
        // The one just written stays wherever it stands.
        prune(&folder, &Kind { keep: 1, ..DAILY }, "desktop", &third);
        assert!(third.exists() && !newest.exists());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn line_never_goes_back() {
        let pc = crate::backup::testing::Pc::new("desktop");
        let app = &pc.context.app_dir;
        assert_eq!(next_in_line(app, 0).unwrap(), 1);
        assert_eq!(next_in_line(app, 0).unwrap(), 2);
        // A backup found further along, as after the file went, moves it on.
        assert_eq!(next_in_line(app, 9).unwrap(), 10);
        assert_eq!(next_in_line(app, 3).unwrap(), 11);
        // A damaged file gives way to the newest backup there is.
        let file = app.join(AUTO_BACKUP_STATE_FILE);
        fs::write(&file, [0_u8; 4]).unwrap();
        assert_eq!(next_in_line(app, 4).unwrap(), 5);
        // One that does not read stops the backup.
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        assert!(next_in_line(app, 0).is_err());
        fs::remove_dir(&file).unwrap();

        // Every automatic backup takes the next place, whatever its sort.
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let daily = back_up_if_due(&pc.db, &pc.assets, &pc.context, Duration::ZERO)
            .unwrap()
            .unwrap();
        pc.play(&game, 10);
        let paired = for_paired(&pc.db, &pc.assets, &pc.context, Duration::ZERO).unwrap();
        assert_eq!(sequence_of(Path::new(&daily.backup_path)), Some(1));
        assert_eq!(sequence_of(&paired), Some(2));
    }

    #[test]
    fn paired_backup_after_clock_back() {
        let phone = crate::backup::testing::Pc::phone("phone");
        let game = phone.game("Velvet Static", None);
        let data = phone.context.app_dir.join(AUTO_BACKUP_DIR);
        for minutes in [10, 20] {
            phone.play(&game, minutes);
            for_paired(&phone.db, &phone.assets, &phone.context, Duration::ZERO).unwrap();
        }
        // The clock goes back, so the names of the backups so far lie ahead.
        for (day, backup) in backups_of(&data, &PAIRED).iter().enumerate() {
            let ahead = format!("{}-2999010{}T000000000Z", PAIRED.prefix, day + 1);
            fs::rename(backup, data.join(ahead)).unwrap();
        }
        phone.play(&game, 30);
        let handed = for_paired(&phone.db, &phone.assets, &phone.context, Duration::ZERO).unwrap();
        assert!(
            handed.join(BACKUP_MANIFEST_FILE).is_file(),
            "the new one stays"
        );
        assert_eq!(newest_of(&data, "phone", &PAIRED), Some(handed));
        assert_eq!(backups_of(&data, &PAIRED).len(), PAIRED_BACKUP_KEEP);
    }

    #[test]
    fn history_orders_after_lost_line() {
        let pc = crate::backup::testing::Pc::new("desktop");
        let picked = picked_folder(&pc);
        let game = pc.game("Hades", None);
        for minutes in [30, 20] {
            pc.play(&game, minutes);
            back_up_if_due(&pc.db, &pc.assets, &pc.context, Duration::ZERO)
                .unwrap()
                .unwrap();
        }
        let before = backups_of(&picked, &DAILY);
        let newest_place = before.last().and_then(|daily| sequence_of(daily));
        // The drive goes away and the file beside the database is lost, so
        // the backup on quit takes an earlier place in line.
        let away = pc.context.app_dir.join("unplugged");
        fs::rename(&picked, &away).unwrap();
        fs::remove_file(pc.context.app_dir.join(AUTO_BACKUP_STATE_FILE)).unwrap();
        restart(&pc);
        pc.db
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE backup_snapshots SET created_at = datetime(created_at, '-2 hours')",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
        pc.play(&game, 10);
        let quit = back_up_on_quit(&pc.db, &pc.assets, &pc.context)
            .unwrap()
            .unwrap();
        let quit_path = PathBuf::from(&quit.backup_path);
        assert!(sequence_of(&quit_path) < newest_place);

        // It comes back, and the newest history stays the newest.
        fs::rename(&away, &picked).unwrap();
        back_up_if_due(&pc.db, &pc.assets, &pc.context, AUTO_BACKUP_INTERVAL).unwrap();
        let dailies = backups_of(&picked, &DAILY);
        assert_eq!(dailies.len(), before.len() + 1, "nothing newer went");
        let newest = super::super::read_manifest(dailies.last().unwrap()).unwrap();
        assert_eq!(newest.backup_id, quit.backup_id);
    }

    #[test]
    fn quit_carried_after_clock_back() {
        let pc = crate::backup::testing::Pc::new("desktop");
        let picked = picked_folder(&pc);
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let daily = back_up_if_due(&pc.db, &pc.assets, &pc.context, Duration::ZERO)
            .unwrap()
            .unwrap();
        // The clock goes back, so the daily one's name lies ahead, and
        // Vaultime starts again an hour later by the history.
        let ahead = picked.join(format!("{}-29990101T000000000Z", DAILY.prefix));
        fs::rename(&daily.backup_path, &ahead).unwrap();
        restart(&pc);
        pc.db
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE backup_snapshots SET created_at = datetime(created_at, '-2 hours')",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
        pc.play(&game, 10);
        let quit = back_up_on_quit(&pc.db, &pc.assets, &pc.context)
            .unwrap()
            .unwrap();

        assert!(
            back_up_at_start(&pc.db, &pc.assets, &pc.context)
                .unwrap()
                .is_none()
        );
        let carried = newest_of(&picked, "desktop", &DAILY).unwrap();
        assert_ne!(carried, ahead);
        let manifest = super::super::read_manifest(&carried).unwrap();
        assert_eq!(manifest.backup_id, quit.backup_id);
        assert!(!Path::new(&quit.backup_path).exists());
    }

    #[test]
    fn start_makes_skipped_quit_backup() {
        let pc = crate::backup::testing::Pc::new("desktop");
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let made = back_up_if_due(&pc.db, &pc.assets, &pc.context, Duration::ZERO)
            .unwrap()
            .unwrap();
        // Two hours later, after more play, a merge held the ledger as
        // Vaultime quit.
        fs::File::options()
            .write(true)
            .open(Path::new(&made.backup_path).join(BACKUP_MANIFEST_FILE))
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_hours(2))
            .unwrap();
        restart(&pc);
        pc.play(&game, 10);
        let held = super::super::ledger_moves(&pc.db);
        assert!(
            back_up_on_quit(&pc.db, &pc.assets, &pc.context)
                .unwrap()
                .is_none()
        );
        drop(held);

        let start = || back_up_at_start(&pc.db, &pc.assets, &pc.context).unwrap();
        assert!(start().is_some());
        assert!(start().is_none(), "nothing changed since");
    }

    #[test]
    fn daily_check_waits_for_ledger() {
        let pc = crate::backup::testing::Pc::new("desktop");
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let data = pc.context.app_dir.join(AUTO_BACKUP_DIR);
        std::thread::scope(|scope| {
            // A restore moves the ledger.
            let restoring = super::super::ledger_moves(&pc.db);
            let (waits, waiting) = mpsc::channel();
            let pc = &pc;
            let checking = scope.spawn(move || {
                pc.act();
                super::super::WAITS_FOR_LEDGER.with(|hook| *hook.borrow_mut() = Some(waits));
                back_up_if_due(&pc.db, &pc.assets, &pc.context, Duration::ZERO)
            });
            waiting
                .recv()
                .expect("the check read the ledger while it moved");
            assert!(backups_of(&data, &DAILY).is_empty());
            drop(restoring);
            assert!(checking.join().unwrap().unwrap().is_some());
        });
    }

    #[test]
    fn restore_backups_prune_once_restored() {
        // The oldest backup before a restore goes only after the restore.
        let pc = crate::backup::testing::Pc::new("desktop");
        let game = pc.game("Hades", None);
        let mut saved = Vec::new();
        for _ in 0..=RESTORE_SAFETY_BACKUP_KEEP {
            pc.play(&game, 10);
            saved.push(
                back_up_before_restore(&pc.db, &pc.assets, &pc.context)
                    .unwrap()
                    .unwrap(),
            );
        }
        // The oldest may be the one the restore restores, which may fail yet.
        let data = pc.context.app_dir.join(AUTO_BACKUP_DIR);
        let oldest = PathBuf::from(&saved[0].backup_path);
        assert!(backups_of(&data, &BEFORE_RESTORE).contains(&oldest));

        note_before_restore(&pc.db, &pc.context, saved.last().unwrap());
        let kept = backups_of(&data, &BEFORE_RESTORE);
        assert_eq!(kept.len(), RESTORE_SAFETY_BACKUP_KEEP);
        assert!(!kept.contains(&oldest));
    }

    #[test]
    fn restore_backup_reused_or_linked() {
        // A new backup before a restore links the artwork of the one before.
        let pc = crate::backup::testing::Pc::new("desktop");
        // The daily backups go elsewhere, so the data folder holds no other
        // sort to link from.
        let picked = pc.context.app_dir.join("nas");
        fs::create_dir_all(&picked).unwrap();
        settings::set_setting(
            &pc.db,
            AUTO_BACKUP_FOLDER_SETTING,
            &picked.to_string_lossy(),
        )
        .unwrap();
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let cover = pc.assets.cache_dir().join(&game).join("cover.jpg");
        fs::create_dir_all(cover.parent().unwrap()).unwrap();
        fs::write(&cover, b"cover").unwrap();
        let before = || {
            back_up_before_restore(&pc.db, &pc.assets, &pc.context)
                .unwrap()
                .unwrap()
        };

        let first = before();
        // Restores that failed after it and are tried again take it again,
        // so they never push out the one that undoes an earlier restore.
        for _ in 0..RESTORE_SAFETY_BACKUP_KEEP {
            assert_eq!(before().backup_path, first.backup_path);
        }
        pc.play(&game, 10);
        let second = before();
        assert_ne!(second.backup_path, first.backup_path);
        let artwork = |backup: &LocalBackupSummary| {
            Path::new(&backup.backup_path)
                .join(ASSET_CACHE_DIR)
                .join(&game)
                .join("cover.jpg")
        };
        // A write through the first shows in the second when both are one file.
        fs::write(artwork(&first), b"one file").unwrap();
        assert_eq!(fs::read(artwork(&second)).unwrap(), b"one file");
    }

    #[test]
    fn device_backups_use_data_folder() {
        // Backups that stay with the device, before a merge and for a paired one.
        let pc = crate::backup::testing::Pc::new("desktop");
        let data = pc.context.app_dir.join(AUTO_BACKUP_DIR);
        let away = pc.context.app_dir.join("nas").join("backups");
        settings::set_setting(&pc.db, AUTO_BACKUP_FOLDER_SETTING, &away.to_string_lossy()).unwrap();
        let game = pc.game("Hades", None);
        pc.play(&game, 30);

        let before = back_up_before_merge(&pc.db, &pc.assets, &pc.context).unwrap();
        assert!(Path::new(&before.backup_path).starts_with(&data));
        let handed = for_paired(&pc.db, &pc.assets, &pc.context, Duration::ZERO).unwrap();
        assert!(handed.starts_with(&data));
        assert!(
            !away.parent().unwrap().exists(),
            "a folder that is away is never made"
        );

        // A daily backup in the folder the player picked is never handed
        // over, as the guest fetches it later, when that folder may be away
        // or a sync service may have changed it.
        pc.play(&game, 10);
        fs::create_dir_all(&away).unwrap();
        let daily = back_up_if_due(&pc.db, &pc.assets, &pc.context, Duration::ZERO)
            .unwrap()
            .unwrap();
        assert!(Path::new(&daily.backup_path).starts_with(&away));
        let handed = for_paired(&pc.db, &pc.assets, &pc.context, Duration::ZERO).unwrap();
        assert!(handed.starts_with(&data));
        assert_eq!(
            for_paired(&pc.db, &pc.assets, &pc.context, Duration::ZERO).unwrap(),
            handed,
            "one that holds what the database holds is handed over again"
        );

        // Starting over finds the newest in either folder, also with the
        // picked one away.
        fs::rename(&away, pc.context.app_dir.join("unplugged")).unwrap();
        assert_eq!(newest_complete(&away, "desktop"), None);
        assert_eq!(
            newest_to_recover(&pc.context.app_dir, &away, "desktop"),
            Some(handed.clone())
        );
        fs::rename(pc.context.app_dir.join("unplugged"), &away).unwrap();
        assert_eq!(
            newest_to_recover(&pc.context.app_dir, &away, "desktop"),
            Some(handed)
        );
        assert_eq!(
            newest_to_recover(&pc.context.app_dir, &data, "desktop"),
            newest_complete(&data, "desktop")
        );

        // A daily one in the data folder is handed over while it holds what
        // the database holds.
        settings::set_setting(&pc.db, AUTO_BACKUP_FOLDER_SETTING, "").unwrap();
        pc.play(&game, 10);
        let daily = back_up_if_due(&pc.db, &pc.assets, &pc.context, Duration::ZERO)
            .unwrap()
            .unwrap();
        assert!(Path::new(&daily.backup_path).starts_with(&data));
        assert_eq!(
            for_paired(&pc.db, &pc.assets, &pc.context, Duration::ZERO).unwrap(),
            PathBuf::from(&daily.backup_path)
        );
    }

    #[test]
    fn new_backups_push_out_leftovers() {
        // Backups that older versions left in the picked folder.
        let pc = crate::backup::testing::Pc::new("desktop");
        let data = pc.context.app_dir.join(AUTO_BACKUP_DIR);
        let picked = pc.context.app_dir.join("nas");
        settings::set_setting(
            &pc.db,
            AUTO_BACKUP_FOLDER_SETTING,
            &picked.to_string_lossy(),
        )
        .unwrap();
        // The data folder holds older ones, from before a folder was picked.
        let made = |folder: &Path, month: u32| -> Vec<PathBuf> {
            (1..=SAFETY_BACKUP_KEEP)
                .map(|day| {
                    let name = format!("{SAFETY_BACKUP_PREFIX}-2026{month:02}{day:02}T010000Z");
                    backup(folder, &name, Some("desktop"))
                })
                .collect()
        };
        let older = made(&data, 1);
        let left = made(&picked, 6);
        let theirs = backup(
            &picked,
            &format!("{PAIRED_BACKUP_PREFIX}-20260101T010000Z"),
            Some("laptop"),
        );
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let check = || back_up_if_due(&pc.db, &pc.assets, &pc.context, Duration::ZERO).unwrap();
        let there = |backups: &[PathBuf]| backups.iter().filter(|backup| backup.exists()).count();

        check();
        assert_eq!(there(&left), SAFETY_BACKUP_KEEP, "the newest stay");
        back_up_before_merge(&pc.db, &pc.assets, &pc.context).unwrap();
        check();
        assert!(!left[0].exists(), "the oldest went");
        assert_eq!(there(&left), SAFETY_BACKUP_KEEP - 1);
        assert_eq!(there(&older), SAFETY_BACKUP_KEEP - 1);
        assert!(theirs.exists(), "another PC's stay");

        // The data folder spelled another way is no other folder.
        let spelled = picked.join("..").join(AUTO_BACKUP_DIR);
        settings::set_setting(
            &pc.db,
            AUTO_BACKUP_FOLDER_SETTING,
            &spelled.to_string_lossy(),
        )
        .unwrap();
        check();
        assert_eq!(there(&older), SAFETY_BACKUP_KEEP - 1);
        assert_eq!(backups_of(&data, &BEFORE_MERGE).len(), SAFETY_BACKUP_KEEP);
    }

    #[test]
    fn failed_daily_backup_heads_history() {
        // It stays first until a daily backup gets through.
        let pc = crate::backup::testing::Pc::new("study");
        let picked = pc.context.app_dir.join("unplugged");
        settings::set_setting(
            &pc.db,
            AUTO_BACKUP_FOLDER_SETTING,
            &picked.to_string_lossy(),
        )
        .unwrap();
        let game = pc.game("Hades", None);
        pc.play(&game, 30);

        assert!(back_up_if_due(&pc.db, &pc.assets, &pc.context, Duration::ZERO).is_err());
        let failed = failed_check(&pc.db, &pc.context.app_dir).unwrap();
        let label = failed.restore_point_label.unwrap();
        assert!(
            label.starts_with("Automatic backup failed: The folder for automatic backups"),
            "{label}"
        );
        assert!(
            label.ends_with("pick another folder with Change."),
            "{label}"
        );
        assert_eq!(
            failed.remote_path,
            Some(picked.to_string_lossy().into_owned())
        );
        assert_eq!(failed.refused_by_system, None);

        fs::create_dir_all(&picked).unwrap();
        back_up_if_due(&pc.db, &pc.assets, &pc.context, Duration::ZERO)
            .unwrap()
            .unwrap();
        assert!(failed_check(&pc.db, &pc.context.app_dir).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn refused_folder_shown_in_history() {
        use std::os::unix::fs::PermissionsExt;

        let pc = crate::backup::testing::Pc::new("study");
        let guarded = pc.context.app_dir.join("Documents");
        let picked = guarded.join("Backups");
        fs::create_dir_all(&picked).unwrap();
        settings::set_setting(
            &pc.db,
            AUTO_BACKUP_FOLDER_SETTING,
            &picked.to_string_lossy(),
        )
        .unwrap();
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        // As one macOS guards, refused until allowed.
        guarded::guard_for_test(&guarded);
        guarded::note_window_shown();
        let open = |mode| fs::set_permissions(&guarded, fs::Permissions::from_mode(mode)).unwrap();
        open(0);
        // Root opens every folder, so nothing refuses it.
        if fs::metadata(&picked).is_ok() {
            open(0o755);
            return;
        }

        let error = back_up_if_due(&pc.db, &pc.assets, &pc.context, Duration::ZERO)
            .unwrap_err()
            .to_string();
        assert!(error.contains(&picked.display().to_string()), "{error}");
        assert!(!error.contains("not there"), "{error}");
        let failed = failed_check(&pc.db, &pc.context.app_dir).unwrap();
        assert_eq!(failed.refused_by_system, Some(true));

        open(0o755);
        back_up_if_due(&pc.db, &pc.assets, &pc.context, Duration::ZERO)
            .unwrap()
            .unwrap();
        assert!(failed_check(&pc.db, &pc.context.app_dir).is_none());
    }

    #[test]
    fn guarded_folder_waits_for_window() {
        let pc = crate::backup::testing::Pc::new("desktop");
        let picked = picked_folder(&pc);
        let sync = pc.context.app_dir.join("iCloud Drive");
        fs::create_dir_all(&sync).unwrap();
        settings::set_setting(
            &pc.db,
            crate::constants::SYNC_FOLDER_SETTING,
            &sync.to_string_lossy(),
        )
        .unwrap();
        guarded::guard_for_test(&picked);
        guarded::guard_for_test(&sync);
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let untouched = |folder: &Path| fs::read_dir(folder).unwrap().next().is_none();

        // The login item started Vaultime, whose window never showed, so the
        // backup waits in the data folder.
        let waiting = back_up_at_start(&pc.db, &pc.assets, &pc.context)
            .unwrap()
            .unwrap();
        let data = pc.context.app_dir.join(AUTO_BACKUP_DIR);
        assert_eq!(
            newest_of(&data, "desktop", &QUIT),
            Some(PathBuf::from(&waiting.backup_path))
        );
        assert!(untouched(&picked) && untouched(&sync));
        // A day later the window still never showed.
        pc.play(&game, 10);
        let next = back_up_if_due(&pc.db, &pc.assets, &pc.context, Duration::ZERO)
            .unwrap()
            .unwrap();
        assert_eq!(backups_of(&data, &QUIT).len(), 2);
        assert!(untouched(&picked) && untouched(&sync));

        // Once it showed, the next check carries both there.
        guarded::note_window_shown();
        assert!(
            back_up_if_due(&pc.db, &pc.assets, &pc.context, AUTO_BACKUP_INTERVAL)
                .unwrap()
                .is_none()
        );
        let carried: Vec<String> = backups_of(&picked, &DAILY)
            .iter()
            .map(|backup| super::super::read_manifest(backup).unwrap().backup_id)
            .collect();
        assert_eq!(carried, [waiting.backup_id, next.backup_id]);
        assert!(backups_of(&data, &QUIT).is_empty());
        assert!(!untouched(&sync), "the sync folder got its copy");
    }

    #[test]
    fn waiting_backup_reaches_sync_folder() {
        let pc = crate::backup::testing::Pc::new("desktop");
        let picked = picked_folder(&pc);
        let sync = pc.context.app_dir.join("Sync");
        fs::create_dir_all(&sync).unwrap();
        settings::set_setting(
            &pc.db,
            crate::constants::SYNC_FOLDER_SETTING,
            &sync.to_string_lossy(),
        )
        .unwrap();
        // Only the folder of the daily backups is one macOS asks about.
        guarded::guard_for_test(&picked);
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let synced = || -> Vec<String> {
            let own = sync.join(crate::constants::SYNC_DIR).join("desktop");
            fs::read_dir(own).map_or_else(
                |_| Vec::new(),
                |entries| {
                    entries
                        .filter_map(std::result::Result::ok)
                        .map(|entry| entry.file_name().to_string_lossy().into_owned())
                        .filter(|name| name.starts_with(DAILY.prefix))
                        .collect()
                },
            )
        };

        let waiting = back_up_at_start(&pc.db, &pc.assets, &pc.context)
            .unwrap()
            .unwrap();
        let name = daily_name(Path::new(&waiting.backup_path)).unwrap();
        assert_eq!(synced(), std::slice::from_ref(&name));

        // Carried later under that name, it is not copied twice.
        guarded::note_window_shown();
        back_up_if_due(&pc.db, &pc.assets, &pc.context, AUTO_BACKUP_INTERVAL).unwrap();
        assert_eq!(synced(), [name]);
    }

    /// The names of the backups of `pc` in the sync folder at `sync`.
    fn in_sync_folder(sync: &Path, pc: &crate::backup::testing::Pc) -> Vec<String> {
        let own = sync
            .join(crate::constants::SYNC_DIR)
            .join(&pc.context.device_id);
        let mut names: Vec<String> = fs::read_dir(own).map_or_else(
            |_| Vec::new(),
            |entries| {
                entries
                    .filter_map(std::result::Result::ok)
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .filter(|name| name.starts_with("vaultime-"))
                    .collect()
            },
        );
        names.sort();
        names
    }

    /// `pc` with a sync folder, and the folder.
    fn syncing(pc: &crate::backup::testing::Pc) -> PathBuf {
        let sync = pc.context.app_dir.join("Sync");
        fs::create_dir_all(&sync).unwrap();
        settings::set_setting(
            &pc.db,
            crate::constants::SYNC_FOLDER_SETTING,
            &sync.to_string_lossy(),
        )
        .unwrap();
        sync
    }

    #[test]
    fn after_play_reaches_sync_folder() {
        let pc = crate::backup::testing::Pc::new("desktop");
        let sync = syncing(&pc);
        let data = pc.context.app_dir.join(AUTO_BACKUP_DIR);
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let hand_over = || assert!(hand_over_after_play(&pc.db, &pc.assets, &pc.context).unwrap());

        hand_over();
        let made = backups_of(&data, &AFTER_PLAY);
        assert_eq!(made.len(), 1);
        let name = made[0].file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(in_sync_folder(&sync, &pc), std::slice::from_ref(&name));
        // The history keeps the daily ones, so it leaves these out.
        assert!(
            backup_snapshots::list_snapshots(&pc.db, crate::constants::BACKUP_HISTORY_LIMIT)
                .unwrap()
                .is_empty()
        );
        // Nothing new makes no other.
        hand_over();
        assert_eq!(backups_of(&data, &AFTER_PLAY), made);

        // Two are kept here.
        for _ in 0..AFTER_PLAY_BACKUP_KEEP {
            pc.play(&game, 5);
            hand_over();
        }
        assert_eq!(backups_of(&data, &AFTER_PLAY).len(), AFTER_PLAY_BACKUP_KEEP);
        assert!(!made[0].exists());

        // A daily one that holds the play goes in place of a new one.
        pc.play(&game, 5);
        let daily = back_up_now(&pc.db, &pc.assets, &pc.context).unwrap();
        let after_play = backups_of(&data, &AFTER_PLAY);
        hand_over();
        assert_eq!(backups_of(&data, &AFTER_PLAY), after_play);
        let daily = Path::new(&daily.backup_path).file_name().unwrap();
        assert!(in_sync_folder(&sync, &pc).contains(&daily.to_string_lossy().into_owned()));
    }

    #[test]
    fn quick_restart_hands_over() {
        let pc = crate::backup::testing::Pc::new("desktop");
        let sync = syncing(&pc);
        let data = pc.context.app_dir.join(AUTO_BACKUP_DIR);
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let daily = back_up_now(&pc.db, &pc.assets, &pc.context).unwrap();
        // Play within the hour after it, then a quit and a start, as for an
        // update, which both leave the newest as it is.
        pc.play(&game, 10);
        assert!(
            back_up_on_quit(&pc.db, &pc.assets, &pc.context)
                .unwrap()
                .is_none()
        );
        restart(&pc);
        assert!(
            back_up_at_start(&pc.db, &pc.assets, &pc.context)
                .unwrap()
                .is_none()
        );
        assert!(backups_of(&data, &AFTER_PLAY).is_empty());

        // The hand-over at the start of the next hour of the new run.
        assert!(hand_over_after_play(&pc.db, &pc.assets, &pc.context).unwrap());
        let made = backups_of(&data, &AFTER_PLAY);
        assert_eq!(made.len(), 1);
        assert_ne!(
            fingerprint_of(&made[0]),
            fingerprint_of(Path::new(&daily.backup_path))
        );
        let name = made[0].file_name().unwrap().to_string_lossy().into_owned();
        assert!(in_sync_folder(&sync, &pc).contains(&name));
    }

    #[test]
    fn after_play_keeps_to_switch() {
        let pc = crate::backup::testing::Pc::new("desktop");
        let sync = syncing(&pc);
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        settings::set_setting(&pc.db, AUTO_BACKUP_ENABLED_SETTING, "false").unwrap();
        assert!(hand_over_after_play(&pc.db, &pc.assets, &pc.context).unwrap());
        assert!(backups_of(&pc.context.app_dir.join(AUTO_BACKUP_DIR), &AFTER_PLAY).is_empty());
        assert!(in_sync_folder(&sync, &pc).is_empty());
    }

    #[test]
    fn nothing_own_hands_nothing_over() {
        let pc = crate::backup::testing::Pc::new("desktop");
        let sync = syncing(&pc);
        pc.game("Hades", None);
        assert!(hand_over_after_play(&pc.db, &pc.assets, &pc.context).unwrap());
        assert!(backups_of(&pc.context.app_dir.join(AUTO_BACKUP_DIR), &AFTER_PLAY).is_empty());
        assert!(in_sync_folder(&sync, &pc).is_empty());
    }

    #[test]
    fn after_play_waits_for_window() {
        let pc = crate::backup::testing::Pc::new("desktop");
        let sync = syncing(&pc);
        guarded::guard_for_test(&sync);
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        assert!(!hand_over_after_play(&pc.db, &pc.assets, &pc.context).unwrap());
        assert!(backups_of(&pc.context.app_dir.join(AUTO_BACKUP_DIR), &AFTER_PLAY).is_empty());
        guarded::note_window_shown();
        assert!(hand_over_after_play(&pc.db, &pc.assets, &pc.context).unwrap());
        assert_eq!(in_sync_folder(&sync, &pc).len(), 1);
    }

    #[test]
    fn sync_copy_waits_for_window() {
        // A sync folder in iCloud Drive, which macOS asks about first.
        let pc = crate::backup::testing::Pc::new("desktop");
        let sync = pc.context.app_dir.join("iCloud Drive");
        fs::create_dir_all(&sync).unwrap();
        settings::set_setting(
            &pc.db,
            crate::constants::SYNC_FOLDER_SETTING,
            &sync.to_string_lossy(),
        )
        .unwrap();
        guarded::guard_for_test(&sync);
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let untouched = || fs::read_dir(&sync).unwrap().next().is_none();

        // The daily backup goes to the data folder, and its copy waits.
        back_up_if_due(&pc.db, &pc.assets, &pc.context, Duration::ZERO)
            .unwrap()
            .unwrap();
        assert!(untouched());

        guarded::note_window_shown();
        assert!(
            back_up_if_due(&pc.db, &pc.assets, &pc.context, AUTO_BACKUP_INTERVAL)
                .unwrap()
                .is_none()
        );
        assert!(!untouched(), "the sync folder got its copy");
    }

    #[test]
    fn unread_settings_stop_backups() {
        let pc = crate::backup::testing::Pc::new("study");
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        settings::set_setting(&pc.db, AUTO_BACKUP_ENABLED_SETTING, "false").unwrap();
        pc.db
            .with_conn(|conn| {
                conn.execute_batch("ALTER TABLE settings RENAME TO settings_away")?;
                Ok(())
            })
            .unwrap();

        for failed in [
            back_up_if_due(&pc.db, &pc.assets, &pc.context, Duration::ZERO),
            back_up_on_quit(&pc.db, &pc.assets, &pc.context),
        ] {
            let error = failed.unwrap_err().to_string();
            assert!(
                error.contains("settings of automatic backups did not read"),
                "{error}"
            );
        }
        assert!(folder(&pc.db, &pc.context.app_dir).is_err());
        let data = pc.context.app_dir.join(AUTO_BACKUP_DIR);
        assert!(backups_of(&data, &DAILY).is_empty() && backups_of(&data, &QUIT).is_empty());
        let label = failed_check(&pc.db, &pc.context.app_dir)
            .unwrap()
            .restore_point_label
            .unwrap();
        assert!(label.contains("did not read"), "{label}");
    }

    #[test]
    fn each_pc_keeps_own_backups() {
        // PCs that share one backup folder.
        let folder = crate::test_support::scratch("auto-shared");
        let mine = backup(&folder, "vaultime-auto-20260901T010000Z", Some("desktop"));
        let theirs = backup(&folder, "vaultime-auto-20260902T010000Z", Some("laptop"));
        let stamp = Utc::now().format("%Y%m%dT%H%M%S%.3fZ");
        let writing = backup(&folder, &format!("vaultime-auto-{stamp}"), None);

        prune_to(&folder, &DAILY, "desktop", 1, None);
        assert!(mine.exists() && theirs.exists());
        assert!(writing.exists(), "a backup another PC is writing stays");
        assert_eq!(newest_complete(&folder, "desktop"), Some(mine.clone()));
        assert_eq!(newest_complete(&folder, "laptop"), Some(theirs));
        assert_eq!(newest_complete(&folder, "tablet"), None);

        let newer = backup(&folder, "vaultime-auto-20260903T010000Z", Some("desktop"));
        prune_to(&folder, &DAILY, "desktop", 1, None);
        assert!(!mine.exists() && newer.exists());
        fs::remove_dir_all(folder).unwrap();
    }
}
