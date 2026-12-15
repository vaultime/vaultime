// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the player adds to their history: the status of a game over time and
//! short notes on sessions. Neither touches tracked time.

use rusqlite::{Row, params};

use crate::constants::SESSION_NOTE_MAX_CHARS;
use crate::db::connection::Database;
use crate::db::models::{GameStatusChange, SessionNote};
use crate::db::repo::{clock, games, map_db, settings};
use crate::error::{Result, VaultimeError};
use crate::integrity;

/// Statuses a game can have. `none` clears it.
pub const GAME_STATUSES: &[&str] = &[
    "backlog",
    "playing",
    "on_hold",
    STATUS_FINISHED,
    "dropped",
    STATUS_NONE,
];
/// The status of a game the player finished.
pub const STATUS_FINISHED: &str = "finished";
/// The status that clears a game's status.
pub const STATUS_NONE: &str = "none";

fn row_to_change(row: &Row) -> rusqlite::Result<GameStatusChange> {
    Ok(GameStatusChange {
        id: row.get("id")?,
        game_id: row.get("game_id")?,
        status: row.get("status")?,
        changed_at: row.get("changed_at")?,
    })
}

fn row_to_note(row: &Row) -> rusqlite::Result<SessionNote> {
    Ok(SessionNote {
        session_id: row.get("session_id")?,
        note: row.get("note")?,
        updated_at: row.get("updated_at")?,
    })
}

/// Every status change that counts, oldest first by the logical clock, each
/// for the game shown. Changes of a game of another PC count for the game it
/// is linked to, so the newest change on any PC wins, the same on every PC. Another install on this PC that counts
/// as a game here keeps its changes, but they wait until it is unlinked, so
/// the game shown keeps the status the player gave it.
pub fn list_status_changes(db: &Database) -> Result<Vec<GameStatusChange>> {
    db.with_conn(counted_changes)
}

/// `list_status_changes` on `conn`, as in a transaction of the caller.
pub(crate) fn counted_changes(conn: &rusqlite::Connection) -> Result<Vec<GameStatusChange>> {
    let this = integrity::ledger::this_device().ok();
    let links = games::links_in(conn)?;
    let mut stmt = conn.prepare_cached(
        "SELECT changes.* FROM game_status_changes AS changes
             LEFT JOIN game_links ON game_links.game_id = changes.game_id
             LEFT JOIN games ON games.id = changes.game_id
             WHERE game_links.game_id IS NULL
                OR (games.origin_device_id IS NOT NULL
                    AND games.origin_device_id IS NOT ?1)
             ORDER BY changes.clock, changes.id",
    )?;
    let rows = stmt.query_map([this], row_to_change)?;
    let mut changes = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    for change in &mut changes {
        if let Some(linked) = links.get(&change.game_id) {
            change.game_id.clone_from(linked);
        }
    }
    Ok(changes)
}

/// Records a new status for a game, or for the game it counts as, which is
/// the one the player sees. Setting the status the game shows already
/// records nothing and returns `None`.
pub fn set_game_status(
    db: &Database,
    game_id: &str,
    status: &str,
) -> Result<Option<GameStatusChange>> {
    if !GAME_STATUSES.contains(&status) {
        return Err(VaultimeError::Invalid(format!(
            "unknown game status {status}"
        )));
    }
    db.with_transaction(|conn| {
        let game_id = games::shown_id(conn, game_id)?;
        let current = counted_changes(conn)?
            .into_iter()
            .rev()
            .find(|change| change.game_id == game_id)
            .map(|change| change.status);
        if current.as_deref().unwrap_or(STATUS_NONE) == status {
            return Ok(None);
        }
        let change = GameStatusChange {
            id: uuid::Uuid::new_v4().to_string(),
            game_id,
            status: status.to_owned(),
            changed_at: integrity::now_timestamp(),
        };
        conn.execute(
            "INSERT INTO game_status_changes (id, game_id, status, changed_at, clock)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                change.id,
                change.game_id,
                change.status,
                change.changed_at,
                clock::next(conn)?
            ],
        )?;
        settings::note_player_change(conn)?;
        Ok(Some(change))
    })
}

pub fn list_session_notes(db: &Database) -> Result<Vec<SessionNote>> {
    db.with_conn(session_notes_in)
}

/// `list_session_notes` on `conn`, as in a transaction of the caller.
pub(crate) fn session_notes_in(conn: &rusqlite::Connection) -> Result<Vec<SessionNote>> {
    let mut stmt =
        conn.prepare("SELECT * FROM session_notes WHERE note != '' ORDER BY session_id")?;
    let rows = stmt.query_map([], row_to_note)?;
    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(map_db)
}

