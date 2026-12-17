// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Merging the sessions of another PC from one of its backups.
//!
//! Sessions come over byte for byte, rows and events as that PC wrote them.
//! Nothing is hashed, pointed or signed again, since the game and the PC a
//! session belongs to are part of its hashed history. Before this PC takes a
//! session in, it checks it the way the other PC sees it, inside the backup
//! and against that PC's ledger. Only then does this PC's own ledger vouch
//! for it. A session that fails comes in unvouched and shows Suspicious, as
//! it does there, so nothing is laundered. A session still running there
//! comes in open, counts up to its last event and takes its end from a
//! later merge. Sessions of this PC are never taken from a backup, sessions
//! removed here never come back, and a session that grew there replaces the
//! copy here only when that copy is the start of it.
//! Games that come along are never tracked here. Each can be linked to a
//! game of this PC, which it then counts as. A game that counts as another
//! one on its PC, like a second install there, follows that game here, and
//! a phone game follows the first game of other devices of its app.
//!
//! The other PC's keys are the ones its ledgers name. This PC trusts them
//! when it has never seen that PC, the way any new PC is taken at its word,
//! and records that in its own ledger. Later, a key that newly claims to be
//! that PC counts only once the player vouches for it, so a backup changed
//! elsewhere cannot bring a ledger of its own to vouch for made up sessions.
//! See `ledger::Trust` for whose keys count for which session. A backup
//! holds only the database parts this version creates, so the copy takes
//! exactly the rows its check saw.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};

use chrono::{DateTime, Utc};
use log::warn;
use rusqlite::Connection;
#[cfg(test)]
use rusqlite::params;
use serde::{Deserialize, Serialize};

use super::cloud_merge::automatic_choices;
use super::files::{extract_archive, holds_archive};
use super::manifest::not_a_backup;
use super::packed::is_backup_file;
use super::{
    BACKUP_MANIFEST_FILE, LocalBackupManifest, MERGE_STAGING_PREFIX, auto, cleanup_staging_dir,
    create_dir, intact_artwork, load_and_validate_manifest, open_staged_database,
    resolve_backup_dir, table_columns,
};
use crate::AppContext;
use crate::assets::AssetManager;
use crate::constants::{ASSET_CACHE_DIR, DATABASE_FILE};
use crate::db::connection::Database;
use crate::db::models::Session;
#[cfg(test)]
use crate::db::repo::map_db;
#[cfg(test)]
use crate::db::repo::sessions::row_to_session;
use crate::db::repo::settings;
use crate::db::repo::{choices, games};
use crate::error::{Result, VaultimeError};
#[cfg(test)]
use crate::integrity;
use crate::integrity::ledger;
use crate::playtime::slices;

mod copy;
mod linking;
mod merged;
mod plan;

use copy::copy_annotations;
use copy::copy_from;
use copy::copy_in;
use copy::copy_relayed_ledgers;
use copy::{CopiedArt, Replaced, replace_stand_ins};
use copy::{carry_covers, copy_artwork};
pub(in crate::backup) use copy::{copy_notes, copy_statuses};
use linking::{chosen_links, take_links};
pub(in crate::backup) use linking::{take_made, take_removals};
pub use merged::SharedPlay;
#[cfg(test)]
use merged::merged_heads;
pub(crate) use merged::{
    BeforeRestore, Restored, after_restore, left_open_elsewhere, merged, shared_play,
};
use plan::plan;

/// The schema name a backup is attached under while it is copied.
const SOURCE: &str = "merge_source";
/// Where a backup file is unpacked in the folder of a staged backup.
const UNPACKED: &str = "unpacked";

/// Why an automatic merge leaves a backup to the player: a key this device
/// does not trust.
pub(crate) const NEW_KEY: &str = "new_key";
/// The same for sessions that fail their check.
pub(crate) const FAILING: &str = "failing";

/// How many merges took sessions in since Vaultime started, by database, so
/// a backup that waited for the player before is tried again, as that may
/// have let it in.
static MERGES: LazyLock<Mutex<HashMap<PathBuf, u64>>> = LazyLock::new(Mutex::default);

