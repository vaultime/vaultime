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
//! waits for the next merge. Sessions of this PC are never taken from a
//! backup, sessions removed here never come back, and a session that grew
//! there replaces the copy here only when that copy is the start of it.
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

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::MutexGuard;

use chrono::{DateTime, Utc};
use log::warn;
#[cfg(test)]
use rusqlite::Connection;
#[cfg(test)]
use rusqlite::params;
use serde::{Deserialize, Serialize};

use super::cloud_merge::automatic_choices;
use super::{
    LocalBackupManifest, auto, cleanup_staging_dir, create_dir, intact_artwork,
    load_and_validate_manifest, open_staged_database, resolve_backup_dir, table_columns,
};
use crate::AppContext;
use crate::assets::AssetManager;
use crate::constants::{
    ASSET_CACHE_DIR, DATABASE_FILE, MERGED_BACKUPS_SETTING, MERGED_HEADS_SETTING,
};
use crate::db::connection::Database;
use crate::db::models::Session;
#[cfg(test)]
use crate::db::repo::games;
#[cfg(test)]
use crate::db::repo::map_db;
#[cfg(test)]
use crate::db::repo::sessions::row_to_session;
use crate::db::repo::settings;
use crate::error::{Result, VaultimeError};
#[cfg(test)]
use crate::integrity;
use crate::integrity::ledger;
use crate::playtime::slices;

mod copy;
mod linking;
mod plan;

use copy::copy_annotations;
use copy::copy_artwork;
use copy::copy_from;
use copy::copy_in;
use linking::chosen_links;
use plan::plan;

/// The schema name a backup is attached under while it is copied.
const SOURCE: &str = "merge_source";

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
    /// The newest ledger entry of a backup from the cloud, noted once it
    /// is merged.
    head: Option<ledger::Head>,
}

/// A backup copied into a folder of this app and opened there, migrated to
/// this version's schema. The backup itself stays untouched.
struct Staged {
    dir: PathBuf,
    db: Option<Database>,
    db_path: PathBuf,
    backup_dir: PathBuf,
    manifest: LocalBackupManifest,
    artwork: Vec<String>,
}

impl Staged {
    fn open(app_context: &AppContext, backup_path: &Path) -> Result<Self> {
        let backup_dir = resolve_backup_dir(backup_path)?;
        let (manifest, artwork) = load_and_validate_manifest(&backup_dir)?;
        let dir = app_context
            .app_dir
            .join(format!(".merge-{}", uuid::Uuid::new_v4()));
        create_dir(&dir)?;
        let db_path = dir.join(DATABASE_FILE);
        // The folder goes again when this is dropped, also after a failure.
        let mut staged = Self {
            dir,
            db: None,
            db_path,
            backup_dir,
            manifest,
            artwork,
        };
        fs::copy(staged.backup_dir.join(DATABASE_FILE), &staged.db_path).map_err(|error| {
            VaultimeError::Backup(format!("failed to stage the backup database: {error}"))
        })?;
        staged.db = Some(open_staged_database(&staged.db_path)?);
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
    Ok(plan(db, &staged, trust_new_keys, None)?.preview)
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
    Ok(plan(db, &staged, trust_new_keys, Some(registered))?.preview)
}

/// Merges the backup at `backup_path`, with the player's choice for each
/// game that comes along. With `trust_new_keys`, the player vouches that new
/// keys claiming the backup's PC are its own. Saves a backup of this PC
/// first.
pub fn apply(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    backup_path: &Path,
    choices: &[GameChoice],
    trust_new_keys: bool,
) -> Result<MergeSummary> {
    apply_checked(
        db,
        asset_manager,
        app_context,
        backup_path,
        choices,
        trust_new_keys,
        None,
    )
}

/// Puts artwork files of a backup in its folder, which lists them only
/// until then: the folder and the paths in it.
pub(crate) type FetchArtwork<'a> = &'a dyn Fn(&Path, &[String]) -> Result<()>;

/// What a merge of a backup from the cloud has besides the backup.
#[derive(Clone, Copy)]
pub(crate) struct FromCloud<'a> {
    /// The keys its PC registered with the server, as in `preview_from_cloud`.
    pub(crate) registered: &'a HashSet<String>,
    /// Fetches the images the backup came without.
    pub(crate) fetch_artwork: FetchArtwork<'a>,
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
    apply_checked(
        db,
        asset_manager,
        app_context,
        backup_path,
        choices,
        trust_new_keys,
        Some(cloud),
    )
}

