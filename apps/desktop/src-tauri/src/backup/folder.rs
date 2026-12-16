// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Backups in a sync folder, one that a sync service or a NAS keeps the same
//! on every PC. Each PC copies its
//! automatic backups into a folder of its own there, named by its id: the
//! database and the manifest as they are, and the artwork once by checksum,
//! so a sync service uploads an image only once however many backups show
//! it. A PC writes only its own folder and reads the others, whose backups
//! it puts together in staging, images back in place, and merges or
//! restores like any backup. One a sync service is still bringing in fails
//! its check there and waits. As with the cloud, the first backup of a PC
//! merges through the player and its newer ones by themselves, as long as
//! they need no choice of the player.

mod account;
mod join;
mod key;
mod picking;
mod seal;
mod sealed;
mod signpost;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use log::{info, warn};
use serde::{Deserialize, Serialize};

pub use account::forget_shared;
pub use join::{
    JoinOffer, JoinStep, cancel_code, cancel_offer, let_in, look_at_offer, look_for_answer, offer,
    take_code,
};
pub use picking::{
    ChosenFolder, Encryption, FolderKeyState, NewRecoveryKey, RecoveryKeyState, change_key, choose,
    confirm_recovery_key, encrypt, key_state, leave, let_go_of_pick, open_with_account,
    open_with_recovery, save_recovery_key, settle_left_pick, unlock,
};

use super::cloud_merge::{AutoMerge, Waiting};
use super::merge::{self, GameChoice, MergePreview, MergeSummary, Retry, Standing, Via};
use super::{
    BACKUP_MANIFEST_FILE, BackupFileEntry, LocalBackupManifest, LocalBackupSummary, PARTIAL,
    cleanup_staging_dir, create_dir, import_local_backup, inspect_local_backup, is_artwork_path,
    is_intact, load_and_validate_manifest, read_manifest, resolve_manifest_file_path,
};
use crate::AppContext;
use crate::assets::{AssetManager, is_plain_name};
use crate::constants::{
    AFTER_PLAY_BACKUP_PREFIX, AUTO_BACKUP_PREFIX, BACKUP_VERSION, DATABASE_FILE,
    SYNC_AFTER_PLAY_KEEP, SYNC_ARTWORK_DIR, SYNC_BACKUP_KEEP, SYNC_DIR, SYNC_FOLDER_PROBE_SECS,
    SYNC_FOLDER_SETTING, SYNC_FOLDER_WAIT_SECS, SYNC_IMAGES_WAIT, SYNC_OUTGOING_DIR, SYNC_PC_FILE,
    SYNC_PUBLISHED_FILE, SYNC_STAGING_DIR,
};
use crate::db::connection::Database;
use crate::db::models::Device;
use crate::db::repo::{devices, settings};
use crate::error::{Result, VaultimeError};
use crate::integrity::ledger;

/// Held while a backup from the sync folder is put together or let go, so no
/// call reads a copy another one is removing.
static STAGING: Mutex<()> = Mutex::new(());

/// The copies the previews the player has open show, changed only under
/// `STAGING`.
static PREVIEWS: super::previews::Open = super::previews::Open::new();

/// A lock for each sync folder, held while a backup is copied into it, apart
/// from the locks of automatic backups, so a sync folder that does not
/// answer holds up no merge, no quitting and no copy into another folder. A
/// copy reads its folder once at its start and only the keys of that
/// folder, so a pick, Stop or a change of the key takes the lock of a folder
/// only around what a copy into it must not see half done, see
/// `publishing_within`. Each lock lives as long as the app, and there are
/// only as many as folders were picked.
static PUBLISHING: LazyLock<Mutex<HashMap<PathBuf, &'static parking_lot::Mutex<()>>>> =
    LazyLock::new(Mutex::default);

/// The lock of the sync folder picked at `folder` in `PUBLISHING`, by
/// `lock_key`, which never looks at the folder, so one that does not answer
/// holds up nothing and the lock stays the same whether it is there or not.
fn publishing_lock(folder: &Path) -> &'static parking_lot::Mutex<()> {
    PUBLISHING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(lock_key(folder))
        .or_insert_with(|| Box::leak(Box::new(parking_lot::Mutex::new(()))))
}

/// The folder backups go in when `picked` is the sync folder, worked out
/// from the path alone: `Vaultime` in it, or itself when it has that name,
/// with `.` dropped, `..` taken back and every part in lower case, so a
/// folder and the Vaultime folder in it, and spellings that differ only in
/// case or separators, share one lock. Folders that share one only take
/// turns.
fn lock_key(picked: &Path) -> PathBuf {
    let named = picked
        .file_name()
        .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(SYNC_DIR));
    let root = if named {
        picked.to_path_buf()
    } else {
        picked.join(SYNC_DIR)
    };
    let mut key = PathBuf::new();
    for part in root.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                key.pop();
            }
            part => key.push(part.as_os_str().to_string_lossy().to_lowercase()),
        }
    }
    key
}

/// The lock of the sync folder picked at `folder`, while no copy into it
/// holds it, for a settle that may not wait, see `key::Wait`.
fn publishing_now(folder: &Path) -> Option<parking_lot::MutexGuard<'static, ()>> {
    publishing_lock(folder).try_lock()
}

/// Takes the lock of the sync folder picked at `folder` for a copy into
/// it, see `PUBLISHING`. A copy the player started waits for a pick, Stop,
/// a change of the key or another copy into that folder at most what is
/// left of its step's wait, see `within_wait`, and past that fails and says
/// so, one in the background as long as it takes.
fn copying(folder: &Path, player: bool) -> Result<parking_lot::MutexGuard<'static, ()>> {
    let lock = publishing_lock(folder);
    if let Some(held) = lock.try_lock() {
        return Ok(held);
    }
    waits_for_publishing();
    if !player {
        return Ok(lock.lock());
    }
    lock.try_lock_for(copy_wait()).ok_or_else(|| {
        VaultimeError::Invalid(format!(
            "Another backup is still on its way into the sync folder {}, so this one did not start. When the drive or share of the sync folder does not answer, connect it, then try again.",
            folder.display()
        ))
    })
}

/// Takes the lock of the sync folder picked at `folder` for a pick, Stop or
/// a change of the key, waiting at most what is left of its step's wait,
/// see `within_wait`, for a copy into it, which may not answer. Past that
/// it fails, and says that `folder` stays as it is.
fn publishing_within(folder: &Path) -> Result<parking_lot::MutexGuard<'static, ()>> {
    let lock = publishing_lock(folder);
    if let Some(held) = lock.try_lock() {
        return Ok(held);
    }
    waits_for_publishing();
    lock.try_lock_for(copy_wait()).ok_or_else(|| {
        VaultimeError::Invalid(format!(
            "A backup is still on its way into the sync folder, so Vaultime leaves {} as it is for now. When the drive or share of the sync folder does not answer, connect it, then try again.",
            folder.display()
        ))
    })
}

#[cfg(test)]
thread_local! {
    /// Told how long a copy, a pick, Stop or a change of the key on this
    /// thread waits when it finds the lock of its folder taken, for tests of
    /// what waits.
    static WAITS_FOR_PUBLISHING: std::cell::RefCell<Option<std::sync::mpsc::Sender<Duration>>> =
        const { std::cell::RefCell::new(None) };
}

/// Tells a test that asked that this thread waits for the lock of a folder.
fn waits_for_publishing() {
    #[cfg(test)]
    WAITS_FOR_PUBLISHING.with(|told| {
        if let Some(told) = told.borrow().as_ref() {
            let _ = told.send(copy_wait());
        }
    });
}

thread_local! {
    /// Until when the step of the player on this thread waits, see
    /// `within_wait`.
    static STEP_ENDS: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// The databases a step of the player on the sync folder runs for, see
/// `one_step`.
static STEPS: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Mutex::default);

/// The databases a way in by the account runs for, from its start, see
/// `asking_account`, counted, as two may ask at once.
static ASKING: LazyLock<Mutex<HashMap<PathBuf, usize>>> = LazyLock::new(Mutex::default);

/// What a step of the player on the sync folder that runs waits for, which
/// the section says, see `step_runs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub enum FolderStep {
    /// A way in by the account, which asks the account's server before it
    /// takes the lock of the steps, see `asking_account`.
    Account,
    /// A step that holds the lock of the steps, which waits for the folder,
    /// see `one_step`.
    Folder,
}

/// What a step of the player on the sync folder says while another runs.
const STEP_RUNS: &str = "Another sync folder step is still running. Try again once it is done.";

#[cfg(test)]
thread_local! {
    /// How long a step of the player on this thread waits in all, for tests
    /// of what comes past that.
    static COPY_WAIT: Cell<Duration> = const { Cell::new(Duration::from_secs(SYNC_FOLDER_WAIT_SECS)) };
}

/// How long a step of the player waits in all.
fn whole_wait() -> Duration {
    #[cfg(test)]
    return COPY_WAIT.get();
    #[cfg(not(test))]
    Duration::from_secs(SYNC_FOLDER_WAIT_SECS)
}

/// Runs `step`, a step of the player on the sync folder, so that its waits
/// for copies and for folders that do not answer, see `answered`, end
/// together at most `SYNC_FOLDER_WAIT_SECS` after it began, its own copy
/// included, and never add up past that. A step inside another keeps the
/// end of the outer one.
pub(super) fn within_wait<T>(step: impl FnOnce() -> T) -> T {
    struct Back(Option<Instant>);
    impl Drop for Back {
        fn drop(&mut self) {
            STEP_ENDS.set(self.0);
        }
    }
    let outer = STEP_ENDS.get();
    let _back = Back(outer);
    STEP_ENDS.set(Some(outer.unwrap_or_else(|| Instant::now() + whole_wait())));
    step()
}

/// Runs `step`, a step of the player on the sync folder, as the only one
/// for `db`, to its end, its own copy and undo included: one that starts
/// while another runs is refused at once, never queued, so no two of them
/// change the folder, its keys, the note or the mark together. Copies and
/// settles in the background take no part in it and keep the lock of the
/// folder, see `publishing_within`. Its waits end together, see
/// `within_wait`.
pub(super) fn one_step<T>(db: &Database, step: impl FnOnce() -> Result<T>) -> Result<T> {
    struct Ends(PathBuf);
    impl Drop for Ends {
        fn drop(&mut self) {
            steps().remove(&self.0);
        }
    }
    let place = step_place(db);
    if !steps().insert(place.clone()) {
        return Err(VaultimeError::Invalid(STEP_RUNS.into()));
    }
    let _ends = Ends(place);
    within_wait(step)
}

/// Runs `way_in`, a way in by the account for `db`, counted from its start
/// for `step_runs`, so the section shows it also while it asks the server,
/// before it takes the lock of the steps. No step is refused for it, as it
/// changes nothing until it holds that lock, see `one_step`.
pub(super) fn asking_account<T>(db: &Database, way_in: impl FnOnce() -> T) -> T {
    struct Ends(PathBuf);
    impl Drop for Ends {
        fn drop(&mut self) {
            let mut asking = asking();
            if let Some(count) = asking.get_mut(&self.0) {
                *count -= 1;
                if *count == 0 {
                    asking.remove(&self.0);
                }
            }
        }
    }
    let place = step_place(db);
    *asking().entry(place.clone()).or_default() += 1;
    let _ends = Ends(place);
    way_in()
}

/// What a step of the player on the sync folder that runs for `db` waits
/// for, see `one_step` and `asking_account`, which the section shows, also
/// once it is shown again. None while none runs.
pub fn step_runs(db: &Database) -> Option<FolderStep> {
    let place = step_place(db);
    if steps().contains(&place) {
        Some(FolderStep::Folder)
    } else {
        asking().contains_key(&place).then_some(FolderStep::Account)
    }
}

/// What the steps of `db` are kept by, see `one_step`.
fn step_place(db: &Database) -> PathBuf {
    db.path().map_or_else(PathBuf::new, Path::to_path_buf)
}

fn steps() -> MutexGuard<'static, HashSet<PathBuf>> {
    STEPS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn asking() -> MutexGuard<'static, HashMap<PathBuf, usize>> {
    ASKING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How long a wait of this thread may still take: what is left of its
/// step's, see `within_wait`, else a whole one.
fn copy_wait() -> Duration {
    STEP_ENDS.get().map_or_else(whole_wait, |ends| {
        ends.saturating_duration_since(Instant::now())
    })
}

/// Makes a step of the player on this test thread wait at most `wait` in
/// all.
#[cfg(test)]
fn wait_for_copies(wait: Duration) {
    COPY_WAIT.set(wait);
}

#[cfg(test)]
thread_local! {
    /// How long `answers` on this thread waits, for tests of a folder that
    /// never answers.
    static PROBE_WAIT: Cell<Duration> =
        const { Cell::new(Duration::from_secs(SYNC_FOLDER_PROBE_SECS)) };
}

/// How long a step's look at its folder waits, see `answers`.
fn probe_wait() -> Duration {
    #[cfg(test)]
    return PROBE_WAIT.get();
    #[cfg(not(test))]
    Duration::from_secs(SYNC_FOLDER_PROBE_SECS)
}

/// Makes the look of `answers` on this test thread wait at most `wait`.
#[cfg(test)]
fn probe_for(wait: Duration) {
    PROBE_WAIT.set(wait);
}

/// What `look` found, which looks at a folder that may not answer, as one
/// a pick left on a share that dropped, run on a helper thread and waited
/// for at most `SYNC_FOLDER_PROBE_SECS` or what is left of the step's
/// wait, see `within_wait`. None when it did not answer in that time, and
/// the helper then ends alone once the system answers it.
pub(super) fn answered<T: Send + 'static>(look: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    answered_within(
        copy_wait().min(Duration::from_secs(SYNC_FOLDER_PROBE_SECS)),
        look,
    )
}

/// What `look` found on a helper thread within `limit`, see `answered`.
fn answered_within<T: Send + 'static>(
    limit: Duration,
    look: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (told, answer) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("sync-folder-look".into())
        .spawn(move || {
            let _ = told.send(look());
        })
        .ok()?;
    answer.recv_timeout(limit).ok()
}

/// Whether the folder at `folder` answers within `SYNC_FOLDER_PROBE_SECS`,
/// which a step of the player looks at first, well within its wait, see
/// `within_wait`, before it works there, as one on a drive or share that
/// dropped may never answer: then the step ends with a message and lets go
/// of its lock, see `one_step`. A folder that is not there answers too,
/// which the step then says. What a step writes once its folder answered is
/// never left halfway, so a folder that stops answering after that holds
/// the step, which the section says once `SYNC_FOLDER_WAIT_SECS` passed.
pub(super) fn answers(folder: &Path) -> Result<()> {
    let looked = folder.to_path_buf();
    let answer = answered_within(probe_wait(), move || {
        #[cfg(test)]
        tests::wait_while_stalled(&looked);
        fs::read_dir(&looked).map(|mut entries| entries.next().is_some())
    });
    match answer {
        Some(_) => Ok(()),
        None => Err(VaultimeError::Invalid(format!(
            "The sync folder {} does not answer. When its drive or share is away, connect it, then try again.",
            folder.display()
        ))),
    }
}

/// `answers` for the sync folder picked now, if one is.
pub(super) fn picked_answers(db: &Database) -> Result<()> {
    picked(db).map_or(Ok(()), |picked| answers(&picked))
}

fn staging() -> MutexGuard<'static, ()> {
    STAGING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The backups the last automatic merge left for the player or refused for
/// what they hold, so the next check puts one together again only once
/// that may let it in.
static WAITING: Waiting = LazyLock::new(Mutex::default);

/// Until when this PC waits for images the backups of a PC list, by PC,
/// see `images_still_coming`.
static IMAGES_AWAITED: LazyLock<Mutex<HashMap<String, Instant>>> = LazyLock::new(Mutex::default);

/// Since when the newest sealed backup of a PC has stayed cut, by its
/// folder, with its head, see `put_together_sealed`.
static CUT_SINCE: LazyLock<Mutex<HashMap<String, (String, Instant)>>> =
    LazyLock::new(Mutex::default);

/// Why the last copy into a sync folder failed, by the folder the player
/// picked, until one gets there, for the page to show beside the log.
static PUBLISH_PROBLEMS: LazyLock<Mutex<HashMap<PathBuf, String>>> = LazyLock::new(Mutex::default);

/// The newest backup of a PC in the sync folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct FolderPc {
    pub device_id: String,
    /// Its name from its folder, or as this PC knows it.
    pub name: Option<String>,
    pub backup_id: String,
    pub backup_created_at: String,
    pub sessions_count: i64,
    /// Whether the folder is this PC's own.
    pub this_pc: bool,
    /// Whether this device trusts keys of it, from a merge, a pairing or the
    /// code a phone joined by, so its newer backups come in by themselves.
    pub merged_before: bool,
    /// Whether the backup is another one than the one merged from the sync
    /// folder last, and not older than one merged here another way.
    pub newer: bool,
    /// How the backup lies in the folder.
    pub storage: FolderStorage,
    /// Why this PC's newest backup did not reach the folder, while the last
    /// copy failed: on this PC's row, or on the first while it has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub problem: Option<String>,
}

/// How a backup lies in the sync folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub enum FolderStorage {
    /// Unencrypted, as Vaultime 0.7 and a folder not encrypted yet keep it.
    Plain,
    Sealed,
}

/// The sorts of backups a PC copies into its folder of the sync folder,
/// each kept apart: the daily ones and those that hand play over once it
/// ended, see `auto::hand_over_after_play`, so these never push the daily
/// ones out. A merge or a restore reads the newest of either by its ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sort {
    Daily,
    AfterPlay,
}

impl Sort {
    const ALL: [Self; 2] = [Self::Daily, Self::AfterPlay];