/// Counts a merge or a restore that took sessions into `db`, after which a
/// backup that waited may come in, see `Retry`.
pub(crate) fn took_in(db: &Database) {
    *MERGES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(db_key(db))
        .or_default() += 1;
}

/// The key of `db` in what automatic merges keep while Vaultime runs. Tests
/// open many databases at once, the app one.
pub(crate) fn db_key(db: &Database) -> PathBuf {
    db.path().map_or_default(Path::to_path_buf)
}

/// Where `db` stood before an automatic merge tried a backup: the merges
/// that took sessions in and the keys of other devices it trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Standing {
    merges: u64,
    trusted: usize,
}

impl Standing {
    pub(crate) fn of(db: &Database) -> Self {
        let merges = MERGES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&db_key(db))
            .copied()
            .unwrap_or(0);
        Self {
            merges,
            // A ledger that does not read counts as a change.
            trusted: db.with_conn(ledger::trusted_count).unwrap_or(usize::MAX),
        }
    }
}

/// What an automatic merge waits for before it tries a backup again that
/// did not come in whole, short of a newer backup, which is another one
/// anyway.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Retry {
    /// Another merge that took sessions in since this many.
    merges: Option<u64>,
    /// Another key this device trusts since this many.
    trusted: Option<usize>,
    /// The time a session it left out for its own device's backup stops
    /// waiting.
    until: Option<DateTime<Utc>>,
}

impl Retry {
    /// For a backup of `device` an automatic merge into `db` tried from
    /// `before` with `outcome`: one with a new key waits for this device to
    /// trust another key, one with sessions that fail their check also for
    /// another merge that took sessions in, one that merged without the
    /// sessions it left out for their own device's backup for another merge
    /// or the first of them to stop waiting, and one refused for what it
    /// holds for a newer backup. None for one that merged whole or failed in
    /// a way the next try may not.
    pub(crate) fn after(
        db: &Database,
        device: &str,
        before: Standing,
        outcome: std::result::Result<
            &std::result::Result<MergeSummary, &'static str>,
            &VaultimeError,
        >,
    ) -> Option<Self> {
        let never = Self {
            merges: None,
            trusted: None,
            until: None,
        };
        match outcome {
            // That merge took sessions in itself.
            Ok(Ok(_)) => merged::waits_until(db, device).map(|until| Self {
                merges: Some(Standing::of(db).merges),
                until: Some(until),
                ..never
            }),
            Ok(Err(NEW_KEY)) => Some(Self {
                trusted: Some(before.trusted),
                ..never
            }),
            Ok(Err(_)) => Some(Self {
                merges: Some(before.merges),
                trusted: Some(before.trusted),
                ..never
            }),
            Err(VaultimeError::Refused(_)) => Some(never),
            Err(_) => None,
        }
    }

    /// Whether what it waits for moved in `db`.
    pub(crate) fn due(&self, db: &Database) -> bool {
        let now = Standing::of(db);
        self.merges.is_some_and(|merges| merges != now.merges)
            || self.trusted.is_some_and(|trusted| trusted != now.trusted)
            || self.until.is_some_and(|until| until <= Utc::now())
    }
}

/// A game that comes with the merged sessions.
#[derive(Debug, Clone, Default, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct MergeGame {
    pub game_id: String,
    pub title: String,
    pub launcher_source: Option<String>,
    /// Sessions of it that come in.
    pub sessions: usize,
    pub runtime_ms: i64,
    /// The game of this PC it most likely is.
    pub suggested_game_id: Option<String>,
    /// Why: `launcher` for the same launcher and launcher id, `title` for
    /// the same title.
    #[cfg_attr(test, ts(type = r#""launcher" | "title" | null"#))]
    pub suggested_because: Option<String>,
    /// The game it counts as on its PC, like the Steam copy for a copy from
    /// another launcher there, when that game comes along too or is here
    /// already. It then counts as whatever that game counts as here, and
    /// needs no choice of its own.
    pub counts_as: Option<String>,
    pub counts_as_title: Option<String>,
    /// Whether `counts_as` is another device's game of the same Android
    /// app, rather than the game it counts as on its PC.
    pub same_app: bool,
    /// Whether it is hidden there, or the game it counts as or most likely
    /// is, there or here, so the preview names it only in a count, as the
    /// library leaves hidden games out, see `linking::mark_hidden`. Its
    /// `title` and `counts_as_title` are then blank.
    pub hidden: bool,
}

