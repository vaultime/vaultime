// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Local backup export, inspection and restore.

pub mod after_play;
pub mod auto;
pub mod cloud_merge;
pub mod copied;
pub mod crypto;
pub(crate) mod fingerprint;
pub mod folder;
pub mod guarded;
pub mod merge;
pub mod packed;
pub mod paired;
pub mod remote;
pub mod server;
#[cfg(test)]
pub(crate) mod testing;
pub mod writer;

use std::fs::{self};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Instant;

use log::warn;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::AppContext;
use crate::assets::AssetManager;
use crate::constants::{ASSET_CACHE_DIR, BACKUP_VERSION, DATABASE_FILE};
use crate::db::connection::Database;
use crate::error::{Result, VaultimeError};
use crate::integrity;

/// Held while this PC's ledger moves or is signed for the server: a cloud
/// upload while it exports, seals and signs its backup, never while it
/// talks to the server, a restore, which starts a new key, and taking the
/// PC's place back while it reads the entry it registers. So none signs from a ledger another
/// one is changing, and two uploads never continue the same entry. A merge
/// holds it too, so it never copies into a database a restore replaced,
/// though not while a cloud merge downloads the images of its games, and
/// so do the automatic backups, the one for paired devices and the phone's
/// usage read. It is the lock of `db`, the app's own database, never of a
/// staged copy.
pub(crate) fn ledger_moves(db: &Database) -> LedgerMoves<'_> {
    #[cfg(test)]
    if let Some(waits) = WAITS_FOR_LEDGER.with(|waits| waits.borrow().clone()) {
        if let Some(guard) = db.ledger_lock().try_lock() {
            return guard;
        }
        let _ = waits.send(());
    }
    db.ledger_lock().lock()
}

/// `ledger_moves`, waiting no later than `until`. None when another holds
/// it that long.
pub(crate) fn ledger_moves_until(db: &Database, until: Instant) -> Option<LedgerMoves<'_>> {
    db.ledger_lock().try_lock_until(until)
}

/// What `ledger_moves` holds.
pub(crate) type LedgerMoves<'db> = parking_lot::MutexGuard<'db, ()>;

#[cfg(test)]
thread_local! {
    /// Told when `ledger_moves` on this thread finds the lock taken and
    /// waits for it, for tests of what waits.
    pub(crate) static WAITS_FOR_LEDGER: std::cell::RefCell<Option<std::sync::mpsc::Sender<()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Whether this device holds something of the player's own worth keeping:
/// play it recorded, manual sessions included, or a change the player made
/// to the library here. A new install that only found games through its
/// launchers holds none, and neither does play merged from other devices,
/// so a new install that signs in to restore a backup next leaves no empty
/// device behind.
pub(crate) fn holds_own(db: &Database) -> Result<bool> {
    db.with_conn(holds_own_in)
}

/// `holds_own` of the database `conn`.
pub(crate) fn holds_own_in(conn: &Connection) -> Result<bool> {
    let this = integrity::ledger::this_device()?;
    let played: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sessions WHERE device_id = ?1)",
        [&this],
        |row| row.get(0),
    )?;
    Ok(played || crate::db::repo::settings::player_changed_on(conn, &this)?)
}

mod checks;
mod files;
mod manifest;
pub(crate) mod padding;
mod previews;
mod rescue;
mod restore;
mod snapshot;
mod taken;