fn apply_checked(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    backup_path: &Path,
    choices: &[GameChoice],
    trust_new_keys: bool,
    cloud: Option<FromCloud>,
) -> Result<MergeSummary> {
    // A restore swaps the database, which a merge must not plan on before
    // and copy into after.
    let ledger = crate::backup::ledger_moves(db);
    let mut staged = Staged::open(app_context, backup_path)?;
    let registered = cloud.map(|cloud| cloud.registered);
    let plan = plan(db, &staged, trust_new_keys, registered)?;
    let fetch = cloud.map(|cloud| cloud.fetch_artwork);
    apply_planned(
        db,
        ledger,
        asset_manager,
        app_context,
        &mut staged,
        &plan,
        choices,
        fetch,
        true,
    )
}

/// Merges the backup at `backup_path` without the player, or says why it
/// waits for them: `new_key` when it brings keys only the player can vouch
/// for, `failing` when sessions in it fail their check. A new game links
/// only as `automatic_choices` says. One staged copy and one plan serve both
/// the check and the merge.
pub(crate) fn apply_by_itself(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    backup_path: &Path,
    cloud: Option<FromCloud>,
) -> Result<std::result::Result<MergeSummary, &'static str>> {
    let ledger = crate::backup::ledger_moves(db);
    let mut staged = Staged::open(app_context, backup_path)?;
    let plan = plan(db, &staged, false, cloud.map(|cloud| cloud.registered))?;
    if plan.preview.unknown_keys {
        return Ok(Err("new_key"));
    }
    if plan.preview.failing > 0 || plan.preview.own_failing > 0 {
        return Ok(Err("failing"));
    }
    let choices = automatic_choices(&plan.preview);
    let fetch = cloud.map(|cloud| cloud.fetch_artwork);
    apply_planned(
        db,
        ledger,
        asset_manager,
        app_context,
        &mut staged,
        &plan,
        &choices,
        fetch,
        false,
    )
    .map(Ok)
}

/// Merges what `plan` takes in from `staged`, with `choices` for the games
/// that come along, and `fetch` for the artwork the staged backup only lists.
/// `ledger` is the lock of `ledger_moves`, which the downloads go without.
/// `by_player` when the player started the merge, so the links of `choices`
/// are theirs.
#[expect(clippy::too_many_arguments)]
fn apply_planned<'db>(
    db: &'db Database,
    ledger: MutexGuard<'db, ()>,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    staged: &mut Staged,
    plan: &Plan,
    choices: &[GameChoice],
    fetch: Option<FetchArtwork>,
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
    };
    // The staged copy is attached for copying, so its own connection closes.
    if plan.sessions.is_empty() {
        staged.close();
        copy_from(db, &staged.db_path, copy_annotations)?;
        // A first merge that brings no session leaves the PC unmerged, so
        // its next backup waits for the player instead of coming in by
        // itself with keys nobody looked at.
        if !plan.trust.first_merge() {
            remember_merged(db, &source, &staged.manifest.created_at);
            remember_head(db, &source, plan);
        }
        return Ok(summary);
    }
    summary.safety_backup_path =
        Some(auto::back_up_before_merge(db, asset_manager, app_context)?.backup_path);
    // A session that grew may have been cut short there, so the sessions
    // that stepped aside for it here are built again where it ended before.
    let grown: Vec<&str> = plan
        .sessions
        .iter()
        .filter(|planned| matches!(planned.take, Take::Grown { .. }))
        .map(|planned| planned.session.id.as_str())
        .collect();
    let before = slices::closed_spans_beside(db, &grown)?;

    staged.close();
    let copied_assets = copy_from(db, &staged.db_path, |conn| {
        let copied = copy_in(
            conn,
            plan,
            &links,
            &source,
            &staged.manifest.backup_id,
            asset_manager,
        )?;
        // A link the player picked is theirs.
        if by_player && player_linked {
            settings::note_player_change(conn)?;
        }
        Ok(copied)
    })?;
    // Checks remembered for the sessions that grew or were vouched for go by
    // themselves, as these gained events or ledger entries.
    remember_merged(db, &source, &staged.manifest.created_at);
    remember_head(db, &source, plan);
    // Quarter hours are a cache, worked out in small batches after the copy
    // and before the images download, so the stats count the play as soon
    // as the library shows it.
    let merged: Vec<String> = plan
        .sessions
        .iter()
        .filter(|planned| !matches!(planned.take, Take::Vouch))
        .map(|planned| planned.session.id.clone())
        .collect();
    // The merge is done. Should this fail, the next start builds every slice.
    if let Err(error) = slices::rebuild_aside_around_spans(db, &before)
        .and_then(|()| slices::rebuild_merged(db, &merged))
    {
        warn!("play slices not rebuilt after the merge: {error}");
    }
    // The images download without the lock. Should a restore come
    // meanwhile, those of games it took away go at the next start.
    let _ledger = match fetch {
        Some(fetch) => {
            drop(ledger);
            fetch_missing_artwork(staged, &copied_assets, fetch);
            crate::backup::ledger_moves(db)
        }
        None => ledger,
    };
    copy_artwork(staged, asset_manager, &copied_assets);

    for planned in &plan.sessions {
        match planned.take {
            Take::New => summary.sessions_added += 1,
            Take::Grown { .. } => summary.sessions_grown += 1,
            Take::Vouch => summary.sessions_vouched += 1,
        }
    }
    Ok(summary)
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