/// A session that stays as it is here.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct MergeConflict {
    pub session_id: String,
    pub game_title: String,
    pub started_at_wall: String,
    /// `changed_on_both` when both copies went on differently,
    /// `update_fails_check` when the copy in the backup grew but fails its
    /// check.
    #[cfg_attr(test, ts(type = r#""changed_on_both" | "update_fails_check""#))]
    pub reason: String,
}

/// What a merge would bring in, without changing anything.
#[derive(Debug, Clone, Default, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct MergePreview {
    pub backup_path: String,
    pub backup_created_at: String,
    pub device_id: String,
    pub device_name: Option<String>,
    /// Sessions that are not here yet.
    pub new_sessions: usize,
    /// Copies of a phone's play here that come in, which count once with
    /// the copies here, see `usage::copies::Rank`.
    pub copies_here: usize,
    /// Sessions here that went on there.
    pub grown_sessions: usize,
    pub already_here: usize,
    /// Sessions that went on further here than in the backup.
    pub newer_here: usize,
    pub removed_here: usize,
    pub running_there: usize,
    /// Sessions that come in without this PC vouching for them, as they fail
    /// their check there too. They show Suspicious.
    pub failing: usize,
    /// Whether the backup holds a ledger that claims to be its PC but signs
    /// with a key this PC does not trust for it. Its pins count only when
    /// the player vouches for them.
    pub unknown_keys: bool,
    /// Whether this PC has never seen the backup's PC, so its ledgers are
    /// taken at their word.
    pub first_merge: bool,
    /// Set when this PC knew the backup's PC only from sessions that came
    /// through others, so its ledgers are taken at their word for the keys
    /// it registered with the cloud.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub known_through_others: Option<bool>,
    /// Set when the player vouched for keys of the backup's PC this PC does
    /// not trust yet, which the merge records even with nothing new.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub vouches_keys: Option<bool>,
    /// Set when merging makes this PC trust keys of the backup's PC it does
    /// not trust yet, as on a first merge, which a merge the player starts
    /// records even with nothing new, so its newer backups come in by
    /// themselves.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub records_trust: Option<bool>,
    /// Sessions here that came in unvouched before and pass their check
    /// now, so this PC vouches for them.
    pub vouched_now: usize,
    /// Sessions this PC recorded before it was set up again that fail their
    /// check there, so they stay out.
    pub own_failing: usize,
    /// Sessions added by hand here that overlap sessions that come in. They
    /// may be the same play.
    pub overlapping_manual: usize,
    pub conflicts: Vec<MergeConflict>,
    pub games: Vec<MergeGame>,
}

/// What the player chose for a game that comes along.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct GameChoice {
    pub game_id: String,
    /// The game of this PC it counts as, or none to keep it on its own.
    pub linked_game_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct MergeSummary {
    pub device_id: String,
    pub device_name: Option<String>,
    pub sessions_added: usize,
    pub sessions_grown: usize,
    /// Sessions here this PC vouches for now.
    pub sessions_vouched: usize,
    pub failing: usize,
    pub games_added: usize,
    pub games_linked: usize,
    /// The backup saved just before, which a restore can go back to.
    pub safety_backup_path: Option<String>,
    /// Set when this PC trusts keys of the backup's PC now that the player
    /// vouched for.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub trusted_new_keys: Option<bool>,
}

enum Take {
    New,
    Grown {
        from_sequence: i64,
    },
    /// Here already as it is there, and vouched for now.
    Vouch,
}

/// The hash of each event of a session, in order.
type Hashes = Vec<Option<String>>;

/// A session in the backup with the hash of each of its events.
type Candidate = (Session, Hashes);

