// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Key value store for app settings.

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::constants::{PLAYER_ARTWORK_SOURCE, PLAYER_CHANGES_SETTING};
use crate::db::connection::Database;
use crate::db::models::Setting;
use crate::db::repo::map_db;
use crate::error::Result;

fn row_to_setting(row: &Row) -> rusqlite::Result<Setting> {
    Ok(Setting {
        key: row.get("key")?,
        value: row.get("value")?,
        updated_at: row.get("updated_at")?,
    })
}

pub fn list_settings(db: &Database) -> Result<Vec<Setting>> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare("SELECT * FROM settings ORDER BY key")?;

        let rows = stmt.query_map([], row_to_setting)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(map_db)
    })
}

/// `None` when the setting was never stored.
pub fn get_setting(db: &Database, key: &str) -> Result<Option<String>> {
    db.with_conn(|conn| {
        conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
            row.get::<_, String>(0)
        })
        .optional()
        .map_err(map_db)
    })
}

/// Leaves the library revision, as the pages load the settings on their own
/// and no list of the library depends on one. Only the settings the tracker
/// keeps move it.
pub fn set_setting(db: &Database, key: &str, value: &str) -> Result<()> {
    let write = || db.with_conn(|conn| put_setting(conn, key, value));
    if crate::db::roles::tracker_keeps(key) {
        write()
    } else {
        Database::live_writes(write)
    }
}

/// Notes in the caller's transaction that the player changed the library
/// on this device, which makes its backups worth sharing, see
/// `backup::holds_own`.
pub(crate) fn note_player_change(conn: &Connection) -> Result<()> {
    let this = crate::integrity::ledger::this_device()?;
    conn.execute(
        "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, datetime('now'))
         ON CONFLICT(key) DO UPDATE SET value = ?2, updated_at = datetime('now')
         WHERE value IS NOT ?2",
        params![PLAYER_CHANGES_SETTING, this],
    )?;
    Ok(())
}

/// Notes a library from before the note of the player's changes as changed
/// on `device` when it holds a status, a note, a cover the player picked or
/// a game added by hand, which only the player makes, else as changed on
/// none. A stand-in, see `db::dangling`, is no game added by hand. Runs at
/// each start for this device and in each restore for the backup's, and
/// changes only a library without the note.
pub(crate) fn note_changes_from_before(conn: &Connection, device: &str) -> Result<()> {
    let noted: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM settings WHERE key = ?1)",
        [PLAYER_CHANGES_SETTING],
        |row| row.get(0),
    )?;
    if noted {
        return Ok(());
    }
    let changed: bool = conn.query_row(
        &format!(
            "SELECT EXISTS(SELECT 1 FROM game_status_changes)
                 OR EXISTS(SELECT 1 FROM session_notes WHERE note != '')
                 OR EXISTS(SELECT 1 FROM game_assets WHERE source = ?1)
                 OR EXISTS(SELECT 1 FROM games
                           WHERE launcher_source IS NULL AND origin_device_id IS NULL
                             AND NOT {})",
            crate::db::repo::games::STAND_IN_SQL
        ),
        [PLAYER_ARTWORK_SOURCE],
        |row| row.get(0),
    )?;
    put_setting(
        conn,
        PLAYER_CHANGES_SETTING,
        if changed { device } else { "" },
    )
}

/// Whether the library here was changed by the player on `device`.
pub(crate) fn player_changed_on(conn: &Connection, device: &str) -> Result<bool> {
    let noted: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [PLAYER_CHANGES_SETTING],
            |row| row.get(0),
        )
        .optional()?;
    Ok(noted.as_deref() == Some(device))
}

/// `set_setting` on an open connection, inside the caller's transaction.
pub(crate) fn put_setting(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO settings (key, value, updated_at)
         VALUES (?1, ?2, datetime('now'))
         ON CONFLICT(key) DO UPDATE SET value = ?2, updated_at = datetime('now')",
        params![key, value],
    )?;
    Ok(())
}
