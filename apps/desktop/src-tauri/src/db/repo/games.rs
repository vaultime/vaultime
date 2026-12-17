// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Queries for the `games` table.

use std::collections::HashMap;

use rusqlite::{OptionalExtension, Row, params};

use crate::db::connection::Database;
use crate::db::models::{CreateGame, Game, GameMetadata, UpdateGame};
use crate::db::repo::choices::{self, Choice};
use crate::db::repo::{clock, map_db, settings};
use crate::error::{Result, VaultimeError};
use crate::integrity;
use crate::paths::folder_key;

pub(crate) fn row_to_game(row: &Row) -> rusqlite::Result<Game> {
    Ok(Game {
        id: row.get("id")?,
        title: row.get("title")?,
        executable_path: row.get("executable_path")?,
        install_folder: row.get("install_folder")?,
        launcher_source: row.get("launcher_source")?,
        metadata_json: row.get("metadata_json")?,
        is_hidden: row.get("is_hidden")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        origin_device_id: row.get("origin_device_id")?,
    })
}

/// The games of this PC, the ones the tracker watches and discovery knows.
/// Games that came with sessions of another PC are left out.
pub fn list_local_games(db: &Database) -> Result<Vec<Game>> {
    db.with_conn(list_local_games_in)
}

/// `list_local_games` on `conn`, as in a transaction of the caller.
pub(crate) fn list_local_games_in(conn: &rusqlite::Connection) -> Result<Vec<Game>> {
    let this = integrity::ledger::this_device().ok();
    Ok(list_all_games_in(conn)?
        .into_iter()
        .filter(|game| game.origin_device_id.is_none() || game.origin_device_id == this)
        .collect())
}

/// The games the library shows: every game that is not linked to another
/// one. A linked game counts as the game it is linked to.
pub fn list_shown_games(db: &Database) -> Result<Vec<Game>> {
    let linked = links(db)?;
    Ok(list_all_games(db)?
        .into_iter()
        .filter(|game| !linked.contains_key(&game.id))
        .collect())
}

/// Each linked game and the game it counts as. Links never chain, so one
/// lookup gives the game shown.
pub fn links(db: &Database) -> Result<HashMap<String, String>> {
    db.with_conn(links_in)
}

pub(crate) fn links_in(conn: &rusqlite::Connection) -> Result<HashMap<String, String>> {
    let mut stmt = conn.prepare_cached("SELECT game_id, linked_game_id FROM game_links")?;
    let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    rows.collect::<rusqlite::Result<_>>().map_err(map_db)
}

/// The game a game is shown as: the one it is linked to, or itself.
pub(crate) fn shown_id(conn: &rusqlite::Connection, game_id: &str) -> Result<String> {
    use rusqlite::OptionalExtension;
    Ok(conn
        .prepare_cached("SELECT linked_game_id FROM game_links WHERE game_id = ?1")
        .and_then(|mut stmt| stmt.query_row([game_id], |row| row.get(0)).optional())?
        .unwrap_or_else(|| game_id.to_owned()))
}

/// Every game that counts as the same game as `game_id`, the shown one first.
pub(crate) fn linked_set(conn: &rusqlite::Connection, game_id: &str) -> Result<Vec<String>> {
    with_linked(conn, &shown_id(conn, game_id)?)
}

/// A game and the games linked to it.
pub(crate) fn with_linked(conn: &rusqlite::Connection, game_id: &str) -> Result<Vec<String>> {
    let mut ids = vec![game_id.to_owned()];
    let mut stmt =
        conn.prepare_cached("SELECT game_id FROM game_links WHERE linked_game_id = ?1")?;
    let rows = stmt.query_map([game_id], |row| row.get::<_, String>(0))?;
    for row in rows {
        ids.push(row?);
    }
    Ok(ids)
}

/// A game linked to another game: a game of another PC, or another install
/// of a game on this PC, like a copy from a second launcher.
#[derive(Debug, Clone, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct GameLink {
    pub game_id: String,
    pub title: String,
    pub origin_device_id: Option<String>,
    pub linked_game_id: String,
    pub launcher_source: Option<String>,
    pub executable_path: Option<String>,
    pub install_folder: Option<String>,
    /// Whether the linked game is a stand-in, see `db::dangling`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(test, ts(as = "Option<bool>", optional))]
    pub stand_in: bool,
}

/// Every link, with what the linked game has of its own.
pub fn list_game_links(db: &Database) -> Result<Vec<GameLink>> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare(&format!(
            "SELECT games.id, games.title, games.origin_device_id, l.linked_game_id,
                        games.launcher_source, games.executable_path, games.install_folder,
                        {STAND_IN_SQL}
                 FROM game_links l JOIN games ON games.id = l.game_id
                 ORDER BY games.title COLLATE NOCASE, games.launcher_source"
        ))?;
        let rows = stmt.query_map([], |row| {
            Ok(GameLink {
                game_id: row.get(0)?,
                title: row.get(1)?,
                origin_device_id: row.get(2)?,
                linked_game_id: row.get(3)?,
                launcher_source: row.get(4)?,
                executable_path: row.get(5)?,
                install_folder: row.get(6)?,
                stand_in: row.get(7)?,
            })
        })?;
        rows.collect::<rusqlite::Result<_>>().map_err(map_db)
    })
}

/// Makes a game count as a game of this PC, or as itself again with `None`.
/// The game may be another install of the same game here, or a game of
/// another PC. Both keep their own sessions, only what is shown changes.
pub fn link_game(db: &Database, game_id: &str, linked_game_id: Option<&str>) -> Result<()> {
    db.with_transaction(|conn| link_by_player(conn, game_id, linked_game_id))
}

/// `link_game` on `conn`, as in a transaction of the caller. The game it
/// links to keeps what it showed against the installs of its device that
/// join it, see `choices::keep_after_link`.
pub(crate) fn link_by_player(
    conn: &rusqlite::Connection,
    game_id: &str,
    linked_game_id: Option<&str>,
) -> Result<()> {
    // A game that is not there is refused by the link with its own words.
    let before = linked_game_id
        .map(|linked| choices::shown_values(conn, linked).map(|shown| (linked, shown)));
    link_in(conn, game_id, linked_game_id)?;
    if let Some(before) = before {
        let (linked, shown) = before?;
        choices::keep_after_link(conn, linked, &shown)?;
    }
    settings::note_player_change(conn)
}