/// The sessions to take in, and those that stay as they are here with why.
type Sorted = (Vec<(Session, Take, Hashes)>, Vec<(Session, &'static str)>);

struct Planned {
    session: Session,
    take: Take,
    vouched: bool,
    /// The events its check saw. What is copied in has to match them.
    hashes: Hashes,
}

struct Plan {
    preview: MergePreview,
    sessions: Vec<Planned>,
    new_games: HashSet<String>,
    trust: ledger::Trust,
    /// The newest entry of the backup's ledger, noted once it is merged.
    head: Option<ledger::Head>,
    /// The newest entry the backup holds of each key that counts for it.
    key_entries: Vec<ledger::Head>,
    /// The sessions an automatic merge leaves out for their own device's
    /// backup, with until when each waits.
    left_out: BTreeMap<String, String>,
    /// Games here that count as a phone game that comes in from now on,
    /// each with it, see `linking::app_targets`.
    moved: Vec<(String, String)>,
    /// The ledgers of other devices the backup holds, taken in with their
    /// play, see `ledger::relayed_keys`.
    relayed_keys: HashSet<String>,
    /// The open sessions of a phone's usage read that a restore brought
    /// back on their device, as the backup's ledgers show, see
    /// `merged::Merged::left_open`.
    left_open: BTreeSet<String>,
}

/// A backup copied into a folder of this app and opened there, migrated to
/// this version's schema. The backup itself stays untouched.
struct Staged {
    dir: PathBuf,
    db: Option<Database>,
    db_path: PathBuf,
    /// The backup folder or file as the player picked it.
    path: PathBuf,
    /// The backup folder, unpacked into `dir` for a backup file.
    backup_dir: PathBuf,
    manifest: LocalBackupManifest,
    artwork: Vec<String>,
}

impl Staged {
    fn open(app_context: &AppContext, backup_path: &Path) -> Result<Self> {
        let dir = app_context
            .app_dir
            .join(format!("{MERGE_STAGING_PREFIX}{}", uuid::Uuid::new_v4()));
        create_dir(&dir)?;
        // A backup file, as a phone saves one, is unpacked into the folder.
        let read = if is_backup_file(backup_path) {
            unpack(backup_path, &dir.join(UNPACKED))
        } else {
            resolve_backup_dir(backup_path)
        }
        .and_then(|backup_dir| {
            let (manifest, artwork) = load_and_validate_manifest(&backup_dir)?;
            Ok((backup_dir, manifest, artwork))
        });
        let (backup_dir, manifest, artwork) = match read {
            Ok(read) => read,
            Err(error) => {
                cleanup_staging_dir(&dir);
                return Err(error);
            }
        };
        let db_path = dir.join(DATABASE_FILE);
        // The folder goes again when this is dropped, also after a failure.
        let mut staged = Self {
            dir,
            db: None,
            db_path,
            path: backup_path.to_path_buf(),
            backup_dir,
            manifest,
            artwork,
        };
        fs::copy(staged.backup_dir.join(DATABASE_FILE), &staged.db_path).map_err(|error| {
            VaultimeError::Backup(format!("failed to stage the backup database: {error}"))
        })?;
        let older = choices::predates(&staged.db_path);
        staged.db = Some(open_staged_database(
            &staged.db_path,
            &staged.manifest.source_device_id,
        )?);
        if older {
            staged.db()?.with_conn(choices::forget_before)?;
        }
        Ok(staged)
    }

    fn db(&self) -> Result<&Database> {
        self.db
            .as_ref()
            .ok_or_else(|| VaultimeError::Backup("the staged backup is closed".into()))
    }

    fn close(&mut self) {
        self.db = None;
    }
}

/// Unpacks the backup file at `path` into `into`, and says where the backup
/// starts there: the folder itself, or the one folder in it, as a system
/// zips a backup folder with its name.
fn unpack(path: &Path, into: &Path) -> Result<PathBuf> {
    if !holds_archive(path)? {
        return Err(not_a_backup());
    }
    create_dir(into)?;
    extract_archive(path, into)?;
    if into.join(BACKUP_MANIFEST_FILE).is_file() {
        return Ok(into.to_path_buf());
    }
    let entries: Vec<_> = fs::read_dir(into).into_iter().flatten().flatten().collect();
    Ok(match entries.as_slice() {
        [only] if only.path().is_dir() => only.path(),
        _ => into.to_path_buf(),
    })
}

impl Drop for Staged {
    fn drop(&mut self) {
        self.db = None;
        cleanup_staging_dir(&self.dir);
    }
}

/// What merging the backup at `backup_path` would bring in.
pub fn preview(
    db: &Database,
    app_context: &AppContext,
    backup_path: &Path,
    trust_new_keys: bool,
) -> Result<MergePreview> {
    let staged = Staged::open(app_context, backup_path)?;
    Ok(plan(db, &staged, trust_new_keys, None, false)?.preview)
}

/// `preview` for a backup from the cloud. `registered` are the keys its PC
/// registered with the server, the only ones a first merge takes at their
/// word.
pub(crate) fn preview_from_cloud(
    db: &Database,
    app_context: &AppContext,
    backup_path: &Path,
    trust_new_keys: bool,
    registered: &HashSet<String>,
) -> Result<MergePreview> {
    let staged = Staged::open(app_context, backup_path)?;
    Ok(plan(db, &staged, trust_new_keys, Some(registered), false)?.preview)
}

/// Merges the backup at `backup_path`, with the player's choice for each
/// game that comes along. With `trust_new_keys`, the player vouches that new
/// keys claiming the backup's PC are its own. Saves a backup of this PC
/// first, so it refuses while rows of this PC's library point at nothing,
/// see `db::dangling::ensure_none`.
pub fn apply(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    backup_path: &Path,
    choices: &[GameChoice],
    trust_new_keys: bool,
) -> Result<MergeSummary> {
    apply_via(
        db,
        asset_manager,
        app_context,
        backup_path,
        choices,
        trust_new_keys,
        Via::File,
    )
}

/// Puts artwork files of a backup in its folder, which lists them only
/// until then: the folder and the paths in it.
pub(crate) type FetchArtwork<'a> = &'a dyn Fn(&Path, &[String]) -> Result<()>;

/// What a merge of a backup from the cloud has besides the backup.
#[derive(Clone, Copy)]
pub(crate) struct FromCloud<'a> {
    /// The server's id of the backup.
    pub(crate) backup_id: &'a str,
    /// The keys its PC registered with the server, as in `preview_from_cloud`.
    pub(crate) registered: &'a HashSet<String>,
    /// Fetches the images the backup came without.
    pub(crate) fetch_artwork: FetchArtwork<'a>,
}

/// The way a backup came, which its merge notes, so the next one that way
/// counts as newer only when it is another backup.
#[derive(Clone, Copy)]
pub(crate) enum Via<'a> {
    /// A backup the player picked.
    File,
    /// The sync folder.
    Folder,
    /// A paired device handed it over.
    Paired,
    Cloud(FromCloud<'a>),
}

impl<'a> Via<'a> {
    fn cloud(&self) -> Option<FromCloud<'a>> {
        match self {
            Self::Cloud(cloud) => Some(*cloud),
            _ => None,
        }
    }
}

