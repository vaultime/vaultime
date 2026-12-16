// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Taking in the play a database that did not open still holds, when
//! Vaultime starts from its newest automatic backup instead. This device's
//! sessions recorded or grown after that backup come over byte for byte
//! from a copy of the database set aside, each only when its events form a
//! sound chain that this device's own keys pinned in that database's
//! ledger, and when it passes its check again in its new place. The new
//! ledger notes that it took them in. The choices made there come by the
//! clock, as in a merge, see `choices`, and a game the backup lacks with
//! its own values. Its copy takes numbers of the clock a library never
//! holds down first, see `clock::bring_in_range`. Sessions that ledger
//! notes the player removed since stay removed. Everything else stays only
//! in the database set aside, which never changes.

use std::fs;
use std::path::{Path, PathBuf};

use log::warn;
use rusqlite::{Connection, Transaction, TransactionBehavior, params};

use super::checks::{check_plain_schema, has_fresh_schema};
use super::merge::copy_notes;
use super::restore::create_dir;
use super::snapshot::table_columns;
use crate::assets::is_plain_name;
use crate::constants::DATABASE_FILE;
use crate::db::connection::Database;
use crate::db::models::Session;
use crate::db::repo::sessions::row_to_session;
use crate::db::repo::{choices, clock, map_db};
use crate::error::{Result, VaultimeError};
use crate::integrity::{self, ledger};

/// The schema name the copy of the database set aside is attached under.
const DAMAGED: &str = "damaged";

/// The side file of a database in WAL mode that holds its newest writes.
const WAL_SUFFIX: &str = "-wal";

/// Why nothing came in from a database that does not read.
const NOT_A_DATABASE: &str = "its file does not read as a database";

/// Why nothing came in from a database with other parts than this
/// version's.
const OTHER_TABLES: &str = "its tables are not the ones this Vaultime makes";

/// Why the new ledger notes a session removed that the ledger of the
/// database set aside notes removed.
const REMOVED_THERE: &str = "removed_in_damaged_database";

/// What a start from a backup took in from the database that did not open.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Rescued {
    /// Sessions of this device that came in or grew.
    pub taken: usize,
    /// Newer sessions of this device that did not read or did not pass
    /// their check, which stay only in the database set aside.
    pub left: usize,
    /// Sessions the backup brought back that the player removed since.
    pub removed: usize,
    /// Whether the list of its sessions broke off, so more may stay there.
    pub cut_short: bool,
    /// Why nothing of it read, when it did not.
    pub problem: Option<String>,
}

/// A session that passed its check there, with its events' hashes and
/// the first of its events this device lacks.
struct Checked {
    session: Session,
    hashes: Vec<(i64, Option<String>)>,
    from_sequence: i64,
}

/// Takes the sessions of this device that `staged`, a restored backup,
/// lacks or holds only the start of, from the database at `damaged`. It
/// reads a copy in `work`, a folder of the restore's own, which it removes
/// again. `source` names the database set aside in the ledger.
pub(super) fn take_in(staged: &Database, damaged: &Path, work: &Path, source: &str) -> Rescued {
    let copy = work.join(DATABASE_FILE);
    let rescued = copied(damaged, &copy).and_then(|()| take_in_from(staged, &copy, source));
    if let Err(error) = fs::remove_dir_all(work) {
        warn!("could not remove {}: {error}", work.display());
    }
    rescued.unwrap_or_else(|problem| {
        warn!("nothing came in from the database that did not open: {problem}");
        Rescued {
            problem: Some(problem.user_message()),
            ..Rescued::default()
        }
    })
}

/// Copies the database at `damaged` with its newest writes to `copy`, so
/// reading it changes nothing of the one set aside.
fn copied(damaged: &Path, copy: &Path) -> Result<()> {
    create_dir(copy.parent().unwrap_or(copy))?;
    let wal = |path: &Path| PathBuf::from(format!("{}{WAL_SUFFIX}", path.display()));
    let failed =
        |error: std::io::Error| VaultimeError::Backup(format!("it could not be copied: {error}"));
    fs::copy(damaged, copy).map_err(failed)?;
    if wal(damaged).exists() {
        fs::copy(wal(damaged), wal(copy)).map_err(failed)?;
    }
    Ok(())
}