    /// The prefix of a plain backup's name.
    fn prefix(self) -> &'static str {
        match self {
            Self::Daily => AUTO_BACKUP_PREFIX,
            Self::AfterPlay => AFTER_PLAY_BACKUP_PREFIX,
        }
    }

    /// How many of the sort a PC keeps in the folder.
    fn keep(self) -> usize {
        match self {
            Self::Daily => SYNC_BACKUP_KEEP,
            Self::AfterPlay => SYNC_AFTER_PLAY_KEEP,
        }
    }

    /// The sort of the backup named `name`, with the time its name ends in,
    /// which sorts by time across both.
    fn of(name: &str) -> Option<(Self, &str)> {
        Self::ALL.into_iter().find_map(|sort| {
            let stamp = name.strip_prefix(sort.prefix())?.strip_prefix('-')?;
            Some((sort, stamp))
        })
    }

    /// The newest `keep` of each sort among `backups`, which come oldest
    /// first, in their order, as `sort_of` tells them apart, with one of
    /// `adding` coming beside them.
    fn kept<T>(backups: &[T], sort_of: impl Fn(&T) -> Self, adding: Option<Self>) -> Vec<&T> {
        let mut left = Self::ALL.map(|sort| {
            sort.keep()
                .saturating_sub(usize::from(adding == Some(sort)))
        });
        let mut kept: Vec<&T> = backups
            .iter()
            .rev()
            .filter(|backup| {
                let sort = sort_of(backup);
                let index = Self::ALL
                    .iter()
                    .position(|each| *each == sort)
                    .unwrap_or_default();
                let keeps = left[index] > 0;
                left[index] = left[index].saturating_sub(1);
                keeps
            })
            .collect();
        kept.reverse();
        kept
    }

    /// `kept` among `backups`, always with the one just copied in, which
    /// `written` tells, wherever it falls by time, as those before it may
    /// carry later times from a clock that ran ahead.
    fn kept_with<T>(
        backups: &[T],
        sort_of: impl Fn(&T) -> Self,
        written: impl Fn(&T) -> bool,
    ) -> Vec<&T> {
        let (just, others): (Vec<&T>, Vec<&T>) = backups.iter().partition(|backup| written(backup));
        let adding = just.first().map(|backup| sort_of(backup));
        let mut kept: Vec<&T> = Self::kept(&others, |backup| sort_of(backup), adding)
            .into_iter()
            .copied()
            .collect();
        kept.extend(just);
        kept
    }
}

/// How `note_published` orders the name of a backup in the sync folder: by
/// the time it ends in, so both sorts fall in line.
fn by_time(name: &str) -> &str {
    Sort::of(name).map_or(name, |(_, stamp)| stamp)
}

/// What `pc.json` tells the other PCs about the PC whose folder it is in.
#[derive(Debug, Default, Serialize, Deserialize)]
struct PcFile {
    name: Option<String>,
    app_version: String,
}

/// The folder the player picked to keep backups in sync, if any.
fn picked(db: &Database) -> Option<PathBuf> {
    let picked = settings::get_setting(db, SYNC_FOLDER_SETTING)
        .ok()
        .flatten()?;
    let picked = picked.trim();
    (!picked.is_empty()).then(|| PathBuf::from(picked))
}

/// Whether the work Vaultime does by itself keeps out of the sync folder for
/// now, as one macOS asks about waits until the window showed, see
/// `guarded`.
pub fn waits(db: &Database) -> bool {
    picked(db).is_some_and(|picked| !super::guarded::may_reach(&picked))
}

/// The folder backups sync in: `Vaultime` in the folder the player picked,
/// or the picked folder itself when it has that name, as when a second PC
/// picks the folder the first one made. None without a sync folder.
pub fn root(db: &Database) -> Option<PathBuf> {
    picked(db).map(|picked| root_in(&picked))
}

fn root_in(picked: &Path) -> PathBuf {
    let named = picked
        .file_name()
        .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(SYNC_DIR));
    if named {
        return picked.to_path_buf();
    }
    // One another PC made with other capitals, as Linux tells them apart.
    fs::read_dir(picked)
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
        .find(|entry| {
            entry.file_type().is_ok_and(|kind| kind.is_dir())
                && entry
                    .file_name()
                    .to_string_lossy()
                    .eq_ignore_ascii_case(SYNC_DIR)
        })
        .map_or_else(|| picked.join(SYNC_DIR), |entry| entry.path())
}

/// Why the sync folder cannot be read now, if it cannot, for the page to
/// say in place of its backups: a drive or a network that is away, or a
/// system that refuses Vaultime the folder.
pub fn reading_problem(db: &Database) -> Option<String> {
    let picked = picked(db)?;
    let error = fs::read_dir(&picked)
        .err()
        .or_else(|| match fs::read_dir(root_in(&picked)) {
            // The folder of the backups comes with the first one.
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Some(error),
            _ => None,
        })?;
    Some(match error.kind() {
        std::io::ErrorKind::NotFound => {
            "The sync folder is not there right now, as when its drive or network is away. Vaultime copies the newest backup in once it is back.".to_owned()
        }
        std::io::ErrorKind::PermissionDenied => refused(&error),
        _ => format!("Vaultime cannot read the sync folder: {error}."),
    })
}

/// What a refused folder says, on a Mac with where to allow it.
fn refused(error: &std::io::Error) -> String {
    if cfg!(target_os = "macos") {
        "macOS does not let Vaultime open the sync folder. Allow it in System Settings, Privacy & Security, Files and Folders.".to_owned()
    } else {
        format!("Vaultime may not open the sync folder: {error}.")
    }
}

/// The folder of `device_id` in the sync folder at `root`.
fn pc_folder(root: &Path, device_id: &str) -> Result<PathBuf> {
    if !is_plain_name(device_id) {
        return Err(VaultimeError::Invalid(
            concat!("Not a ", any_device!(), " of the sync folder.").into(),
        ));
    }
    Ok(root.join(device_id))
}

/// A SHA-256 in lowercase hex, the only name an image in the sync folder has.
pub(super) fn is_checksum(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Copies the finished automatic backup in `backup` into this PC's folder in
/// the sync folder, then deletes all but the newest few of each sort there,
/// see `Sort`, and the images none of them shows. Does nothing without a
/// sync folder. A backup there already gets only what went missing there,
/// and the name of this PC only when it changed. It never makes the picked
/// folder, so a drive that is away does not fill up here instead. A failure
/// is kept for `publish_problem`.
pub fn publish(db: &Database, backup: &Path) -> Result<()> {
    publish_taking(db, backup, None, false)
}

/// `publish` of the backup on quit in `backup` under `name`, that of the
/// daily backup it becomes once carried, as while the folder of the daily
/// ones waits.
pub fn publish_as(db: &Database, backup: &Path, name: &str) -> Result<()> {
    publish_taking(db, backup, Some(name), false)
}

/// `publish` as when the player picks the sync folder: this PC's folder
/// there becomes this copy's again, also from another copy of Vaultime that
/// put backups into it as this PC, which stops then, see `note_published`.
pub fn take_and_publish(db: &Database, backup: &Path) -> Result<()> {
    publish_taking(db, backup, None, true)
}

fn publish_taking(db: &Database, backup: &Path, name: Option<&str>, take: bool) -> Result<()> {
    let Some(picked) = picked(db) else {
        return Ok(());
    };
    // The account's copies of a key this PC lacks come before the lock of
    // the folder, see `account_copies`. A step's own copy asks for none.
    let copies = if take {
        Vec::new()
    } else {
        crate::secure_storage::quietly(|| account_copies(db, &picked))
    };
    // A copy the player started waits for the lock of its folder only so
    // long, see `copying`, and says on the page that it waits.
    let publishing = match copying(&picked, take) {
        Ok(publishing) => publishing,
        Err(error) => {
            note_problem(&picked, &error);
            return Err(error);
        }
    };
    // A pick or Stop that a copy in the background waited for may have
    // changed the folder, which then takes no copy read for the one before.
    // A step's own copy (`take`) meets none, see `one_step`.
    if self::picked(db).as_ref() != Some(&picked) {
        log::info!(
            "the sync folder changed while a copy into {} waited",
            picked.display()
        );
        return if take {
            Err(VaultimeError::Invalid(
                "The sync folder changed meanwhile, so this backup did not go in.".into(),
            ))
        } else {
            Ok(())
        };
    }
    // Only the player's pick may have the credential store ask, see
    // `copy_into`.
    let published = if take {
        copy_into(db, &picked, backup, name, take, copies)
    } else {
        crate::secure_storage::quietly(|| copy_into(db, &picked, backup, name, take, copies))
    };
    #[cfg(test)]
    if let Some(meanwhile) = NOTING.with(std::cell::RefCell::take) {
        meanwhile();
    }
    // Noted under the folder's lock, so a copy that waited for it and went
    // in after this one is never covered by this one's problem.
    match &published {
        Ok(_) => {
            PUBLISH_PROBLEMS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&picked);
        }
        Err(error) => note_problem(&picked, error),
    }
    drop(publishing);
    // The account's copy of the key goes once the folder's lock went, so
    // nothing that waits for the folder waits for the server, see
    // `account::share`.
    if let Ok(Some(ring)) = &published {
        let at = (picked.as_path(), root_in(&picked));
        if take {
            account::share(db, ring, (at.0, &at.1), true);
        } else {
            crate::secure_storage::quietly(|| account::share(db, ring, (at.0, &at.1), false));
        }
    }
    published.map(|_| ())
}

/// Keeps why a copy into the sync folder as picked at `picked` failed with
/// `error`, for `publish_problem`.
fn note_problem(picked: &Path, error: &VaultimeError) {
    PUBLISH_PROBLEMS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(picked.to_path_buf(), error.user_message());
}

/// Runs `copy`, the first backup a step of the player puts into the sync
/// folder as picked at `picked`, which the step read at its start, and
/// keeps why it failed for `publish_problem`, also where it failed before
/// it reached the folder, as when the folder of automatic backups refuses
/// Vaultime, as the step goes on without it.
pub(super) fn first_copy(picked: &Path, copy: impl FnOnce() -> Result<()>) {
    if let Err(error) = copy() {
        warn!(
            "the first backup of a step in the sync folder {} did not go in: {error}",
            picked.display()
        );
        note_problem(picked, &error);
    }
}

/// Takes this PC's folder in the sync folder back for this copy, as picking
/// the folder does, while no backup can go there yet, and says `why` until
/// one does, see `publish_problem`. A step's copy comes this way, which no
/// pick or Stop meets, see `one_step`.
pub fn take_while_waiting(db: &Database, why: &str) -> Result<()> {
    let Some(picked) = picked(db) else {
        return Ok(());
    };
    let _publishing = match copying(&picked, true) {
        Ok(publishing) => publishing,
        Err(error) => {
            note_problem(&picked, &error);
            return Err(error);
        }
    };
    // Read again under the lock of the folder, as every copy does, so a
    // caller outside a step takes back nothing of a folder left meanwhile.
    if self::picked(db).as_ref() != Some(&picked) {
        return Ok(());
    }
    PUBLISH_PROBLEMS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(picked.clone(), why.to_owned());
    // A PC that holds nothing of its own copies nothing yet, see `copy_into`.
    let device = {
        let _ledger = super::ledger_moves(db);
        if !super::holds_own(db)? {
            return Ok(());
        }
        ledger::this_device()?
    };
    let root = root_in(&picked);
    let mut there = match key::access_at(db, &picked, &root, key::Reading::Player)? {
        key::Access::Plain => names(&backups_in(&pc_folder(&root, &device)?)),
        key::Access::Open(ring) => {
            let tag = ring.newest().tag(&device);
            sealed::heads_in(&root.join(&tag), &ring, &tag)
                .iter()
                .map(|found| sealed::noted_as(&found.manifest, &found.file))
                .collect()
        }
        // Nothing of this PC there to take back.
        _ => Vec::new(),
    };
    let record = db
        .path()
        .map(|path| path.with_file_name(SYNC_PUBLISHED_FILE));
    match (there.pop(), record) {
        (Some(newest), Some(record)) => {
            there.push(newest.clone());
            note_published(&record, &device, there, &newest, true)
        }
        _ => Ok(()),
    }
}

/// The names of `backups`.
fn names(backups: &[PathBuf]) -> Vec<String> {
    backups
        .iter()
        .filter_map(|backup| Some(backup.file_name()?.to_str()?.to_owned()))
        .collect()
}

/// Why this PC's newest backup did not reach the sync folder, while the
/// last copy into it failed.
pub fn publish_problem(db: &Database) -> Option<String> {
    let picked = picked(db)?;
    let problem = PUBLISH_PROBLEMS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&picked)
        .cloned()?;
    Some(format!(
        concat!(
            "The newest backup of this ",
            device!(),
            " did not reach the sync folder: {}."
        ),
        problem.trim_end_matches('.')
    ))
}

/// The account's copies of the key of the sync folder picked at `picked`,
/// which a copy in the background fetches before it takes the lock of the
/// folder, so no lock waits for the server, see `copy_into`. None where
/// this PC holds nothing of its own to copy, the folder is not there or
/// this PC holds its key.
fn account_copies(db: &Database, picked: &Path) -> Vec<key::FolderKey> {
    if !matches!(super::holds_own(db), Ok(true)) || !picked.is_dir() {
        return Vec::new();
    }
    let root = root_in(picked);
    match key::access_at(db, picked, &root, key::Reading::Background) {
        Ok(key::Access::Locked | key::Access::Behind(..)) => {
            account::copies(db, &root).unwrap_or_default()
        }
        _ => Vec::new(),
    }
}

/// Copies `backup` into the sync folder picked at `picked`, see `publish`,
/// and returns the keys it sealed with, none for a plain folder. `copies`
/// are those of `account_copies`.
fn copy_into(
    db: &Database,
    picked: &Path,
    backup: &Path,
    name: Option<&str>,
    take: bool,
    copies: Vec<key::FolderKey>,
) -> Result<Option<key::Ring>> {
    if !picked.is_dir() {
        return Err(VaultimeError::Backup(format!(
            "the sync folder {} is not there",
            picked.display()
        )));
    }
    let manifest = read_manifest(backup)?;
    if !holds_own_backup(db, &manifest)? {
        return Ok(None);
    }
    let root = root_in(picked);
    join::sweep(&root);
    // The player's pick may have the credential store ask, work in the
    // background never.
    let reading = if take {
        key::Reading::Player
    } else {
        key::Reading::Background
    };
    let record = db
        .path()
        .map(|path| path.with_file_name(SYNC_PUBLISHED_FILE));
    let mut access = key::access_at(db, picked, &root, reading)?;
    // A PC signed in to the account takes a key it lacks from the copies
    // fetched before the lock, in the background only, as a step of the
    // player waits for no server: its way in by the account fetches before
    // the step, see `picking::open_with_account`.
    if !copies.is_empty()
        && matches!(access, key::Access::Locked | key::Access::Behind(..))
        && matches!(
            account::take_copy(db, picked, &root, copies, reading),
            Ok(true)
        )
    {
        access = key::access_at(db, picked, &root, reading)?;
    }
    match access {
        key::Access::Plain => {
            copy_plain(db, (picked, &root), backup, name, &manifest, reading).map(|()| None)
        }
        key::Access::Open(ring) => {
            let named = name.or_else(|| backup.file_name().and_then(|name| name.to_str()));
            let sort = named
                .and_then(Sort::of)
                .map(|(sort, _)| sort)
                .ok_or_else(|| {
                    VaultimeError::Backup("only automatic backups go to the sync folder".into())
                })?;
            let into = sealed::Copying {
                record: record.as_deref(),
                take,
                sort,
            };
            sealed::copy(db, &root, &ring, backup, &manifest, into)?;
            signpost::settle(&root, &manifest.source_device_id, &manifest.app_version);
            Ok(Some(ring))
        }
        key::Access::Locked => Err(VaultimeError::Invalid(
            concat!(
                "The sync folder is encrypted, and this ",
                device!(),
                " has no key for it yet. Open it under Settings, Sync folder."
            )
            .into(),
        )),
        key::Access::Behind(..) => Err(VaultimeError::Invalid(
            concat!(
                "The key of the sync folder changed on another ",
                any_device!(),
                ", so backups of this ",
                device!(),
                " wait. Open the folder again under Settings, Sync folder."
            )
            .into(),
        )),
        key::Access::KeyringLocked => Err(VaultimeError::Invalid(KEYRING_LOCKED.into())),
        key::Access::Newer => Err(VaultimeError::Refused(
            concat!(
                "A newer Vaultime encrypted the sync folder. Update Vaultime on this ",
                device!(),
                "."
            )
            .into(),
        )),
    }
}

/// What the page says while the credential store keeps the key locked.
const KEYRING_LOCKED: &str =
    "Vaultime reads the sync folder's key once the system's keyring is unlocked.";

