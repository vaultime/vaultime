// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::checks::open_staged_database;
use super::rescue::{self, Rescued};
use super::snapshot::{restore_database_snapshot, rewrite_asset_cache_paths};
use super::{
    DAMAGED_DIR, LocalBackupManifest, PREVIOUS_CACHE_DIR, RESTORED_OPEN_SESSION_REASON, merge,
};
use crate::AppContext;
use crate::assets::AssetManager;
use crate::constants::{ASSET_CACHE_DIR, DATABASE_FILE};
use crate::db::connection::Database;
use crate::db::repo::{choices, devices, games, sessions};
use crate::error::{Result, VaultimeError};
use crate::integrity;
use crate::tracking::usage;
use log::warn;
use std::fs::{self};
use std::path::Path;

/// Stages the backup, checks it, then swaps the artwork cache and the
/// database. A failed database swap puts the old cache back, and this PC
/// stays the PC it was. Returns the PC this one continues as, if it took
/// one over, which it only may with `take_over`, and with `damaged`, the
/// database that did not open, what came in from it, see `rescue`.
#[expect(clippy::too_many_arguments)]
pub(super) fn restore_from_staging(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    manifest: &LocalBackupManifest,
    backup_dir: &Path,
    staging_dir: &Path,
    artwork: &[String],
    take_over: bool,
    cloud_id: Option<&str>,
    damaged: Option<&Path>,
) -> Result<(Option<integrity::ledger::Takeover>, Option<Rescued>)> {
    let _ledger = super::ledger_moves(db);
    let staged_assets = staging_dir.join(ASSET_CACHE_DIR);
    create_dir(&staged_assets)?;
    for relative_path in artwork {
        let target = staging_dir.join(relative_path);
        if let Some(parent) = target.parent() {
            create_dir(parent)?;
        }
        fs::copy(backup_dir.join(relative_path), &target).map_err(|error| {
            VaultimeError::Backup(format!("failed to stage {relative_path}: {error}"))
        })?;
    }

    // Older backups are migrated on a copy first so their columns match ours.
    let staged_db = staging_dir.join(DATABASE_FILE);
    fs::copy(backup_dir.join(DATABASE_FILE), &staged_db).map_err(|error| {
        VaultimeError::Backup(format!("failed to stage backup database: {error}"))
    })?;

    // Everything that can still fail runs on the staged copy, so swapping the
    // artwork and the database is the last step.
    let cache_dir = asset_manager.cache_dir();
    // Before its migrations, see `choices::predates`.
    let older = choices::predates(&staged_db);
    let staged = open_staged_database(&staged_db, &manifest.source_device_id)?;
    // Once the backup opened, and while this PC is still the PC it was, so
    // restoring this one undoes the restore.
    let before = super::auto::back_up_before_restore(db, asset_manager, app_context)?;
    let planned;
    let rescued;
    let mut taking_over = None;
    // Where this PC's ledger stood, before a new key starts a new chain.
    let ledger_before = db.with_conn(integrity::ledger::this_tail)?;
    let mut new_key = NewKeyStep {
        before: ledger_before,
        key: None,
    };
    {
        // A fresh install continues as the PC whose backup it restores,
        // unless the player declined it.
        planned = if take_over {
            staged.with_conn(|staged_conn| {
                db.with_conn(|local| {
                    integrity::ledger::plan_takeover(local, staged_conn, &manifest.source_device_id)
                })
            })?
        } else {
            None
        };
        if let Some(plan) = &planned {
            taking_over = Some(integrity::ledger::TakingOver::begin(plan)?);
        }
        // Another device's backup made before the choices says what its
        // flags were then, which that device may have cleared since, so
        // they stay in the rows here and travel no further, as a merge's.
        let own =
            taking_over.is_some() || manifest.source_device_id == integrity::ledger::this_device()?;
        if older && !own {
            staged.with_conn(choices::forget_before)?;
        }
        take_in_restored(
            db,
            &staged,
            manifest,
            cloud_id,
            taking_over.as_ref(),
            &mut new_key,
        )?;
        rewrite_asset_cache_paths(&staged, cache_dir)?;
        // The restored device list may not contain this PC yet.
        let this = integrity::ledger::this_device()?;
        devices::ensure_device(
            &staged,
            &this,
            std::env::consts::OS,
            &app_context.app_version,
        )?;
        // Before running sessions close, so one that went on there grows.
        rescued = damaged.map(|damaged| {
            let source = damaged.file_name().map_or_else(
                || damaged.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            );
            rescue::take_in(&staged, damaged, &staging_dir.join(DAMAGED_DIR), &source)
        });
        // A backup made during play holds sessions that were still running.
        // Nothing tracks this PC's own here, so they are closed like after a
        // crash. Those of other PCs stay open until a merge brings their end,
        // as only the PC that recorded a session may close it. So do those
        // the PC this one takes over left running, which ran on after its
        // backup there, and those a phone's usage read holds open, which its
        // next read continues or ends.
        for session in sessions::get_active_sessions(&staged, &this)? {
            sessions::recover_session(&staged, &session.id, RESTORED_OPEN_SESSION_REASON)?;
        }
        // The rows show the backup's choices as the restored library links
        // its games, with the games put in place of stand-ins and those the
        // database set aside brought.
        staged.with_transaction(|conn| choices::show_all(conn).map(drop))?;
    }
    drop(staged);
    if let Some(key) = new_key.key.as_mut() {
        key.write_files(&app_context.app_dir)?;
    }
    crash_point(BEFORE_SWAP, &mut taking_over, &mut new_key)?;
    swap_in(db, cache_dir, staging_dir, &staged_assets, &staged_db)?;
    crash_point(AFTER_SWAP, &mut taking_over, &mut new_key)?;
    if let Some(before) = &before {
        super::auto::note_before_restore(db, app_context, before);
    }
    // Its files only now, as the signed entry in the restored database is
    // the record a start completes them from.
    if let Some(change) = taking_over {
        change.keep(&app_context.app_dir);
    }
    if let Some(key) = new_key.key {
        key.keep();
    }
    settle_restored(db);
    Ok((planned, rescued))
}