/// `link_game` inside its transaction. Links never chain: a game that
/// counts as another one cannot be linked to, and games that counted as
/// `game_id` move along to the game it now counts as. A refused link leaves
/// the old one. The rows show the choices of the games as linked now, see
/// `choices::show_all`.
pub(crate) fn link_in(
    conn: &rusqlite::Connection,
    game_id: &str,
    linked_game_id: Option<&str>,
) -> Result<()> {
    relink(conn, game_id, linked_game_id)?;
    choices::show_all(conn)?;
    Ok(())
}

/// `link_in` without the rows worked out again, for a caller that links
/// several games and then runs `choices::show_all` once. A link it refuses
/// writes nothing.
pub(crate) fn relink(
    conn: &rusqlite::Connection,
    game_id: &str,
    linked_game_id: Option<&str>,
) -> Result<()> {
    use rusqlite::OptionalExtension;
    let this = integrity::ledger::this_device().ok();
    let game = |id: &str| -> Result<Option<(String, Option<String>)>> {
        conn.query_row(
            "SELECT title, origin_device_id FROM games WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(map_db)
    };
    if game(game_id)?.is_none() {
        return Err(VaultimeError::Invalid(
            "This game is not in the library.".into(),
        ));
    }
    let Some(linked) = linked_game_id else {
        note_unlinked(conn, game_id)?;
        conn.execute("DELETE FROM game_links WHERE game_id = ?1", [game_id])?;
        return Ok(());
    };
    if linked == game_id {
        return Err(VaultimeError::Invalid(
            "A game cannot count as itself.".into(),
        ));
    }
    let Some((title, origin)) = game(linked)? else {
        return Err(VaultimeError::Invalid(
            "That game is not in the library.".into(),
        ));
    };
    if origin.is_some() && origin != this {
        return Err(VaultimeError::Invalid(
            concat!("A game can only count as a game of this ", device!(), ".").into(),
        ));
    }
    if shown_id(conn, linked)? != linked {
        return Err(VaultimeError::Invalid(format!(
            "{title} counts as another game already. Pick that game instead."
        )));
    }
    if shown_id(conn, game_id)? == linked {
        return Ok(());
    }
    // Moving to another game removes the link to the one it counted as.
    note_unlinked(conn, game_id)?;
    write_link(conn, game_id, linked, clock::next(conn)?)
}

/// Makes `game_id` count as `target`, which counts as no other, from
/// `clock` on, in place of the game it counted as, and the games that
/// counted as `game_id` move along, so the map stays flat. Those count as
/// linked at `clock` too, so no removal from before it takes them away.
pub(crate) fn write_link(
    conn: &rusqlite::Connection,
    game_id: &str,
    target: &str,
    clock: i64,
) -> Result<()> {
    conn.execute("DELETE FROM main.game_links WHERE game_id = ?1", [game_id])?;
    conn.execute(
        "UPDATE main.game_links SET linked_game_id = ?2, clock = MAX(clock, ?3)
         WHERE linked_game_id = ?1",
        params![game_id, target, clock],
    )?;
    conn.execute(
        "INSERT INTO main.game_links (game_id, linked_game_id, clock) VALUES (?1, ?2, ?3)",
        params![game_id, target, clock],
    )?;
    Ok(())
}

/// Records that `game_id` leaves the game it counts as, as a removal of its
/// link with every game counted as that one, so no merge brings any of them
/// back from a device that still has it and the removal travels, see
/// `merge::linking::take_links`. Nothing for a game that counts as none.
fn note_unlinked(conn: &rusqlite::Connection, game_id: &str) -> Result<()> {
    if shown_id(conn, game_id)? == game_id {
        return Ok(());
    }
    let device = integrity::ledger::this_device()?;
    let clock = clock::next(conn)?;
    for other in linked_set(conn, game_id)? {
        if other == game_id {
            continue;
        }
        let (first, second) = if game_id < other.as_str() {
            (game_id, other.as_str())
        } else {
            (other.as_str(), game_id)
        };
        conn.execute(
            "INSERT INTO game_unlinks (game_id, other_game_id, clock, device_id)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(game_id, other_game_id) DO UPDATE
                 SET clock = excluded.clock, device_id = excluded.device_id
                 WHERE excluded.clock > game_unlinks.clock",
            params![first, second, clock, device],
        )?;
    }
    Ok(())
}

/// A game the player adds by hand.
pub fn create_game(db: &Database, input: &CreateGame) -> Result<Game> {
    db.with_transaction(|conn| {
        let game = create_game_in(conn, input)?;
        settings::note_player_change(conn)?;
        Ok(game)
    })
}

/// `create_game` on `conn`, as in a transaction of the caller, for a game
/// found by discovery or picked from a phone's apps rather than added by
/// hand.
pub(crate) fn create_game_in(conn: &rusqlite::Connection, input: &CreateGame) -> Result<Game> {
    let id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO games (id, title, executable_path, install_folder, launcher_source)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            id,
            input.title,
            input.executable_path,
            input.install_folder,
            input.launcher_source,
        ],
    )?;
    conn.query_row("SELECT * FROM games WHERE id = ?1", [&id], row_to_game)
        .map_err(map_db)
}

/// Hidden games included, ordered by title.
pub fn list_all_games(db: &Database) -> Result<Vec<Game>> {
    db.with_conn(list_all_games_in)
}

/// `list_all_games` on `conn`, as in a transaction of the caller.
pub(crate) fn list_all_games_in(conn: &rusqlite::Connection) -> Result<Vec<Game>> {
    let mut stmt = conn.prepare("SELECT * FROM games ORDER BY title COLLATE NOCASE")?;

    let rows = stmt.query_map([], row_to_game)?;

    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(map_db)
}