/// Sets the note of a session. An empty note clears it, kept as an empty
/// note with its time, so a merge brings the clearing along instead of the
/// note it cleared.
pub fn set_session_note(
    db: &Database,
    session_id: &str,
    note: &str,
) -> Result<Option<SessionNote>> {
    let note = note.trim();
    if note.chars().count() > SESSION_NOTE_MAX_CHARS {
        return Err(VaultimeError::Invalid(format!(
            "a note has at most {SESSION_NOTE_MAX_CHARS} characters"
        )));
    }
    db.with_transaction(|conn| {
        if note.is_empty() {
            let cleared = conn.execute(
                "UPDATE session_notes SET note = '', updated_at = ?2, clock = ?3
                 WHERE session_id = ?1 AND note != ''",
                params![session_id, integrity::now_timestamp(), clock::next(conn)?],
            )?;
            if cleared > 0 {
                settings::note_player_change(conn)?;
            }
            return Ok(None);
        }
        let saved = SessionNote {
            session_id: session_id.to_owned(),
            note: note.to_owned(),
            updated_at: integrity::now_timestamp(),
        };
        conn.execute(
            "INSERT INTO session_notes (session_id, note, updated_at, clock)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(session_id) DO UPDATE SET note = ?2, updated_at = ?3, clock = ?4",
            params![
                saved.session_id,
                saved.note,
                saved.updated_at,
                clock::next(conn)?
            ],
        )?;
        settings::note_player_change(conn)?;
        Ok(Some(saved))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::models::CreateGame;
    use crate::db::repo::{devices, games, sessions};

    fn game(db: &Database) -> String {
        games::create_game(
            db,
            &CreateGame {
                title: "Hades II".into(),
                executable_path: Some("C:/Games/Hades2.exe".into()),
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap()
        .id
    }

    #[test]
    fn keeps_status_history_without_repeats() {
        let db = Database::open_in_memory().unwrap();
        let id = game(&db);
        assert!(
            set_game_status(&db, &id, "none").unwrap().is_none(),
            "no status is the start"
        );
        assert!(set_game_status(&db, &id, "playing").unwrap().is_some());
        assert!(set_game_status(&db, &id, "playing").unwrap().is_none());
        assert!(set_game_status(&db, &id, "on_hold").unwrap().is_some());
        assert!(set_game_status(&db, &id, "on_hold").unwrap().is_none());
        assert!(set_game_status(&db, &id, "finished").unwrap().is_some());
        assert!(set_game_status(&db, &id, "won").is_err());
        let statuses: Vec<String> = list_status_changes(&db)
            .unwrap()
            .into_iter()
            .map(|change| change.status)
            .collect();
        assert_eq!(statuses, ["playing", "on_hold", "finished"]);
    }

    #[test]
    fn status_keeps_note_of_change() {
        let db = Database::open_in_memory().unwrap();
        let id = game(&db);
        // The note of the player's change fails to go in.
        db.with_conn(|conn| {
            conn.execute_batch(&format!(
                "CREATE TEMP TRIGGER refuse_note BEFORE INSERT ON settings
                     WHEN NEW.key = '{}' BEGIN SELECT RAISE(ABORT, 'refused'); END",
                crate::constants::PLAYER_CHANGES_SETTING
            ))?;
            Ok(())
        })
        .unwrap();
        assert!(set_game_status(&db, &id, "playing").is_err());
        assert!(list_status_changes(&db).unwrap().is_empty());
    }

    /// The status each game shows, by the last change that counts for it.
    fn shown_statuses(db: &Database) -> std::collections::HashMap<String, String> {
        list_status_changes(db)
            .unwrap()
            .into_iter()
            .map(|change| (change.game_id, change.status))
            .collect()
    }

    #[test]
    fn unlinked_install_gets_status_back() {
        // A linked install shows the status of the game it counts as meanwhile.
        let db = Database::open_in_memory().unwrap();
        let (steam, gog) = (game(&db), game(&db));
        set_game_status(&db, &steam, "backlog").unwrap();
        set_game_status(&db, &gog, "playing").unwrap();

        games::link_game(&db, &gog, Some(&steam)).unwrap();
        assert_eq!(
            shown_statuses(&db),
            [(steam.clone(), "backlog".into())].into()
        );
        // Set on the install, the status goes to the game shown.
        let change = set_game_status(&db, &gog, "finished").unwrap().unwrap();
        assert_eq!(change.game_id, steam);
        assert!(set_game_status(&db, &gog, "finished").unwrap().is_none());

        games::link_game(&db, &gog, None).unwrap();
        assert_eq!(
            shown_statuses(&db),
            [(steam, "finished".into()), (gog, "playing".into())].into()
        );
    }

    #[test]
    fn newest_status_wins_by_clock() {
        let db = Database::open_in_memory().unwrap();
        let (here, laptop) = (game(&db), game(&db));
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE games SET origin_device_id = 'laptop' WHERE id = ?1",
                [&laptop],
            )
            .map_err(map_db)
        })
        .unwrap();
        db.with_conn(|conn| {
            conn.execute(
                // The laptop's clock runs a month behind, and it set its status
                // after this one came in by a merge.
                "INSERT INTO game_status_changes (id, game_id, status, changed_at, clock) VALUES
                     ('here', ?1, 'playing', '2026-02-01T00:00:00Z', 7),
                     ('from-laptop', ?2, 'finished', '2026-01-01T00:00:00Z', 8)",
                [&here, &laptop],
            )
            .map_err(map_db)
        })
        .unwrap();
        games::link_game(&db, &laptop, Some(&here)).unwrap();

        assert_eq!(
            shown_statuses(&db),
            [(here.clone(), "finished".into())].into()
        );
        // What the game shows is what a new status is compared with.
        assert!(set_game_status(&db, &here, "finished").unwrap().is_none());
        assert!(set_game_status(&db, &here, "playing").unwrap().is_some());
        assert_eq!(shown_statuses(&db), [(here, "playing".into())].into());
    }

    #[test]
    fn notes_set_replaced_and_cleared() {
        let db = Database::open_in_memory().unwrap();
        let id = game(&db);
        devices::ensure_device(&db, "device", "windows", "0.1.0").unwrap();
        let session = sessions::create_session(&db, &id, "device").unwrap();

        set_session_note(&db, &session.id, "  Beat Malenia  ").unwrap();
        set_session_note(&db, &session.id, "Beat Malenia at last").unwrap();
        let notes = list_session_notes(&db).unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].note, "Beat Malenia at last");

        let long = "x".repeat(SESSION_NOTE_MAX_CHARS + 1);
        assert!(set_session_note(&db, &session.id, &long).is_err());
        set_session_note(&db, &session.id, "   ").unwrap();
        assert!(list_session_notes(&db).unwrap().is_empty());
    }
}