/// When the newest backup of each PC that was merged here was made, by PC.
pub(crate) fn last_merged(db: &Database) -> HashMap<String, String> {
    settings::get_setting(db, MERGED_BACKUPS_SETTING)
        .ok()
        .flatten()
        .and_then(|stored| serde_json::from_str(&stored).ok())
        .unwrap_or_default()
}

/// A time a server or a manifest gave, comparable whatever its digits.
/// Anything unreadable comes first.
pub(crate) fn instant(text: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|time| time.with_timezone(&Utc))
}

/// Notes that the backup of `device_id` made at `created_at` was merged, so
/// automatic merges wait for a newer one. The merge itself is done, so a
/// failure here only costs a merge that brings nothing.
fn remember_merged(db: &Database, device_id: &str, created_at: &str) {
    let mut merged = last_merged(db);
    if merged
        .get(device_id)
        .is_some_and(|known| instant(known) >= instant(created_at))
    {
        return;
    }
    merged.insert(device_id.to_owned(), created_at.to_owned());
    let stored = serde_json::to_string(&merged).unwrap_or_default();
    if let Err(error) = settings::set_setting(db, MERGED_BACKUPS_SETTING, &stored) {
        warn!("could not note the merged backup of {device_id}: {error}");
    }
}

/// The newest ledger entry of each PC whose cloud backup was merged here,
/// by PC.
pub(crate) fn merged_heads(db: &Database) -> HashMap<String, ledger::Head> {
    settings::get_setting(db, MERGED_HEADS_SETTING)
        .ok()
        .flatten()
        .and_then(|stored| serde_json::from_str(&stored).ok())
        .unwrap_or_default()
}

/// Notes the newest ledger entry of the merged cloud backup of `device_id`,
/// so the server cannot hand out an older one later. Only a key that counted
/// for the merge becomes the reference, so a key nobody vouched for never
/// makes the PC's own later backups look older. The merge itself is done, so
/// a failure here only costs that check.
fn remember_head(db: &Database, device_id: &str, plan: &Plan) {
    let Some(head) = plan
        .head
        .as_ref()
        .filter(|head| plan.trust.source_keys().contains(&head.key))
    else {
        return;
    };
    let mut heads = merged_heads(db);
    heads.insert(device_id.to_owned(), head.clone());
    let stored = serde_json::to_string(&heads).unwrap_or_default();
    if let Err(error) = settings::set_setting(db, MERGED_HEADS_SETTING, &stored) {
        warn!("could not note the ledger of the merged backup of {device_id}: {error}");
    }
}

#[cfg(test)]
mod tests;