/// What each game's play counts for where play is split by launcher: its
/// launcher, none for a game added by hand, and `STAND_IN_LAUNCHER` for a
/// stand-in, see `db::dangling`, so that play is no game added by hand.
pub(crate) fn launchers_in(conn: &rusqlite::Connection) -> Result<HashMap<String, Option<String>>> {
    Ok(list_all_games_in(conn)?
        .into_iter()
        .map(|game| {
            let launcher = if is_stand_in(&game) {
                Some(crate::constants::STAND_IN_LAUNCHER.to_owned())
            } else {
                game.launcher_source
            };
            (game.id, launcher)
        })
        .collect())
}

pub fn get_game(db: &Database, id: &str) -> Result<Game> {
    db.with_conn(|conn| {
        conn.query_row("SELECT * FROM games WHERE id = ?1", [id], row_to_game)
            .map_err(map_db)
    })
}

/// Only the fields set in `input` change. The title and whether the game is
/// hidden are the player's choices, see `choices::choose`, and a title is
/// refused when it is empty.
pub fn update_game(db: &Database, id: &str, input: &UpdateGame) -> Result<Game> {
    db.with_transaction(|conn| {
        let current = conn.query_row("SELECT * FROM games WHERE id = ?1", [id], row_to_game)?;

        // An empty path clears the field, a missing one keeps it.
        let path_or_keep = |given: Option<&str>, kept: Option<&str>| match given {
            Some(path) if path.trim().is_empty() => None,
            Some(path) => Some(path.to_owned()),
            None => kept.map(str::to_owned),
        };
        let exe = path_or_keep(
            input.executable_path.as_deref(),
            current.executable_path.as_deref(),
        );
        let folder = path_or_keep(
            input.install_folder.as_deref(),
            current.install_folder.as_deref(),
        );
        let launcher = input
            .launcher_source
            .as_deref()
            .or(current.launcher_source.as_deref());

        conn.execute(
            "UPDATE games
             SET executable_path = ?1, install_folder = ?2, launcher_source = ?3,
                 updated_at = datetime('now')
             WHERE id = ?4",
            params![exe, folder, launcher, id],
        )?;
        let renamed = match input.title.as_deref() {
            Some(title) => choices::choose(conn, id, Choice::Title, title.trim())?,
            None => false,
        };
        let hid = match input.is_hidden {
            Some(hidden) => choices::choose(conn, id, Choice::Hidden, choices::flag(hidden))?,
            None => false,
        };
        // A stand-in the player names or points at a program is the game
        // they know it as, which no merge replaces any more.
        let known = is_stand_in(&current)
            && (renamed
                || exe != current.executable_path
                || folder != current.install_folder
                || launcher != current.launcher_source.as_deref());
        if known {
            change_metadata_in(conn, id, |metadata| metadata.stand_in = false)?;
        }
        settings::note_player_change(conn)?;
        // Only a choice or a stand-in that became a game changes what rows
        // show, not a program or a folder.
        if renamed || hid || known {
            choices::show_all(conn)?;
        }

        conn.query_row("SELECT * FROM games WHERE id = ?1", [id], row_to_game)
            .map_err(map_db)
    })
}

/// Points a game at `program` in `folder`, where Vaultime found it lies now,
/// while it still names the program `before`. No change of the player's.
/// Returns whether it did.
pub(crate) fn move_program(
    db: &Database,
    id: &str,
    before: &str,
    program: &str,
    folder: Option<&str>,
) -> Result<bool> {
    db.with_conn(|conn| {
        let moved = conn.execute(
            "UPDATE games
             SET executable_path = ?3, install_folder = ?4, updated_at = datetime('now')
             WHERE id = ?1 AND executable_path = ?2",
            params![id, before, program, folder],
        )?;
        Ok(moved > 0)
    })
}

/// Returns `false` when there was no such game. Other installs of this PC
/// linked to it go too, as the library showed their sessions as its own,
/// while games of other PCs stay with their play. The ledger notes each
/// session as removed by the player, and the look for new games never adds
/// their programs or folders again.
pub fn delete_game(db: &Database, id: &str) -> Result<bool> {
    // The removals are signed with this PC's key, which a restore swaps.
    let _ledger = crate::backup::ledger_moves(db);
    db.with_transaction(|conn| delete_in(conn, id))
}