/// `apply` for a backup from the cloud.
pub(crate) fn apply_from_cloud(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    backup_path: &Path,
    choices: &[GameChoice],
    trust_new_keys: bool,
    cloud: FromCloud,
) -> Result<MergeSummary> {
    apply_via(
        db,
        asset_manager,
        app_context,
        backup_path,
        choices,
        trust_new_keys,
        Via::Cloud(cloud),
    )
}

/// `apply` for a backup that came `via` that way.
pub(crate) fn apply_via(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    backup_path: &Path,
    choices: &[GameChoice],
    trust_new_keys: bool,
    via: Via,
) -> Result<MergeSummary> {
    // Its backup before, which undoes it, would hold rows that point at
    // nothing. The player's step read the key first, which tried to fill
    // them again.
    crate::db::dangling::ensure_none(db)?;
    // A restore swaps the database, which a merge must not plan on before
    // and copy into after.
    let ledger = crate::backup::ledger_moves(db);
    let mut staged = Staged::open(app_context, backup_path)?;
    let registered = via.cloud().map(|cloud| cloud.registered);
    let plan = plan(db, &staged, trust_new_keys, registered, false)?;
    apply_planned(
        db,
        ledger,
        asset_manager,
        app_context,
        &mut staged,
        &plan,
        choices,
        via,
        true,
    )
}

