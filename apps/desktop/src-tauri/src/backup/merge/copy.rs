// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::plan::event_hashes;
use super::table_columns;
use super::{Plan, Planned, SOURCE, Staged, Take};
use crate::assets::{AssetManager, is_plain_name};
use crate::constants::ASSET_CACHE_DIR;
use crate::db::connection::Database;
use crate::db::models::GameMetadata;
use crate::db::repo::map_db;
use crate::error::{Result, VaultimeError};
use crate::integrity::{self, ledger};
use crate::paths::file_name;
use log::warn;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

/// The artwork a merge took in, for its files to follow once it committed.
pub(super) struct CopiedArt {
    /// The rows of games that came along, as game id and file name.
    pub(super) rows: Vec<(String, String)>,
    /// The covers carried over to the game that shows their app now.
    pub(super) carried: Vec<Carried>,
}

/// A cover that went along to the game that shows its app now: the cached
/// file it had and the file its row names since, in that game's folder.
pub(super) struct Carried {
    from: PathBuf,
    to: PathBuf,
}

/// Runs `copy` in one transaction with the staged backup at `path`
/// attached.
pub(super) fn copy_from<T>(
    db: &Database,
    path: &Path,
    copy: impl FnOnce(&Connection) -> Result<T>,
) -> Result<T> {
    db.with_conn(|conn| {
        attach(conn, path)?;
        // Rolled back when dropped unless committed, also when the commit fails.
        let written = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)
            .map_err(map_db)
            .and_then(|transaction| {
                let copied = copy(&transaction)?;
                transaction.commit()?;
                Ok(copied)
            });
        let detached = conn
            .execute_batch(&format!("DETACH DATABASE {SOURCE}"))
            .map_err(map_db);
        let copied = written?;
        detached?;
        Ok(copied)
    })
}

fn attach(conn: &Connection, path: &Path) -> Result<()> {
    conn.execute(
        &format!("ATTACH DATABASE ?1 AS {SOURCE}"),
        [path.to_string_lossy()],
    )?;
    Ok(())
}

/// `INSERT` of the given columns of `table` from the attached backup.
fn copy_statement(conn: &Connection, table: &str, conflict: &str, filter: &str) -> Result<String> {
    let columns = table_columns(conn, "main", table)?.join(", ");
    Ok(format!(
        "INSERT {conflict} INTO main.{table} ({columns})
         SELECT {columns} FROM {SOURCE}.{table} WHERE {filter}"
    ))
}

/// A list of ids as the JSON array the copy statements read with
/// `json_each`.
fn json_list<'a>(ids: impl IntoIterator<Item = &'a str>) -> String {
    serde_json::to_string(&ids.into_iter().collect::<Vec<_>>()).unwrap_or_else(|_| "[]".into())
}

/// Matches an id against the JSON list in the first parameter.
const IN_LIST: &str = "IN (SELECT value FROM json_each(?1))";

/// Why a merge stops when the copy does not match what was checked.
const READ_DIFFERENTLY: &str =
    "this backup reads differently from one moment to the next, so nothing was merged";

/// Stops the merge unless a copy wrote exactly the rows the plan expects.
fn expect_rows(written: usize, expected: usize) -> Result<()> {
    if written == expected {
        Ok(())
    } else {
        Err(VaultimeError::Backup(READ_DIFFERENTLY.into()))
    }
}