/// `delete_game` on `conn`, inside a transaction of a caller that holds
/// `ledger_moves`.
pub(crate) fn delete_in(conn: &rusqlite::Connection, id: &str) -> Result<bool> {
    let ids = deleted_with(conn, id)?;
    let this = integrity::ledger::this_device().ok();
    // Play of this device's own that goes is a change of the player's.
    for game_id in &ids {
        let own: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE game_id = ?1 AND device_id = ?2)",
            params![game_id, this],
            |row| row.get(0),
        )?;
        if own {
            settings::note_player_change(conn)?;
            break;
        }
    }
    let mut deleted = false;
    for game_id in &ids {
        let found = conn
            .query_row("SELECT * FROM games WHERE id = ?1", [game_id], row_to_game)
            .optional()?;
        // A game of another PC names paths on that PC. One of this PC is
        // kept out by its program, its launcher id, and its folder where that
        // tells the game, see `Install::marks`, so an update that changes the
        // program it names keeps it out, while other games in a folder they
        // share still come.
        let marks = found
            .filter(|game| game.origin_device_id.is_none() || game.origin_device_id == this)
            .map(|game| crate::discovery::Install::of_game(&game).marks());
        if let Some((paths, id)) = marks {
            for path in paths {
                let key = folder_key(&path);
                if !key.is_empty() {
                    crate::db::repo::offered::mark_removed_in(conn, &key)?;
                }
            }
            if let Some(id) = id {
                crate::db::repo::offered::mark_removed_id_in(conn, &id)?;
            }
        }
        let sessions: Vec<String> = {
            let mut stmt = conn
                .prepare("SELECT id FROM sessions WHERE game_id = ?1 ORDER BY started_at_wall")?;
            let rows = stmt.query_map([game_id], |row| row.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for session_id in &sessions {
            integrity::ledger::record_removed(conn, session_id, "game_deleted")?;
        }
        deleted |= conn.execute("DELETE FROM games WHERE id = ?1", [game_id])? > 0;
        // What the player chose for it goes with it, here.
        choices::forget(conn, game_id)?;
    }
    // The events go with the sessions, and the row numbers of the newest
    // can come back, which remembered checks go by.
    if deleted {
        integrity::forget_checks();
        // The game it counted as no longer shows its choices.
        choices::show_all(conn)?;
    }
    Ok(deleted)
}

/// The games deleting `id` removes: the game and the other installs on this
/// PC that count as it. Games of other PCs that count as it stay, with their
/// play, and show as games of their own, as that play is theirs.
pub(crate) fn deleted_with(conn: &rusqlite::Connection, id: &str) -> Result<Vec<String>> {
    let this = integrity::ledger::this_device().ok();
    let mut stmt = conn.prepare_cached(
        "SELECT game_links.game_id FROM game_links
         JOIN games ON games.id = game_links.game_id
         WHERE game_links.linked_game_id = ?1
           AND (games.origin_device_id IS NULL OR games.origin_device_id IS ?2)",
    )?;
    let mut ids = vec![id.to_owned()];
    for row in stmt.query_map(params![id, this], |row| row.get::<_, String>(0))? {
        ids.push(row?);
    }
    Ok(ids)
}

/// Makes a game count only while no other game runs, or always again. The
/// rest of its metadata stays as it is.
pub fn set_steps_aside(db: &Database, id: &str, steps_aside: bool) -> Result<Game> {
    db.with_transaction(|conn| set_steps_aside_in(conn, id, steps_aside))
}

/// `set_steps_aside` on `conn`, as in a transaction of the caller. Returns
/// the game shown, whose switch it is.
pub(crate) fn set_steps_aside_in(
    conn: &rusqlite::Connection,
    id: &str,
    steps_aside: bool,
) -> Result<Game> {
    choose_by_player(conn, id, Choice::StepsAside, choices::flag(steps_aside))
}

/// Makes a game one of the player's favorites, or no longer. The rest of
/// its metadata stays as it is. Returns the game shown, whose heart it is.
pub fn set_favorite(db: &Database, id: &str, favorite: bool) -> Result<Game> {
    db.with_transaction(|conn| {
        choose_by_player(conn, id, Choice::Favorite, choices::flag(favorite))
    })
}

/// `choices::choose` for a flag the player sets, with the note of the change
/// in the same transaction. Returns the game shown, which shows the flag.
fn choose_by_player(
    conn: &rusqlite::Connection,
    id: &str,
    choice: Choice,
    value: &str,
) -> Result<Game> {
    if choices::choose(conn, id, choice, value)? {
        settings::note_player_change(conn)?;
        choices::show_all(conn)?;
    }
    let shown = shown_id(conn, id)?;
    conn.query_row("SELECT * FROM games WHERE id = ?1", [&shown], row_to_game)
        .map_err(map_db)
}

/// Stores the launcher's own id for a game. The rest of its metadata stays.
pub fn set_launcher_id(db: &Database, id: &str, launcher_id: &str) -> Result<Game> {
    db.with_transaction(|conn| set_launcher_id_in(conn, id, launcher_id))
}

/// `set_launcher_id` on `conn`, as in a transaction of the caller.
pub(crate) fn set_launcher_id_in(
    conn: &rusqlite::Connection,
    id: &str,
    launcher_id: &str,
) -> Result<Game> {
    change_metadata_in(conn, id, |metadata| {
        metadata.launcher_id = Some(launcher_id.to_owned());
    })
}

/// Drops the launcher's id of a game, as nothing confirms it. The rest of
/// its metadata stays.
pub(crate) fn clear_launcher_id(db: &Database, id: &str) -> Result<Game> {
    db.with_transaction(|conn| change_metadata_in(conn, id, |metadata| metadata.launcher_id = None))
}

/// Whether a game stands in for one the library lacked, see `db::dangling`.
pub(crate) fn is_stand_in(game: &Game) -> bool {
    serde_json::from_str::<GameMetadata>(&game.metadata_json)
        .is_ok_and(|metadata| metadata.stand_in)
}

/// Whether the row of `games` in a query is a stand-in, as `is_stand_in`
/// reads it, in SQL. Metadata that does not read is none.
pub(crate) const STAND_IN_SQL: &str = "COALESCE(CASE WHEN json_valid(games.metadata_json)
     THEN json_extract(games.metadata_json, '$.stand_in') END, 0) = 1";

/// The metadata of a stand-in's real row, `theirs`, with what the player
/// chose for the stand-in, `ours`: a favorite, a game that counts only
/// alone, and the cover picked with its cut. A choice made on either side
/// holds.
pub(crate) fn keep_stand_in_choices(ours: GameMetadata, mut theirs: GameMetadata) -> GameMetadata {
    theirs.favorite |= ours.favorite;
    theirs.steps_aside |= ours.steps_aside;
    if let Some(cover) = ours.preferred_cover_asset_id {
        if let Some(crop) = ours.cover_crops.get(&cover) {
            theirs.cover_crops.insert(cover.clone(), *crop);
        }
        theirs.preferred_cover_asset_id = Some(cover);
    }
    theirs
}

/// The ids of the stand-ins in `conn`, see `db::dangling`.
pub(crate) fn stand_in_ids(conn: &rusqlite::Connection) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(&format!("SELECT id FROM games WHERE {STAND_IN_SQL}"))?;
    let rows = stmt.query_map([], |row| row.get(0))?;
    rows.collect::<rusqlite::Result<_>>().map_err(map_db)
}

/// The rows in `conn` of the games `ids` that are no stand-ins.
fn real_rows_in(conn: &rusqlite::Connection, ids: &[String]) -> Result<Vec<Game>> {
    let mut stmt = conn.prepare("SELECT * FROM games WHERE id = ?1")?;
    let mut rows = Vec::new();
    for id in ids {
        let row = stmt.query_row([id], row_to_game).optional()?;
        rows.extend(row.filter(|game| !is_stand_in(game)));
    }
    Ok(rows)
}