/// Brings what goes by the library up to the one just restored. What fails
/// here the next start does again.
fn settle_restored(db: &Database) {
    // Checks made before the keys taken over counted must not vouch either.
    integrity::forget_checks();
    // Backups that waited go by what this library merged now.
    super::merge::took_in(db);
    // The restored list names this device with the key it had then, or with
    // another device's after a takeover.
    if let Err(error) = integrity::ledger::this_device()
        .and_then(|this| crate::boot::describe_this_device(db, &this))
    {
        warn!("this device was not described after the restore: {error}");
    }
}

/// Moves the artwork staged at `staged_assets` in place of the one at
/// `cache_dir`, then the database staged at `staged_db`, and puts the old
/// artwork back from `staging_dir` when either fails.
fn swap_in(
    db: &Database,
    cache_dir: &Path,
    staging_dir: &Path,
    staged_assets: &Path,
    staged_db: &Path,
) -> Result<()> {
    let previous_cache = staging_dir.join(PREVIOUS_CACHE_DIR);
    // A thumbnail or a new cover moves in before or after, never between.
    let _swapping = crate::assets::swapping_cache();
    let had_cache = cache_dir.exists();
    if had_cache {
        fs::rename(cache_dir, &previous_cache).map_err(|error| {
            VaultimeError::Backup(format!("failed to set the current artwork aside: {error}"))
        })?;
    }
    let put_back = || {
        let _ = fs::remove_dir_all(cache_dir);
        if had_cache {
            let _ = fs::rename(&previous_cache, cache_dir);
        }
    };
    if let Err(error) = fs::rename(staged_assets, cache_dir) {
        put_back();
        return Err(VaultimeError::Backup(format!(
            "failed to move the restored artwork in place: {error}"
        )));
    }
    if let Err(error) = restore_database_snapshot(db, staged_db) {
        put_back();
        return Err(error);
    }
    Ok(())
}

pub(super) fn create_dir(path: &Path) -> Result<()> {
    fs::create_dir_all(path).map_err(|error| {
        VaultimeError::Backup(format!(
            "failed to create directory {}: {error}",
            path.display()
        ))
    })
}

/// Where a test makes a restore go down as by a crash: before the restored
/// database is swapped in, and right after.
pub(crate) const BEFORE_SWAP: &str = "before the swap";
pub(crate) const AFTER_SWAP: &str = "after the swap";

#[cfg(test)]
thread_local! {
    /// The step at which restores of this test thread go down.
    static CRASH_AT: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}