/// Merges the backup at `backup_path` without the player, or says why it
/// waits for them: `new_key` when it brings keys only the player can vouch
/// for, `failing` when sessions in it fail their check. A session that came
/// through it from a device this one trusts and lacks that device's own
/// pins stays out a while, see `plan`. A new game links only as
/// `automatic_choices` says. One staged copy and one plan serve both
/// the check and the merge.
pub(crate) fn apply_by_itself(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    backup_path: &Path,
    cloud: Option<FromCloud>,
) -> Result<std::result::Result<MergeSummary, &'static str>> {
    let via = cloud.map_or(Via::File, Via::Cloud);
    apply_by_itself_via(db, asset_manager, app_context, backup_path, via)
}

/// `apply_by_itself` for a backup that came `via` that way.
pub(crate) fn apply_by_itself_via(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    backup_path: &Path,
    via: Via,
) -> Result<std::result::Result<MergeSummary, &'static str>> {
    // What a merge takes in it vouches for with this device's key, which
    // has to be one the next start still has, with no pin owed.
    crate::integrity::ledger::ensure_shareable()?;
    let ledger = crate::backup::ledger_moves(db);
    let mut staged = Staged::open(app_context, backup_path)?;
    let plan = plan(
        db,
        &staged,
        false,
        via.cloud().map(|cloud| cloud.registered),
        true,
    )?;
    merged::note_left_out(db, &plan)?;
    if plan.preview.unknown_keys {
        return Ok(Err(NEW_KEY));
    }
    if plan.preview.failing > 0 || plan.preview.own_failing > 0 {
        return Ok(Err(FAILING));
    }
    let choices = automatic_choices(&plan.preview);
    apply_planned(
        db,
        ledger,
        asset_manager,
        app_context,
        &mut staged,
        &plan,
        &choices,
        via,
        false,
    )
    .map(Ok)
}

/// Takes in what every merge brings besides sessions: the ledgers of other
/// devices, see `copy_relayed_ledgers`, with `stand_ins` the rows of the
/// stand-ins here that the backup of `source` holds, see
/// `replace_stand_ins`, the links, see `take_links`, and the choices of
/// games, see `choices::take_in`. Returns the games whose play is worked out
/// again, those shown for links that changed, for stand-ins replaced and
/// for games whose switch to step aside changed, and the artwork of those.
fn take_besides_sessions(
    conn: &rusqlite::Connection,
    plan: &Plan,
    source: &str,
    stand_ins: bool,
    asset_manager: &AssetManager,
) -> Result<(Vec<String>, CopiedArt)> {
    copy_relayed_ledgers(conn, &plan.relayed_keys)?;
    let replaced = if stand_ins {
        replace_stand_ins(conn, source, asset_manager)?
    } else {
        Replaced::default()
    };
    let mut changed = take_links(conn)?;
    for game in &replaced.games {
        changed.push(games::shown_id(conn, game)?);
    }
    // After the links, which the rows show the choices by.
    choices::take_in(conn, SOURCE)?;
    choices::keep_real_titles(conn, &replaced.titles)?;
    for game in choices::show_all(conn)? {
        changed.push(games::shown_id(conn, &game)?);
    }
    changed.sort();
    changed.dedup();
    Ok((changed, replaced.art))
}

