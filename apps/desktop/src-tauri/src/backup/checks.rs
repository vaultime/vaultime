// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use crate::assets::is_plain_name;
use crate::db::connection::Database;
use crate::db::migrate::known_migrations;
use crate::error::{Result, VaultimeError};
use rusqlite::Connection;
use std::path::Path;
use std::sync::OnceLock;

/// Opens the staged copy of a backup database at `path` once it passed
/// every check: no parts of its own, intact, the schema this version
/// creates once migrated, and game ids that are plain names.
pub(crate) fn open_staged_database(path: &Path) -> Result<Database> {
    check_plain_schema(path)?;
    check_integrity(path)?;
    let staged = Database::open(path)?;
    check_same_schema(&staged)?;
    check_restored_ids(path)?;
    Ok(staged)
}

fn check_failed(error: rusqlite::Error) -> VaultimeError {
    VaultimeError::Backup(format!("failed to check the backup database: {error}"))
}

/// Why a backup with database parts of its own is refused.
const FOREIGN_SCHEMA: &str =
    "this backup holds database parts Vaultime never writes, so it was not used";

/// Refuses a backup database that holds views, triggers or virtual tables,
/// before any of them could run. Any of them could show one thing to a
/// check and another to the copy that follows it.
pub(super) fn check_plain_schema(database_path: &Path) -> Result<()> {
    // Read only, as a restore preview runs it on the backup the player picked.
    let conn =
        Connection::open_with_flags(database_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(check_failed)?;
    // Virtual tables keep no pages of their own, whatever their statement says.
    let odd: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master
             WHERE type IN ('view', 'trigger') OR (type = 'table' AND rootpage = 0)",
            [],
            |row| row.get(0),
        )
        .map_err(check_failed)?;
    if odd > 0 {
        return Err(VaultimeError::Backup(FOREIGN_SCHEMA.into()));
    }
    Ok(())
}

/// Refuses a backup database that fails SQLite's own check. One whose
/// indexes disagree with its tables could show a check other rows than the
/// copy that follows it.
fn check_integrity(database_path: &Path) -> Result<()> {
    let conn = Connection::open(database_path).map_err(check_failed)?;
    let verdict: String = conn
        .query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))
        .map_err(check_failed)?;
    if verdict != "ok" {
        return Err(VaultimeError::Backup(
            "this backup database is damaged, so it was not used".into(),
        ));
    }
    Ok(())
}

/// Refuses a migrated backup database whose tables, indexes and other parts
/// differ from the ones this version creates. A column compared another way
/// or a key left out could let a copy take rows its check never saw.
fn check_same_schema(staged: &Database) -> Result<()> {
    // The schema a fresh database gets never changes while the app runs.
    static EXPECTED: OnceLock<Vec<SchemaPart>> = OnceLock::new();
    let expected = if let Some(expected) = EXPECTED.get() {
        expected
    } else {
        let fresh = Database::open_in_memory()?.with_conn(schema_of)?;
        EXPECTED.get_or_init(|| fresh)
    };
    if staged.with_conn(schema_of)? != *expected {
        return Err(VaultimeError::Backup(FOREIGN_SCHEMA.into()));
    }
    Ok(())
}

/// A part of a database: its type, name, table and statement.
pub(super) type SchemaPart = (String, String, String, Option<String>);

/// Every part of a database, its statements exactly as stored, since even
/// a moved line break can end a comment elsewhere. Only a CRLF reads as the
/// line break it is, as each build stores the line endings of the checkout
/// it was made from. Statistics SQLite may keep are left out.
fn schema_of(conn: &Connection) -> Result<Vec<SchemaPart>> {
    let mut stmt = conn
        .prepare(
            "SELECT type, name, tbl_name, sql FROM sqlite_master
             WHERE NOT (type = 'table' AND name IN ('sqlite_stat1', 'sqlite_stat4'))
             ORDER BY type, name",
        )
        .map_err(check_failed)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get::<_, Option<String>>(3)?
                    .map(|sql| sql.replace("\r\n", "\n")),
            ))
        })
        .map_err(check_failed)?;
    rows.collect::<rusqlite::Result<_>>().map_err(check_failed)
}

/// Game ids become folder names in the artwork cache, so a backup with an id
/// that is not a plain name is refused before anything changes.
fn check_restored_ids(database_path: &Path) -> Result<()> {
    let conn = Connection::open(database_path).map_err(check_failed)?;
    let mut stmt = conn
        .prepare("SELECT id FROM games UNION SELECT game_id FROM game_assets")
        .map_err(check_failed)?;
    let ids = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
        .map_err(check_failed)?;
    if ids.iter().any(|id| !is_plain_name(id)) {
        return Err(VaultimeError::Backup(
            "this backup holds a game id Vaultime cannot use, so it was not restored".into(),
        ));
    }
    Ok(())
}

/// Rejects backups made by a newer app version with migrations we do not know.
pub(super) fn ensure_schema_supported(backup_migrations: &[String]) -> Result<()> {
    let known: Vec<&str> = known_migrations().collect();
    match backup_migrations
        .iter()
        .find(|name| !known.contains(&name.as_str()))
    {
        Some(unknown) => Err(VaultimeError::Backup(format!(
            "this backup was made by a newer Vaultime version (unknown migration {unknown}). Update Vaultime and try again."
        ))),
        None => Ok(()),
    }
}