/// Opens the copy at `copy` once its parts are the ones this version makes,
/// before any row of it is read. One whose update to this version failed,
/// as on a full disk, takes the migrations it lacks first. Only these write
/// to the copy, so no trigger of it runs, and one with parts that could
/// run is refused before them.
fn opened_current(copy: &Path) -> Result<Connection> {
    let fresh = |conn: &Connection| {
        has_fresh_schema(conn).map_err(|error| {
            warn!("the database that did not open does not read: {error}");
            VaultimeError::Backup(NOT_A_DATABASE.into())
        })
    };
    let damaged = Connection::open(copy).map_err(map_db)?;
    if fresh(&damaged)? {
        return Ok(damaged);
    }
    drop(damaged);
    check_plain_schema(copy).map_err(|error| match error {
        VaultimeError::Refused(_) => VaultimeError::Refused(OTHER_TABLES.into()),
        error => {
            warn!("the database that did not open does not read: {error}");
            VaultimeError::Backup(NOT_A_DATABASE.into())
        }
    })?;
    if let Err(error) = Database::open(copy) {
        warn!("the database that did not open did not take this version's migrations: {error}");
        return Err(VaultimeError::Backup(
            "it did not take the update to this version".into(),
        ));
    }
    let damaged = Connection::open(copy).map_err(map_db)?;
    if !fresh(&damaged)? {
        return Err(VaultimeError::Refused(OTHER_TABLES.into()));
    }
    Ok(damaged)
}

fn take_in_from(staged: &Database, copy: &Path, source: &str) -> Result<Rescued> {
    let damaged = opened_current(copy)?;
    clock::bring_in_range(&damaged)?;
    let this = ledger::this_device()?;
    let keys = ledger::own_keys()?;
    let (ids, whole) = session_ids(&damaged, &this);
    let mut rescued = Rescued {
        cut_short: !whole,
        ..Rescued::default()
    };
    let mut checked = Vec::new();
    for id in ids {
        match check(&damaged, staged, &id, &keys) {
            Ok(Some(found)) => checked.push(found),
            Ok(None) => {}
            Err(problem) => {
                warn!("session {id} stays in the database that did not open: {problem}");
                rescued.left += 1;
            }
        }
    }
    let removed = removed_since(&damaged, staged, &keys)?;
    drop(damaged);
    staged.with_conn(|conn| {
        conn.execute(
            &format!("ATTACH DATABASE ?1 AS {DAMAGED}"),
            [copy.to_string_lossy()],
        )?;
        let copied = copy_checked(conn, &checked, &removed, source, &mut rescued);
        let detached = conn
            .execute_batch(&format!("DETACH DATABASE {DAMAGED}"))
            .map_err(map_db);
        copied.and(detached)
    })?;
    Ok(rescued)
}

/// The ids of `device`'s sessions, as far as they read, and whether all of
/// them did.
fn session_ids(conn: &Connection, device: &str) -> (Vec<String>, bool) {
    let mut ids = Vec::new();
    let read = conn
        .prepare("SELECT id FROM sessions WHERE device_id = ?1")
        .and_then(|mut stmt| {
            for id in stmt.query_map([device], |row| row.get(0))? {
                ids.push(id?);
            }
            Ok(())
        });
    if let Err(error) = &read {
        warn!("the sessions of the database that did not open read only in part: {error}");
    }
    (ids, read.is_ok())
}