/// Copies the artwork files of `rows` from `staged` into this PC's cache,
/// those a backup that came `via` the cloud only lists fetched first
/// without `ledger`, the lock of `ledger_moves`, which it returns held.
fn bring_artwork<'db>(
    db: &'db Database,
    ledger: super::LedgerMoves<'db>,
    staged: &mut Staged,
    via: &Via,
    asset_manager: &AssetManager,
    rows: &[(String, String)],
) -> super::LedgerMoves<'db> {
    // The images download without the lock. Should a restore come
    // meanwhile, those of games it took away go at the next start.
    let ledger = match via.cloud() {
        Some(cloud) if !rows.is_empty() => {
            drop(ledger);
            fetch_missing_artwork(staged, rows, cloud.fetch_artwork);
            crate::backup::ledger_moves(db)
        }
        _ => ledger,
    };
    copy_artwork(staged, asset_manager, rows);
    ledger
}

/// Merges what `plan` takes in from `staged`, with `choices` for the games
/// that come along, as it came `via`, which fetches the artwork a backup from
/// the cloud only lists. `ledger` is the lock of `ledger_moves`, which the
/// downloads go without. `by_player` when the player started the merge, so
/// the links of `choices` are theirs.
#[expect(clippy::too_many_arguments)]
fn apply_planned<'db>(
    db: &'db Database,
    ledger: super::LedgerMoves<'db>,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    staged: &mut Staged,
    plan: &Plan,
    choices: &[GameChoice],
    via: Via,
    by_player: bool,
) -> Result<MergeSummary> {
    let (links, player_linked) = chosen_links(db, plan, choices)?;
    let source = staged.manifest.source_device_id.clone();
    let mut summary = MergeSummary {
        device_id: source.clone(),
        device_name: plan.preview.device_name.clone(),
        sessions_added: 0,
        sessions_grown: 0,
        sessions_vouched: 0,
        failing: plan
            .sessions
            .iter()
            .filter(|planned| !planned.vouched)
            .count(),
        games_added: plan.new_games.len(),
        games_linked: links.len(),
        safety_backup_path: None,
        trusted_new_keys: None,
    };
    // The staged copy is attached for copying, so its own connection closes.
    if plan.sessions.is_empty() {
        staged.close();
        // Keys the player vouched for, or took at their word by starting the
        // merge, count with nothing to take in, so the PC's next backups come
        // in by themselves.
        let trusts = plan.trust.vouches_new_keys() || (by_player && plan.trust.adds_keys());
        // Rows of stand-ins come only from a PC whose keys count here and
        // wrote the backup's newest ledger entry, as a game comes only with
        // play this merge takes in, so neither a first merge nobody vouched
        // for nor a backup under a key nobody trusts brings any.
        let stand_ins = (trusts || !plan.trust.adds_keys())
            && plan
                .head
                .as_ref()
                .is_some_and(|head| plan.trust.source_keys().contains(&head.key));
        let art = copy_from(db, &staged.db_path, |conn| {
            copy_annotations(conn)?;
            let (relinked, art) =
                take_besides_sessions(conn, plan, &source, stand_ins, asset_manager)?;
            if trusts {
                plan.trust.record(conn, false)?;
            }
            // An automatic first merge that brings no session notes no trust
            // and no backup, so the PC stays unmerged and its next backup
            // waits for the player instead of coming in by itself with keys
            // nobody looked at.
            if trusts || !plan.trust.first_merge() {
                merged::remember(conn, plan, &via, &staged.manifest)?;
            }
            rebuild_slices(conn, plan, &[], &relinked)?;
            Ok(art)
        })?;
        db.ask_look();
        carry_covers(&art.carried);
        drop(bring_artwork(
            db,
            ledger,
            staged,
            &via,
            asset_manager,
            &art.rows,
        ));
        if trusts {
            summary.trusted_new_keys = Some(true);
        }
        return Ok(summary);
    }
    summary.safety_backup_path =
        Some(auto::back_up_before_merge(db, asset_manager, app_context)?.backup_path);
    staged.close();
    let art = copy_from(db, &staged.db_path, |conn| {
        // Read before the copy changes them.
        let now_ms = chrono::Utc::now().timestamp_millis();
        let before = slices::spans_beside_sessions(conn, &grown(plan), now_ms)?;
        let mut copied = copy_in(
            conn,
            plan,
            &links,
            &source,
            &staged.manifest.backup_id,
            asset_manager,
        )?;
        let (relinked, art) = take_besides_sessions(conn, plan, &source, true, asset_manager)?;
        copied.rows.extend(art.rows);
        copied.carried.extend(art.carried);
        // A link the player picked is theirs.
        if by_player && player_linked {
            settings::note_player_change(conn)?;
        }
        merged::remember(conn, plan, &via, &staged.manifest)?;
        rebuild_slices(conn, plan, &before, &relinked)?;
        Ok(copied)
    })?;
    db.ask_look();
    // Checks remembered for the sessions that grew or were vouched for go by
    // themselves, as these gained events or ledger entries.
    took_in(db);
    // From this PC's own cache, while the lock keeps a restore from
    // swapping it.
    carry_covers(&art.carried);
    let _ledger = bring_artwork(db, ledger, staged, &via, asset_manager, &art.rows);

    for planned in &plan.sessions {
        match planned.take {
            Take::New => summary.sessions_added += 1,
            Take::Grown { .. } => summary.sessions_grown += 1,
            Take::Vouch => summary.sessions_vouched += 1,
        }
    }
    Ok(summary)
}