/// `copy_into` for a folder that is not encrypted, the sync folder as
/// picked at `at` with its folder `root`, under `name` in place of the
/// backup's own, see `publish_as`. A pick of that folder by another
/// spelling, which takes another lock, may encrypt it meanwhile, so the
/// copy reads the sync folder again before each file, and the key of the
/// folder before the backup goes in whole, the way `reading` allows, and
/// drops what it began otherwise. Plain images it copied before go with
/// this PC's plain folder once a sealed backup is in, see
/// `signpost::settle`.
fn copy_plain(
    db: &Database,
    at: (&Path, &Path),
    backup: &Path,
    name: Option<&str>,
    manifest: &LocalBackupManifest,
    reading: key::Reading,
) -> Result<()> {
    let root = at.1;
    let take = reading == key::Reading::Player;
    let still = || still_plain(db, at, reading, false);
    let own = pc_folder(root, &manifest.source_device_id)?;
    let name = name
        .or_else(|| backup.file_name().and_then(|name| name.to_str()))
        .filter(|name| Sort::of(name).is_some())
        .ok_or_else(|| {
            VaultimeError::Backup("only automatic backups go to the sync folder".into())
        })?;
    // A link would lead the copies and the deletes of `prune` into another
    // folder, as one a player linked there, so these two are real folders.
    for folder in [own.clone(), own.join(SYNC_ARTWORK_DIR)] {
        if is_link(&folder) {
            return Err(VaultimeError::Backup(format!(
                "{} is a link, which Vaultime never writes through",
                folder.display()
            )));
        }
    }
    // Noted before the copy, so this copy never takes its own for another's.
    if let Some(record) = db
        .path()
        .map(|path| path.with_file_name(SYNC_PUBLISHED_FILE))
    {
        note_published(
            &record,
            &manifest.source_device_id,
            names(&backups_in(&own)),
            name,
            take,
        )?;
    }

    let target = own.join(name);
    let whole = !is_link(&target) && is_whole(&target, manifest);
    // Images that went missing there or changed size since come back with
    // every copy. A new backup reads those there too, so one stored damaged,
    // as older versions copied images in unchecked, is replaced.
    let artwork = own.join(SYNC_ARTWORK_DIR);
    create_dir(&artwork)?;
    #[cfg(test)]
    plain_copying(db);
    for file in manifest
        .files
        .iter()
        .filter(|file| is_artwork_path(&file.path) && is_checksum(&file.sha256))
    {
        let stored = artwork.join(&file.sha256);
        let sound = if whole {
            fs::symlink_metadata(&stored)
                .is_ok_and(|meta| meta.is_file() && meta.len() == file.bytes)
        } else {
            is_intact(&stored, file)
        };
        if !sound {
            still()?;
            copy_in(backup, &stored, file)?;
        }
    }
    sync_folder(&artwork)?;

    if !whole {
        let partial = own.join(format!(".{name}{PARTIAL}"));
        remove(&partial);
        create_dir(&partial)?;
        let database = manifest
            .files
            .iter()
            .find(|file| file.path == DATABASE_FILE)
            .ok_or_else(|| VaultimeError::Backup("the backup lists no database".into()))?;
        let source = backup.join(DATABASE_FILE);
        still().inspect_err(|_| remove(&partial))?;
        let copied = super::copy_hashed(&source, &partial.join(DATABASE_FILE))
            .inspect_err(|_| remove(&partial))?;
        if copied != (database.bytes, database.sha256.clone()) {
            remove(&partial);
            let_go_of_damaged(backup, database);
            return Err(VaultimeError::Backup(
                "the database of the backup is damaged, so the next backup goes in its place"
                    .into(),
            ));
        }
        // The manifest goes last, so a backup that has one is whole.
        still().inspect_err(|_| remove(&partial))?;
        super::copy_hashed(
            &backup.join(BACKUP_MANIFEST_FILE),
            &partial.join(BACKUP_MANIFEST_FILE),
        )
        .inspect_err(|_| remove(&partial))?;
        sync_folder(&partial)?;
        still_plain(db, at, reading, true).inspect_err(|_| remove(&partial))?;
        remove(&target);
        fs::rename(&partial, &target).map_err(|error| {
            VaultimeError::Backup(format!("could not finish the sync folder backup: {error}"))
        })?;
        sync_folder(&own)?;
        info!("backup copied into the sync folder at {}", target.display());
    }
    write_pc_file(db, &own, manifest);
    prune(&own, &target);
    Ok(())
}

/// Whether a plain copy goes on into the sync folder as picked at `at.0`,
/// whose folder is `at.1`, see `copy_plain`: that is still the sync folder,
/// and once its backup is about to go in whole, `finishing`, the key of the
/// folder, read the way `reading` allows, still leaves it plain.
fn still_plain(
    db: &Database,
    at: (&Path, &Path),
    reading: key::Reading,
    finishing: bool,
) -> Result<()> {
    if picked(db).as_deref() != Some(at.0) {
        return Err(VaultimeError::Backup(
            "the sync folder changed while the backup went in".into(),
        ));
    }
    if finishing
        && !matches!(
            key::access_at(db, at.0, at.1, reading),
            Ok(key::Access::Plain)
        )
    {
        return Err(VaultimeError::Backup(
            "the sync folder was encrypted while the backup went in".into(),
        ));
    }
    Ok(())
}

/// Runs what a test asked for while a plain copy runs, see `PLAIN_COPYING`.
#[cfg(test)]
fn plain_copying(db: &Database) {
    if let Some(meanwhile) = PLAIN_COPYING.with(std::cell::RefCell::take) {
        meanwhile(db);
    }
}

#[cfg(test)]
thread_local! {
    /// Runs on this thread once a plain copy into the sync folder began and
    /// before its images go in, for tests of a pick, Stop or another PC
    /// meanwhile.
    static PLAIN_COPYING: std::cell::RefCell<Option<key::Taking>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// Runs on this thread once a copy into the sync folder ended and
    /// before it notes how, for tests of a copy that waited for it.
    static NOTING: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// Runs on this thread while a copy into the sync folder looks whose
    /// backup it is, for tests of the locks it holds.
    static CHECKING: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Whether the backup `manifest` describes goes into the sync folder: one
/// of the PC this one is now, as a restore may have made it continue as
/// another one since the backup was picked, whose folder there takes only
/// its own, and only once this PC holds something of the player's own, as
/// one holding nothing has nothing for the others yet. Both are read under
/// the ledger lock, which a takeover holds, so none lands between them. A
/// PC whose key waits for the credential store copies nothing and says so,
/// as its newest play lacks its pins.
fn holds_own_backup(db: &Database, manifest: &LocalBackupManifest) -> Result<bool> {
    let _ledger = super::ledger_moves(db);
    ledger::ensure_shareable()?;
    #[cfg(test)]
    if let Some(meanwhile) = CHECKING.with(std::cell::RefCell::take) {
        meanwhile();
    }
    if ledger::this_device()? != manifest.source_device_id {
        info!(
            "the backup {} is of another PC than this one is now, so it stays out of the sync folder",
            manifest.backup_id
        );
        return Ok(false);
    }
    super::holds_own(db)
}

/// What `SYNC_PUBLISHED_FILE` holds: the backups this copy of Vaultime put
/// into its PC's folder in the sync folder, also those it deleted since, as
/// a sync service may bring one back.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Published {
    /// The PC this copy ran as, whose folder holds them.
    device: String,
    backups: Vec<String>,
}

/// Notes in `record` that this copy of Vaultime puts the backup `name` into
/// the folder of its PC, `device`, in the sync folder, which holds the
/// backups `there`, by names that sort by the time they end in, see
/// `by_time`. Refuses while one of those is a backup this copy did not put
/// there, which another copy that runs as this PC put there, as after its
/// data folder was copied, unless the player `take`s the folder back. The
/// first time every backup there counts as this copy's, as before this
/// copy noted any, and so it does after a takeover made this copy another
/// PC, whose record of the PC before reads as none. The record keeps the
/// names from the oldest backup there on, so it stays small, and a backup
/// older than every name it keeps counts as this copy's, as one a sync
/// service brought back after it was deleted.
fn note_published(
    record: &Path,
    device: &str,
    there: Vec<String>,
    name: &str,
    take: bool,
) -> Result<()> {
    let noted: Option<HashSet<String>> = fs::read_to_string(record)
        .ok()
        .and_then(|json| serde_json::from_str::<Published>(&json).ok())
        .filter(|published| published.device == device)
        .map(|published| published.backups.into_iter().collect());
    let oldest_noted = noted
        .as_ref()
        .and_then(|noted| noted.iter().min_by_key(|name| by_time(name)).cloned());
    let foreign = |backup: &String| {
        noted.as_ref().is_some_and(|noted| !noted.contains(backup))
            && oldest_noted
                .as_ref()
                .is_none_or(|oldest| by_time(backup) > by_time(oldest))
    };
    if !take && there.iter().any(foreign) {
        return Err(VaultimeError::Invalid(
            concat!(
                "The sync folder holds a backup of this ",
                device!(),
                " that this copy of Vaultime did not put there, as when another copy runs as this ",
                device!(),
                " after its data folder was copied. Pick the folder again with Change on the ",
                device!(),
                " you use, and the other copy stops putting backups there."
            )
            .into(),
        ));
    }
    let oldest_there = there
        .iter()
        .map(String::as_str)
        .chain([name])
        .min_by_key(|name| by_time(name))
        .unwrap_or(name)
        .to_owned();
    let mut backups: Vec<String> = noted
        .into_iter()
        .flatten()
        .chain(there)
        .chain([name.to_owned()])
        .filter(|backup| by_time(backup) >= by_time(&oldest_there))
        .collect();
    backups.sort_by(|a, b| by_time(a).cmp(by_time(b)).then_with(|| a.cmp(b)));
    backups.dedup();
    let failed = |error: String| {
        VaultimeError::Backup(format!(
            "could not note the backup for the sync folder: {error}"
        ))
    };
    let published = Published {
        device: device.to_owned(),
        backups,
    };
    let json =
        serde_json::to_string_pretty(&published).map_err(|error| failed(error.to_string()))?;
    let mut passing = record.as_os_str().to_owned();
    passing.push(PARTIAL);
    let passing = PathBuf::from(passing);
    fs::write(&passing, json)
        .and_then(|()| fs::rename(&passing, record))
        .map_err(|error| {
            let _ = fs::remove_file(&passing);
            failed(error.to_string())
        })
}

/// Whether the copy of the backup `manifest` describes is there whole at
/// `target`: its manifest, which went in last, the same, and its database
/// as the manifest lists it, so one whose database was deleted, cut short
/// or damaged there is copied again.
fn is_whole(target: &Path, manifest: &LocalBackupManifest) -> bool {
    manifest
        .files
        .iter()
        .find(|file| file.path == DATABASE_FILE)
        .is_some_and(|database| is_intact(&target.join(DATABASE_FILE), database))
        && read_manifest(target)
            .is_ok_and(|copied| copied.overall_checksum == manifest.overall_checksum)
}

fn copy(source: &Path, target: &Path) -> Result<()> {
    fs::copy(source, target).map(|_| ()).map_err(|error| {
        VaultimeError::Backup(format!("could not copy {}: {error}", source.display()))
    })
}

/// Copies the image `file` names from its copy in the local `backup` to
/// `stored` through a partial file, checked as it is copied, so an image cut
/// short or damaged never takes the name of a whole one, and one there
/// already is replaced. One the backup lost or holds damaged stays out, and
/// a damaged one goes from the backup too, so the next daily backup finds
/// it lost, copies it afresh and puts it back into the older backups.
fn copy_in(backup: &Path, stored: &Path, file: &BackupFileEntry) -> Result<()> {
    let source = backup.join(&file.path);
    let source = source.as_path();
    if !source.is_file() {
        warn!(
            "the image {} is not in the backup, so it stays out of the sync folder",
            file.path
        );
        return Ok(());
    }
    let mut partial = stored.as_os_str().to_owned();
    partial.push(PARTIAL);
    let partial = PathBuf::from(partial);
    let copied = super::copy_hashed(source, &partial).inspect_err(|_| remove(&partial))?;
    if copied != (file.bytes, file.sha256.clone()) {
        remove(&partial);
        warn!(
            "the image {} of the backup is damaged, so it stays out of the sync folder until the next backup",
            file.path
        );
        let_go_of_damaged(backup, file);
        return Ok(());
    }
    // A link there goes itself, so nothing is written where it led.
    if is_link(stored) {
        remove(stored);
    }
    fs::rename(&partial, stored).map_err(|error| {
        remove(&partial);
        VaultimeError::Backup(format!(
            "could not store an image in the sync folder: {error}"
        ))
    })
}

#[cfg(test)]
thread_local! {
    /// Runs in `let_go_of_damaged` on this thread once it found the file
    /// still damaged, before it deletes it, for tests of what a backup does
    /// meanwhile.
    static LETTING_GO: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Deletes the copy of `file` in the local `backup` that turned out
/// damaged, so the next daily backup finds it lost and makes it afresh.
/// It is read again first under the lock that tidies its folder, as a
/// backup may have put a sound copy back meanwhile, see `Earlier::repair`,
/// which takes the same lock, and no other, as the folder may be slow.
fn let_go_of_damaged(backup: &Path, file: &BackupFileEntry) {
    let source = backup.join(&file.path);
    let source = source.as_path();
    let _tidying = super::auto::tidying(backup.parent().unwrap_or(backup));
    if is_intact(source, file) {
        return;
    }
    #[cfg(test)]
    if let Some(meanwhile) = LETTING_GO.with(std::cell::RefCell::take) {
        meanwhile();
    }
    if let Err(error) = fs::remove_file(source)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        warn!("could not let go of the damaged {}: {error}", file.path);
    }
}

/// `files::sync_dir` with the error a copy into the sync folder reports.
fn sync_folder(folder: &Path) -> Result<()> {
    super::sync_dir(folder).map_err(|error| {
        VaultimeError::Backup(format!(
            "could not write {} to the disk: {error}",
            folder.display()
        ))
    })
}

/// Writes the file `name` in `dir` through `.<name>.partial`, which reaches
/// the disk before it takes the name, so a file under a name Vaultime gives
/// is whole on the PC that wrote it. Returns what `fill` returned.
fn put_file<T>(
    dir: &Path,
    name: &str,
    fill: impl FnOnce(&mut std::io::BufWriter<&fs::File>) -> Result<T>,
) -> Result<T> {
    let partial = dir.join(format!(".{name}{PARTIAL}"));
    let target = dir.join(name);
    let failed = |error: std::io::Error| {
        VaultimeError::Backup(format!("could not write {}: {error}", target.display()))
    };
    let written = fs::File::create(&partial).map_err(failed).and_then(|file| {
        let mut out = std::io::BufWriter::new(&file);
        let value = fill(&mut out)?;
        std::io::Write::flush(&mut out).map_err(failed)?;
        drop(out);
        super::files::sync_written(&file).map_err(failed)?;
        drop(file);
        if is_link(&target) {
            remove(&target);
        }
        fs::rename(&partial, &target).map_err(failed)?;
        sync_folder(dir)?;
        Ok(value)
    });
    if written.is_err() {
        remove(&partial);
    }
    written
}

/// Whether `path` is a link, a junction on Windows included, which the sync
/// folder takes only as something to replace, never to follow.
fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

/// Deletes a file or folder that may not be there, and a link itself,
/// never what it leads to.
fn remove(path: &Path) {
    let removed = match fs::symlink_metadata(path) {
        // Windows deletes a link to a folder as a folder.
        Ok(meta) if meta.file_type().is_symlink() => {
            fs::remove_file(path).or_else(|_| fs::remove_dir(path))
        }
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(_) => Ok(()),
    };
    if let Err(error) = removed {
        warn!(
            "could not delete {} from the sync folder: {error}",
            path.display()
        );
    }
}

/// Names this PC for the others, unless the file says so already, so a sync
/// service has nothing to upload. A name that does not get there leaves its
/// id.
fn write_pc_file(db: &Database, own: &Path, manifest: &LocalBackupManifest) {
    let file = PcFile {
        name: devices::get_device(db, &manifest.source_device_id)
            .ok()
            .and_then(|device| device.name),
        app_version: manifest.app_version.clone(),
    };
    let path = own.join(SYNC_PC_FILE);
    let written = serde_json::to_string_pretty(&file)
        .map_err(|error| error.to_string())
        .and_then(|json| {
            if is_link(&path) {
                remove(&path);
            } else if fs::read_to_string(&path).is_ok_and(|stored| stored == json) {
                return Ok(());
            }
            fs::write(&path, json).map_err(|error| error.to_string())
        });
    if let Err(error) = written {
        warn!("could not name this PC in the sync folder: {error}");
    }
}

/// The whole backups in a PC's folder, oldest first, of both sorts. Their
/// names end in a timestamp that sorts by time, and the manifest is copied
/// in last. A link is no backup, as automatic backups count none either.
fn backups_in(folder: &Path) -> Vec<PathBuf> {
    let mut backups: Vec<PathBuf> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| is_backup_name(&entry.file_name().to_string_lossy()))
        .map(|entry| entry.path())
        .filter(|path| path.join(BACKUP_MANIFEST_FILE).is_file())
        .collect();
    backups.sort_by_cached_key(|backup| {
        let name = backup
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        (
            name.as_deref().map(by_time).map(str::to_owned),
            backup.clone(),
        )
    });
    backups
}

/// The sort of the backup at `backup`, by its name, see `Sort`.
fn sort_of(backup: &Path) -> Sort {
    backup
        .file_name()
        .and_then(|name| Sort::of(&name.to_string_lossy()).map(|(sort, _)| sort))
        .unwrap_or(Sort::Daily)
}

/// Whether `name` is one Vaultime gives a backup: the prefix of a sort and
/// the time it started, never a copy a sync service made beside one, like a
/// copy it named for a conflict.
fn is_backup_name(name: &str) -> bool {
    Sort::of(name).is_some_and(|(_, stamp)| stamp.bytes().all(|byte| byte.is_ascii_alphanumeric()))
        && super::auto::started_at(Path::new(name)).is_some()
}

/// A backup in a PC's folder of the sync folder: where it is, its manifest
/// and the newest entry of each key's ledger it holds, the one it wrote
/// last at the end, none for one still syncing.
type FolderBackup = (PathBuf, LocalBackupManifest, Vec<ledger::Head>);

/// The newest backup in a PC's folder whose manifest reads. The names carry
/// the clock of the PC that wrote them, which may have run ahead for a
/// while, so the one whose ledger holds the newest entry of each other one
/// counts, else the one with the newest name, also while that one does not
/// read.
fn newest_backup(folder: &Path) -> Option<FolderBackup> {
    let readable: Vec<FolderBackup> = backups_in(folder)
        .into_iter()
        .rev()
        .filter_map(|backup| {
            let manifest = read_manifest(&backup)
                .ok()
                .filter(|manifest| !signpost::is_signpost(manifest))?;
            let heads = ledger_of(&backup, &manifest);
            Some((backup, manifest, heads))
        })
        .collect();
    let newest = newest_of(&readable, |(_, _, heads)| heads);
    readable.into_iter().nth(newest?)
}

/// Which of `readable`, newest name first, is the newest backup by the
/// ledger heads `heads_of` gives, see `newest_backup`.
fn newest_of<T>(readable: &[T], heads_of: impl Fn(&T) -> &Vec<ledger::Head>) -> Option<usize> {
    // One with the newest name that does not read yet may still be syncing,
    // and its merge says so.
    if readable
        .first()
        .is_some_and(|first| heads_of(first).is_empty())
    {
        return Some(0);
    }
    let holds = |heads: &[ledger::Head], entry: &ledger::Head| {
        heads.iter().any(|held| {
            held.key == entry.key
                && (held.sequence > entry.sequence
                    || (held.sequence == entry.sequence && held.hash == entry.hash))
        })
    };
    let holds_every_other = |index: usize| {
        let heads = heads_of(&readable[index]);
        !heads.is_empty()
            && readable.iter().enumerate().all(|(other, theirs)| {
                other == index
                    || heads_of(theirs)
                        .last()
                        .is_none_or(|head| holds(heads, head))
            })
    };
    (!readable.is_empty()).then(|| {
        (0..readable.len())
            .find(|index| holds_every_other(*index))
            .unwrap_or(0)
    })
}