/// Puts the rows of the games this PC knew before a restore, in `local`,
/// in place of the stand-ins of their ids in `conn`, the restored library,
/// as the restore keeps what this PC knows of a device, see
/// `ledger::keep_seen`. Each keeps where the backup says it comes from, the
/// backup's artwork, which the restore takes, and what the player chose for
/// the stand-in, see `keep_stand_in_choices`, and takes the choices of the
/// game here where they are newer than the backup's, see `choices`, with
/// its own values as its row's. A program, folder or launcher comes along
/// only from a game of this PC, `this`, or for a stand-in of play this PC
/// did not record, so the tracker never watches for this PC's own play what
/// another device named. Returns the title each game brought, which the
/// restore keeps once its games say whose they are, see
/// `choices::keep_real_titles`.
pub(crate) fn keep_known(
    conn: &rusqlite::Connection,
    local: &Database,
    this: &str,
) -> Result<Vec<(String, String)>> {
    let stand_ins = stand_in_ids(conn)?;
    if stand_ins.is_empty() {
        return Ok(Vec::new());
    }
    let known = local.with_conn(|local| real_rows_in(local, &stand_ins))?;
    let read = choices::read_metadata;
    let mut titles = Vec::new();
    for game in &known {
        let Some(stand_in) = conn
            .query_row("SELECT * FROM games WHERE id = ?1", [&game.id], row_to_game)
            .optional()?
            .filter(is_stand_in)
        else {
            continue;
        };
        let own_play: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE game_id = ?1 AND device_id = ?2)",
            params![game.id, this],
            |row| row.get(0),
        )?;
        let ours = game
            .origin_device_id
            .as_deref()
            .is_none_or(|origin| origin == this);
        let program = ours || !own_play;
        // Its own values, which its row here may hide behind a choice of a
        // game linked to it, as the stand-in's row there may, see `choices`,
        // and its choices, which stay by the clock as a merge's do.
        let (mut title, mut hidden) = (game.title.clone(), game.is_hidden);
        let mut theirs = read(&game.metadata_json);
        let held = local.with_conn(|local| {
            choices::own_row(
                local,
                "main",
                &game.id,
                false,
                &mut title,
                &mut hidden,
                &mut theirs,
            )?;
            choices::registers_of(local, &game.id)
        })?;
        choices::take_registers(conn, &game.id, &held)?;
        let (mut standing_hidden, mut standing) =
            (stand_in.is_hidden, read(&stand_in.metadata_json));
        let ignored = &mut String::new();
        choices::own_row(
            conn,
            "main",
            &game.id,
            false,
            ignored,
            &mut standing_hidden,
            &mut standing,
        )?;
        choices::forget_own(conn, &game.id)?;
        theirs.preferred_cover_asset_id = None;
        theirs.cover_crops.clear();
        if !program {
            theirs.launcher_id = None;
        }
        let taken = |value: &Option<String>| value.clone().filter(|_| program);
        conn.execute(
            "UPDATE games SET executable_path = ?2, install_folder = ?3, launcher_source = ?4,
                 created_at = ?5
             WHERE id = ?1",
            params![
                game.id,
                taken(&game.executable_path),
                taken(&game.install_folder),
                taken(&game.launcher_source),
                game.created_at,
            ],
        )?;
        choices::write_values(
            conn,
            &game.id,
            &title,
            standing_hidden || hidden,
            &choices::metadata_json(&keep_stand_in_choices(standing, theirs))?,
        )?;
        titles.push((game.id.clone(), title));
    }
    Ok(titles)
}

/// The launcher's own id for a game, when it was imported from a launcher.
pub fn launcher_id(game: &Game) -> Option<String> {
    serde_json::from_str::<GameMetadata>(&game.metadata_json)
        .ok()?
        .launcher_id
}

/// `change_metadata_in` in a transaction of its own.
#[cfg(test)]
pub(crate) fn change_metadata(
    db: &Database,
    id: &str,
    change: impl FnOnce(&mut GameMetadata),
) -> Result<Game> {
    db.with_transaction(|conn| change_metadata_in(conn, id, change))
}