/// The sessions `plan` grows. One may have been cut short there, so the
/// sessions that stepped aside for it here are built again where it lay
/// before.
fn grown(plan: &Plan) -> Vec<&str> {
    plan.sessions
        .iter()
        .filter(|planned| matches!(planned.take, Take::Grown { .. }))
        .map(|planned| planned.session.id.as_str())
        .collect()
}

/// Works out, in the merge's transaction, the quarter hours of what `plan`
/// took in and of the sessions that stepped aside around it and around
/// `before`, see `slices::rebuild_merged_in`, so the stats count the play as
/// soon as the library shows it. Sessions only vouched for keep theirs,
/// unless they are copies of phone play, which rank anew. The trust the
/// merge records and the ledgers it relays may move other copies, which
/// the look of the upkeep it asks for then ranks anew, see
/// `slices::ensure_current`.
/// Games that count as another one now step aside as that one does, and so
/// do the `relinked` games, whose links the merge took from another device.
fn rebuild_slices(
    conn: &Connection,
    plan: &Plan,
    before: &[(String, String, String)],
    relinked: &[String],
) -> Result<()> {
    let (mut vouched, mut merged) = (Vec::new(), Vec::new());
    for planned in &plan.sessions {
        let id = planned.session.id.as_str();
        match planned.take {
            Take::Vouch => vouched.push(id),
            _ => merged.push(id),
        }
    }
    slices::rebuild_merged_in(conn, &merged, &vouched, before)?;
    for (old, _) in &plan.moved {
        slices::rebuild_for_game_in(conn, &games::shown_id(conn, old)?)?;
    }
    for game in relinked {
        slices::rebuild_for_game_in(conn, game)?;
    }
    Ok(())
}

/// Fetches the artwork files of `copied` that `staged` lists but does not
/// hold, as a backup from the cloud comes without its images, and takes
/// those that arrive as its manifest lists them. A file that fails only
/// leaves its game without the picture.
fn fetch_missing_artwork(staged: &mut Staged, copied: &[(String, String)], fetch: FetchArtwork) {
    let wanted: Vec<String> = copied
        .iter()
        .map(|(game_id, name)| format!("{ASSET_CACHE_DIR}/{game_id}/{name}"))
        .filter(|path| !staged.artwork.contains(path))
        .collect();
    if wanted.is_empty() {
        return;
    }
    if let Err(error) = fetch(&staged.backup_dir, &wanted) {
        warn!("artwork of the merged games not fetched: {error}");
    }
    let arrived = intact_artwork(&staged.backup_dir, &staged.manifest, &wanted);
    staged.artwork.extend(arrived);
}

/// A time a server or a manifest gave, comparable whatever its digits.
/// Anything unreadable comes first.
pub(crate) fn instant(text: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|time| time.with_timezone(&Utc))
}

#[cfg(test)]
mod tests;