/// The sessions `staged` holds that the database set aside lacks as the
/// player removed them there, which its ledger notes with this device's own
/// `keys`. A ledger of theirs that fails its check notes nothing.
fn removed_since(
    damaged: &Connection,
    staged: &Database,
    keys: &std::collections::HashSet<String>,
) -> Result<Vec<String>> {
    if ledger::any_broken(damaged, keys)? {
        return Ok(Vec::new());
    }
    let here: Vec<String> = staged.with_conn(|conn| {
        let mut stmt = conn.prepare("SELECT id FROM sessions")?;
        let ids = stmt.query_map([], |row| row.get(0))?;
        Ok(ids.collect::<rusqlite::Result<_>>()?)
    })?;
    Ok(here
        .into_iter()
        .filter(|id| {
            // One that does not read counts as there.
            let there = damaged
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?1)",
                    [id],
                    |row| row.get(0),
                )
                .unwrap_or(true);
            !there && ledger::removed_here(damaged, id).unwrap_or(false)
        })
        .collect())
}

/// Session `id` of the database set aside, when it holds more of it than
/// `staged` and passes its check with `keys`, this device's own.
fn check(
    damaged: &Connection,
    staged: &Database,
    id: &str,
    keys: &std::collections::HashSet<String>,
) -> Result<Option<Checked>> {
    let session =
        damaged.query_row("SELECT * FROM sessions WHERE id = ?1", [id], row_to_session)?;
    let hashes = event_hashes(damaged, "main", id)?;
    let (here, removed) = staged.with_conn(|conn| {
        Ok((
            event_hashes(conn, "main", id)?,
            ledger::removed_here(conn, id)?,
        ))
    })?;
    let from_sequence = match here.last() {
        None if removed => return Ok(None),
        None => 1,
        Some(_) if here.starts_with(&hashes) => return Ok(None),
        Some((newest, _)) if hashes.starts_with(&here) => newest + 1,
        Some(_) => {
            return Err(VaultimeError::Integrity(
                "its events differ from the restored ones".into(),
            ));
        }
    };
    let viewpoint = ledger::Viewpoint::Keys(keys);
    if let Some(problem) = integrity::validate_session_history_from(damaged, &session, viewpoint)? {
        return Err(VaultimeError::Integrity(format!(
            "it did not pass its check ({problem})"
        )));
    }
    Ok(Some(Checked {
        session,
        hashes,
        from_sequence,
    }))
}