/// The newest entry of each key's ledger a backup in the sync folder holds,
/// as its manifest names them, else as its database holds them, for a
/// backup of a version that named none. Empty for one still syncing.
fn ledger_of(backup: &Path, manifest: &LocalBackupManifest) -> Vec<ledger::Head> {
    if let Some(heads) = &manifest.ledger_heads {
        return heads.clone();
    }
    rusqlite::Connection::open_with_flags(
        backup.join(DATABASE_FILE),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .ok()
    .and_then(|conn| ledger::newest_entries(&conn, &manifest.source_device_id).ok())
    .unwrap_or_default()
}

/// The newest backup of a PC in the sync folder, plain or sealed.
struct Newest {
    manifest: LocalBackupManifest,
    heads: Vec<ledger::Head>,
    /// The name the PC gave itself in the folder.
    name: Option<String>,
    at: At,
}

/// Where a backup of the sync folder lies.
enum At {
    Plain {
        backup: PathBuf,
        artwork: PathBuf,
    },
    /// In the sealed folder `own` of the PC `tag` names, with the PC's
    /// older backups there newest first, for one that does not open.
    Sealed {
        own: PathBuf,
        tag: String,
        found: Box<sealed::Found>,
        older: Vec<sealed::Found>,
    },
}

/// The newest plain backup in `own`, the folder of `device_id`.
fn newest_plain(own: &Path, device_id: &str) -> Option<Newest> {
    let (backup, manifest, heads) =
        newest_backup(own).filter(|(_, manifest, _)| manifest.source_device_id == device_id)?;
    let name = fs::read_to_string(own.join(SYNC_PC_FILE))
        .ok()
        .and_then(|json| serde_json::from_str::<PcFile>(&json).ok())
        .and_then(|file| file.name);
    Some(Newest {
        manifest,
        heads,
        name,
        at: At::Plain {
            backup,
            artwork: own.join(SYNC_ARTWORK_DIR),
        },
    })
}

/// The newest sealed backup in `own`, the folder `tag` names.
fn newest_sealed(own: &Path, ring: &key::Ring, tag: &str) -> Option<Newest> {
    let mut readable: Vec<(sealed::Found, Vec<ledger::Head>)> = sealed::heads_in(own, ring, tag)
        .into_iter()
        .rev()
        .map(|found| {
            let heads = found.manifest.ledger_heads.clone().unwrap_or_default();
            (found, heads)
        })
        .collect();
    let newest = newest_of(&readable, |(_, heads)| heads)?;
    let (found, heads) = readable.remove(newest);
    Some(Newest {
        manifest: found.manifest.clone(),
        name: found.head.name.clone(),
        heads,
        at: At::Sealed {
            own: own.to_path_buf(),
            tag: tag.to_owned(),
            found: Box::new(found),
            older: readable.into_iter().map(|(found, _)| found).collect(),
        },
    })
}

/// The newest backup of `device_id` in the sync folder at `root`: sealed
/// when this PC holds the key and finds one, else plain.
fn newest_in(root: &Path, ring: Option<&key::Ring>, device_id: &str) -> Result<Option<Newest>> {
    let sealed = ring.and_then(|ring| {
        ring.tags(device_id)
            .into_iter()
            .find_map(|tag| newest_sealed(&root.join(&tag), ring, &tag))
    });
    Ok(sealed.or(newest_plain(&pc_folder(root, device_id)?, device_id)))
}

/// The keys this PC reads the sync folder at `root` with, the way `reading`
/// allows, none while it cannot, which leaves its sealed backups out.
fn ring_of(db: &Database, root: &Path, reading: key::Reading) -> Result<Option<key::Ring>> {
    Ok(match key::access(db, root, reading)? {
        key::Access::Open(ring) | key::Access::Behind(ring, _) => Some(ring),
        _ => None,
    })
}

/// The newest backup of every PC in the sync folder, this one's too. A
/// folder counts only with the backups of the PC it is named after. Sealed
/// ones count while the key reads without asking the player.
pub fn list_pcs(db: &Database) -> Result<Vec<FolderPc>> {
    let Some(root) = root(db) else {
        return Ok(Vec::new());
    };
    let ring = ring_of(db, &root, key::Reading::Background)?;
    let this = ledger::this_device()?;
    let merged = merge::merged(db)?;
    let trusted = db.with_conn(ledger::trusted_devices)?;
    let known: HashMap<String, Device> = devices::list_devices(db)?
        .into_iter()
        .map(|device| (device.id.clone(), device))
        .collect();
    let mut newest: HashMap<String, Newest> = HashMap::new();
    for entry in fs::read_dir(&root)
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
    {
        let folder = entry.file_name().to_string_lossy().into_owned();
        if !is_plain_name(&folder) {
            continue;
        }
        let found = match &ring {
            Some(ring) if sealed::is_tag(&folder) => newest_sealed(&entry.path(), ring, &folder),
            _ => newest_plain(&entry.path(), &folder),
        };
        let Some(found) = found else {
            continue;
        };
        // A PC's sealed backups count over plain ones it left, and those of
        // a newer key over older ones.
        let device_id = found.manifest.source_device_id.clone();
        let rank = |found: &Newest| match (&found.at, &ring) {
            (At::Sealed { tag, .. }, Some(ring)) => ring
                .tags(&device_id)
                .iter()
                .position(|ours| ours == tag)
                .unwrap_or(usize::MAX - 1),
            _ => usize::MAX,
        };
        if newest
            .get(&device_id)
            .is_none_or(|kept| rank(&found) < rank(kept))
        {
            newest.insert(device_id, found);
        }
    }
    let mut pcs: Vec<FolderPc> = newest
        .into_iter()
        .map(|(device_id, found)| {
            let record = merged.get(&device_id);
            FolderPc {
                name: found
                    .name
                    .or_else(|| known.get(&device_id).and_then(|device| device.name.clone())),
                newer: record.is_none_or(|record| {
                    record.newer_in_folder(&found.manifest.backup_id, found.heads.last())
                }),
                storage: match found.at {
                    At::Plain { .. } => FolderStorage::Plain,
                    At::Sealed { .. } => FolderStorage::Sealed,
                },
                backup_id: found.manifest.backup_id,
                sessions_count: found.manifest.sessions_count,
                this_pc: device_id == this,
                merged_before: trusted.contains(&device_id),
                backup_created_at: found.manifest.created_at,
                device_id,
                problem: None,
            }
        })
        .collect();
    pcs.sort_by(|a, b| {
        (a.name.as_deref().unwrap_or(&a.device_id)).cmp(b.name.as_deref().unwrap_or(&b.device_id))
    });
    Ok(pcs)
}

/// Deletes the plain backups of `device_id`, another PC, from the sync
/// folder once it is encrypted: the one place a PC deletes what another
/// wrote, for a PC that is gone, whose plain history would stay readable
/// for good otherwise. This PC's own go once its sealed backup is there.
pub fn delete_plain(db: &Database, device_id: &str) -> Result<()> {
    one_step(db, || delete_plain_now(db, device_id))
}

/// `delete_plain` as the only step, see `one_step`.
fn delete_plain_now(db: &Database, device_id: &str) -> Result<()> {
    picked_answers(db)?;
    let root = root(db).ok_or_else(|| VaultimeError::Invalid("No sync folder is set.".into()))?;
    if device_id == ledger::this_device()? {
        return Err(VaultimeError::Invalid(
            concat!(
                "The plain backups of this ",
                device!(),
                " go by themselves once its encrypted backup is in the folder."
            )
            .into(),
        ));
    }
    if key::key_files(&root).files.is_empty() {
        return Err(VaultimeError::Invalid(
            "The sync folder is not encrypted, so its backups stay.".into(),
        ));
    }
    let own = pc_folder(&root, device_id)?;
    if newest_plain(&own, device_id).is_none() {
        return Err(VaultimeError::Invalid(
            concat!(
                "That ",
                any_device!(),
                " has no plain backups in the sync folder."
            )
            .into(),
        ));
    }
    // No backup is put together from it while it goes.
    let _staging = staging();
    remove(&own);
    info!("the plain backups of {device_id} went from the sync folder");
    Ok(())
}

/// Where a backup of `device_id` from the sync folder is put together.
fn staging_folder(app_context: &AppContext, device_id: &str) -> Result<PathBuf> {
    if !is_plain_name(device_id) {
        return Err(VaultimeError::Invalid(
            concat!("Not a ", any_device!(), " of the sync folder.").into(),
        ));
    }
    Ok(app_context.app_dir.join(SYNC_STAGING_DIR).join(device_id))
}

/// The newest backup of `device_id` in the sync folder, put together in
/// staging with its images back in place, and checked. With `reuse`, the
/// copy an open preview shows stays, so a merge takes the backup its preview
/// showed. The key is read the way `reading` allows.
fn staged(
    db: &Database,
    app_context: &AppContext,
    device_id: &str,
    reuse: bool,
    reading: key::Reading,
) -> Result<PathBuf> {
    let folder = staging_folder(app_context, device_id)?;
    let staged = folder.join("backup");
    if reuse && PREVIEWS.shows(&staged) && staged.join(BACKUP_MANIFEST_FILE).is_file() {
        return Ok(staged);
    }
    let root = root(db).ok_or_else(|| VaultimeError::Invalid("No sync folder is set.".into()))?;
    let ring = ring_of(db, &root, reading)?;
    let newest = newest_in(&root, ring.as_ref(), device_id)?.ok_or_else(|| {
        VaultimeError::Invalid(
            concat!("That ", any_device!(), " has no backup in the sync folder.").into(),
        )
    })?;
    cleanup_staging_dir(&folder);
    let put = match (&newest.at, &ring) {
        (At::Plain { backup, artwork }, _) => {
            put_together(backup, &newest.manifest, artwork, &staged, STILL_COMING)
        }
        (
            At::Sealed {
                own,
                tag,
                found,
                older,
            },
            Some(ring),
        ) => put_together_sealed(own, ring, tag, found, older, &staged),
        (At::Sealed { .. }, None) => Err(VaultimeError::Invalid(STILL_COMING.into())),
    };
    if let Err(error) = put {
        cleanup_staging_dir(&folder);
        return Err(error);
    }
    Ok(staged)
}

/// Puts together the sealed backup `found` in `staged`, or while its body
/// does not open, as when it is damaged, the newest of `older` that does.
/// One still syncing waits, until it stayed cut `SYNC_IMAGES_WAIT`.
fn put_together_sealed(
    own: &Path,
    ring: &key::Ring,
    tag: &str,
    found: &sealed::Found,
    older: &[sealed::Found],
    staged: &Path,
) -> Result<()> {
    let first = match sealed::put_together(own, ring, tag, found, staged, STILL_COMING) {
        Ok(()) => {
            CUT_SINCE
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(tag);
            return Ok(());
        }
        Err(error) => error,
    };
    if matches!(&first, VaultimeError::Invalid(why) if why == STILL_COMING) {
        let mut cut = CUT_SINCE.lock().unwrap_or_else(PoisonError::into_inner);
        let since = cut
            .entry(tag.to_owned())
            .or_insert_with(|| (found.file.clone(), Instant::now()));
        if since.0 != found.file {
            *since = (found.file.clone(), Instant::now());
        }
        if since.1.elapsed() < SYNC_IMAGES_WAIT {
            return Err(first);
        }
    }
    warn!("the newest sealed backup in {tag} is left out: {first}");
    for older in older {
        cleanup_staging_dir(staged);
        match sealed::put_together(own, ring, tag, older, staged, STILL_COMING) {
            Ok(()) => {
                warn!(
                    "the older sealed backup {} in {tag} came instead",
                    older.file
                );
                return Ok(());
            }
            Err(error) => warn!(
                "the older sealed backup {} in {tag} is left out: {error}",
                older.file
            ),
        }
    }
    Err(first)
}

/// What a backup of the sync folder that is not whole yet says.
const STILL_COMING: &str = concat!(
    "The newest backup of that ",
    any_device!(),
    " is not whole in the sync folder yet. It may still be syncing."
);

/// Fails while images the newest backup of `device_id` lists are still on
/// their way, see `images_still_coming`, so a merge by itself waits for
/// them. The player's merges and restores go without them, and later looks
/// fill them in.
fn wait_for_images(db: &Database, device_id: &str) -> Result<()> {
    let root = root(db).ok_or_else(|| VaultimeError::Invalid("No sync folder is set.".into()))?;
    let ring = ring_of(db, &root, key::Reading::Background)?;
    let Some(newest) = newest_in(&root, ring.as_ref(), device_id)? else {
        return Ok(());
    };
    let missing = match &newest.at {
        At::Plain { artwork, .. } => newest
            .manifest
            .files
            .iter()
            .filter(|file| is_artwork_path(&file.path) && is_checksum(&file.sha256))
            .filter(|file| !artwork.join(&file.sha256).is_file())
            .count(),
        At::Sealed { own, found, .. } => sealed::missing_images(own, found),
    };
    if images_still_coming(device_id, missing) {
        return Err(VaultimeError::Invalid(STILL_COMING.into()));
    }
    Ok(())
}

/// Whether the newest backup of `device_id` misses `missing` images and
/// this PC has waited less than `SYNC_IMAGES_WAIT` since a look first missed
/// one, as a sync service brings files in any order. The wait starts again
/// only once every image came, so newer backups never make it longer. After
/// that the backups go without them, and later looks fill them in, see
/// `fill_in_images`.
fn images_still_coming(device_id: &str, missing: usize) -> bool {
    let mut awaited = IMAGES_AWAITED
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if missing == 0 {
        awaited.remove(device_id);
        return false;
    }
    let now = Instant::now();
    let until = *awaited
        .entry(device_id.to_owned())
        .or_insert(now + SYNC_IMAGES_WAIT);
    let waiting = now < until;
    if !waiting {
        info!(
            "{missing} images of the sync folder backup of {device_id} did not come, it goes without them"
        );
    }
    waiting
}

/// Fills in the images that artwork rows here name but whose files are
/// missing from the newest backup of every PC in the sync folder this PC
/// knows, as images a sync service brought only after the merge or restore
/// that wanted them, also when no newer backup comes. Returns how many came.
pub fn fill_in_images(db: &Database, asset_manager: &AssetManager) -> usize {
    if waits(db) {
        return 0;
    }
    let (Some(root), Ok(known)) = (root(db), devices::list_devices(db)) else {
        return 0;
    };
    let ring = ring_of(db, &root, key::Reading::Background).ok().flatten();
    let known: HashSet<String> = known.into_iter().map(|device| device.id).collect();
    let mut filled = 0;
    for device_id in known {
        let Ok(Some(newest)) = newest_in(&root, ring.as_ref(), &device_id) else {
            continue;
        };
        filled += match (&newest.at, &ring) {
            (At::Plain { artwork, .. }, _) => {
                super::fill_missing_artwork_from(db, asset_manager, &newest.manifest, &|file| {
                    is_checksum(&file.sha256).then(|| artwork.join(&file.sha256))
                })
            }
            (
                At::Sealed {
                    own, tag, found, ..
                },
                Some(ring),
            ) => fill_in_sealed(db, asset_manager, own, ring, tag, found),
            (At::Sealed { .. }, None) => 0,
        };
    }
    filled
}

/// `fill_in_images` for the sealed backup `found`: the images missing here
/// are cut out of their packs into staging first.
fn fill_in_sealed(
    db: &Database,
    asset_manager: &AssetManager,
    own: &Path,
    ring: &key::Ring,
    tag: &str,
    found: &sealed::Found,
) -> usize {
    let missing = super::missing_artwork(db, asset_manager.cache_dir());
    let wanted: HashSet<&str> = found
        .manifest
        .files
        .iter()
        .filter(|file| missing.contains(&file.path))
        .map(|file| file.sha256.as_str())
        .collect();
    let Some(scratch) = db
        .path()
        .and_then(Path::parent)
        .map(|data| data.join(SYNC_OUTGOING_DIR).join(format!("images-{tag}")))
    else {
        return 0;
    };
    if wanted.is_empty() {
        return 0;
    }
    let images = scratch.join("images");
    sealed::cut_images(own, ring, tag, found, &scratch.join("packs"), &|image| {
        if wanted.contains(image.sha256.as_str()) {
            vec![images.join(&image.sha256)]
        } else {
            Vec::new()
        }
    });
    let filled = super::fill_missing_artwork_from(db, asset_manager, &found.manifest, &|file| {
        Some(images.join(&file.sha256)).filter(|image| image.is_file())
    });
    remove(&scratch);
    filled
}

/// Puts together `backup` of a folder laid out as a PC's folder in the sync
/// folder, with its images from `artwork`, in `staged`, and checks it. A
/// backup not whole yet fails with `still_coming`.
pub(super) fn put_together(
    backup: &Path,
    manifest: &LocalBackupManifest,
    artwork: &Path,
    staged: &Path,
    still_coming: &'static str,
) -> Result<()> {
    // A sync service may bring the manifest before the database.
    if !backup.join(DATABASE_FILE).is_file() {
        return Err(VaultimeError::Invalid(still_coming.into()));
    }
    create_dir(staged)?;
    copy(&backup.join(DATABASE_FILE), &staged.join(DATABASE_FILE))?;
    copy(
        &backup.join(BACKUP_MANIFEST_FILE),
        &staged.join(BACKUP_MANIFEST_FILE),
    )?;
    for file in manifest
        .files
        .iter()
        .filter(|file| is_artwork_path(&file.path) && is_checksum(&file.sha256))
    {
        // An image the sync service has not brought yet is left out, as a
        // damaged one is.
        let stored = artwork.join(&file.sha256);
        if stored.is_file() {
            let target = resolve_manifest_file_path(staged, &file.path)?;
            if let Some(parent) = target.parent() {
                create_dir(parent)?;
            }
            copy(&stored, &target)?;
        }
    }
    validate_staged(staged, still_coming)
}

/// Checks a backup put together in `staged`. One of another backup version
/// says so, any other that does not check out fails with `still_coming`.
fn validate_staged(staged: &Path, still_coming: &'static str) -> Result<()> {
    load_and_validate_manifest(staged).map(|_| ()).map_err(|_| {
        let other_version = read_manifest(staged)
            .is_ok_and(|manifest| !(1..=BACKUP_VERSION).contains(&manifest.backup_version));
        if other_version {
            VaultimeError::Refused(
                concat!(
                    "The newest backup of that ",
                    any_device!(),
                    " comes from a Vaultime this one cannot read. Update Vaultime on this ",
                    device!(),
                    "."
                )
                .into(),
            )
        } else {
            VaultimeError::Invalid(still_coming.into())
        }
    })
}

/// Lets the copy of the backup of `device_id` go, which no preview shows
/// from then on, and says why when it could not.
fn discard_staged(app_context: &AppContext, device_id: &str) -> Result<()> {
    let Ok(folder) = staging_folder(app_context, device_id) else {
        return Ok(());
    };
    PREVIEWS.close(&folder.join("backup"));
    super::previews::let_go(&folder)
}

/// Keeps what `staged` put together shown while `read` of it worked, else
/// lets it go at once.
fn shown<T>(
    app_context: &AppContext,
    device_id: &str,
    staged: Result<PathBuf>,
    read: impl FnOnce(&Path) -> Result<T>,
) -> Result<T> {
    let read = staged.and_then(|staged| {
        let read = read(&staged)?;
        PREVIEWS.show(&staged);
        Ok(read)
    });
    if read.is_err() {
        let _ = discard_staged(app_context, device_id);
    }
    read
}

/// What merging the newest sync folder backup of `device_id` would bring in.
/// It stays put together until it is merged or let go.
pub fn preview_merge(
    db: &Database,
    app_context: &AppContext,
    device_id: &str,
    trust_new_keys: bool,
) -> Result<MergePreview> {
    let _staging = staging();
    let staged = staged(db, app_context, device_id, false, key::Reading::Player);
    shown(app_context, device_id, staged, |staged| {
        merge::preview(db, app_context, staged, trust_new_keys)
    })
}

/// Merges the backup the preview put together with the player's choices, as
/// `merge::apply` does, fills in the images missing here that it holds, and
/// lets it go.
pub fn merge_backup(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    device_id: &str,
    choices: &[GameChoice],
    trust_new_keys: bool,
) -> Result<MergeSummary> {
    let _staging = staging();
    let staged = staged(db, app_context, device_id, true, key::Reading::Player)?;
    let summary = merge::apply_via(
        db,
        asset_manager,
        app_context,
        &staged,
        choices,
        trust_new_keys,
        Via::Folder,
    );
    if summary.is_ok() {
        super::fill_missing_artwork(db, asset_manager, &staged);
    }
    let _ = discard_staged(app_context, device_id);
    summary
}

/// Lets the backup of `device_id` a preview put together go, and says why
/// when it could not.
pub fn discard(app_context: &AppContext, device_id: &str) -> Result<()> {
    let _staging = staging();
    discard_staged(app_context, device_id)
}

/// The newest sync folder backup of `device_id` as a restore would see it.
pub fn inspect(
    db: &Database,
    app_context: &AppContext,
    device_id: &str,
) -> Result<LocalBackupSummary> {
    let _staging = staging();
    let staged = staged(db, app_context, device_id, false, key::Reading::Player);
    shown(app_context, device_id, staged, |staged| {
        inspect_local_backup(db, staged)
    })
}

/// Restores the backup `inspect` put together and lets it go. `take_over`
/// works as in `import_local_backup`. Only the import runs inside
/// `importing`, as one that pauses tracking, while the folder, which may
/// be a share on the network, is read before.
pub fn restore(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    device_id: &str,
    take_over: bool,
    importing: impl FnOnce(&dyn Fn() -> Result<LocalBackupSummary>) -> Result<LocalBackupSummary>,
) -> Result<LocalBackupSummary> {
    let _staging = staging();
    let staged = staged(db, app_context, device_id, true, key::Reading::Player)?;
    let summary =
        importing(&|| import_local_backup(db, asset_manager, app_context, &staged, take_over));
    let _ = discard_staged(app_context, device_id);
    summary
}

/// Merges the newest sync folder backup of every PC merged here before that
/// has a newer one, as far as it needs no choice of the player. Returns what
/// it did, with the backups that still wait for the player.
pub fn merge_due(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
) -> Result<Vec<AutoMerge>> {
    if waits(db) || root(db).is_none() {
        return Ok(Vec::new());
    }
    // Before anything stages, as none of it could come in.
    ledger::ensure_shareable()?;
    let _staging = staging();
    let pcs = list_pcs(db)?;
    let here = merge::db_key(db);
    let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
    let mut done = Vec::new();
    for pc in pcs
        .into_iter()
        .filter(|pc| !pc.this_pc && pc.merged_before && pc.newer)
    {
        let key = (here.clone(), pc.device_id.clone());
        // A wait stands until what it waits for moved. One that merged
        // without what it left out said what it took in when it ran.
        if let Some((waited, _)) = waiting
            .get(&key)
            .filter(|(waited, retry)| waited.backup_id == pc.backup_id && !retry.due(db))
        {
            if waited.outcome != "merged" {
                done.push(waited.clone());
            }
            continue;
        }
        let Some((outcome, retry)) = merge_one(db, asset_manager, app_context, pc) else {
            continue;
        };
        match retry {
            Some(retry) => waiting.insert(key, (outcome.clone(), retry)),
            // Tried again at the next check, as one may still be syncing.
            None => waiting.remove(&key),
        };
        done.push(outcome);
    }
    Ok(done)
}

/// Merges the newest backup of `pc` by itself, or notes why it waits for the
/// player, with what it waits for when it did not come in, see `Retry`.
/// None while a preview the player has open keeps the copy it shows.
fn merge_one(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    pc: FolderPc,
) -> Option<(AutoMerge, Option<Retry>)> {
    // A preview the player has open keeps the copy it shows. The next check
    // merges.
    if staging_folder(app_context, &pc.device_id)
        .is_ok_and(|folder| PREVIEWS.shows(&folder.join("backup")))
    {
        return None;
    }
    let before = Standing::of(db);
    let merged = wait_for_images(db, &pc.device_id)
        .and_then(|()| {
            staged(
                db,
                app_context,
                &pc.device_id,
                false,
                key::Reading::Background,
            )
        })
        .and_then(|staged| merge_by_itself(db, asset_manager, app_context, &staged, Via::Folder));
    // A copy that stays behind stops nothing, and the next start clears it.
    let _ = discard_staged(app_context, &pc.device_id);
    let retry = Retry::after(db, &pc.device_id, before, merged.as_ref());
    let mut outcome = AutoMerge {
        device_id: pc.device_id,
        name: pc.name,
        backup_id: pc.backup_id,
        outcome: "merged",
        sessions_added: 0,
        sessions_grown: 0,
    };
    match merged {
        Ok(Ok(summary)) => {
            info!(
                "merged the sync folder backup of {} by itself: {} new, {} grown",
                outcome.device_id, summary.sessions_added, summary.sessions_grown
            );
            outcome.sessions_added = summary.sessions_added;
            outcome.sessions_grown = summary.sessions_grown;
        }
        Ok(Err(reason)) => {
            info!(
                "the sync folder backup of {} waits for the player: {reason}",
                outcome.device_id
            );
            outcome.outcome = reason;
        }
        Err(error) => {
            warn!(
                "the sync folder backup of {} did not merge: {error}",
                outcome.device_id
            );
            outcome.outcome = "error";
        }
    }
    Some((outcome, retry))
}

/// Merges the staged backup that came `via` that way without the player, or
/// says why it needs them: `new_key` or `failing`. A merge fills in the
/// images missing here that the backup holds.
pub(super) fn merge_by_itself(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    staged: &Path,
    via: Via,
) -> Result<std::result::Result<MergeSummary, &'static str>> {
    let merged = merge::apply_by_itself_via(db, asset_manager, app_context, staged, via)?;
    if merged.is_ok() {
        super::fill_missing_artwork(db, asset_manager, staged);
    }
    Ok(merged)
}