/// Reads a game's metadata, changes it and writes it back, in a transaction
/// of the caller, so two changes at once both stay. A change that leaves it
/// as it was writes nothing.
pub(crate) fn change_metadata_in(
    conn: &rusqlite::Connection,
    id: &str,
    change: impl FnOnce(&mut GameMetadata),
) -> Result<Game> {
    let game = conn.query_row("SELECT * FROM games WHERE id = ?1", [id], row_to_game)?;
    let mut metadata: GameMetadata = serde_json::from_str(&game.metadata_json).unwrap_or_default();
    let before = serde_json::to_string(&metadata).ok();
    change(&mut metadata);
    let metadata_json = serde_json::to_string(&metadata)
        .map_err(|error| VaultimeError::Database(format!("invalid metadata json: {error}")))?;
    if before.as_ref() == Some(&metadata_json) {
        return Ok(game);
    }
    conn.execute(
        "UPDATE games SET metadata_json = ?1, updated_at = datetime('now') WHERE id = ?2",
        params![metadata_json, id],
    )?;
    conn.query_row("SELECT * FROM games WHERE id = ?1", [id], row_to_game)
        .map_err(map_db)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::connection::Database;

    fn test_db() -> Database {
        Database::open_in_memory().expect("in-memory db")
    }

    #[test]
    fn others_program_stays_out() {
        // A restored library with a stand-in of this PC's play, and this
        // PC's library before, which knew the game as one of the laptop's.
        let restored = test_db();
        let local = test_db();
        restored
            .with_conn(|conn| {
                conn.execute_batch(
                    r#"INSERT INTO devices (id, platform, app_version) VALUES ('desktop', 'linux', '');
                     INSERT INTO games (id, title, metadata_json, origin_device_id)
                         VALUES ('tunic', 'Game not in the backup', '{"stand_in":true}', NULL);
                     INSERT INTO sessions (id, game_id, device_id, started_at_wall)
                         VALUES ('own', 'tunic', 'desktop', '2026-12-01T20:00:00.000Z');"#,
                )
                .map_err(map_db)
            })
            .unwrap();
        local
            .with_conn(|conn| {
                conn.execute_batch(
                    r#"INSERT INTO devices (id, platform, app_version) VALUES ('laptop', 'linux', '');
                     INSERT INTO games (id, title, executable_path, launcher_source,
                                        metadata_json, origin_device_id)
                         VALUES ('tunic', 'Tunic', '/games/Tunic.exe', 'steam',
                                 '{"launcher_id":"553420"}', 'laptop');"#,
                )
                .map_err(map_db)
            })
            .unwrap();
        restored
            .with_conn(|conn| keep_known(conn, &local, "desktop"))
            .unwrap();
        // It takes the title, and no program, folder or launcher another PC
        // named for this PC's own play.
        let game = get_game(&restored, "tunic").unwrap();
        assert!(!is_stand_in(&game));
        assert_eq!(launcher_id(&game), None);
        assert_eq!(game.title, "Tunic");
        assert_eq!((game.executable_path, game.launcher_source), (None, None));
    }

    #[test]
    fn known_game_keeps_newer_choices() {
        use crate::db::repo::choices::{self, Choice};
        // The restored library holds the backup's choices for its stand-in,
        // this PC's library before newer and older ones, and the title the
        // game had of its own while it showed a linked game's.
        let restored = test_db();
        let local = test_db();
        let at = |ms: i64| clock::of_wall_ms(ms);
        restored
            .with_conn(|conn| {
                conn.execute_batch(
                    r#"INSERT INTO games (id, title, metadata_json)
                         VALUES ('tunic', 'Game not in the backup', '{"stand_in":true}');"#,
                )?;
                conn.execute(
                    "INSERT INTO game_choices (game_id, choice, value, clock) VALUES
                         ('tunic', 'favorite', '0', ?1), ('tunic', 'hidden', '0', ?2)",
                    params![at(5), at(4)],
                )?;
                Ok(())
            })
            .unwrap();
        local
            .with_conn(|conn| {
                conn.execute_batch(
                    "INSERT INTO games (id, title, metadata_json)
                         VALUES ('tunic', 'Tunic, shown', '{}');",
                )?;
                conn.execute(
                    "INSERT INTO game_choices (game_id, choice, value, clock) VALUES
                         ('tunic', 'favorite', '1', ?1), ('tunic', 'hidden', '1', ?2),
                         ('tunic', 'title', 'Tunic', ?3)",
                    params![at(9), at(3), crate::constants::CHOICE_OWN_CLOCK],
                )?;
                Ok(())
            })
            .unwrap();
        restored
            .with_conn(|conn| {
                keep_known(conn, &local, "desktop")?;
                choices::show_all(conn).map(drop)
            })
            .unwrap();
        let game = get_game(&restored, "tunic").unwrap();
        assert_eq!((game.title.as_str(), game.is_hidden), ("Tunic", false));
        let held = |choice| {
            restored
                .with_conn(|conn| choices::register(conn, "tunic", choice))
                .unwrap()
        };
        assert_eq!(held(Choice::Favorite), Some(("1".into(), at(9))));
        assert_eq!(held(Choice::Hidden), Some(("0".into(), at(4))));
        assert_eq!(held(Choice::Title), None);
    }

    #[test]
    fn known_game_keeps_own_title() {
        use crate::db::repo::choices;
        // The restored library holds a stand-in with an install linked to
        // it that the player named on its own, and this PC knew the game.
        let restored = test_db();
        let local = test_db();
        restored
            .with_conn(|conn| {
                conn.execute_batch(
                    r#"INSERT INTO games (id, title, metadata_json)
                         VALUES ('tunic', 'Game not in the backup', '{"stand_in":true}'),
                                ('demo', 'Tunic, demo', '{}');
                     INSERT INTO game_links (game_id, linked_game_id, clock)
                         VALUES ('demo', 'tunic', 1);"#,
                )?;
                conn.execute(
                    "INSERT INTO game_choices (game_id, choice, value, clock)
                         VALUES ('demo', 'title', 'Tunic, demo', ?1)",
                    [clock::of_wall_ms(5)],
                )?;
                Ok(())
            })
            .unwrap();
        local
            .with_conn(|conn| {
                conn.execute_batch(
                    "INSERT INTO games (id, title, metadata_json) VALUES ('tunic', 'Tunic', '{}');",
                )?;
                Ok(())
            })
            .unwrap();
        restored
            .with_conn(|conn| {
                let titles = keep_known(conn, &local, "desktop")?;
                choices::keep_real_titles(conn, &titles)?;
                choices::show_all(conn).map(drop)
            })
            .unwrap();
        assert_eq!(get_game(&restored, "tunic").unwrap().title, "Tunic");
        assert_eq!(get_game(&restored, "demo").unwrap().title, "Tunic, demo");
        // Right after the install's, so any title chosen since wins.
        let kept = restored
            .with_conn(|conn| choices::register(conn, "tunic", Choice::Title))
            .unwrap();
        assert_eq!(kept, Some(("Tunic".into(), clock::of_wall_ms(5) + 1)));
    }

    #[test]
    fn create_and_get() {
        let db = test_db();
        let input = CreateGame {
            title: "Test Game".into(),
            executable_path: Some("/usr/bin/game".into()),
            install_folder: None,
            launcher_source: None,
        };
        let game = create_game(&db, &input).unwrap();
        assert_eq!(game.title, "Test Game");

        let fetched = get_game(&db, &game.id).unwrap();
        assert_eq!(fetched.id, game.id);
    }

    #[test]
    fn hidden_games_stay_listed_flagged() {
        let db = test_db();
        let g1 = create_game(
            &db,
            &CreateGame {
                title: "Visible".into(),
                executable_path: None,
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();

        let g2 = create_game(
            &db,
            &CreateGame {
                title: "Hidden".into(),
                executable_path: None,
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();

        update_game(
            &db,
            &g2.id,
            &UpdateGame {
                title: None,
                executable_path: None,
                install_folder: None,
                launcher_source: None,
                is_hidden: Some(true),
            },
        )
        .unwrap();

        let all = list_all_games(&db).unwrap();
        assert_eq!(all.len(), 2);
        let hidden: Vec<&str> = all
            .iter()
            .filter(|game| game.is_hidden)
            .map(|game| game.id.as_str())
            .collect();
        assert_eq!(hidden, [g2.id.as_str()]);
        assert!(all.iter().any(|game| game.id == g1.id && !game.is_hidden));
    }

    #[test]
    fn update_partial() {
        let db = test_db();
        let game = create_game(
            &db,
            &CreateGame {
                title: "Original".into(),
                executable_path: Some("/bin/orig".into()),
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();

        let updated = update_game(
            &db,
            &game.id,
            &UpdateGame {
                title: Some("Renamed".into()),
                executable_path: None,
                install_folder: None,
                launcher_source: None,
                is_hidden: None,
            },
        )
        .unwrap();

        assert_eq!(updated.title, "Renamed");
        assert_eq!(updated.executable_path.as_deref(), Some("/bin/orig"));
    }

    #[test]
    fn editing_clears_stand_in() {
        let db = test_db();
        let game = create_game(
            &db,
            &CreateGame {
                title: crate::db::dangling::STAND_IN_TITLE.into(),
                executable_path: None,
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();
        change_metadata(&db, &game.id, |metadata| {
            metadata.stand_in = true;
            metadata.favorite = true;
        })
        .unwrap();
        let in_sql = || {
            db.with_conn(|conn| {
                conn.query_row(
                    &format!("SELECT {STAND_IN_SQL} FROM games WHERE id = ?1"),
                    [&game.id],
                    |row| row.get::<_, bool>(0),
                )
                .map_err(map_db)
            })
            .unwrap()
        };
        assert!(in_sql());
        let update = |title: Option<&str>, exe: Option<&str>, hidden: Option<bool>| {
            let input = UpdateGame {
                title: title.map(Into::into),
                executable_path: exe.map(Into::into),
                install_folder: None,
                launcher_source: None,
                is_hidden: hidden,
            };
            update_game(&db, &game.id, &input).unwrap()
        };
        // Hiding it, or saving it as it is, keeps it a stand-in.
        assert!(is_stand_in(&update(None, None, Some(true))));
        assert!(is_stand_in(&update(
            Some(crate::db::dangling::STAND_IN_TITLE),
            Some(""),
            None
        )));
        let renamed = update(Some("Hades"), None, None);
        assert!(!is_stand_in(&renamed));
        assert!(!in_sql());
        let metadata: GameMetadata = serde_json::from_str(&renamed.metadata_json).unwrap();
        assert!(metadata.favorite);
        // Pointing it at a program makes it the player's too.
        change_metadata(&db, &game.id, |metadata| metadata.stand_in = true).unwrap();
        assert!(!is_stand_in(&update(None, Some("/games/Hades"), None)));
    }

    #[test]
    fn stand_in_play_counts_apart() {
        let db = test_db();
        let added = |title: &str| {
            let game = CreateGame {
                title: title.into(),
                executable_path: None,
                install_folder: None,
                launcher_source: None,
            };
            create_game(&db, &game).unwrap().id
        };
        let (by_hand, stand_in) = (added("Hades"), added("Game not in the backup"));
        change_metadata(&db, &stand_in, |metadata| metadata.stand_in = true).unwrap();
        // Its play counts for no game added by hand, also as a linked copy.
        let launchers = db.with_conn(launchers_in).unwrap();
        assert_eq!(launchers[&by_hand], None);
        assert_eq!(
            launchers[&stand_in].as_deref(),
            Some(crate::constants::STAND_IN_LAUNCHER)
        );
        link_game(&db, &stand_in, Some(&by_hand)).unwrap();
        let links = list_game_links(&db).unwrap();
        assert!(
            links
                .iter()
                .all(|link| link.stand_in == (link.game_id == stand_in))
        );
    }

    #[test]
    fn delete_removes_game() {
        let db = test_db();
        let game = create_game(
            &db,
            &CreateGame {
                title: "Doomed".into(),
                executable_path: Some("C:/Games/Doomed/doomed.exe".into()),
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();

        assert!(delete_game(&db, &game.id).unwrap());
        assert!(!delete_game(&db, &game.id).unwrap());
        assert!(
            crate::db::repo::offered::keys(&db)
                .unwrap()
                .contains(&folder_key("C:/Games/Doomed/doomed.exe"))
        );
    }

    #[test]
    fn delete_marks_launcher_folder_only() {
        // A scanned game's folder may hold other games, a launcher's is its own.
        let db = test_db();
        let add = |title: &str, program: &str, source: &str| {
            create_game(
                &db,
                &CreateGame {
                    title: title.into(),
                    executable_path: Some(program.into()),
                    install_folder: Some("/usr/games".into()),
                    launcher_source: Some(source.into()),
                },
            )
            .unwrap()
        };
        let marks = || crate::db::repo::offered::keys(&db).unwrap();
        let scanned = add("SuperTux", "/usr/games/supertux2", "folder_scan");
        assert!(delete_game(&db, &scanned.id).unwrap());
        assert!(marks().contains(&folder_key("/usr/games/supertux2")));
        assert!(!marks().contains(&folder_key("/usr/games")));
        let listed = add("Frozen Bubble", "/usr/games/frozen-bubble", "lutris");
        assert!(delete_game(&db, &listed.id).unwrap());
        assert!(marks().contains(&folder_key("/usr/games")));
    }

    #[test]
    fn delete_marks_launcher_id() {
        // Lutris names the folder distro games share, Steam a folder of the game's own.
        use crate::db::repo::offered;
        let db = test_db();
        let add = |program: &str, folder: &str, source: &str, id: &str| {
            let game = create_game(
                &db,
                &CreateGame {
                    title: id.into(),
                    executable_path: Some(program.into()),
                    install_folder: Some(folder.into()),
                    launcher_source: Some(source.into()),
                },
            )
            .unwrap();
            set_launcher_id(&db, &game.id, id).unwrap()
        };
        let lutris = add("/usr/games/supertux2", "/usr/games", "lutris", "supertux");
        let steam = add("/steam/Tunic/Tunic.exe", "/steam/Tunic", "steam", "553420");
        assert!(delete_game(&db, &lutris.id).unwrap());
        assert!(delete_game(&db, &steam.id).unwrap());
        let removed = db.with_conn(offered::marks_in).unwrap().removed;
        let paths = [
            "/usr/games/supertux2",
            "/steam/Tunic/Tunic.exe",
            "/steam/Tunic",
        ];
        assert_eq!(removed.paths, paths.map(folder_key).into_iter().collect());
        let ids = [("lutris", "supertux"), ("steam", "553420")];
        let ids = ids.map(|(source, id)| (source.to_owned(), id.to_owned()));
        assert_eq!(removed.ids, ids.into_iter().collect());
    }

    #[test]
    fn delete_waits_for_moving_ledger() {
        let db = test_db();
        let game = create_game(
            &db,
            &CreateGame {
                title: "Doomed".into(),
                executable_path: Some("C:/Games/Doomed/doomed.exe".into()),
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();
        let moving = crate::backup::ledger_moves(&db);
        std::thread::scope(|scope| {
            let deleting = scope.spawn(|| delete_game(&db, &game.id));
            std::thread::sleep(std::time::Duration::from_millis(200));
            assert!(!deleting.is_finished());
            assert!(get_game(&db, &game.id).is_ok());
            drop(moving);
            assert!(deleting.join().unwrap().unwrap());
        });
    }

    fn titled(db: &Database, title: &str, launcher: &str) -> String {
        create_game(
            db,
            &CreateGame {
                title: title.into(),
                executable_path: Some(format!("/{launcher}/{title}.exe")),
                install_folder: None,
                launcher_source: Some(launcher.into()),
            },
        )
        .unwrap()
        .id
    }

    fn shown(db: &Database) -> Vec<String> {
        list_shown_games(db)
            .unwrap()
            .into_iter()
            .map(|game| game.id)
            .collect()
    }

    #[test]
    fn favorite_keeps_other_metadata() {
        let db = test_db();
        let hades = titled(&db, "Hades II", "steam");
        set_launcher_id(&db, &hades, "1145350").unwrap();

        let favorite = set_favorite(&db, &hades, true).unwrap();
        let metadata: GameMetadata = serde_json::from_str(&favorite.metadata_json).unwrap();
        assert!(metadata.favorite);
        assert_eq!(metadata.launcher_id.as_deref(), Some("1145350"));

        let plain = set_favorite(&db, &hades, false).unwrap();
        assert!(!plain.metadata_json.contains("favorite"));
        assert!(set_favorite(&db, "missing", true).is_err());
    }

    #[test]
    fn unchanged_metadata_not_written() {
        let db = test_db();
        let hades = titled(&db, "Hades II", "steam");
        let old = "2020-01-01 00:00:00";
        db.with_conn(|conn| {
            conn.execute("UPDATE games SET updated_at = ?1", [old])
                .map_err(map_db)
        })
        .unwrap();

        let same = change_metadata(&db, &hades, |_| {}).unwrap();
        assert_eq!(same.updated_at, old);
        let changed = change_metadata(&db, &hades, |metadata| metadata.favorite = true).unwrap();
        assert_ne!(changed.updated_at, old);
    }

    #[test]
    fn linked_installs_count_as_one() {
        // Two installs of one game, until the player unlinks them.
        let db = test_db();
        let steam = titled(&db, "Cyberpunk 2077", "steam");
        let gog = titled(&db, "Cyberpunk 2077", "gog");

        link_game(&db, &gog, Some(&steam)).unwrap();
        assert_eq!(shown(&db), std::slice::from_ref(&steam));
        assert_eq!(links(&db).unwrap()[&gog], steam);
        // Both stay games of this PC, so the tracker keeps watching both.
        assert_eq!(list_local_games(&db).unwrap().len(), 2);
        let set = db.with_conn(|conn| linked_set(conn, &gog)).unwrap();
        assert_eq!(set, [steam.clone(), gog.clone()]);

        link_game(&db, &gog, None).unwrap();
        assert_eq!(shown(&db).len(), 2);
        assert!(links(&db).unwrap().is_empty());
    }

    #[test]
    fn links_never_chain_move_along() {
        let db = test_db();
        let steam = titled(&db, "Cyberpunk 2077", "steam");
        let gog = titled(&db, "Cyberpunk 2077", "gog");
        let xbox = titled(&db, "Cyberpunk 2077", "xbox");
        let laptop = titled(&db, "Cyberpunk 2077", "steam");
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE games SET origin_device_id = 'laptop' WHERE id = ?1",
                [&laptop],
            )
            .map_err(map_db)
        })
        .unwrap();

        assert!(link_game(&db, &steam, Some(&steam)).is_err());
        link_game(&db, &gog, Some(&steam)).unwrap();
        link_game(&db, &laptop, Some(&steam)).unwrap();
        // A game that counts as another one is no target.
        let refused = link_game(&db, &xbox, Some(&gog)).unwrap_err();
        assert!(
            refused
                .to_string()
                .contains("counts as another game already")
        );
        // Nor is a game of another PC.
        assert!(link_game(&db, &xbox, Some(&laptop)).is_err());

        // The target counts as another game now, and what counted as it
        // follows, so the map stays flat.
        link_game(&db, &steam, Some(&xbox)).unwrap();
        let map = links(&db).unwrap();
        assert_eq!(map.len(), 3);
        assert!(map.values().all(|target| *target == xbox));
        assert_eq!(shown(&db), std::slice::from_ref(&xbox));
        // The links that moved along count as made with the new one, so no
        // removal from before it takes them away.
        let clocks: Vec<i64> = db
            .with_conn(|conn| {
                let mut stmt = conn.prepare("SELECT clock FROM game_links")?;
                let rows = stmt.query_map([], |row| row.get(0))?;
                rows.collect::<rusqlite::Result<_>>().map_err(map_db)
            })
            .unwrap();
        assert!(clocks.iter().all(|clock| *clock == clocks[0]), "{clocks:?}");
    }

    #[test]
    fn refused_link_keeps_old_one() {
        let db = test_db();
        let steam = titled(&db, "Cyberpunk 2077", "steam");
        let gog = titled(&db, "Cyberpunk 2077", "gog");
        let xbox = titled(&db, "Cyberpunk 2077", "xbox");
        link_game(&db, &gog, Some(&steam)).unwrap();
        link_game(&db, &xbox, Some(&steam)).unwrap();

        // Outside a transaction too, so nothing rolls back for it.
        let refused = db.with_conn(|conn| link_in(conn, &gog, Some(&xbox)));
        assert!(refused.is_err());
        assert!(
            db.with_conn(|conn| link_in(conn, &gog, Some(&gog)))
                .is_err()
        );
        let map = links(&db).unwrap();
        assert_eq!(map.len(), 2);
        assert_eq!(map[&gog], steam);
    }
}