use checks::check_plain_schema;
#[cfg(test)]
pub(crate) use checks::has_fresh_schema;
pub(crate) use checks::open_staged_database;
#[cfg(test)]
use files::collect_backup_files;
use files::collect_files_beside_artwork;
use files::compact_timestamp;
use files::compute_overall_checksum;
use files::copy_hashed;
use files::hash_file;
use files::is_artwork_path;
use files::resolve_backup_dir;
use files::resolve_manifest_file_path;
use files::summary_from_manifest;
use files::{Images, copy_artwork};
pub(crate) use files::{move_durably, sync_dir, sync_written};
use manifest::checks_out;
use manifest::intact_artwork;
use manifest::is_intact;
use manifest::load_and_validate_manifest;
use manifest::put_manifest_in_place;
use manifest::read_manifest;
use manifest::write_manifest;
use manifest::write_passing_manifest;
use restore::create_dir;
use restore::restore_from_staging;
#[cfg(test)]
pub(crate) use restore::{AFTER_SWAP, BEFORE_SWAP, crash_restores_at};
use snapshot::export_database_snapshot;
use snapshot::ledger_heads_of;
use snapshot::list_applied_migrations;
#[cfg(test)]
use snapshot::restore_database_snapshot;
use snapshot::summarize_database;
use snapshot::table_columns;