/// The sequence and hash of each event of session `id` in `schema`.
fn event_hashes(conn: &Connection, schema: &str, id: &str) -> Result<Vec<(i64, Option<String>)>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT sequence, hash_self FROM {schema}.session_events
         WHERE session_id = ?1 ORDER BY sequence"
    ))?;
    let rows = stmt.query_map([id], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Copies each checked session in a step of its own, so one that does not
/// come in as checked stays out alone.
fn copy_checked(
    conn: &Connection,
    checked: &[Checked],
    removed: &[String],
    source: &str,
    rescued: &mut Rescued,
) -> Result<()> {
    let mut transaction = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    // The choices made there after the backup, by the clock, as a merge
    // takes them, also of the games the backup holds.
    choices::take_in(&transaction, DAMAGED)?;
    for found in checked {
        let step = transaction.savepoint()?;
        match copy_one(&step, found, source) {
            Ok(()) => {
                step.commit()?;
                rescued.taken += 1;
            }
            // Dropping the step takes back what it wrote.
            Err(problem) => {
                warn!(
                    "session {} stays in the database that did not open: {problem}",
                    found.session.id
                );
                rescued.left += 1;
            }
        }
    }
    for id in removed {
        let step = transaction.savepoint()?;
        match remove_one(&step, id) {
            Ok(()) => {
                step.commit()?;
                rescued.removed += 1;
            }
            Err(problem) => warn!("session {id} stays as the backup has it: {problem}"),
        }
    }
    transaction.commit()?;
    Ok(())
}

fn copy_one(conn: &Connection, found: &Checked, source: &str) -> Result<()> {
    let id = &found.session.id;
    let game = &found.session.game_id;
    let known: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.games WHERE id = ?1)",
        [game],
        |row| row.get(0),
    )?;
    if !known {
        // Game ids become folder names in the artwork cache.
        if !is_plain_name(game) {
            return Err(VaultimeError::Integrity(
                "its game has an id Vaultime cannot use".into(),
            ));
        }
        let games = copy_rows(conn, "games", "id = ?1", "")?;
        expect(conn.execute(&games, [game])?, 1)?;
        // Its own values, where its row there showed a linked game's choice.
        let listed = serde_json::to_string(&[game])
            .map_err(|error| VaultimeError::Backup(format!("game id not listed: {error}")))?;
        choices::take_own_values(conn, DAMAGED, &listed)?;
    }
    // A session that grew takes its newer row in place of the start of it.
    let columns = table_columns(conn, "main", "sessions")?;
    let newer_row = columns
        .iter()
        .map(|column| format!("{column} = excluded.{column}"))
        .collect::<Vec<_>>()
        .join(", ");
    let row = copy_rows(
        conn,
        "sessions",
        "id = ?1",
        &format!("ON CONFLICT(id) DO UPDATE SET {newer_row}"),
    )?;
    expect(conn.execute(&row, [id])?, 1)?;
    let events = copy_rows(
        conn,
        "session_events",
        "session_id = ?1 AND sequence >= ?2",
        "",
    )?;
    let newer = found
        .hashes
        .iter()
        .filter(|(sequence, _)| *sequence >= found.from_sequence)
        .count();
    expect(
        conn.execute(&events, params![id, found.from_sequence])?,
        newer,
    )?;
    // By the logical clock, as every merge, so a note that comes in later
    // from another device stays out where this one is newer.
    conn.execute(&copy_notes(DAMAGED, "session_id = ?1"), [id])?;
    let changed =
        || VaultimeError::Backup("it read differently from one moment to the next".into());
    if event_hashes(conn, "main", id)? != found.hashes {
        return Err(changed());
    }
    let Some((sequence, Some(hash))) = found.hashes.last() else {
        return Err(changed());
    };
    ledger::adopt(
        conn,
        id,
        *sequence,
        hash,
        &found.session.device_id,
        "recovery",
        source,
    )?;
    // What came in passes in its new place, as it did in the old one.
    let session = conn.query_row(
        "SELECT * FROM main.sessions WHERE id = ?1",
        [id],
        row_to_session,
    )?;
    if serde_json::to_value(&session).ok() != serde_json::to_value(&found.session).ok() {
        return Err(changed());
    }
    if let Some(problem) = integrity::validate_session_history(conn, &session)? {
        return Err(VaultimeError::Integrity(format!(
            "it did not pass its check here ({problem})"
        )));
    }
    Ok(())
}

/// Removes session `id`, which the player removed after the backup, and
/// its game when that went there too, as when the player deleted the game.
fn remove_one(conn: &Connection, id: &str) -> Result<()> {
    let game: String = conn.query_row(
        "SELECT game_id FROM main.sessions WHERE id = ?1",
        [id],
        |row| row.get(0),
    )?;
    conn.execute("DELETE FROM main.sessions WHERE id = ?1", [id])?;
    ledger::record_removed(conn, id, REMOVED_THERE)?;
    let deleted = conn.execute(
        &format!(
            "DELETE FROM main.games WHERE id = ?1
               AND NOT EXISTS (SELECT 1 FROM main.sessions WHERE game_id = ?1)
               AND NOT EXISTS (SELECT 1 FROM {DAMAGED}.games WHERE id = ?1)"
        ),
        [&game],
    )?;
    if deleted > 0 {
        choices::forget(conn, &game)?;
    }
    Ok(())
}

/// `INSERT` of `table`'s columns here from the database set aside, with
/// `conflict` saying what a row already here does.
fn copy_rows(conn: &Connection, table: &str, filter: &str, conflict: &str) -> Result<String> {
    let columns = table_columns(conn, "main", table)?.join(", ");
    Ok(format!(
        "INSERT INTO main.{table} ({columns})
         SELECT {columns} FROM {DAMAGED}.{table} WHERE {filter} {conflict}"
    ))
}