/// Makes the restores of this test thread go down as by a crash at `step`,
/// see `crash_point`, or no more.
#[cfg(test)]
pub(crate) fn crash_restores_at(step: Option<&'static str>) {
    CRASH_AT.set(step);
}

/// Goes down as by a crash at `step` when a test asks: undoes nothing, as
/// neither the takeover nor the new key runs its drop.
#[cfg(test)]
fn crash_point(
    step: &'static str,
    taking_over: &mut Option<integrity::ledger::TakingOver>,
    new_key: &mut NewKeyStep,
) -> Result<()> {
    if CRASH_AT.get() != Some(step) {
        return Ok(());
    }
    std::mem::forget(taking_over.take());
    std::mem::forget(new_key.key.take());
    Err(VaultimeError::Backup(format!("went down {step}")))
}

#[cfg(not(test))]
fn crash_point(
    _step: &'static str,
    _taking_over: &mut Option<integrity::ledger::TakingOver>,
    _new_key: &mut NewKeyStep,
) -> Result<()> {
    Ok(())
}

/// Where this PC's ledger stood before the restore, and the new key the
/// restore starts once that is known.
struct NewKeyStep {
    before: Option<(i64, String)>,
    key: Option<integrity::ledger::NewKey>,
}

/// Notes the restore in this PC's ledger inside the staged copy and takes
/// in the sessions that pass, see `integrity::adopt_sound_sessions`. Every
/// restore gives this PC a new key, handed over by the old one, so its
/// ledger begins a new chain instead of stepping back on the old one.
fn take_in_restored(
    db: &Database,
    staged: &Database,
    manifest: &LocalBackupManifest,
    cloud_id: Option<&str>,
    taking_over: Option<&integrity::ledger::TakingOver>,
    new_key: &mut NewKeyStep,
) -> Result<()> {
    let ledger_before = new_key.before.clone();
    // A backup of this PC may name keys of its own that this PC lost track
    // of, as when `device-keys` went missing.
    staged.with_conn(integrity::ledger::count_own_keys)?;
    // What this PC vouched for before, so the restore can tell a backup of
    // this history from one changed elsewhere. Only its ledgers that pass
    // their check vouch.
    let own_broken =
        db.with_conn(|conn| integrity::ledger::any_broken(conn, &integrity::ledger::own_keys()?))?;
    let vouched_before = db.with_conn(integrity::ledger::own_pins)?;
    // A ledger that never vouched for a session is a fresh start, the only
    // time a backup from before ledgers is taken in as it is.
    let fresh = !own_broken && vouched_before.is_empty();
    let this = integrity::ledger::this_device()?;
    let (trust, _) = staged.with_conn(|staged_conn| {
        db.with_conn(|local| {
            integrity::ledger::Trust::new(
                local,
                staged_conn,
                &manifest.source_device_id,
                false,
                None,
            )
        })
    })?;
    let seen = db.with_conn(integrity::ledger::seen_pcs)?;
    // Read before this device's own entries go into the staged ledger.
    let merged_before = merge::BeforeRestore::of(db)?;
    let source_head = staged
        .with_conn(|conn| integrity::ledger::backup_head(conn, &manifest.source_device_id))?;
    let source_entries =
        staged.with_conn(|conn| integrity::ledger::held_entries(conn, trust.source_keys()))?;
    let key = new_key.key.insert(integrity::ledger::NewKey::begin()?);
    let handover = key.handover(&this)?;
    // The restore of a copied data folder is where this PC's ledger names
    // the copy, as the entry that began it stays in the database replaced.
    let reason = if integrity::ledger::copied_from()?.is_some_and(|from| !from.restored) {
        integrity::ledger::REASON_COPIED
    } else {
        "restore"
    };
    // This PC's ledger notes the restore and where it stood before. It
    // takes in each session it does not cover yet that passes with the
    // keys that count for the PC that recorded it, or that it vouched for
    // before at this state. Others stay as they are and show Suspicious.
    staged.with_transaction(|conn| {
        // A library from before the note of the player's changes names the
        // backup's device, where they were made.
        crate::db::repo::settings::note_changes_from_before(conn, &manifest.source_device_id)?;
        let began = if fresh {
            integrity::ledger::begin_if_empty(conn, "restored_backup_without_ledger")?
        } else {
            None
        };
        if began.is_none() {
            integrity::ledger::begin_new_key(conn, &handover, reason)?;
        }
        if let Some(change) = taking_over {
            change.record(conn, &manifest.backup_id)?;
        }
        integrity::ledger::record_restored(conn, &manifest.backup_id, ledger_before)?;
        if began.is_none() {
            integrity::adopt_sound_sessions(
                conn,
                &trust,
                &vouched_before,
                "restore",
                &manifest.backup_id,
            )?;
        }
        // Trust this PC had stays, the restored ledger may not hold it. So do
        // the PCs it has seen, so none of them counts as new again, and what
        // it knows of the games and PCs the backup lacked.
        trust.record(conn, true)?;
        integrity::ledger::keep_seen(conn, &seen)?;
        let titles = games::keep_known(conn, db, &this)?;
        merge::after_restore(
            conn,
            merged_before,
            &merge::Restored {
                device: &manifest.source_device_id,
                backup_id: &manifest.backup_id,
                made_at: &manifest.created_at,
                cloud: cloud_id,
                entries: &source_entries,
                head: source_head
                    .as_ref()
                    .filter(|head| trust.source_keys().contains(&head.key)),
            },
            &this,
        )?;
        settle_games(conn, &manifest.source_device_id, &this)?;
        // By the devices and the links the games have from now on.
        choices::keep_real_titles(conn, &titles)?;
        conn.execute("UPDATE devices SET merged_at = NULL WHERE id = ?1", [&this])?;
        // A backup of another PC leaves its sessions to that PC, as a merge
        // does, so only that PC corrects them.
        conn.execute(
            "UPDATE devices SET merged_at = COALESCE(merged_at, ?2) WHERE id = ?1 AND id != ?3",
            rusqlite::params![manifest.source_device_id, integrity::now_timestamp(), this],
        )?;
        devices::clean_names(conn)
    })?;
    Ok(())
}