const BACKUP_DIR_PREFIX: &str = "vaultime-backup";
/// How the folder in the data folder begins that a restore works in.
const RESTORE_STAGING_PREFIX: &str = ".restore-";
/// How the one begins that a merge or its preview works in.
const MERGE_STAGING_PREFIX: &str = ".merge-";
/// Name ending of a file or a folder of a backup while it is written or
/// copied in.
const PARTIAL: &str = ".partial";
pub(crate) const BACKUP_MANIFEST_FILE: &str = "manifest.json";
/// Where a restore keeps the current artwork until the new one is in place.
const PREVIOUS_CACHE_DIR: &str = "previous-asset-cache";
/// Where a restore after a database that did not open reads a copy of it.
const DAMAGED_DIR: &str = "damaged-database";
/// Why sessions that a backup caught while they ran are closed after a restore.
const RESTORED_OPEN_SESSION_REASON: &str = "restored_while_running";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct LocalBackupSummary {
    pub backup_id: String,
    pub backup_version: u32,
    pub created_at: String,
    pub app_version: String,
    pub source_device_id: String,
    pub overall_checksum: String,
    pub games_count: i64,
    pub sessions_count: i64,
    pub assets_count: i64,
    pub asset_file_count: usize,
    pub backup_path: String,
    /// The PC this one continues as, after restoring this backup or when it
    /// would restore it, see `ledger::Takeover`.
    #[serde(default)]
    pub continues_as: Option<integrity::ledger::Takeover>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LocalBackupManifest {
    backup_id: String,
    backup_version: u32,
    created_at: String,
    app_version: String,
    source_device_id: String,
    schema_migrations: Vec<String>,
    overall_checksum: String,
    games_count: i64,
    sessions_count: i64,
    assets_count: i64,
    files: Vec<BackupFileEntry>,
    /// What the backup holds, as `fingerprint::of_backup` reads it before
    /// the copy. Older versions wrote none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fingerprint: Option<String>,
    /// The newest entry of each key's ledger the backup holds, the one it
    /// wrote last at the end, so the sync folder tells a PC's newest backup
    /// without opening each. Older versions wrote none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ledger_heads: Option<Vec<integrity::ledger::Head>>,
    /// The place of an automatic backup in the line of this PC's automatic
    /// backups, which orders them as no clock can, see `auto::next_in_line`.
    /// Backups saved by hand and those of older versions note none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sequence: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BackupFileEntry {
    path: String,
    bytes: u64,
    sha256: String,
}

/// Saves a backup the player asked for into `destination_dir`, unless rows
/// of the library point at nothing, see `db::dangling::ensure_none`.
pub fn export_local_backup(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    destination_dir: &Path,
) -> Result<LocalBackupSummary> {
    crate::db::dangling::ensure_none(db)?;
    export_backup_to(
        db,
        asset_manager,
        app_context,
        destination_dir,
        BACKUP_DIR_PREFIX,
        None,
        None,
    )
}

/// Clears the staging folders an earlier run of the cloud, the sync folder,
/// backup files, paired devices, merges and restores left.
pub fn sweep(app_dir: &Path) {
    sweep_cut_short(app_dir);
    cloud_merge::sweep(app_dir);
    folder::sweep(app_dir);
    packed::sweep(app_dir);
    paired::sweep(app_dir);
    taken::sweep(app_dir);
}

/// Clears what merges and restores left that were cut short, which may hold
/// another device's history. A restore sets the artwork aside just before it
/// swaps the database, so images the cache lacks go back first.
fn sweep_cut_short(app_dir: &Path) {
    let Ok(entries) = fs::read_dir(app_dir) else {
        return;
    };
    for entry in entries.filter_map(std::result::Result::ok) {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let restores = name.starts_with(RESTORE_STAGING_PREFIX);
        if !(restores || name.starts_with(MERGE_STAGING_PREFIX))
            || !entry.file_type().is_ok_and(|kind| kind.is_dir())
        {
            continue;
        }
        let folder = entry.path();
        if restores
            && let Err(error) = files::move_lacking(
                &folder.join(PREVIOUS_CACHE_DIR),
                &app_dir.join(ASSET_CACHE_DIR),
            )
        {
            warn!("the earlier artwork stays in {}: {error}", folder.display());
            continue;
        }
        cleanup_staging_dir(&folder);
    }
}

/// Writes a backup folder named `<prefix>-<timestamp>` into `destination_dir`.
/// Artwork that `previous_backup` holds unchanged is hard linked from there,
/// so it is stored once however many backups share it.
pub(crate) fn export_backup_to(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    destination_dir: &Path,
    prefix: &str,
    previous_backup: Option<&Path>,
    sequence: Option<u64>,
) -> Result<LocalBackupSummary> {
    let fingerprint = fingerprint::of_backup(db, asset_manager.cache_dir())?;
    let described = Described::of(db, app_context, fingerprint, sequence)?;
    let (backup_dir, manifest) = described.write_dir(destination_dir, prefix, |backup_dir| {
        export_database_snapshot(db, &backup_dir.join(DATABASE_FILE))?;
        let artwork = copy_artwork(
            asset_manager.cache_dir(),
            Images::Own,
            backup_dir,
            previous_backup,
        )?;
        let manifest = described.manifest(backup_dir, artwork)?;
        write_manifest(backup_dir, &manifest)?;
        Ok(manifest)
    })?;
    Ok(summary_from_manifest(&manifest, &backup_dir))
}

/// Writes the backup at `backup` into `destination_dir` again as it is,
/// as `<prefix>-<timestamp>`, linking artwork that `previous_backup` holds
/// unchanged from there, and checks that every file came across as its
/// manifest lists it. Only a backup of this backup version that noted what
/// it holds is carried. Its manifest keeps the time it finished.
fn carry(
    backup: &Path,
    destination_dir: &Path,
    prefix: &str,
    previous_backup: Option<&Path>,
) -> Result<PathBuf> {
    let manifest = read_manifest(backup)?;
    let described = Described::from_manifest(&manifest).ok_or_else(|| {
        VaultimeError::Backup("the backup comes from another version of Vaultime".into())
    })?;
    let finished = fs::metadata(backup.join(BACKUP_MANIFEST_FILE)).and_then(|meta| meta.modified());
    let (backup_dir, ()) = described.write_dir(destination_dir, prefix, |backup_dir| {
        copy_hashed(&backup.join(DATABASE_FILE), &backup_dir.join(DATABASE_FILE))?;
        let artwork = copy_artwork(
            &backup.join(ASSET_CACHE_DIR),
            Images::Own,
            backup_dir,
            previous_backup,
        )?;
        let carried = described.manifest(backup_dir, artwork)?;
        if carried.overall_checksum != manifest.overall_checksum {
            return Err(VaultimeError::Backup(
                "the backup changed since it was written".into(),
            ));
        }
        write_manifest(backup_dir, &carried)?;
        // How old a backup is goes by when its manifest was written.
        if let Ok(finished) = finished
            && let Err(error) = fs::File::options()
                .write(true)
                .open(backup_dir.join(BACKUP_MANIFEST_FILE))
                .and_then(|file| file.set_modified(finished))
        {
            warn!("the carried backup counts as finished now: {error}");
        }
        Ok(())
    })?;
    Ok(backup_dir)
}

/// Deletes the folder of a backup that does not count, as one that could
/// not be written whole, under the lock that tidies the folder that holds
/// it, as its manifest may be in place for a repair to read already.
fn remove_backup_dir(backup_dir: &Path) {
    let _tidying = auto::tidying(backup_dir.parent().unwrap_or(backup_dir));
    if let Err(error) = fs::remove_dir_all(backup_dir)
        && error.kind() != ErrorKind::NotFound
    {
        warn!(
            "could not delete the backup {}: {error}",
            backup_dir.display()
        );
    }
}

/// What the manifest of a backup says beyond its files, read with what the
/// backup holds.
struct Described {
    backup_id: String,
    created_at: String,
    app_version: String,
    /// The PC the ledger names, which a restore that made this PC continue
    /// as another one changes while the app runs.
    device_id: String,
    schema_migrations: Vec<String>,
    /// What the backup holds, see `fingerprint::of_backup`.
    fingerprint: String,
    /// The place of an automatic backup in line, see `auto::next_in_line`.
    sequence: Option<u64>,
}

impl Described {
    fn of(
        db: &Database,
        app_context: &AppContext,
        fingerprint: String,
        sequence: Option<u64>,
    ) -> Result<Self> {
        Ok(Self {
            backup_id: uuid::Uuid::new_v4().to_string(),
            created_at: integrity::now_timestamp(),
            app_version: app_context.app_version.clone(),
            device_id: integrity::ledger::this_device()?,
            schema_migrations: list_applied_migrations(db)?,
            fingerprint,
            sequence,
        })
    }

    /// What the manifest of the backup it describes says, to write it again
    /// elsewhere, none for one of another backup version or one that noted
    /// nothing of what it holds.
    fn from_manifest(manifest: &LocalBackupManifest) -> Option<Self> {
        if manifest.backup_version != BACKUP_VERSION {
            return None;
        }
        Some(Self {
            backup_id: manifest.backup_id.clone(),
            created_at: manifest.created_at.clone(),
            app_version: manifest.app_version.clone(),
            device_id: manifest.source_device_id.clone(),
            schema_migrations: manifest.schema_migrations.clone(),
            fingerprint: manifest.fingerprint.clone()?,
            sequence: manifest.sequence,
        })
    }

    /// Makes the folder of the backup in `destination_dir`, named
    /// `<prefix>-<timestamp>` by when it was read, and has `fill` write it.
    /// A folder of that name that is there already, like one of another PC
    /// that shares the folder, is never written into, and one that `fill`
    /// could not finish goes again, so a failed backup leaves nothing behind.
    fn write_dir<T>(
        &self,
        destination_dir: &Path,
        prefix: &str,
        fill: impl FnOnce(&Path) -> Result<T>,
    ) -> Result<(PathBuf, T)> {
        if !destination_dir.is_dir() {
            return Err(VaultimeError::Backup(
                "backup destination must be an existing directory".into(),
            ));
        }
        let backup_dir =
            destination_dir.join(format!("{prefix}-{}", compact_timestamp(&self.created_at)));
        fs::create_dir(&backup_dir).map_err(|error| {
            VaultimeError::Backup(format!(
                "failed to create backup directory {}: {error}",
                backup_dir.display()
            ))
        })?;
        match fill(&backup_dir) {
            Ok(filled) => Ok((backup_dir, filled)),
            Err(error) => {
                remove_backup_dir(&backup_dir);
                Err(error)
            }
        }
    }

    /// The manifest of the backup at `backup_dir`, which holds its database
    /// and `artwork`.
    fn manifest(
        &self,
        backup_dir: &Path,
        artwork: Vec<BackupFileEntry>,
    ) -> Result<LocalBackupManifest> {
        let database = backup_dir.join(DATABASE_FILE);
        let (games_count, sessions_count, assets_count) = summarize_database(&database)?;
        let ledger_heads = ledger_heads_of(&database);
        let mut files = collect_files_beside_artwork(backup_dir)?;
        files.extend(artwork);
        files.sort_by(|left, right| left.path.cmp(&right.path));
        let overall_checksum = compute_overall_checksum(
            &self.backup_id,
            &self.created_at,
            &self.app_version,
            &self.device_id,
            &self.schema_migrations,
            &files,
        );
        Ok(LocalBackupManifest {
            backup_id: self.backup_id.clone(),
            backup_version: BACKUP_VERSION,
            created_at: self.created_at.clone(),
            app_version: self.app_version.clone(),
            source_device_id: self.device_id.clone(),
            schema_migrations: self.schema_migrations.clone(),
            overall_checksum,
            games_count,
            sessions_count,
            assets_count,
            files,
            fingerprint: Some(self.fingerprint.clone()),
            ledger_heads,
            sequence: self.sequence,
        })
    }
}

/// What a backup holds, and the PC this one would continue as when it
/// restored it, see `ledger::Takeover`.
pub fn inspect_local_backup(db: &Database, backup_path: &Path) -> Result<LocalBackupSummary> {
    let backup_dir = resolve_backup_dir(backup_path)?;
    let (manifest, _) = load_and_validate_manifest(&backup_dir)?;
    let mut summary = summary_from_manifest(&manifest, &backup_dir);
    summary.continues_as = preview_takeover(
        db,
        &backup_dir.join(DATABASE_FILE),
        &manifest.source_device_id,
    );
    Ok(summary)
}

/// The takeover a restore of the backup database at `database_path` would
/// bring, read without changing it. A backup with database parts of its
/// own, or one that cannot be read here, brings none. The other checks run
/// on the copy the restore stages, which refuses before anything changes.
fn preview_takeover(
    db: &Database,
    database_path: &Path,
    source: &str,
) -> Option<integrity::ledger::Takeover> {
    check_plain_schema(database_path).ok()?;
    let conn =
        Connection::open_with_flags(database_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .ok()?;
    db.with_conn(|local| integrity::ledger::plan_takeover(local, &conn, source))
        .ok()
        .flatten()
}

/// Restores the backup at `backup_path`. With `take_over`, a fresh install
/// continues as the PC that made it, see `ledger::Takeover`. Without, it
/// stays the PC it is and the backup's history comes in as another PC's.
pub fn import_local_backup(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    backup_path: &Path,
    take_over: bool,
) -> Result<LocalBackupSummary> {
    import_backup(db, asset_manager, app_context, backup_path, take_over, None)
}

/// `import_local_backup` of a backup that came from the cloud as the
/// backup `cloud_id` there, when it did.
pub(crate) fn import_backup(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    backup_path: &Path,
    take_over: bool,
    cloud_id: Option<&str>,
) -> Result<LocalBackupSummary> {
    import_with(
        db,
        asset_manager,
        app_context,
        backup_path,
        take_over,
        cloud_id,
        None,
    )
    .map(|(summary, _)| summary)
}

/// Restores this device's backup at `backup_path` into `db`, a new database
/// in place of the one at `damaged` that did not open, and takes in the
/// play of this device the damaged one holds beyond the backup, see
/// `rescue`. Returns what it took in.
pub fn restore_after_damage(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    backup_path: &Path,
    damaged: &Path,
) -> Result<rescue::Rescued> {
    let (_, rescued) = import_with(
        db,
        asset_manager,
        app_context,
        backup_path,
        false,
        None,
        Some(damaged),
    )?;
    Ok(rescued.unwrap_or_default())
}

pub use rescue::Rescued;

fn import_with(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    backup_path: &Path,
    take_over: bool,
    cloud_id: Option<&str>,
    damaged: Option<&Path>,
) -> Result<(LocalBackupSummary, Option<Rescued>)> {
    let backup_dir = resolve_backup_dir(backup_path)?;
    let (manifest, artwork) = load_and_validate_manifest(&backup_dir)?;

    // A fresh name, never one from the backup, so the folder that is cleared
    // afterwards is always our own.
    let staging_dir = app_context
        .app_dir
        .join(format!("{RESTORE_STAGING_PREFIX}{}", uuid::Uuid::new_v4()));

    let result = restore_from_staging(
        db,
        asset_manager,
        app_context,
        &manifest,
        &backup_dir,
        &staging_dir,
        &artwork,
        take_over,
        cloud_id,
        damaged,
    );
    // When putting the old artwork back failed, it is still in the staging
    // folder, which then stays so nothing is lost.
    if result.is_err() && staging_dir.join(PREVIOUS_CACHE_DIR).exists() {
        warn!(
            "the earlier artwork stays in {} after a failed restore",
            staging_dir.display()
        );
    } else {
        cleanup_staging_dir(&staging_dir);
    }
    let mut summary = summary_from_manifest(&manifest, &backup_dir);
    let (continues_as, rescued) = result?;
    summary.continues_as = continues_as;
    // The library it brings may lack a game a look added, which comes back.
    crate::discovery::auto::look_again().ask();
    Ok((summary, rescued))
}

/// Copies the images of the backup at `backup_dir` that artwork rows here
/// name but whose files are missing, see `fill_missing_artwork_from`.
pub(crate) fn fill_missing_artwork(
    db: &Database,
    asset_manager: &AssetManager,
    backup_dir: &Path,
) -> usize {
    let Ok(manifest) = read_manifest(backup_dir) else {
        return 0;
    };
    fill_missing_artwork_from(db, asset_manager, &manifest, &|file| {
        resolve_manifest_file_path(backup_dir, &file.path).ok()
    })
}

#[cfg(test)]
thread_local! {
    /// Runs in `fill_missing_artwork_from` on this thread once the images are
    /// copied and before they move in, for tests of what comes between.
    pub(crate) static BEFORE_MOVING_IN: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Copies the images `manifest` lists that artwork rows here name but whose
/// files are missing, from where `stored_at` says its backup keeps each, as
/// after a merge that came while a sync service still brought them. A merge
/// copies the images of the games that are new here only, so a later look
/// fills them in this way. Only images that pass their check come, and the
/// library reads again once one came, so its covers show. Returns how many
/// came.
fn fill_missing_artwork_from(
    db: &Database,
    asset_manager: &AssetManager,
    manifest: &LocalBackupManifest,
    stored_at: &dyn Fn(&BackupFileEntry) -> Option<PathBuf>,
) -> usize {
    let cache_dir = asset_manager.cache_dir();
    let missing = missing_artwork(db, cache_dir);
    let wanted: Vec<(&BackupFileEntry, PathBuf, PathBuf)> = manifest
        .files
        .iter()
        .filter(|file| missing.contains(&file.path))
        .filter_map(|file| {
            let target = cache_dir.join(file.path.strip_prefix(&format!("{ASSET_CACHE_DIR}/"))?);
            Some((file, stored_at(file)?, target))
        })
        .collect();
    if wanted.is_empty() {
        return 0;
    }
    // A restore swaps the artwork, which must never hold a file still open
    // then, and a cover read meanwhile must never find half an image, as its
    // row is in already. So each image comes together in the folder beside
    // the artwork, checked as it is copied, outside the ledger lock, as a
    // sync folder that stops answering must hold up nothing else, and moves
    // in under it.
    let mut passed = Vec::new();
    for (file, source, target) in wanted {
        let passing = match crate::assets::passing_file(cache_dir) {
            Ok(passing) => passing,
            Err(error) => {
                warn!("missing artwork {} not filled in: {error}", file.path);
                continue;
            }
        };
        match copy_hashed(&source, &passing) {
            Ok((bytes, sha256)) if bytes == file.bytes && sha256 == file.sha256 => {
                passed.push((file.path.as_str(), passing, target));
            }
            copied => {
                let _ = fs::remove_file(&passing);
                if let Err(error) = copied {
                    warn!("missing artwork {} not filled in: {error}", file.path);
                }
            }
        }
    }
    #[cfg(test)]
    if let Some(meanwhile) = BEFORE_MOVING_IN.with(std::cell::RefCell::take) {
        meanwhile();
    }
    let mut failed = Vec::new();
    let filled = {
        let _ledger = ledger_moves(db);
        // Its row may have changed, or its image come another way, meanwhile.
        let still_missing = missing_artwork(db, cache_dir);
        let mut filled = 0;
        for (path, passing, target) in passed
            .iter()
            .filter(|(path, ..)| still_missing.contains(*path))
        {
            let moved = target
                .parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|()| fs::rename(passing, target));
            match moved {
                Ok(()) => filled += 1,
                Err(error) => failed.push(format!("{path}: {error}")),
            }
        }
        filled
    };
    if let Some(first) = failed.first() {
        warn!(
            "{} missing images did not move into the artwork folder, the first {first}",
            failed.len()
        );
    }
    for (_, passing, _) in &passed {
        if passing.exists() {
            let _ = fs::remove_file(passing);
        }
    }
    if filled > 0 {
        log::info!("filled in {filled} missing images");
        db.bump_revision();
    }
    filled
}

/// The artwork that rows here name but whose files are missing from
/// `cache_dir`, as the paths a manifest lists.
fn missing_artwork(db: &Database, cache_dir: &Path) -> std::collections::HashSet<String> {
    let Ok(rows) = crate::db::repo::game_assets::list_cache_paths(db) else {
        return std::collections::HashSet::new();
    };
    rows.iter()
        .filter_map(|row| {
            let row = Path::new(row);
            let name = row.file_name()?.to_str()?;
            let game = row.parent()?.file_name()?.to_str()?;
            let path = format!("{ASSET_CACHE_DIR}/{game}/{name}");
            (is_artwork_path(&path) && !cache_dir.join(game).join(name).exists()).then_some(path)
        })
        .collect()
}

/// Writes the settings and rows that stay with a PC from a backup into `db`,
/// as a restore keeps them from the database it replaces. For a backup of
/// this PC restored into a new database, which has none of its own.
pub(crate) fn take_device_settings(db: &Database, backup_path: &Path) -> Result<()> {
    use crate::db::roles::{self, Restore};
    use rusqlite::OptionalExtension;
    let backup_dir = resolve_backup_dir(backup_path)?;
    let backup_db = backup_dir.join(DATABASE_FILE);
    let conn = Connection::open_with_flags(&backup_db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|error| VaultimeError::Backup(format!("failed to open the backup: {error}")))?;
    for key in roles::settings_of_this_pc() {
        let value: Option<String> = conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .optional()?;
        if let Some(value) = value {
            crate::db::repo::settings::set_setting(db, key, &value)?;
        }
    }
    db.with_conn(|conn| {
        conn.execute(
            "ATTACH DATABASE ?1 AS device_backup",
            [backup_db.to_string_lossy()],
        )?;
        let copied = roles::tables_restored(Restore::ThisPc).try_for_each(|table| {
            let theirs = table_columns(conn, "device_backup", table)?;
            let columns: Vec<String> = table_columns(conn, "main", table)?
                .into_iter()
                .filter(|column| theirs.contains(column))
                .collect();
            if !columns.is_empty() {
                let columns = columns.join(", ");
                conn.execute(
                    &format!(
                        "INSERT OR IGNORE INTO main.{table} ({columns})
                         SELECT {columns} FROM device_backup.{table}"
                    ),
                    [],
                )?;
            }
            Ok::<_, VaultimeError>(())
        });
        let detached = conn.execute_batch("DETACH DATABASE device_backup");
        copied?;
        detached.map_err(crate::db::repo::map_db)
    })
}

/// Removes a staging folder. It can hold a decrypted backup, so a failure is logged.
fn cleanup_staging_dir(staging_dir: &Path) {
    match fs::remove_dir_all(staging_dir) {
        Err(error) if error.kind() != ErrorKind::NotFound => warn!(
            "failed to remove staging directory {}: {error}",
            staging_dir.display()
        ),
        _ => {}
    }
}

#[cfg(test)]
mod tests;