/// Takes into this PC's ledger, byte for byte and never signed again, the
/// entries the backup holds of each ledger of `keys` beyond this PC's copy
/// of it, so its own backups relay the play of other devices with their
/// own pins. A ledger whose copy here went another way stays as it is here.
/// The plan found each of them sound in the backup, so one that fails its
/// check here once copied stops the merge.
pub(super) fn copy_relayed_ledgers(conn: &Connection, keys: &HashSet<String>) -> Result<()> {
    let mut sorted: Vec<&String> = keys.iter().collect();
    sorted.sort();
    let copy = copy_statement(conn, "ledger_entries", "", "key_id = ?1 AND sequence > ?2")?;
    let mut copied = HashSet::new();
    for key in sorted {
        let ours: Option<(i64, String)> = conn
            .query_row(
                "SELECT sequence, hash_self FROM main.ledger_entries
                 WHERE key_id = ?1 ORDER BY sequence DESC LIMIT 1",
                [key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((sequence, hash)) = &ours {
            let theirs: Option<String> = conn
                .query_row(
                    &format!(
                        "SELECT hash_self FROM {SOURCE}.ledger_entries
                         WHERE key_id = ?1 AND sequence = ?2"
                    ),
                    params![key, sequence],
                    |row| row.get(0),
                )
                .optional()?;
            match theirs {
                Some(theirs) if theirs == *hash => {}
                Some(_) => {
                    warn!(
                        "the ledger of key {key} went another way in this backup, so it stays as it is here"
                    );
                    continue;
                }
                None => continue,
            }
        }
        let sound_here =
            ours.is_none() || !ledger::any_broken(conn, &HashSet::from([key.clone()]))?;
        let from = ours.map_or(0, |(sequence, _)| sequence);
        if conn.execute(&copy, params![key, from])? > 0 && sound_here {
            copied.insert(key.clone());
        }
    }
    if ledger::any_broken(conn, &copied)? {
        return Err(VaultimeError::Backup(READ_DIFFERENTLY.into()));
    }
    Ok(())
}

/// Copies everything the plan takes in, inside the open transaction, and
/// vouches for the sessions that passed. Returns the artwork it took in.
pub(super) fn copy_in(
    conn: &Connection,
    plan: &Plan,
    links: &[(String, String)],
    source: &str,
    backup_id: &str,
    asset_manager: &AssetManager,
) -> Result<CopiedArt> {
    // The plan was made before the safety backup, so nothing here may have
    // changed since: no session that comes in was removed meanwhile, and
    // the ones vouched for now are as they were checked.
    for planned in &plan.sessions {
        let changed = match planned.take {
            Take::New => ledger::removed_here(conn, &planned.session.id)?,
            Take::Vouch => event_hashes(conn, &planned.session.id)? != planned.hashes,
            Take::Grown { .. } => false,
        };
        if changed {
            return Err(VaultimeError::Invalid(
                "Sessions here changed while merging, so nothing was merged. Try again.".into(),
            ));
        }
    }
    // This PC is never merged into itself, also when its own sessions come
    // back after it was set up again.
    let this = ledger::this_device()?;
    let devices: HashSet<&str> = plan
        .sessions
        .iter()
        .map(|planned| planned.session.device_id.as_str())
        .filter(|device| *device != this)
        .collect();
    let devices = json_list(devices);
    let arriving = absent_devices(conn, &devices)?;
    copy_devices(conn, &devices, source)?;
    // From now on, only these keys count for that PC.
    plan.trust.record(conn, false)?;
    copy_games(conn, plan, links, source)?;
    copy_sessions(conn, plan)?;
    let new_games = json_list(plan.new_games.iter().map(String::as_str));
    name_arriving_stand_ins(conn, &new_games, &arriving)?;
    copy_annotations(conn)?;
    // What came in has to be what was checked, event by event.
    for planned in &plan.sessions {
        if event_hashes(conn, &planned.session.id)? != planned.hashes {
            return Err(VaultimeError::Backup(READ_DIFFERENTLY.into()));
        }
    }
    let linked: HashSet<&str> = links.iter().map(|(game, _)| game.as_str()).collect();
    let rows = copy_artwork_rows(
        conn,
        &json_list(
            plan.new_games
                .iter()
                .map(String::as_str)
                .filter(|game| !linked.contains(game)),
        ),
        asset_manager,
    )?;
    let mut carried = Vec::new();
    for (old, new) in &plan.moved {
        let target = links.iter().rev().find(|(game, _)| game == old);
        if target.is_some_and(|(_, target)| target == new) {
            carried.extend(carry_over(conn, old, new, asset_manager)?);
        }
    }
    // This PC vouches only for sessions that passed, at the event checked.
    for planned in plan.sessions.iter().filter(|planned| planned.vouched) {
        let (Some(sequence), Some(Some(hash))) = (
            i64::try_from(planned.hashes.len()).ok(),
            planned.hashes.last(),
        ) else {
            continue;
        };
        ledger::adopt(
            conn,
            &planned.session.id,
            sequence,
            hash,
            source,
            "merge",
            backup_id,
        )?;
    }
    Ok(CopiedArt { rows, carried })
}

/// Lets `new`, which shows an app here in place of `old` from now on, show it
/// as `old` did: under its title, hidden or not, a favorite or not, stepping
/// aside or not, and with its cover, which goes along. Its row names the
/// file in the folder of `new`, where a restore and a merge look for it, and
/// the cover returned goes there once the merge committed.
fn carry_over(
    conn: &Connection,
    old: &str,
    new: &str,
    asset_manager: &AssetManager,
) -> Result<Option<Carried>> {
    let read = |id: &str| -> Result<(String, bool, GameMetadata)> {
        let (title, hidden, metadata): (String, bool, String) = conn.query_row(
            "SELECT title, is_hidden, metadata_json FROM main.games WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        Ok((
            title,
            hidden,
            serde_json::from_str(&metadata).unwrap_or_default(),
        ))
    };
    let (title, hidden, before) = read(old)?;
    let (_, _, mut metadata) = read(new)?;
    metadata.favorite = before.favorite;
    metadata.steps_aside = before.steps_aside;
    let mut carried = None;
    if let Some(cover) = before.preferred_cover_asset_id.as_deref() {
        let cached: Option<Option<String>> = conn
            .query_row(
                "SELECT cache_path FROM main.game_assets WHERE id = ?1 AND game_id = ?2",
                params![cover, old],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(cached) = cached {
            // Found by its folder and file name, as a cover read finds it.
            carried = cached.as_deref().and_then(|path| {
                let mut parts = path.rsplit(['/', '\\']).filter(|part| !part.is_empty());
                let (name, folder) = (parts.next()?, parts.next()?);
                (is_plain_name(name) && is_plain_name(folder) && is_plain_name(new)).then(|| {
                    Carried {
                        from: asset_manager.cache_dir().join(folder).join(name),
                        to: asset_manager.cache_dir().join(new).join(name),
                    }
                })
            });
            let to = carried
                .as_ref()
                .map(|carried| carried.to.to_string_lossy().into_owned());
            conn.execute(
                "UPDATE main.game_assets SET game_id = ?2, cache_path = COALESCE(?3, cache_path)
                     WHERE id = ?1",
                params![cover, new, to],
            )?;
            metadata.preferred_cover_asset_id = Some(cover.to_owned());
            if let Some(crop) = before.cover_crops.get(cover) {
                metadata.cover_crops.insert(cover.to_owned(), *crop);
            }
        }
    }
    let metadata = serde_json::to_string(&metadata)
        .map_err(|error| VaultimeError::Database(format!("invalid metadata json: {error}")))?;
    conn.execute(
        "UPDATE main.games SET title = ?2, is_hidden = ?3, metadata_json = ?4 WHERE id = ?1",
        params![new, title, hidden, metadata],
    )?;
    Ok(carried)
}

/// Those of the devices of the JSON list `devices` that are not here yet.
fn absent_devices(conn: &Connection, devices: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT value FROM json_each(?1) WHERE value NOT IN (SELECT id FROM main.devices)",
    )?;
    let rows = stmt.query_map([devices], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Names the stand-ins, see `db::dangling`, among the games of the JSON list
/// `games` and the devices `devices` that came in after those here, as the
/// backup numbered them after its own.
fn name_arriving_stand_ins(conn: &Connection, games: &str, devices: &[String]) -> Result<()> {
    use crate::db::dangling::{Numbered, number_stand_ins};
    let ids = |sql: &str, params: &[&dyn rusqlite::ToSql]| -> Result<Vec<String>> {
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt.query_map(params, |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    };
    let games = ids(
        &format!(
            "SELECT id FROM main.games WHERE id {IN_LIST} AND {}",
            crate::db::repo::games::STAND_IN_SQL
        ),
        &[&games],
    )?;
    number_stand_ins(conn, Numbered::Games, &games)?;
    let devices = ids(
        &format!("SELECT id FROM main.devices WHERE id {IN_LIST} AND platform = ?2"),
        &[
            &json_list(devices.iter().map(String::as_str)),
            &crate::constants::STAND_IN_PLATFORM,
        ],
    )?;
    number_stand_ins(conn, Numbered::Devices, &devices)
}

/// The PCs of the sessions, marked as merged, so only they may change their
/// sessions. The backup's PC keeps the name it gave itself.
fn copy_devices(conn: &Connection, devices: &str, source: &str) -> Result<()> {
    conn.execute(
        &copy_statement(conn, "devices", "OR IGNORE", &format!("id {IN_LIST}"))?,
        [devices],
    )?;
    conn.execute(
        &format!("UPDATE main.devices SET merged_at = ?2 WHERE id {IN_LIST}"),
        params![devices, integrity::now_timestamp()],
    )?;
    conn.execute(
        &format!(
            "UPDATE main.devices SET name = (SELECT name FROM {SOURCE}.devices WHERE id = ?1)
             WHERE id = ?1 AND (SELECT name FROM {SOURCE}.devices WHERE id = ?1) IS NOT NULL"
        ),
        [source],
    )?;
    // A phone notes its id once, which a device here from before lacks.
    conn.execute(
        &format!(
            "UPDATE main.devices SET phone_id = (
                 SELECT theirs.phone_id FROM {SOURCE}.devices AS theirs
                  WHERE theirs.id = main.devices.id)
             WHERE id {IN_LIST} AND phone_id IS NULL"
        ),
        [devices],
    )?;
    // A name is cleaned as a rename here would clean it.
    crate::db::repo::devices::clean_names(conn)
}

/// Games that come along, never tracked here, their status changes and the
/// links the player chose.
fn copy_games(
    conn: &Connection,
    plan: &Plan,
    links: &[(String, String)],
    source: &str,
) -> Result<()> {
    let games = json_list(plan.new_games.iter().map(String::as_str));
    let written = conn.execute(
        &copy_statement(conn, "games", "", &format!("id {IN_LIST}"))?,
        [&games],
    )?;
    expect_rows(written, plan.new_games.len())?;
    // Games of this PC's own sessions, which come along after it was set up
    // again, are its own once more. Any other game stays out of the tracker,
    // whatever PC its row names.
    let this = ledger::this_device()?;
    let own_games = json_list(
        plan.sessions
            .iter()
            .filter(|planned| planned.session.device_id == this)
            .map(|planned| planned.session.game_id.as_str()),
    );
    conn.execute(
        &format!(
            "UPDATE main.games SET origin_device_id = CASE
                 WHEN origin_device_id = ?3 AND id IN (SELECT value FROM json_each(?4)) THEN NULL
                 WHEN origin_device_id IS NULL OR origin_device_id = ?3 THEN ?2
                 ELSE origin_device_id END
             WHERE id {IN_LIST}"
        ),
        params![games, source, this, own_games],
    )?;
    // A game here that counts as another one from now on takes the games
    // that counted as it along, and that one counts as no other, so the map
    // stays flat.
    // A link the game follows from the backup keeps the time it was made
    // there, so a removal made later anywhere still wins over it, while one
    // chosen now or by an app is made now.
    let follows_backup: HashSet<&str> = plan
        .preview
        .games
        .iter()
        .filter(|game| game.counts_as.is_some() && !game.same_app)
        .map(|game| game.game_id.as_str())
        .collect();
    for (game, local) in links {
        let made_there: Option<i64> = if follows_backup.contains(game.as_str()) {
            conn.query_row(
                &format!("SELECT clock FROM {SOURCE}.game_links WHERE game_id = ?1"),
                [game],
                |row| row.get(0),
            )
            .optional()?
        } else {
            None
        };
        let clock = match made_there {
            Some(clock) => clock,
            None => crate::db::repo::clock::next(conn)?,
        };
        conn.execute("DELETE FROM main.game_links WHERE game_id = ?1", [local])?;
        conn.execute(
            "UPDATE main.game_links SET linked_game_id = ?2, clock = MAX(clock, ?3)
             WHERE linked_game_id = ?1",
            params![game, local, clock],
        )?;
        conn.execute(
            "INSERT INTO main.game_links (game_id, linked_game_id, clock) VALUES (?1, ?2, ?3)",
            params![game, local, clock],
        )?;
    }
    Ok(())
}

/// Status changes and notes of every game and session here, also those that
/// came in before, so the newest on any PC wins by the logical clock, see
/// `clock`. Status changes add up to a history, of notes the one written
/// last stays, the one with the larger text where two share a number.
pub(super) fn copy_annotations(conn: &Connection) -> Result<()> {
    conn.execute(
        &copy_statement(
            conn,
            "game_status_changes",
            "OR IGNORE",
            "game_id IN (SELECT id FROM main.games)",
        )?,
        [],
    )?;
    conn.execute(
        &copy_notes(SOURCE, "session_id IN (SELECT id FROM main.sessions)"),
        [],
    )?;
    Ok(())
}

/// `INSERT` of the session notes of the database attached as `schema` that
/// `filter` picks, so the newest on any device stays by the logical clock,
/// the one with the larger text where two share a number.
pub(in crate::backup) fn copy_notes(schema: &str, filter: &str) -> String {
    format!(
        "INSERT INTO main.session_notes (session_id, note, updated_at, clock)
         SELECT session_id, note, updated_at, clock FROM {schema}.session_notes
         WHERE {filter}
         ON CONFLICT(session_id) DO UPDATE SET note = excluded.note,
             updated_at = excluded.updated_at, clock = excluded.clock
         WHERE excluded.clock > main.session_notes.clock
            OR (excluded.clock = main.session_notes.clock
                AND excluded.note > main.session_notes.note)"
    )
}

/// Sessions and their events as they are, and the missing events of
/// sessions that grew.
fn copy_sessions(conn: &Connection, plan: &Plan) -> Result<()> {
    let new: Vec<&Planned> = plan
        .sessions
        .iter()
        .filter(|planned| matches!(planned.take, Take::New))
        .collect();
    let new_ids = json_list(new.iter().map(|planned| planned.session.id.as_str()));
    let written = conn.execute(
        &copy_statement(conn, "sessions", "", &format!("id {IN_LIST}"))?,
        [&new_ids],
    )?;
    expect_rows(written, new.len())?;
    let written = conn.execute(
        &copy_statement(conn, "session_events", "", &format!("session_id {IN_LIST}"))?,
        [&new_ids],
    )?;
    expect_rows(
        written,
        new.iter().map(|planned| planned.hashes.len()).sum(),
    )?;
    let session_columns = table_columns(conn, "main", "sessions")?.join(", ");
    let copy_newer_events = copy_statement(
        conn,
        "session_events",
        "",
        "session_id = ?1 AND sequence >= ?2",
    )?;
    let update_session = format!(
        "UPDATE main.sessions SET ({session_columns}) =
             (SELECT {session_columns} FROM {SOURCE}.sessions WHERE id = ?1)
         WHERE id = ?1"
    );
    for planned in &plan.sessions {
        let Take::Grown { from_sequence } = planned.take else {
            continue;
        };
        let written = conn.execute(
            &copy_newer_events,
            params![planned.session.id, from_sequence],
        )?;
        let kept = usize::try_from(from_sequence - 1).unwrap_or(usize::MAX);
        expect_rows(written, planned.hashes.len().saturating_sub(kept))?;
        let written = conn.execute(&update_session, [&planned.session.id])?;
        expect_rows(written, 1)?;
    }
    Ok(())
}

/// Artwork rows of games that stay on their own, pointed at this PC's cache.
/// Returns each row's game id and file name, for the files to follow.
fn copy_artwork_rows(
    conn: &Connection,
    games: &str,
    asset_manager: &AssetManager,
) -> Result<Vec<(String, String)>> {
    conn.execute(
        &copy_statement(
            conn,
            "game_assets",
            "OR IGNORE",
            &format!("game_id {IN_LIST}"),
        )?,
        [games],
    )?;
    let rows = {
        let mut stmt = conn.prepare(&format!(
            "SELECT id, game_id, cache_path FROM main.game_assets
                 WHERE cache_path IS NOT NULL AND game_id {IN_LIST}"
        ))?;
        stmt.query_map([games], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut copied = Vec::new();
    for (asset_id, game_id, old_path) in rows {
        let name = file_name(&old_path)
            .filter(|name| is_plain_name(name) && is_plain_name(&game_id))
            .map(str::to_owned);
        let next_path = name.as_ref().map(|name| {
            asset_manager
                .cache_dir()
                .join(&game_id)
                .join(name)
                .to_string_lossy()
                .into_owned()
        });
        conn.execute(
            "UPDATE main.game_assets SET cache_path = ?1 WHERE id = ?2",
            params![next_path, asset_id],
        )?;
        if let Some(name) = name {
            copied.push((game_id, name));
        }
    }
    Ok(copied)
}

/// Copies the artwork files of games that came along. A file that fails to
/// copy only leaves its game without the picture.
pub(super) fn copy_artwork(
    staged: &Staged,
    asset_manager: &AssetManager,
    copied: &[(String, String)],
) {
    let listed: HashSet<&str> = staged.artwork.iter().map(String::as_str).collect();
    for (game_id, name) in copied {
        let relative = format!("{ASSET_CACHE_DIR}/{game_id}/{name}");
        if !listed.contains(relative.as_str()) {
            continue;
        }
        let target = asset_manager.cache_dir().join(game_id).join(name);
        if let Err(error) = copy_into_cache(&staged.backup_dir.join(&relative), &target) {
            warn!("artwork {relative} not merged: {error}");
        }
    }
}

/// Copies the files of the covers `carried` over into the folders their rows
/// name now. The one each came from goes with the next sweep of the cache,
/// as no row names it. A file that fails to copy only leaves its game
/// without the picture.
pub(super) fn carry_covers(carried: &[Carried]) {
    for Carried { from, to } in carried {
        if let Err(error) = copy_into_cache(from, to) {
            warn!("cover {} not carried over: {error}", from.display());
        }
    }
}

/// Copies `source` to `target` in the cache. Its row is in already, so a
/// cover read meanwhile must never find half the image and keep a thumbnail
/// and colors made from it.
fn copy_into_cache(source: &Path, target: &Path) -> std::io::Result<()> {
    let passing = target.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let copied = target
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::copy(source, &passing))
        .and_then(|_| fs::rename(&passing, target));
    if copied.is_err() {
        let _ = fs::remove_file(&passing);
    }
    copied
}