/// Stops the copy of a session unless it wrote the rows its check saw.
fn expect(written: usize, expected: usize) -> Result<()> {
    if written == expected {
        Ok(())
    } else {
        Err(VaultimeError::Backup(format!(
            "it wrote {written} rows where {expected} were checked"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::testing::{MINUTE, Pc};
    use crate::db::repo::{annotations, games, sessions};
    use crate::integrity::{STATUS_LOCAL, STATUS_RECOVERED};
    use rusqlite::OptionalExtension;

    /// Starts `pc` again from `backup` in a new database, after its database
    /// as it is now, changed by `damage`, did not open.
    fn started_again(pc: &Pc, backup: &Path, damage: impl FnOnce(&Path)) -> (Database, Rescued) {
        let damaged = set_aside(pc);
        damage(&damaged);
        started_from(pc, backup, &damaged)
    }

    /// A copy of `pc`'s database as it is now, its newest writes still in
    /// the side file, as a crash leaves them.
    fn set_aside(pc: &Pc) -> PathBuf {
        let damaged = pc.context.app_dir.join("damaged.db");
        for suffix in ["", WAL_SUFFIX] {
            let from = format!(
                "{}{suffix}",
                pc.context.app_dir.join(DATABASE_FILE).display()
            );
            fs::copy(from, format!("{}{suffix}", damaged.display())).unwrap();
        }
        damaged
    }

    fn started_from(pc: &Pc, backup: &Path, damaged: &Path) -> (Database, Rescued) {
        let fresh = Database::open(&pc.context.app_dir.join("fresh.db")).unwrap();
        let rescued =
            super::super::restore_after_damage(&fresh, &pc.assets, &pc.context, backup, damaged)
                .unwrap();
        (fresh, rescued)
    }

    fn found(db: &Database, id: &str) -> Option<Session> {
        sessions::list_all_sessions(db)
            .unwrap()
            .into_iter()
            .find(|session| session.id == id)
    }

    fn hashes(db: &Database, id: &str) -> Vec<(i64, Option<String>)> {
        db.with_conn(|conn| event_hashes(conn, "main", id)).unwrap()
    }

    #[test]
    fn newer_sessions_come_in() {
        let pc = Pc::new("desktop");
        let game = pc.game("Hades", None);
        let before = pc.play(&game, 30);
        let grown = sessions::create_session(&pc.db, &game, "desktop")
            .unwrap()
            .id;
        let backup = pc.back_up();
        sessions::end_session(&pc.db, &grown, 40 * MINUTE, 40 * MINUTE, 0, STATUS_LOCAL).unwrap();
        let later = pc.game("Celeste", None);
        let new = pc.play(&later, 20);
        let running = sessions::create_session(&pc.db, &later, "desktop")
            .unwrap()
            .id;
        let held = |id: &str| hashes(&pc.db, id);
        let (before_held, grown_held, new_held) = (held(&before), held(&grown), held(&new));

        let (fresh, rescued) = started_again(&pc, &backup, |_| {});
        assert_eq!(
            rescued,
            Rescued {
                taken: 3,
                ..Rescued::default()
            }
        );
        // Byte for byte, and checked as this device's own.
        assert_eq!(hashes(&fresh, &before), before_held);
        assert_eq!(hashes(&fresh, &grown), grown_held);
        assert_eq!(hashes(&fresh, &new), new_held);
        let session = |id: &str| found(&fresh, id).unwrap();
        assert_eq!(
            session(&grown).runtime_ms,
            40 * MINUTE,
            "it ended after the backup"
        );
        assert_eq!(session(&grown).integrity_status, STATUS_LOCAL);
        assert_eq!(session(&new).integrity_status, STATUS_LOCAL);
        // One still running there closes as after a crash.
        assert_eq!(session(&running).integrity_status, STATUS_RECOVERED);
        assert_eq!(games::get_game(&fresh, &later).unwrap().title, "Celeste");
        // Their slices saved with the restore.
        let counted = |id: &str| -> i64 {
            fresh
                .with_conn(|conn| {
                    Ok(conn.query_row(
                        "SELECT COALESCE(SUM(runtime_ms), 0) FROM play_slices WHERE session_id = ?1",
                        [id],
                        |row| row.get(0),
                    )?)
                })
                .unwrap()
        };
        assert_eq!(counted(&grown), 40 * MINUTE);
        assert_eq!(counted(&new), 20 * MINUTE);
    }

    /// The note of session `id` in `db` with its logical clock.
    fn note_of(db: &Database, id: &str) -> Option<(String, i64)> {
        db.with_conn(|conn| {
            conn.query_row(
                "SELECT note, clock FROM session_notes WHERE session_id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(map_db)
        })
        .unwrap()
    }

    #[test]
    fn notes_keep_their_clock() {
        let pc = Pc::new("desktop");
        let game = pc.game("Hades", None);
        let grown = sessions::create_session(&pc.db, &game, "desktop")
            .unwrap()
            .id;
        annotations::set_session_note(&pc.db, &grown, "Before the backup").unwrap();
        let backup = pc.back_up();
        annotations::set_session_note(&pc.db, &grown, "After it").unwrap();
        sessions::end_session(&pc.db, &grown, 40 * MINUTE, 40 * MINUTE, 0, STATUS_LOCAL).unwrap();
        let new = pc.play(&game, 20);
        annotations::set_session_note(&pc.db, &new, "A new one").unwrap();
        let held = |id: &str| note_of(&pc.db, id);
        let (grown_held, new_held) = (held(&grown), held(&new));

        let (fresh, rescued) = started_again(&pc, &backup, |_| {});
        assert_eq!(rescued.taken, 2);
        // So an older note a merge brings from another device stays out.
        assert_eq!(note_of(&fresh, &grown), grown_held);
        assert_eq!(note_of(&fresh, &new), new_held);
    }

    #[test]
    fn later_choices_come_in() {
        use crate::db::models::GameMetadata;
        use crate::db::repo::choices::{self, Choice};
        let pc = Pc::new("desktop");
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let backup = pc.back_up();
        // A heart after the backup, with no play since.
        games::set_favorite(&pc.db, &game, true).unwrap();
        let held = |db: &Database| {
            db.with_conn(|conn| choices::register(conn, &game, Choice::Favorite))
                .unwrap()
        };
        let before = held(&pc.db);

        let (fresh, rescued) = started_again(&pc, &backup, |_| {});
        assert_eq!(rescued.taken, 0);
        assert_eq!(held(&fresh), before);
        let shown = games::get_game(&fresh, &game).unwrap().metadata_json;
        assert!(
            serde_json::from_str::<GameMetadata>(&shown)
                .unwrap()
                .favorite
        );
    }

    #[test]
    fn new_game_keeps_its_choices() {
        use crate::db::models::GameMetadata;
        use crate::db::repo::choices::{self, Choice};
        let pc = Pc::new("desktop");
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let backup = pc.back_up();
        let later = pc.game("Celeste", None);
        pc.play(&later, 20);
        games::set_favorite(&pc.db, &later, true).unwrap();
        let held = |db: &Database| {
            db.with_conn(|conn| choices::register(conn, &later, Choice::Favorite))
                .unwrap()
        };
        let before = held(&pc.db);

        let (fresh, rescued) = started_again(&pc, &backup, |_| {});
        assert_eq!(rescued.taken, 1);
        // With its clock, so an older choice a merge brings stays out.
        assert_eq!(held(&fresh), before);
        let shown = games::get_game(&fresh, &later).unwrap().metadata_json;
        assert!(
            serde_json::from_str::<GameMetadata>(&shown)
                .unwrap()
                .favorite
        );
    }

    #[test]
    fn far_clocks_come_down() {
        use crate::db::models::UpdateGame;
        use crate::db::repo::choices::{self, Choice};
        use crate::db::repo::clock;
        let pc = Pc::new("desktop");
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let backup = pc.back_up();
        let notes = [20, 10].map(|minutes| {
            let session = pc.play(&game, minutes);
            annotations::set_session_note(&pc.db, &session, "After the backup").unwrap();
            session
        });
        games::set_favorite(&pc.db, &game, true).unwrap();
        let input = UpdateGame {
            title: Some("Hades II".into()),
            executable_path: None,
            install_folder: None,
            launcher_source: None,
            is_hidden: Some(true),
        };
        games::update_game(&pc.db, &game, &input).unwrap();

        // Numbers the clock could not count on from, as damage leaves them.
        let far = clock::LIMIT + 1;
        let (fresh, rescued) = started_again(&pc, &backup, |damaged| {
            let conn = Connection::open(damaged).unwrap();
            conn.execute_batch(&format!(
                "UPDATE session_notes SET clock = {far} WHERE session_id = '{}';
                 UPDATE session_notes SET clock = 1.5 WHERE session_id = '{}';
                 UPDATE game_choices SET clock = {far} WHERE choice = 'favorite';
                 UPDATE game_choices SET clock = 1.5 WHERE choice = 'title';
                 UPDATE game_choices SET clock = 'soon' WHERE choice = 'hidden';",
                notes[0], notes[1]
            ))
            .unwrap();
        });
        // Their sessions come in, and those rows at the year 3000, as the
        // update to this version repairs them.
        assert_eq!(rescued.taken, 2);
        for session in &notes {
            assert_eq!(
                note_of(&fresh, session),
                Some(("After the backup".into(), clock::WALL_LIMIT))
            );
        }
        for choice in [Choice::Favorite, Choice::Title, Choice::Hidden] {
            let held = fresh
                .with_conn(|conn| choices::register(conn, &game, choice))
                .unwrap();
            assert_eq!(
                held.map(|(_, at)| at),
                Some(clock::WALL_LIMIT),
                "{choice:?}"
            );
        }
        // Changes made since count on far below what other devices refuse.
        assert!(fresh.with_conn(clock::next).unwrap() < clock::TAKE_IN_LIMIT);
    }

    #[test]
    fn removed_session_never_returns() {
        let pc = Pc::new("desktop");
        let game = pc.game("Hades", None);
        let removed = pc.play(&game, 30);
        // A database older than the backup, as one put back from a copy.
        let damaged = set_aside(&pc);
        games::delete_game(&pc.db, &game).unwrap();
        let kept = pc.game("Celeste", None);
        pc.play(&kept, 10);
        let backup = pc.back_up();

        let (fresh, rescued) = started_from(&pc, &backup, &damaged);
        assert_eq!(rescued, Rescued::default());
        assert!(found(&fresh, &removed).is_none());
    }

    #[test]
    fn removed_after_backup_stays_removed() {
        let pc = Pc::new("desktop");
        let game = pc.game("Hades", None);
        let removed = pc.play(&game, 30);
        let kept = pc.game("Celeste", None);
        pc.play(&kept, 10);
        let backup = pc.back_up();
        games::delete_game(&pc.db, &game).unwrap();

        let (fresh, rescued) = started_again(&pc, &backup, |_| {});
        assert_eq!(
            rescued,
            Rescued {
                removed: 1,
                ..Rescued::default()
            }
        );
        assert!(found(&fresh, &removed).is_none());
        assert!(games::get_game(&fresh, &game).is_err());
        assert!(games::get_game(&fresh, &kept).is_ok());
    }

    #[test]
    fn unchecked_sessions_stay_out() {
        let pc = Pc::new("desktop");
        let game = pc.game("Hades", None);
        pc.play(&game, 30);
        let backup = pc.back_up();
        // Raised by hand, so the row no longer matches its events.
        let raised = pc.play(&game, 10);
        // One in this device's name from a key that is not its own.
        ledger::act_as(Some(&ledger::test_pc("desktop")));
        let forged = sessions::create_session(&pc.db, &game, "desktop")
            .unwrap()
            .id;
        sessions::end_session(&pc.db, &forged, 90 * MINUTE, 90 * MINUTE, 0, STATUS_LOCAL).unwrap();
        pc.act();

        let (fresh, rescued) = started_again(&pc, &backup, |damaged| {
            Connection::open(damaged)
                .unwrap()
                .execute(
                    "UPDATE sessions SET runtime_ms = runtime_ms * 10 WHERE id = ?1",
                    [&raised],
                )
                .unwrap();
        });
        assert_eq!(
            rescued,
            Rescued {
                left: 2,
                ..Rescued::default()
            }
        );
        assert!(found(&fresh, &raised).is_none());
        assert!(found(&fresh, &forged).is_none());
    }

    #[test]
    fn unreadable_database_gives_nothing() {
        let pc = Pc::new("desktop");
        let game = pc.game("Hades", None);
        let backup = pc.back_up();
        let new = pc.play(&game, 30);

        let (fresh, rescued) = started_again(&pc, &backup, |damaged| {
            fs::write(damaged, "no database").unwrap();
            fs::remove_file(format!("{}{WAL_SUFFIX}", damaged.display())).unwrap();
        });
        assert_eq!(
            rescued.problem.as_deref(),
            Some("Its file does not read as a database")
        );
        assert!(found(&fresh, &new).is_none());
    }

    #[test]
    fn other_tables_give_nothing() {
        let pc = Pc::new("desktop");
        let game = pc.game("Hades", None);
        let backup = pc.back_up();
        let new = pc.play(&game, 30);

        let (fresh, rescued) = started_again(&pc, &backup, |damaged| {
            Connection::open(damaged)
                .unwrap()
                .execute_batch("DROP INDEX idx_sessions_game_id")
                .unwrap();
        });
        assert_eq!(
            rescued.problem.as_deref(),
            Some("Its tables are not the ones this Vaultime makes")
        );
        assert!(found(&fresh, &new).is_none());
    }

    #[test]
    fn failed_update_still_gives_play() {
        let pc = Pc::new("desktop");
        let game = pc.game("Hades", None);
        let backup = pc.back_up();
        let new = pc.play(&game, 30);

        // As the update to this version left it when its last migration
        // failed, as on a full disk.
        let (fresh, rescued) = started_again(&pc, &backup, |damaged| {
            Connection::open(damaged)
                .unwrap()
                .execute_batch(
                    "ALTER TABLE play_spans DROP COLUMN yielded_runtime_ms;
                     ALTER TABLE play_spans DROP COLUMN yielded_active_ms;
                     ALTER TABLE play_spans DROP COLUMN yielded_idle_ms;
                     DELETE FROM _migrations WHERE name = '0023_play_span_yields';",
                )
                .unwrap();
        });
        assert_eq!(
            rescued,
            Rescued {
                taken: 1,
                ..Rescued::default()
            }
        );
        assert!(found(&fresh, &new).is_some());
    }

    #[test]
    fn parts_that_run_give_nothing() {
        let pc = Pc::new("desktop");
        let game = pc.game("Hades", None);
        let backup = pc.back_up();
        let new = pc.play(&game, 30);

        // One that a migration would set off, behind on its migrations.
        let (fresh, rescued) = started_again(&pc, &backup, |damaged| {
            Connection::open(damaged)
                .unwrap()
                .execute_batch(
                    "DELETE FROM _migrations WHERE name = '0023_play_span_yields';
                     CREATE TRIGGER planted AFTER INSERT ON _migrations
                     BEGIN UPDATE sessions SET runtime_ms = runtime_ms * 10; END;",
                )
                .unwrap();
        });
        assert_eq!(
            rescued.problem.as_deref(),
            Some("Its tables are not the ones this Vaultime makes")
        );
        assert!(found(&fresh, &new).is_none());
    }
}