/// Settles whose each game of the backup the device `source` made is, as
/// the restore takes it in on `this`, and which links between them stay.
fn settle_games(conn: &rusqlite::Connection, source: &str, this: &str) -> Result<()> {
    // This PC's own games and sessions stay its own, also in a backup
    // of a PC that merged them. Their links to games of that PC go.
    // Links between games of this PC, like two installs of one game,
    // stay, and so do links of other games to them. A phone game linked
    // to another device's game of its package stays one game with it,
    // linked the other way round, as when the player picks it here.
    let phone_links = usage::games::linked_to_others_in(conn, this)?;
    conn.execute(
        "DELETE FROM game_links
         WHERE game_id IN (SELECT id FROM games WHERE origin_device_id = ?1)
           AND linked_game_id NOT IN (SELECT id FROM games WHERE origin_device_id = ?1)",
        [this],
    )?;
    // The games of a backup of another PC are that PC's, as after a
    // merge, so the tracker here never takes them for this PC's.
    conn.execute(
        "UPDATE games SET origin_device_id = ?1
         WHERE origin_device_id IS NULL AND ?1 != ?2
           AND id NOT IN (SELECT game_id FROM sessions WHERE device_id = ?2)",
        rusqlite::params![source, this],
    )?;
    conn.execute(
        "UPDATE games SET origin_device_id = NULL WHERE origin_device_id = ?1",
        [this],
    )?;
    for (ours, other) in &phone_links {
        usage::games::link_to_ours_in(conn, other, ours)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_swap_keeps_artwork() {
        let dir = crate::test_support::scratch("swap");
        let (cache, staging) = (dir.join("cache"), dir.join("staging"));
        let staged = staging.join("assets");
        fs::create_dir_all(&cache).unwrap();
        fs::write(cache.join("cover.jpg"), b"mine").unwrap();
        fs::create_dir_all(&staged).unwrap();
        fs::write(staged.join("cover.jpg"), b"restored").unwrap();
        let db = Database::open_in_memory().unwrap();
        let unreadable = dir.join("missing").join("vaultime.db");

        // A database the restore cannot open fails once the artwork moved in.
        assert!(swap_in(&db, &cache, &staging, &staged, &unreadable).is_err());
        assert_eq!(fs::read(cache.join("cover.jpg")).unwrap(), b"mine");
        // So does artwork that cannot move in.
        assert!(swap_in(&db, &cache, &staging, &dir.join("gone"), &unreadable).is_err());
        assert_eq!(fs::read(cache.join("cover.jpg")).unwrap(), b"mine");
        assert!(!staging.join(PREVIOUS_CACHE_DIR).exists());
    }
}