/// Clears what an earlier run left in staging and in the folder of
/// databases deflated for a sealed copy.
pub fn sweep(app_dir: &Path) {
    for folder in [SYNC_STAGING_DIR, SYNC_OUTGOING_DIR].map(|name| app_dir.join(name)) {
        if folder.exists()
            && let Err(error) = fs::remove_dir_all(&folder)
        {
            warn!("could not clear {}: {error}", folder.display());
        }
    }
}

/// Deletes all but the newest few backups of each sort in this PC's folder
/// `own`, see `Sort`, never `written`, the one just copied in, see
/// `Sort::kept_with`, the copies cut short, the copies of backups a sync
/// service made beside them, and the images no kept backup shows. Images go
/// only when every kept manifest reads, so none a kept backup shows goes.
fn prune(own: &Path, written: &Path) {
    if is_link(own) || is_link(&own.join(SYNC_ARTWORK_DIR)) {
        return;
    }
    let backups = backups_in(own);
    let kept = Sort::kept_with(
        &backups,
        |backup| sort_of(backup),
        |backup| backup.as_path() == written,
    );
    for backup in backups.iter().filter(|backup| !kept.contains(backup)) {
        remove(backup);
    }
    for entry in fs::read_dir(own)
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        let cut_short = name.starts_with('.') && name.ends_with(PARTIAL);
        let copied =
            Sort::ALL.iter().any(|sort| name.starts_with(sort.prefix())) && !is_backup_name(&name);
        if cut_short || copied {
            remove(&entry.path());
        }
    }
    let mut shown = HashSet::new();
    for backup in kept {
        let Ok(manifest) = read_manifest(backup) else {
            return;
        };
        shown.extend(
            manifest
                .files
                .into_iter()
                .filter(|file| is_artwork_path(&file.path))
                .map(|file| file.sha256),
        );
    }
    for entry in fs::read_dir(own.join(SYNC_ARTWORK_DIR))
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
    {
        if !shown.contains(entry.file_name().to_string_lossy().as_ref()) {
            remove(&entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::backup::auto;
    use crate::backup::testing::Pc;
    use crate::constants::ASSET_CACHE_DIR;
    use crate::db::repo::sessions;

    /// Points `pc` at a sync folder and returns the folder backups go in.
    pub(super) fn sync_folder(pc: &Pc, picked: &Path) -> PathBuf {
        fs::create_dir_all(picked).unwrap();
        settings::set_setting(&pc.db, SYNC_FOLDER_SETTING, &picked.to_string_lossy()).unwrap();
        root_in(picked)
    }

    pub(super) fn art(pc: &Pc, game: &str, name: &str, content: &[u8]) {
        let folder = pc.assets.cache_dir().join(game);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(name), content).unwrap();
    }

    /// The folders whose look in `answers` waits, as on a share that does
    /// not answer, see `stalled`.
    static STALLED: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Mutex::default);

    /// Has every look of `answers` at `folder` wait until the guard goes.
    pub(super) fn stalled(folder: &Path) -> impl Drop + use<> {
        struct Answers(PathBuf);
        impl Drop for Answers {
            fn drop(&mut self) {
                STALLED.lock().unwrap().remove(&self.0);
            }
        }
        STALLED.lock().unwrap().insert(folder.to_path_buf());
        Answers(folder.to_path_buf())
    }

    /// Waits while `folder` is stalled, see `stalled`.
    pub(super) fn wait_while_stalled(folder: &Path) {
        while STALLED.lock().unwrap().contains(folder) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub(super) fn back_up(pc: &Pc) -> PathBuf {
        pc.act();
        PathBuf::from(
            auto::back_up_now(&pc.db, &pc.assets, &pc.context)
                .unwrap()
                .backup_path,
        )
    }

    /// A game of `pc` with a session, so its backups go to the sync folder.
    pub(super) fn played(pc: &Pc) -> String {
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        game
    }

    fn images(own: &Path) -> usize {
        fs::read_dir(own.join(SYNC_ARTWORK_DIR)).unwrap().count()
    }

    #[test]
    fn sync_folder_named_vaultime() {
        assert_eq!(
            root_in(Path::new("/d/Dropbox")),
            Path::new("/d/Dropbox").join(SYNC_DIR)
        );
        assert_eq!(
            root_in(Path::new("/d/Dropbox/vaultime")),
            Path::new("/d/Dropbox/vaultime")
        );
        // Another PC picked the folder inside, named in small letters.
        let pc = Pc::new("laptop");
        let picked = pc.context.app_dir.join("Dropbox");
        fs::create_dir_all(picked.join("vaultime")).unwrap();
        assert_eq!(root_in(&picked), picked.join("vaultime"));
    }

    #[test]
    fn stores_images_once_keeps_newest() {
        let laptop = Pc::new("laptop");
        let root = sync_folder(&laptop, &laptop.context.app_dir.join("Dropbox"));
        let game = played(&laptop);
        art(&laptop, &game, "cover.jpg", b"cover");
        art(&laptop, &game, "banner.jpg", b"banner");
        let first = back_up(&laptop);
        publish(&laptop.db, &first).unwrap();

        let own = root.join("laptop");
        let copied = own.join(first.file_name().unwrap());
        assert!(copied.join(DATABASE_FILE).is_file());
        assert!(copied.join(BACKUP_MANIFEST_FILE).is_file());
        assert!(
            !copied.join(ASSET_CACHE_DIR).exists(),
            "artwork is kept apart"
        );
        assert_eq!(images(&own), 2);
        let named: PcFile =
            serde_json::from_str(&fs::read_to_string(own.join(SYNC_PC_FILE)).unwrap()).unwrap();
        assert_eq!(named.name.as_deref(), Some("laptop"));

        // A changed image comes in once, and the old one goes with the last
        // backup that shows it.
        art(&laptop, &game, "banner.jpg", b"new banner");
        for _ in 0..SYNC_BACKUP_KEEP {
            let backup = back_up(&laptop);
            publish(&laptop.db, &backup).unwrap();
        }
        assert_eq!(backups_in(&own).len(), SYNC_BACKUP_KEEP);
        assert!(!copied.exists(), "the oldest backup goes");
        assert_eq!(images(&own), 2);
    }

    #[test]
    fn present_backup_not_written_again() {
        // A backup the sync folder already holds.
        let laptop = Pc::new("laptop");
        let root = sync_folder(&laptop, &laptop.context.app_dir.join("Dropbox"));
        let game = played(&laptop);
        art(&laptop, &game, "cover.jpg", b"cover");
        let backup = back_up(&laptop);
        publish(&laptop.db, &backup).unwrap();
        let own = root.join("laptop");
        let changed = |path: PathBuf| fs::metadata(path).unwrap().modified().unwrap();
        let copied = own.join(backup.file_name().unwrap()).join(DATABASE_FILE);
        let (database, named) = (changed(copied.clone()), changed(own.join(SYNC_PC_FILE)));

        // Past the steps of coarse file times.
        std::thread::sleep(Duration::from_millis(50));
        publish(&laptop.db, &backup).unwrap();
        assert_eq!(changed(copied.clone()), database);
        assert_eq!(changed(own.join(SYNC_PC_FILE)), named);

        // A new name gets there with the same backup.
        devices::rename_device(&laptop.db, "laptop", "Couch laptop").unwrap();
        publish(&laptop.db, &backup).unwrap();
        let file: PcFile =
            serde_json::from_str(&fs::read_to_string(own.join(SYNC_PC_FILE)).unwrap()).unwrap();
        assert_eq!(file.name.as_deref(), Some("Couch laptop"));
        assert_eq!(changed(copied.clone()), database);

        // What went missing there comes back with the next copy.
        fs::remove_dir_all(own.join(SYNC_ARTWORK_DIR)).unwrap();
        fs::remove_file(&copied).unwrap();
        publish(&laptop.db, &backup).unwrap();
        assert_eq!(images(&own), 1);
        assert!(copied.is_file());
        fs::write(&copied, b"cut short").unwrap();
        publish(&laptop.db, &backup).unwrap();
        assert_eq!(
            fs::read(&copied).unwrap(),
            fs::read(backup.join(DATABASE_FILE)).unwrap()
        );
    }

    #[test]
    fn locked_store_copies_plain() {
        let laptop = Pc::new("laptop");
        let root = sync_folder(&laptop, &laptop.context.app_dir.join("Dropbox"));
        played(&laptop);
        let backup = back_up(&laptop);
        // This PC never kept a key, and its keyring stays locked.
        key::forget_held(&laptop.db);
        crate::secure_storage::lock_quietly(true);
        let published = publish(&laptop.db, &backup);
        crate::secure_storage::lock_quietly(false);
        published.unwrap();
        assert_eq!(backups_in(&root.join("laptop")).len(), 1);
    }

    /// The folder at `path` by another spelling, which takes another lock.
    pub(super) fn other_spelling(path: &Path) -> PathBuf {
        #[cfg(windows)]
        return PathBuf::from(format!(r"\\?\{}", path.display()));
        #[cfg(unix)]
        {
            let link = path.with_extension("link");
            std::os::unix::fs::symlink(path, &link).unwrap();
            link
        }
    }

    #[test]
    fn other_spelling_pick_stops_copy() {
        // A pick of the same folder by another spelling encrypts it while a
        // plain copy into it runs, whichever spelling the copy has.
        for swapped in [false, true] {
            let laptop = Pc::new("laptop");
            let dropbox = laptop.context.app_dir.join("Dropbox");
            fs::create_dir_all(&dropbox).unwrap();
            let other = other_spelling(&dropbox);
            let (copied, picked) = if swapped {
                (other, dropbox)
            } else {
                (dropbox, other)
            };
            let root = sync_folder(&laptop, &copied);
            played(&laptop);
            let backup = back_up(&laptop);
            PLAIN_COPYING.with(|hook| {
                *hook.borrow_mut() = Some(Box::new(move |db: &Database| {
                    let chosen = picking::choose(db, &picked, || Ok(())).unwrap();
                    assert!(chosen.recovery_key.is_some());
                }));
            });
            assert!(publish(&laptop.db, &backup).is_err());
            assert!(backups_in(&root.join("laptop")).is_empty());
            assert_eq!(key::key_files(&root).files.len(), 1);
        }
    }

    #[test]
    fn stop_mid_copy_stops_plain() {
        let laptop = Pc::new("laptop");
        let root = sync_folder(&laptop, &laptop.context.app_dir.join("Dropbox"));
        let game = played(&laptop);
        art(&laptop, &game, "cover.jpg", b"cover");
        let backup = back_up(&laptop);
        PLAIN_COPYING.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(|db: &Database| {
                picking::leave(db).unwrap();
            }));
        });
        assert!(publish(&laptop.db, &backup).is_err());
        let own = root.join("laptop");
        assert!(backups_in(&own).is_empty());
        assert_eq!(images(&own), 0);
    }

    #[test]
    fn key_file_stops_plain_copy() {
        let laptop = Pc::new("laptop");
        let root = sync_folder(&laptop, &laptop.context.app_dir.join("Dropbox"));
        played(&laptop);
        let backup = back_up(&laptop);
        // Another PC encrypts the folder while a plain copy into it runs.
        let folder = root.clone();
        PLAIN_COPYING.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move |_: &Database| {
                key::make(&folder).unwrap();
            }));
        });
        assert!(publish(&laptop.db, &backup).is_err());
        assert!(backups_in(&root.join("laptop")).is_empty());
    }

    #[test]
    fn late_problem_never_covers_copy() {
        let laptop = Pc::new("laptop");
        sync_folder(&laptop, &laptop.context.app_dir.join("Dropbox"));
        played(&laptop);
        let backup = back_up(&laptop);
        let (start, started) = std::sync::mpsc::channel::<()>();
        let (finish, finished) = std::sync::mpsc::channel::<()>();
        // A copy that fails ends, and one that waited for it may go in
        // before the first notes its problem, where nothing holds it back.
        NOTING.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move || {
                start.send(()).unwrap();
                let _ = finished.recv_timeout(Duration::from_millis(300));
            }));
        });
        std::thread::scope(|scope| {
            let laptop = &laptop;
            let backup = &backup;
            let waiting = scope.spawn(move || {
                laptop.act();
                started.recv().unwrap();
                let copied = publish(&laptop.db, backup);
                let _ = finish.send(());
                copied
            });
            let gone = laptop.context.app_dir.join("gone-backup");
            assert!(publish(&laptop.db, &gone).is_err());
            waiting.join().unwrap().unwrap();
        });
        assert_eq!(publish_problem(&laptop.db), None);
    }

    #[test]
    fn daily_backup_reaches_sync_folder() {
        let laptop = Pc::new("laptop");
        let root = sync_folder(&laptop, &laptop.context.app_dir.join("Vaultime"));
        played(&laptop);
        auto::back_up_if_due(&laptop.db, &laptop.assets, &laptop.context, Duration::ZERO)
            .unwrap()
            .unwrap();
        assert_eq!(backups_in(&root.join("laptop")).len(), 1);
        assert!(
            !root.join(SYNC_DIR).exists(),
            "a picked Vaultime folder is used as it is"
        );
    }

    #[test]
    fn quit_backup_reaches_folder_later() {
        // It reaches the sync folder at the next start.
        let laptop = Pc::new("laptop");
        let root = sync_folder(&laptop, &laptop.context.app_dir.join("Vaultime"));
        played(&laptop);
        auto::back_up_on_quit(&laptop.db, &laptop.assets, &laptop.context)
            .unwrap()
            .unwrap();
        assert!(backups_in(&root.join("laptop")).is_empty());
        let start = auto::back_up_at_start(&laptop.db, &laptop.assets, &laptop.context);
        assert!(start.unwrap().is_none(), "no second backup at the start");
        assert_eq!(backups_in(&root.join("laptop")).len(), 1);
    }

    #[test]
    fn copy_in_holds_up_nothing() {
        // Neither a merge nor another backup waits for the copy.
        let laptop = Pc::new("laptop");
        let root = sync_folder(&laptop, &laptop.context.app_dir.join("Dropbox"));
        played(&laptop);
        let data = laptop
            .context
            .app_dir
            .join(crate::constants::AUTO_BACKUP_DIR);
        std::thread::scope(|scope| {
            // A share that stops answering holds the copy up.
            let stuck = publishing_lock(&laptop.context.app_dir.join("Dropbox")).lock();
            let laptop = &laptop;
            let daily = scope.spawn(move || {
                laptop.act();
                auto::back_up_if_due(&laptop.db, &laptop.assets, &laptop.context, Duration::ZERO)
            });
            // The daily backup is written, and its copy waits.
            let written = std::time::Instant::now();
            while !fs::read_dir(&data).is_ok_and(|mut backups| {
                backups.any(|backup| {
                    backup.is_ok_and(|backup| backup.path().join(BACKUP_MANIFEST_FILE).is_file())
                })
            }) {
                assert!(
                    written.elapsed() < Duration::from_secs(10),
                    "no daily backup"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            let (done, merged) = std::sync::mpsc::channel();
            scope.spawn(move || {
                laptop.act();
                let _ledger = crate::backup::ledger_moves(&laptop.db);
                let made = auto::back_up_before_merge(&laptop.db, &laptop.assets, &laptop.context);
                let _ = done.send(made.is_ok());
            });
            assert!(
                merged
                    .recv_timeout(Duration::from_secs(5))
                    .expect("the copy held up the backup before a merge")
            );
            drop(stuck);
            daily.join().unwrap().unwrap().unwrap();
        });
        assert_eq!(backups_in(&root.join("laptop")).len(), 1);
    }

    #[test]
    fn images_checked_while_copied_in() {
        let laptop = Pc::new("laptop");
        let root = sync_folder(&laptop, &laptop.context.app_dir.join("Dropbox"));
        let game = played(&laptop);
        art(&laptop, &game, "cover.jpg", b"cover");
        let backup = back_up(&laptop);
        let own = root.join("laptop");
        let local = backup.join(ASSET_CACHE_DIR).join(&game).join("cover.jpg");
        let stored = || {
            let images: Vec<PathBuf> = fs::read_dir(own.join(SYNC_ARTWORK_DIR))
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .collect();
            images
        };

        // A copy in the backup whose bytes went bad stays out, and goes from
        // the backup, so the next one copies it afresh.
        fs::write(&local, b"c0ver").unwrap();
        publish(&laptop.db, &backup).unwrap();
        assert!(stored().is_empty());
        assert!(!local.exists());
        assert_eq!(backups_in(&own).len(), 1, "the rest of the backup goes in");

        // One stored damaged, as older versions copied images in unchecked,
        // is replaced by the next backup, and one cut short by any copy.
        let backup = back_up(&laptop);
        publish(&laptop.db, &backup).unwrap();
        let image = stored().pop().unwrap();
        fs::write(&image, b"c0ver").unwrap();
        publish(&laptop.db, &backup).unwrap();
        assert_eq!(
            fs::read(&image).unwrap(),
            b"c0ver",
            "the same backup reads no image"
        );
        fs::write(&image, b"cov").unwrap();
        publish(&laptop.db, &backup).unwrap();
        assert_eq!(fs::read(&image).unwrap(), b"cover");
        fs::write(&image, b"c0ver").unwrap();
        laptop.play(&game, 10);
        publish(&laptop.db, &back_up(&laptop)).unwrap();
        assert_eq!(fs::read(&image).unwrap(), b"cover");
    }

    #[test]
    fn record_before_takeover_starts_anew() {
        let (laptop, desktop, root) = two_pcs();
        // A fresh install that holds a change of the player's own.
        laptop.act();
        laptop.db.with_conn(settings::note_player_change).unwrap();
        publish(&laptop.db, &back_up(&laptop)).unwrap();
        // The desktop goes on copying after it.
        let game = played(&desktop);
        let restore_point = back_up(&desktop);
        publish(&desktop.db, &restore_point).unwrap();
        desktop.play(&game, 10);
        publish(&desktop.db, &back_up(&desktop)).unwrap();

        laptop.act();
        super::super::import_local_backup(
            &laptop.db,
            &laptop.assets,
            &laptop.context,
            &restore_point,
            true,
        )
        .unwrap();
        laptop.act();
        assert_eq!(ledger::this_device().unwrap(), "desktop");
        publish(&laptop.db, &back_up(&laptop)).unwrap();
        assert_eq!(backups_in(&root.join("desktop")).len(), 3);
    }

    #[test]
    fn pre_takeover_backup_stays_out() {
        // A backup of the PC this one was before a takeover.
        let laptop = Pc::new("laptop");
        let root = sync_folder(&laptop, &laptop.context.app_dir.join("Dropbox"));
        played(&laptop);
        let backup = back_up(&laptop);
        // A restore made this PC continue as the desktop since, which holds
        // a change of the player's own.
        Pc::new("desktop").act();
        laptop.db.with_conn(settings::note_player_change).unwrap();
        publish(&laptop.db, &backup).unwrap();
        assert!(!root.join("laptop").exists());
        assert!(!root.join("desktop").exists());
    }

    #[test]
    fn owner_read_under_ledger_lock() {
        // Whose backup it is, as a takeover may land while the copy looks.
        let laptop = Pc::new("laptop");
        let root = sync_folder(&laptop, &laptop.context.app_dir.join("Dropbox"));
        played(&laptop);
        let backup = back_up(&laptop);
        let (checking, check) = std::sync::mpsc::channel::<()>();
        let (checked, go_on) = std::sync::mpsc::channel::<()>();
        std::thread::scope(|scope| {
            let laptop = &laptop;
            let backup = &backup;
            let copy = scope.spawn(move || {
                laptop.act();
                CHECKING.with(|hook| {
                    *hook.borrow_mut() = Some(Box::new(move || {
                        checking.send(()).unwrap();
                        let _ = go_on.recv();
                    }));
                });
                publish(&laptop.db, backup)
            });
            check.recv().unwrap();
            let held = laptop.db.ledger_lock().try_lock().is_none();
            drop(checked);
            assert!(held, "a takeover may land while the copy looks");
            copy.join().unwrap().unwrap();
        });
        assert_eq!(backups_in(&root.join("laptop")).len(), 1);
    }

    #[test]
    fn image_put_back_meanwhile_stays() {
        // A backup puts an image back while the copy drops the damaged one.
        let laptop = Pc::new("laptop");
        sync_folder(&laptop, &laptop.context.app_dir.join("Dropbox"));
        let game = played(&laptop);
        art(&laptop, &game, "cover.jpg", b"cover");
        let backup = back_up(&laptop);
        let local = backup.join(ASSET_CACHE_DIR).join(&game).join("cover.jpg");
        fs::write(&local, b"c0ver").unwrap();
        let (go, gone) = std::sync::mpsc::channel::<()>();
        let (events, event) = std::sync::mpsc::channel::<()>();
        // The next daily backup finds the copy bad and puts a sound one
        // back: the damaged one goes once that waits for the lock, or once
        // it went ahead without.
        LETTING_GO.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move || {
                go.send(()).unwrap();
                let _ = event.recv();
            }));
        });
        std::thread::scope(|scope| {
            let laptop = &laptop;
            let daily = scope.spawn(move || {
                gone.recv().unwrap();
                laptop.act();
                let repaired = events.clone();
                auto::TIDY_WAITING.with(|hook| {
                    *hook.borrow_mut() = Some(Box::new(move || {
                        let _ = events.send(());
                    }));
                });
                auto::back_up_now(&laptop.db, &laptop.assets, &laptop.context).unwrap();
                let _ = repaired.send(());
            });
            publish(&laptop.db, &backup).unwrap();
            daily.join().unwrap();
        });
        assert_eq!(fs::read(&local).unwrap(), b"cover");
    }

    #[test]
    fn damaged_database_never_counts_whole() {
        // Damaged in the sync folder or in the backup itself.
        let laptop = Pc::new("laptop");
        let root = sync_folder(&laptop, &laptop.context.app_dir.join("Dropbox"));
        played(&laptop);
        let backup = back_up(&laptop);
        publish(&laptop.db, &backup).unwrap();
        let copied = root
            .join("laptop")
            .join(backup.file_name().unwrap())
            .join(DATABASE_FILE);
        let local = fs::read(backup.join(DATABASE_FILE)).unwrap();

        // Damaged there without a change of size, it is copied again.
        let mut damaged = local.clone();
        damaged[0] ^= 1;
        fs::write(&copied, &damaged).unwrap();
        publish(&laptop.db, &backup).unwrap();
        assert_eq!(fs::read(&copied).unwrap(), local);

        // Damaged in the backup, it stays out and goes from the backup, so
        // the next check makes a new backup that goes in.
        let next = back_up(&laptop);
        fs::write(next.join(DATABASE_FILE), &damaged).unwrap();
        let refused = publish(&laptop.db, &next).unwrap_err();
        assert!(refused.to_string().contains("damaged"), "{refused}");
        assert!(!root.join("laptop").join(next.file_name().unwrap()).exists());
        assert!(!next.join(DATABASE_FILE).exists());
        let made =
            auto::back_up_if_due(&laptop.db, &laptop.assets, &laptop.context, Duration::ZERO)
                .unwrap()
                .unwrap();
        assert!(
            root.join("laptop")
                .join(Path::new(&made.backup_path).file_name().unwrap())
                .is_dir()
        );
    }

    /// The PC `other` and a PC that merged its backup in the sync folder,
    /// which lies in the folder of `other`, and lost the cover it took in,
    /// with the cover's place. Each test names another PC, as the wait for
    /// images is kept by PC for the whole app.
    fn lost_cover(other: &str) -> (Pc, Pc, PathBuf) {
        let cellar = Pc::new(other);
        let desktop = Pc::new("desktop");
        let shared = cellar.context.app_dir.join("Dropbox");
        sync_folder(&cellar, &shared);
        sync_folder(&desktop, &shared);
        let game = played(&cellar);
        art(&cellar, &game, "cover.jpg", b"cover");
        let cached = cellar.assets.cache_dir().join(&game).join("cover.jpg");
        crate::db::repo::game_assets::create_asset(
            &cellar.db,
            &game,
            "cover",
            "user_picked",
            "/games/cover.jpg",
            Some(&cached.to_string_lossy()),
            Some("cover-hash"),
        )
        .unwrap();
        publish(&cellar.db, &back_up(&cellar)).unwrap();
        desktop.act();
        preview_merge(&desktop.db, &desktop.context, other, false).unwrap();
        merge_backup(
            &desktop.db,
            &desktop.assets,
            &desktop.context,
            other,
            &[link(&game)],
            false,
        )
        .unwrap();
        let cover = desktop.assets.cache_dir().join(&game).join("cover.jpg");
        fs::remove_file(&cover).unwrap();
        (cellar, desktop, cover)
    }

    /// The files in the folder beside the artwork of `pc`.
    fn coming_in(pc: &Pc) -> Vec<PathBuf> {
        fs::read_dir(crate::assets::staging_dir(pc.assets.cache_dir()))
            .into_iter()
            .flatten()
            .flatten()
            .map(|file| file.path())
            .collect()
    }

    #[test]
    fn images_arrive_without_ledger_lock() {
        let (_cellar, desktop, cover) = lost_cover("cellar");
        std::thread::scope(|scope| {
            // A restore holds the ledger lock. The image is copied and
            // checked beside the artwork meanwhile, and moved in once the
            // lock is free.
            let restoring = crate::backup::ledger_moves(&desktop.db);
            let desktop = &desktop;
            let filling = scope.spawn(move || {
                desktop.act();
                fill_in_images(&desktop.db, &desktop.assets)
            });
            let copying = Instant::now();
            while coming_in(desktop).is_empty() {
                assert!(
                    copying.elapsed() < Duration::from_secs(10),
                    "the image waited for the ledger lock"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(
                fs::read_dir(cover.parent().unwrap())
                    .unwrap()
                    .next()
                    .is_none()
            );
            drop(restoring);
            assert_eq!(filling.join().unwrap(), 1);
        });
        assert_eq!(fs::read(&cover).unwrap(), b"cover");
        assert_eq!(fs::read_dir(cover.parent().unwrap()).unwrap().count(), 1);
        assert!(coming_in(&desktop).is_empty());
    }

    #[test]
    fn restore_during_image_fill_succeeds() {
        let (_cellar, desktop, cover) = lost_cover("attic");
        let restore_point = desktop.back_up();
        std::thread::scope(|scope| {
            let (copied, was_copied) = std::sync::mpsc::channel();
            let (go_on, goes_on) = std::sync::mpsc::channel::<()>();
            let desktop = &desktop;
            let filling = scope.spawn(move || {
                desktop.act();
                crate::backup::BEFORE_MOVING_IN.with(|meanwhile| {
                    *meanwhile.borrow_mut() = Some(Box::new(move || {
                        let _ = copied.send(());
                        let _ = goes_on.recv();
                    }));
                });
                fill_in_images(&desktop.db, &desktop.assets)
            });
            was_copied
                .recv_timeout(Duration::from_secs(10))
                .expect("the image was not copied");
            // Held open, as an image still being written, which on Windows
            // keeps the folder around it from being moved.
            let open: Vec<fs::File> = coming_in(desktop)
                .iter()
                .map(|file| fs::File::open(file).unwrap())
                .collect();
            assert!(!open.is_empty());
            desktop.act();
            let restored = super::super::import_local_backup(
                &desktop.db,
                &desktop.assets,
                &desktop.context,
                &restore_point,
                false,
            );
            drop(open);
            let _ = go_on.send(());
            assert!(restored.is_ok(), "{restored:?}");
            // The restored history names the cover, which it lacks too.
            assert_eq!(filling.join().unwrap(), 1);
        });
        assert_eq!(fs::read(&cover).unwrap(), b"cover");
        assert!(coming_in(&desktop).is_empty());
    }

    fn link(game: &str) -> GameChoice {
        GameChoice {
            game_id: game.into(),
            linked_game_id: None,
        }
    }

    /// Two PCs that share one sync folder, with the folder.
    fn two_pcs() -> (Pc, Pc, PathBuf) {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let shared = laptop.context.app_dir.join("Dropbox");
        let root = sync_folder(&laptop, &shared);
        sync_folder(&desktop, &shared);
        (laptop, desktop, root)
    }

    #[test]
    fn other_pc_merges_through_folder() {
        // Another PC finds the backup in the sync folder and merges it.
        let (laptop, desktop, _) = two_pcs();
        let game = laptop.game("Hades", Some("1145360"));
        art(&laptop, &game, "cover.jpg", b"cover");
        let first = laptop.play(&game, 30);
        publish(&laptop.db, &back_up(&laptop)).unwrap();

        desktop.act();
        let pcs = list_pcs(&desktop.db).unwrap();
        assert_eq!(pcs.len(), 1);
        assert_eq!(pcs[0].device_id, "laptop");
        assert_eq!(pcs[0].name.as_deref(), Some("laptop"));
        assert_eq!(pcs[0].sessions_count, 1);
        assert!(!pcs[0].this_pc && !pcs[0].merged_before && pcs[0].newer);

        let preview = preview_merge(&desktop.db, &desktop.context, "laptop", false).unwrap();
        assert_eq!((preview.new_sessions, preview.failing), (1, 0));
        let staged = staging_folder(&desktop.context, "laptop")
            .unwrap()
            .join("backup");
        assert_eq!(
            fs::read(staged.join(ASSET_CACHE_DIR).join(&game).join("cover.jpg")).unwrap(),
            b"cover",
            "the images are back in place"
        );

        let summary = merge_backup(
            &desktop.db,
            &desktop.assets,
            &desktop.context,
            "laptop",
            &[link(&game)],
            false,
        )
        .unwrap();
        assert_eq!(summary.sessions_added, 1);
        assert_eq!(desktop.events(&first), laptop.events(&first));
        assert!(!staged.exists(), "the merged copy goes");

        // Play merged from the laptop is the laptop's, so the desktop has
        // nothing of its own for the folder until it plays.
        publish(&desktop.db, &back_up(&desktop)).unwrap();
        assert_eq!(list_pcs(&desktop.db).unwrap().len(), 1);
        played(&desktop);
        publish(&desktop.db, &back_up(&desktop)).unwrap();
        let pcs = list_pcs(&desktop.db).unwrap();
        assert_eq!(pcs.len(), 2);
        let laptop_row = pcs.iter().find(|pc| pc.device_id == "laptop").unwrap();
        assert!(laptop_row.merged_before && !laptop_row.newer);
        assert!(pcs.iter().any(|pc| pc.device_id == "desktop" && pc.this_pc));

        // Another backup is newer whatever the clock of the laptop said.
        let noted = format!(
            r#"{{"laptop":{{"created_at":"2099-01-01T00:00:00Z","folder":"{}"}}}}"#,
            laptop_row.backup_id
        );
        settings::set_setting(
            &desktop.db,
            crate::constants::MERGED_BACKUPS_SETTING,
            &noted,
        )
        .unwrap();
        let newer = |db: &Database| {
            let pcs = list_pcs(db).unwrap();
            pcs.into_iter()
                .find(|pc| pc.device_id == "laptop")
                .unwrap()
                .newer
        };
        assert!(!newer(&desktop.db));
        let other = noted.replace(&laptop_row.backup_id, "another");
        settings::set_setting(
            &desktop.db,
            crate::constants::MERGED_BACKUPS_SETTING,
            &other,
        )
        .unwrap();
        assert!(newer(&desktop.db));
    }

    #[test]
    fn paired_pc_merges_by_itself() {
        // A PC trusted by a pairing, with no merge of it before.
        let (laptop, desktop, _root) = two_pcs();
        let game = laptop.game("Hades", Some("1145360"));
        let session = laptop.play(&game, 30);
        publish(&laptop.db, &back_up(&laptop)).unwrap();
        laptop.act();
        let keys = ledger::own_keys().unwrap();

        desktop.act();
        let due = || merge_due(&desktop.db, &desktop.assets, &desktop.context).unwrap();
        assert!(
            due().is_empty(),
            "a PC this one never trusted waits for the player"
        );
        desktop
            .db
            .with_conn(|conn| ledger::trust_keys(conn, "laptop", &keys))
            .unwrap();
        let done = due();
        assert_eq!(done.len(), 1);
        assert_eq!((done[0].outcome, done[0].sessions_added), ("merged", 1));
        assert_eq!(desktop.status(&session), crate::integrity::STATUS_LOCAL);
    }

    #[test]
    fn unkept_key_stages_nothing() {
        let (laptop, desktop, _root) = two_pcs();
        let game = laptop.game("Hades", Some("1145360"));
        let session = laptop.play(&game, 30);
        publish(&laptop.db, &back_up(&laptop)).unwrap();
        laptop.act();
        let keys = ledger::own_keys().unwrap();
        desktop.act();
        desktop
            .db
            .with_conn(|conn| ledger::trust_keys(conn, "laptop", &keys))
            .unwrap();
        // A key no store took yet, which the next start may replace.
        ledger::keep_key_outside_store(false);
        let refused = merge_due(&desktop.db, &desktop.assets, &desktop.context);
        assert_eq!(refused.unwrap_err().kind(), "locked");
        assert_eq!(desktop.status(&session), "missing");
    }

    #[test]
    fn guarded_sync_folder_waits() {
        let (laptop, desktop, root) = two_pcs();
        let game = laptop.game("Hades", Some("1145360"));
        laptop.play(&game, 30);
        publish(&laptop.db, &back_up(&laptop)).unwrap();
        laptop.act();
        let keys = ledger::own_keys().unwrap();
        desktop.act();
        desktop
            .db
            .with_conn(|conn| ledger::trust_keys(conn, "laptop", &keys))
            .unwrap();
        super::super::guarded::guard_for_test(root.parent().unwrap());

        let due = || merge_due(&desktop.db, &desktop.assets, &desktop.context).unwrap();
        assert!(due().is_empty(), "the window never showed");
        super::super::guarded::note_window_shown();
        let done = due();
        assert_eq!((done.len(), done[0].outcome), (1, "merged"));
    }

    #[test]
    fn new_key_backup_retried_later() {
        // Tried again once the new key counts here.
        let (laptop, desktop, _root) = two_pcs();
        let game = laptop.game("Hades", None);
        laptop.play(&game, 30);
        laptop.act();
        let keys = ledger::own_keys().unwrap();
        desktop.act();
        desktop
            .db
            .with_conn(|conn| ledger::trust_keys(conn, "laptop", &keys))
            .unwrap();
        // A key the desktop does not know signs the laptop's backup.
        ledger::act_as(Some(&ledger::test_pc("laptop")));
        let renewed = sessions::create_session(&laptop.db, &game, "laptop").unwrap();
        let minute = crate::backup::testing::MINUTE;
        sessions::end_session(&laptop.db, &renewed.id, minute, minute, 0, "local").unwrap();
        let backup = back_up(&laptop);
        publish(&laptop.db, &backup).unwrap();
        desktop.act();
        let due = || merge_due(&desktop.db, &desktop.assets, &desktop.context).unwrap();
        assert_eq!(due()[0].outcome, "new_key");

        // The player vouches for it in a merge of a file of the same backup.
        merge::apply(
            &desktop.db,
            &desktop.assets,
            &desktop.context,
            &backup,
            &[],
            true,
        )
        .unwrap();
        assert_eq!(due()[0].outcome, "merged");
        assert_eq!(desktop.status(&renewed.id), crate::integrity::STATUS_LOCAL);
    }

    #[test]
    fn relayed_play_left_out_waits() {
        // A merge that left relayed play out says so once.
        let (laptop, desktop, _) = two_pcs();
        let phone = Pc::new("phone");
        sync_folder(&phone, &laptop.context.app_dir.join("Dropbox"));
        let game = laptop.game("Hades", None);
        laptop.play(&game, 20);
        let laptop_backup = back_up(&laptop);
        phone.merge(&laptop_backup, &[]);
        desktop.merge(&laptop_backup, &[]);
        let celeste = phone.game("Celeste", None);
        phone.play(&celeste, 10);
        desktop.merge(&back_up(&phone), &[]);
        // The phone takes in new play of the laptop before the desktop does,
        // and plays itself, as a version that took in no ledgers of others.
        let relayed = laptop.play(&game, 30);
        phone.merge(&back_up(&laptop), &[]);
        phone.drop_ledgers_of("laptop");
        phone.play(&celeste, 5);
        publish(&phone.db, &back_up(&phone)).unwrap();

        desktop.act();
        let due = || merge_due(&desktop.db, &desktop.assets, &desktop.context).unwrap();
        let done = due();
        assert_eq!(done.len(), 1);
        assert_eq!((done[0].outcome, done[0].sessions_added), ("merged", 1));
        assert_eq!(desktop.status(&relayed), "missing");
        // It waits for the laptop's own backup without saying the same
        // merge again.
        assert!(due().is_empty());
        let key = (merge::db_key(&desktop.db), "phone".to_owned());
        assert!(WAITING.lock().unwrap().contains_key(&key));
    }

    #[test]
    fn older_than_merged_stays_out() {
        // A backup older than one merged another way.
        let (laptop, desktop, _) = two_pcs();
        let game = played(&laptop);
        publish(&laptop.db, &back_up(&laptop)).unwrap();
        laptop.play(&game, 10);
        desktop.merge(&back_up(&laptop), &[]);

        desktop.act();
        let pcs = list_pcs(&desktop.db).unwrap();
        assert!(pcs[0].merged_before && !pcs[0].newer);
        assert!(
            merge_due(&desktop.db, &desktop.assets, &desktop.context)
                .unwrap()
                .is_empty()
        );
        let refused = preview_merge(&desktop.db, &desktop.context, "laptop", false).unwrap_err();
        assert!(
            refused.to_string().contains("older than one merged here"),
            "{refused}"
        );
    }

    /// `pc` hands its play over to the sync folder, as after play.
    fn hand_over(pc: &Pc) {
        pc.act();
        assert!(auto::hand_over_after_play(&pc.db, &pc.assets, &pc.context).unwrap());
    }

    /// The backups of `sort` in the folder `own`, oldest first.
    fn of_sort(own: &Path, sort: Sort) -> Vec<PathBuf> {
        backups_in(own)
            .into_iter()
            .filter(|backup| sort_of(backup) == sort)
            .collect()
    }

    #[test]
    fn after_play_keeps_own_two() {
        let laptop = Pc::new("laptop");
        let root = sync_folder(&laptop, &laptop.context.app_dir.join("Dropbox"));
        let game = played(&laptop);
        art(&laptop, &game, "cover.jpg", b"cover");
        for _ in 0..SYNC_BACKUP_KEEP {
            laptop.play(&game, 5);
            publish(&laptop.db, &back_up(&laptop)).unwrap();
        }
        let own = root.join("laptop");
        let daily = of_sort(&own, Sort::Daily);
        for _ in 0..=SYNC_AFTER_PLAY_KEEP {
            laptop.play(&game, 5);
            hand_over(&laptop);
        }
        assert_eq!(of_sort(&own, Sort::Daily), daily, "the daily ones stay");
        let after_play = of_sort(&own, Sort::AfterPlay);
        assert_eq!(after_play.len(), SYNC_AFTER_PLAY_KEEP);
        assert_eq!(images(&own), 1);
        // The newest goes by its ledger, whatever its sort.
        let newest = read_manifest(after_play.last().unwrap()).unwrap().backup_id;
        let listed = list_pcs(&laptop.db).unwrap();
        assert_eq!(listed[0].backup_id, newest);
        laptop.play(&game, 5);
        let next = back_up(&laptop);
        publish(&laptop.db, &next).unwrap();
        assert_eq!(of_sort(&own, Sort::AfterPlay), after_play);
        let listed = list_pcs(&laptop.db).unwrap();
        assert_eq!(listed[0].backup_id, read_manifest(&next).unwrap().backup_id);
    }

    #[test]
    fn clock_ahead_keeps_new_copy() {
        let laptop = Pc::new("laptop");
        let root = sync_folder(&laptop, &laptop.context.app_dir.join("Dropbox"));
        let game = played(&laptop);
        let own = root.join("laptop");
        let record = laptop
            .db
            .path()
            .unwrap()
            .with_file_name(SYNC_PUBLISHED_FILE);
        // Two went in while the clock ran ahead over two hour starts, under
        // the names it gave them.
        let ahead = ["29991231T010000000Z", "29991231T020000000Z"]
            .map(|at| format!("{AFTER_PLAY_BACKUP_PREFIX}-{at}"));
        // Told by the name alone, as the folders on the way and the time in
        // the name of one on time may hold the same digits.
        let on_time = || {
            of_sort(&own, Sort::AfterPlay)
                .into_iter()
                .find(|backup| !ahead.iter().any(|name| backup.ends_with(name)))
        };
        for name in &ahead {
            laptop.play(&game, 5);
            hand_over(&laptop);
            let written = on_time().unwrap();
            let renamed = own.join(name);
            fs::rename(&written, &renamed).unwrap();
            let noted = fs::read_to_string(&record).unwrap().replace(
                written.file_name().unwrap().to_str().unwrap(),
                renamed.file_name().unwrap().to_str().unwrap(),
            );
            fs::write(&record, noted).unwrap();
        }
        // Back on time, the next one's name is the oldest, and it stays.
        laptop.play(&game, 5);
        hand_over(&laptop);
        let written = on_time().expect("the newest play stays");
        assert_eq!(of_sort(&own, Sort::AfterPlay).len(), SYNC_AFTER_PLAY_KEEP);
        let newest = read_manifest(&written).unwrap().backup_id;
        assert_eq!(list_pcs(&laptop.db).unwrap()[0].backup_id, newest);
    }

    #[test]
    fn merge_takes_play_handed_over() {
        let (laptop, desktop, _) = two_pcs();
        let game = laptop.game("Hades", None);
        laptop.play(&game, 30);
        publish(&laptop.db, &back_up(&laptop)).unwrap();
        let later = laptop.play(&game, 10);
        hand_over(&laptop);

        desktop.act();
        let summary = merge_backup(
            &desktop.db,
            &desktop.assets,
            &desktop.context,
            "laptop",
            &[link(&game)],
            false,
        )
        .unwrap();
        assert_eq!(summary.sessions_added, 2);
        assert_eq!(desktop.events(&later), laptop.events(&later));
    }

    #[test]
    fn noted_names_go_by_time() {
        let laptop = Pc::new("laptop");
        let record = laptop.context.app_dir.join(SYNC_PUBLISHED_FILE);
        let daily = format!("{AUTO_BACKUP_PREFIX}-20261211T090000000Z");
        let after = format!("{AFTER_PLAY_BACKUP_PREFIX}-20261211T170000000Z");
        let next = format!("{AUTO_BACKUP_PREFIX}-20261212T090000000Z");
        let note =
            |there: Vec<String>, name: &str| note_published(&record, "laptop", there, name, false);
        note(Vec::new(), &daily).unwrap();
        note(vec![daily.clone()], &after).unwrap();
        note(vec![daily.clone(), after.clone()], &next).unwrap();
        let noted: Published = serde_json::from_str(&fs::read_to_string(&record).unwrap()).unwrap();
        assert_eq!(noted.backups, [daily.clone(), after.clone(), next.clone()]);
        // One another copy put there, older by its time than one of this
        // copy's, but not older than every name kept, is still foreign.
        let foreign = format!("{AFTER_PLAY_BACKUP_PREFIX}-20261211T120000000Z");
        assert!(note(vec![daily, foreign, after], &next).is_err());
    }

    #[test]
    fn newest_backup_goes_by_ledger() {
        // Not by the clock in its name, which ran ahead.
        let (laptop, desktop, root) = two_pcs();
        let game = laptop.game("Hades", None);
        laptop.play(&game, 30);
        publish(&laptop.db, &back_up(&laptop)).unwrap();
        // The laptop's clock ran ahead when it wrote that one, and it noted
        // it under that name.
        let folder = root.join("laptop");
        let first = backups_in(&folder)[0].clone();
        let ahead = folder.join(format!("{AUTO_BACKUP_PREFIX}-29991231T000000000Z"));
        fs::rename(&first, &ahead).unwrap();
        let record = laptop
            .db
            .path()
            .unwrap()
            .with_file_name(SYNC_PUBLISHED_FILE);
        let noted = fs::read_to_string(&record).unwrap().replace(
            first.file_name().unwrap().to_str().unwrap(),
            ahead.file_name().unwrap().to_str().unwrap(),
        );
        fs::write(&record, noted).unwrap();
        laptop.play(&game, 10);
        let later = back_up(&laptop);
        publish(&laptop.db, &later).unwrap();
        let later_id = read_manifest(&later).unwrap().backup_id;

        desktop.act();
        let newest = || {
            let pcs = list_pcs(&desktop.db).unwrap();
            pcs.into_iter()
                .find(|pc| pc.device_id == "laptop")
                .unwrap()
                .backup_id
        };
        assert_eq!(newest(), later_id);
        assert_eq!(backups_in(&folder).last(), Some(&ahead));

        // Each manifest names the newest entry of each key's ledger, the one
        // written last at the end.
        let held = rusqlite::Connection::open(later.join(DATABASE_FILE)).unwrap();
        let heads = ledger::newest_entries(&held, "laptop").unwrap();
        assert_eq!(
            heads.last(),
            ledger::backup_head(&held, "laptop").unwrap().as_ref()
        );
        drop(held);
        assert_eq!(read_manifest(&later).unwrap().ledger_heads, Some(heads));
        // One of an older version names none and is read from its database.
        let manifests: Vec<(PathBuf, String)> = backups_in(&folder)
            .iter()
            .map(|backup| {
                let path = backup.join(BACKUP_MANIFEST_FILE);
                let text = fs::read_to_string(&path).unwrap();
                (path, text)
            })
            .collect();
        for (path, text) in &manifests {
            let mut manifest: serde_json::Value = serde_json::from_str(text).unwrap();
            manifest
                .as_object_mut()
                .unwrap()
                .remove("ledger_heads")
                .unwrap();
            fs::write(path, manifest.to_string()).unwrap();
        }
        assert_eq!(newest(), later_id);
        // With the entries named, the listing needs no database.
        for (path, text) in &manifests {
            fs::write(path, text).unwrap();
            fs::write(path.with_file_name(DATABASE_FILE), b"not a database").unwrap();
        }
        assert_eq!(newest(), later_id);
    }

    #[test]
    fn merged_pc_backups_come_in() {
        // Newer ones come in by themselves once the player merged the PC first.
        let (laptop, desktop, root) = two_pcs();
        let game = laptop.game("Hades", Some("1145360"));
        laptop.play(&game, 30);
        publish(&laptop.db, &back_up(&laptop)).unwrap();

        desktop.act();
        let due = || merge_due(&desktop.db, &desktop.assets, &desktop.context).unwrap();
        assert!(
            due().is_empty(),
            "the first backup of a PC waits for the player"
        );
        preview_merge(&desktop.db, &desktop.context, "laptop", false).unwrap();
        merge_backup(
            &desktop.db,
            &desktop.assets,
            &desktop.context,
            "laptop",
            &[link(&game)],
            false,
        )
        .unwrap();

        let second = laptop.play(&game, 45);
        publish(&laptop.db, &back_up(&laptop)).unwrap();
        desktop.act();
        let done = due();
        assert_eq!(done.len(), 1);
        assert_eq!((done[0].outcome, done[0].sessions_added), ("merged", 1));
        assert_eq!(desktop.events(&second), laptop.events(&second));
        assert!(due().is_empty(), "a merged backup is not merged again");

        // One that does not come in says so, and is tried again.
        laptop.play(&game, 10);
        let broken = back_up(&laptop);
        publish(&laptop.db, &broken).unwrap();
        let copied = root.join("laptop").join(broken.file_name().unwrap());
        let whole = fs::read(copied.join(DATABASE_FILE)).unwrap();
        fs::write(copied.join(DATABASE_FILE), b"half of a database").unwrap();
        desktop.act();
        assert_eq!(due()[0].outcome, "error");
        fs::write(copied.join(DATABASE_FILE), whole).unwrap();
        assert_eq!(due()[0].outcome, "merged");

        laptop.play(&game, 20);
        publish(&laptop.db, &back_up(&laptop)).unwrap();
        desktop.act();
        preview_merge(&desktop.db, &desktop.context, "laptop", false).unwrap();
        assert!(due().is_empty(), "an open preview keeps its backup");
        discard(&desktop.context, "laptop").unwrap();
        assert_eq!(due().len(), 1);

        // A copy a let-go left behind, as when another program held a file
        // in it, stops nothing.
        laptop.play(&game, 5);
        publish(&laptop.db, &back_up(&laptop)).unwrap();
        desktop.act();
        let left = staging_folder(&desktop.context, "laptop")
            .unwrap()
            .join("backup");
        fs::create_dir_all(&left).unwrap();
        fs::write(left.join(BACKUP_MANIFEST_FILE), b"{}").unwrap();
        assert_eq!(due()[0].outcome, "merged");

        // Nor does it stand in for the newest backup in a merge the player
        // starts.
        let third = laptop.play(&game, 5);
        publish(&laptop.db, &back_up(&laptop)).unwrap();
        desktop.act();
        fs::create_dir_all(&left).unwrap();
        fs::write(left.join(BACKUP_MANIFEST_FILE), b"{}").unwrap();
        let summary = merge_backup(
            &desktop.db,
            &desktop.assets,
            &desktop.context,
            "laptop",
            &[],
            false,
        )
        .unwrap();
        assert_eq!(summary.sessions_added, 1);
        assert_eq!(desktop.events(&third), laptop.events(&third));
    }

    #[test]
    fn new_pc_restores_from_folder() {
        // A new PC restores the backup of another PC from the sync folder.
        let (laptop, desktop, _) = two_pcs();
        let game = laptop.game("Hades", None);
        let first = laptop.play(&game, 30);
        publish(&laptop.db, &back_up(&laptop)).unwrap();

        desktop.act();
        let seen = inspect(&desktop.db, &desktop.context, "laptop").unwrap();
        assert_eq!((seen.sessions_count, seen.games_count), (1, 1));
        restore(
            &desktop.db,
            &desktop.assets,
            &desktop.context,
            "laptop",
            false,
            |import| import(),
        )
        .unwrap();
        let restored = sessions::list_all_sessions(&desktop.db).unwrap();
        assert!(restored.iter().any(|session| session.id == first));
        assert!(!staging_folder(&desktop.context, "laptop").unwrap().exists());
    }

    #[test]
    fn restore_reads_folder_first() {
        // With no inspection that staged it, a restore reads the folder,
        // which may be a slow share, before the import, which alone pauses
        // tracking.
        let (laptop, desktop, root) = two_pcs();
        let game = laptop.game("Hades", None);
        let first = laptop.play(&game, 30);
        publish(&laptop.db, &back_up(&laptop)).unwrap();

        desktop.act();
        restore(
            &desktop.db,
            &desktop.assets,
            &desktop.context,
            "laptop",
            false,
            |import| {
                fs::remove_dir_all(root.join("laptop")).unwrap();
                import()
            },
        )
        .unwrap();
        let restored = sessions::list_all_sessions(&desktop.db).unwrap();
        assert!(restored.iter().any(|session| session.id == first));
    }

    #[test]
    fn a_backup_still_syncing_waits() {
        let (laptop, desktop, root) = two_pcs();
        played(&laptop);
        let backup = back_up(&laptop);
        publish(&laptop.db, &backup).unwrap();
        let copied = root.join("laptop").join(backup.file_name().unwrap());
        fs::write(copied.join(DATABASE_FILE), b"half of a database").unwrap();

        desktop.act();
        let waiting = preview_merge(&desktop.db, &desktop.context, "laptop", false).unwrap_err();
        assert!(waiting.to_string().contains("still be syncing"));
        assert!(!staging_folder(&desktop.context, "laptop").unwrap().exists());

        // A backup of another backup version says so instead.
        let manifest = copied.join(BACKUP_MANIFEST_FILE);
        let text = fs::read_to_string(&manifest).unwrap();
        let newer = text.replace(
            &format!("\"backup_version\": {BACKUP_VERSION}"),
            "\"backup_version\": 99",
        );
        assert_ne!(newer, text);
        fs::write(&manifest, newer).unwrap();
        let other = preview_merge(&desktop.db, &desktop.context, "laptop", false).unwrap_err();
        assert!(
            other
                .to_string()
                .contains(concat!("Update Vaultime on this ", device!()))
        );

        // A manifest that came before its database waits too.
        fs::remove_file(copied.join(DATABASE_FILE)).unwrap();
        let waiting = preview_merge(&desktop.db, &desktop.context, "laptop", false).unwrap_err();
        assert!(waiting.to_string().contains("still be syncing"));
    }

    #[test]
    fn late_images_are_filled_in() {
        // A PC of its own, as the wait is kept by PC for the whole app.
        let garage = Pc::new("garage");
        let desktop = Pc::new("desktop");
        let shared = garage.context.app_dir.join("Dropbox");
        let root = sync_folder(&garage, &shared);
        sync_folder(&desktop, &shared);
        let game = played(&garage);
        art(&garage, &game, "cover.jpg", b"cover");
        let cached = garage.assets.cache_dir().join(&game).join("cover.jpg");
        crate::db::repo::game_assets::create_asset(
            &garage.db,
            &game,
            "cover",
            "user_picked",
            "/games/cover.jpg",
            Some(&cached.to_string_lossy()),
            Some("cover-hash"),
        )
        .unwrap();
        publish(&garage.db, &back_up(&garage)).unwrap();
        let image = fs::read_dir(root.join("garage").join(SYNC_ARTWORK_DIR))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let on_its_way = shared.join("on-its-way");
        fs::rename(&image, &on_its_way).unwrap();

        // The player's first merge goes without the cover.
        desktop.act();
        preview_merge(&desktop.db, &desktop.context, "garage", false).unwrap();
        merge_backup(
            &desktop.db,
            &desktop.assets,
            &desktop.context,
            "garage",
            &[link(&game)],
            false,
        )
        .unwrap();
        let cover = desktop.assets.cache_dir().join(&game).join("cover.jpg");
        assert!(!cover.exists());

        // It came, and the next backup of that PC brings it along.
        fs::rename(&on_its_way, &image).unwrap();
        garage.play(&game, 10);
        publish(&garage.db, &back_up(&garage)).unwrap();
        desktop.act();
        let done = merge_due(&desktop.db, &desktop.assets, &desktop.context).unwrap();
        assert_eq!(done[0].outcome, "merged");
        assert_eq!(fs::read(&cover).unwrap(), b"cover");

        // Without a newer backup, the next look brings it, and the library
        // reads again to show it.
        fs::remove_file(&cover).unwrap();
        // Not while macOS would ask for the folder from a Vaultime whose
        // window never showed.
        super::super::guarded::guard_for_test(&shared);
        assert_eq!(fill_in_images(&desktop.db, &desktop.assets), 0);
        super::super::guarded::note_window_shown();
        let revision = desktop.db.revision();
        assert_eq!(fill_in_images(&desktop.db, &desktop.assets), 1);
        assert_eq!(fs::read(&cover).unwrap(), b"cover");
        assert!(desktop.db.revision() > revision);
        assert_eq!(fill_in_images(&desktop.db, &desktop.assets), 0);
    }

    #[test]
    fn waits_awhile_for_syncing_images() {
        // A PC of its own, as the wait is kept by PC for the whole app.
        let attic = Pc::new("attic");
        let desktop = Pc::new("desktop");
        let shared = attic.context.app_dir.join("Dropbox");
        let root = sync_folder(&attic, &shared);
        sync_folder(&desktop, &shared);
        let game = played(&attic);
        art(&attic, &game, "cover.jpg", b"cover");
        publish(&attic.db, &back_up(&attic)).unwrap();
        let image = fs::read_dir(root.join("attic").join(SYNC_ARTWORK_DIR))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let on_its_way = shared.join("on-its-way");
        let wait = || wait_for_images(&desktop.db, "attic");

        desktop.act();
        fs::rename(&image, &on_its_way).unwrap();
        let waiting = wait().unwrap_err();
        assert!(waiting.to_string().contains("still be syncing"));
        // The player's merge goes without it.
        let preview = preview_merge(&desktop.db, &desktop.context, "attic", false).unwrap();
        assert_eq!(preview.new_sessions, 1);
        discard(&desktop.context, "attic").unwrap();
        fs::rename(&on_its_way, &image).unwrap();
        wait().unwrap();

        // A newer backup meanwhile makes the wait no longer, and one that
        // does not come in time is left out.
        fs::rename(&image, &on_its_way).unwrap();
        wait().unwrap_err();
        let until = IMAGES_AWAITED.lock().unwrap()["attic"];
        attic.act();
        attic.play(&game, 10);
        publish(&attic.db, &back_up(&attic)).unwrap();
        desktop.act();
        // Copied in again, but not here yet.
        fs::remove_file(&image).unwrap();
        wait().unwrap_err();
        assert_eq!(IMAGES_AWAITED.lock().unwrap()["attic"], until);
        *IMAGES_AWAITED.lock().unwrap().get_mut("attic").unwrap() = Instant::now();
        wait().unwrap();
    }

    #[test]
    fn folder_counts_only_own_pc() {
        // A PC folder counts only with backups of the PC it is named for.
        let (laptop, desktop, root) = two_pcs();
        played(&laptop);
        let backup = back_up(&laptop);
        publish(&laptop.db, &backup).unwrap();
        fs::rename(root.join("laptop"), root.join("tablet")).unwrap();

        desktop.act();
        assert!(list_pcs(&desktop.db).unwrap().is_empty());
        assert!(preview_merge(&desktop.db, &desktop.context, "../laptop", false).is_err());
    }

    #[test]
    fn pick_copies_backup_right_away() {
        // The player picks a sync folder.
        let laptop = Pc::new("laptop");
        let root = sync_folder(&laptop, &laptop.context.app_dir.join("Dropbox"));
        played(&laptop);
        let first = auto::back_up_to_sync_folder(&laptop.db, &laptop.assets, &laptop.context)
            .unwrap()
            .unwrap();
        assert_eq!(backups_in(&root.join("laptop")).len(), 1);

        // Picked again with nothing new, the same backup goes in.
        let again = auto::back_up_to_sync_folder(&laptop.db, &laptop.assets, &laptop.context)
            .unwrap()
            .unwrap();
        assert_eq!(again, first);
        let daily = fs::read_dir(first.parent().unwrap()).unwrap().count();
        assert_eq!(daily, 1, "no second daily backup");
    }

    #[test]
    fn pc_without_play_stays_out() {
        // It holds a game but recorded no play.
        let laptop = Pc::new("laptop");
        let root = sync_folder(&laptop, &laptop.context.app_dir.join("Dropbox"));
        laptop.game("Hades", None);
        publish(&laptop.db, &back_up(&laptop)).unwrap();
        assert!(!root.join("laptop").exists());
    }

    #[test]
    fn failed_copy_shows_on_page() {
        // Its problem stays for the page until a copy gets through.
        let laptop = Pc::new("laptop");
        let root = sync_folder(&laptop, &laptop.context.app_dir.join("Dropbox"));
        played(&laptop);
        let backup = back_up(&laptop);
        // A file where this PC's folder goes, so nothing can be copied in.
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("laptop"), b"in the way").unwrap();
        assert!(publish(&laptop.db, &backup).is_err());
        let problem = publish_problem(&laptop.db).unwrap();
        assert!(
            problem.starts_with(concat!("The newest backup of this ", device!())),
            "{problem}"
        );

        fs::remove_file(root.join("laptop")).unwrap();
        publish(&laptop.db, &backup).unwrap();
        assert_eq!(publish_problem(&laptop.db), None);
    }

    #[test]
    fn other_copy_stops_until_picked() {
        // Another copy of Vaultime runs as this PC in the same sync folder.
        let laptop = Pc::new("laptop");
        let root = sync_folder(&laptop, &laptop.context.app_dir.join("Dropbox"));
        played(&laptop);
        let own = root.join("laptop");
        // One an earlier version put there counts as this copy's.
        let earlier = back_up(&laptop);
        fs::create_dir_all(&own).unwrap();
        copy_dir(&earlier, &own.join("vaultime-auto-20260101T000000000Z"));
        publish(&laptop.db, &back_up(&laptop)).unwrap();

        // Another copy, as after the data folder was copied, put one there.
        let theirs = own.join("vaultime-auto-29991231T000000000Z");
        copy_dir(&earlier, &theirs);
        let backup = back_up(&laptop);
        let refused = publish(&laptop.db, &backup).unwrap_err();
        assert!(
            refused.to_string().contains("did not put there"),
            "{refused}"
        );
        assert!(!own.join(backup.file_name().unwrap()).exists());
        assert!(theirs.exists(), "what the other copy put there stays");
        let problem = publish_problem(&laptop.db).unwrap();
        assert!(problem.contains("Pick the folder again"), "{problem}");

        take_and_publish(&laptop.db, &backup).unwrap();
        assert!(own.join(backup.file_name().unwrap()).is_dir());
        assert_eq!(publish_problem(&laptop.db), None);
        publish(&laptop.db, &back_up(&laptop)).unwrap();
    }

    #[test]
    fn sync_service_leftovers_stop_nothing() {
        // A sync service brings a deleted backup back or keeps a conflicted copy.
        let laptop = Pc::new("laptop");
        let root = sync_folder(&laptop, &laptop.context.app_dir.join("Dropbox"));
        played(&laptop);
        let own = root.join("laptop");
        let first = back_up(&laptop);
        publish(&laptop.db, &first).unwrap();
        let name = first.file_name().unwrap().to_string_lossy().into_owned();
        let saved = laptop.context.app_dir.join("saved");
        copy_dir(&own.join(&name), &saved);
        // Deleted, and one more copy in since.
        for _ in 0..=SYNC_BACKUP_KEEP {
            publish(&laptop.db, &back_up(&laptop)).unwrap();
        }
        assert!(!own.join(&name).exists());
        let record = laptop
            .db
            .path()
            .unwrap()
            .with_file_name(SYNC_PUBLISHED_FILE);
        let noted: Published = serde_json::from_str(&fs::read_to_string(record).unwrap()).unwrap();
        assert!(
            noted.backups.len() <= SYNC_BACKUP_KEEP + 1,
            "{:?}",
            noted.backups
        );

        // A sync service brings the deleted one back, and keeps a copy of it
        // under another name.
        copy_dir(&saved, &own.join(&name));
        let conflict = own.join(format!("{name} (conflicted copy)"));
        copy_dir(&saved, &conflict);
        publish(&laptop.db, &back_up(&laptop)).unwrap();
        assert_eq!(backups_in(&own).len(), SYNC_BACKUP_KEEP);
        assert!(!own.join(&name).exists());
        assert!(!conflict.exists());
    }

    /// Makes `link` lead to the folder `target`, as a junction on Windows,
    /// which needs no rights there.
    fn link_folder(target: &Path, link: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        #[cfg(windows)]
        assert!(
            std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()
                .unwrap()
                .status
                .success()
        );
    }

    #[test]
    fn links_never_written_through() {
        // Links in the sync folder that lead elsewhere.
        let laptop = Pc::new("laptop");
        let root = sync_folder(&laptop, &laptop.context.app_dir.join("Dropbox"));
        let game = played(&laptop);
        art(&laptop, &game, "cover.jpg", b"cover");
        let elsewhere = laptop.context.app_dir.join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        fs::write(elsewhere.join("keep.txt"), b"keep").unwrap();
        let untouched = || {
            let names: Vec<_> = fs::read_dir(&elsewhere)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            assert_eq!(names, ["keep.txt"]);
        };
        let own = root.join("laptop");
        fs::create_dir_all(&root).unwrap();

        // This PC's folder, then its images, lead elsewhere.
        link_folder(&elsewhere, &own);
        let refused = publish(&laptop.db, &back_up(&laptop)).unwrap_err();
        assert!(refused.to_string().contains("link"), "{refused}");
        untouched();
        remove(&own);
        fs::create_dir_all(&own).unwrap();
        let images = own.join(SYNC_ARTWORK_DIR);
        link_folder(&elsewhere, &images);
        assert!(publish(&laptop.db, &back_up(&laptop)).is_err());
        untouched();
        remove(&images);

        // A backup there that leads elsewhere is replaced by the backup.
        let backup = back_up(&laptop);
        let target = own.join(backup.file_name().unwrap());
        link_folder(&elsewhere, &target);
        publish(&laptop.db, &backup).unwrap();
        assert!(!is_link(&target));
        assert!(target.join(BACKUP_MANIFEST_FILE).is_file());
        untouched();
    }

    fn copy_dir(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for entry in fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_file() {
                fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
            }
        }
    }

    #[test]
    fn away_sync_folder_says_so() {
        let laptop = Pc::new("laptop");
        let picked = laptop.context.app_dir.join("Dropbox");
        sync_folder(&laptop, &picked);
        assert_eq!(
            reading_problem(&laptop.db),
            None,
            "a folder without backups yet reads"
        );
        fs::remove_dir_all(&picked).unwrap();
        let away = reading_problem(&laptop.db).unwrap();
        assert!(away.contains("not there right now"), "{away}");
    }

    #[test]
    fn away_sync_folder_stays_away() {
        // A copy never makes a picked sync folder that is not there.
        let laptop = Pc::new("laptop");
        let away = laptop.context.app_dir.join("nas");
        settings::set_setting(&laptop.db, SYNC_FOLDER_SETTING, &away.to_string_lossy()).unwrap();
        let backup = back_up(&laptop);
        assert!(publish(&laptop.db, &backup).is_err());
        assert!(!away.exists());
    }
}
