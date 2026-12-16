// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::files::sqlite_string_literal;
use crate::assets::is_plain_name;
use crate::db::connection::Database;
use crate::db::migrate::{known_migrations, newer_migration};
use crate::db::repo::clock;
use crate::error::{Result, VaultimeError};
use rusqlite::Connection;
use std::fmt::Write;
use std::path::Path;
use std::sync::OnceLock;

/// Opens the staged copy of a backup database at `path` once it passed
/// every check: no parts of its own, intact, game ids that are plain names,
/// its rows that point at nothing given stand-ins, see
/// `db::dangling::fill_staged` as stand-ins of the backup of `source`, and
/// then none left, the schema this version creates once migrated, numbers
/// of the logical clock it can count on from, brought down where they lie
/// past what a library takes in, and the ids of the stand-ins
/// plain names too.
pub(crate) fn open_staged_database(path: &Path, source: &str) -> Result<Database> {
    check_plain_schema(path)?;
    check_integrity(path)?;
    // Before the fill removes a row that names no game, as such an id is
    // no damage but a backup made to reach outside the artwork cache.
    check_restored_ids(path)?;
    let filled = crate::db::dangling::fill_staged(path, source)?;
    check_references(path)?;
    let newer = forget_newer_migrations(path)?;
    let staged = Database::open(path)?;
    check_same_schema(&staged).map_err(|refused| {
        if newer {
            VaultimeError::Refused(NEWER_SCHEMA.into())
        } else {
            refused
        }
    })?;
    check_clocks(&staged)?;
    check_restored_ids(path)?;
    if filled {
        crate::db::dangling::merge_staged(&staged)?;
    }
    Ok(staged)
}

/// Why a backup of a newer version that changed more than its indexes is
/// refused, though its backup version said otherwise.
const NEWER_SCHEMA: &str = "this backup comes from a newer Vaultime that changed more than this one can read. Update Vaultime and try again.";

/// Brings the staged copy of a backup that a newer Vaultime of the same
/// backup version made to this version, as its newer migrations only
/// touched indexes or cleaned up: its indexes become the ones this version
/// creates and the names of those migrations go. The schema check after
/// compares its tables like any other's. Returns whether it was newer.
fn forget_newer_migrations(database_path: &Path) -> Result<bool> {
    let conn = Connection::open(database_path).map_err(check_failed)?;
    if newer_migration(&conn)?.is_none() {
        return Ok(false);
    }
    let indexes = |parts: &[SchemaPart]| -> Vec<(String, String)> {
        parts
            .iter()
            .filter(|(kind, ..)| kind == "index")
            .filter_map(|(_, name, _, sql)| Some((name.clone(), sql.clone()?)))
            .collect()
    };
    let wanted = indexes(fresh_schema()?);
    let present = indexes(&schema_of(&conn)?);
    let mut statements = String::from("BEGIN;\n");
    for index in present.iter().filter(|index| !wanted.contains(index)) {
        let _ = writeln!(
            statements,
            "DROP INDEX \"{}\";",
            index.0.replace('"', "\"\"")
        );
    }
    for index in wanted.iter().filter(|index| !present.contains(index)) {
        let _ = writeln!(statements, "{};", index.1);
    }
    let known: Vec<String> = known_migrations()
        .map(|name| format!("'{}'", sqlite_string_literal(name)))
        .collect();
    let _ = writeln!(
        statements,
        "DELETE FROM _migrations WHERE name NOT IN ({});\nCOMMIT;",
        known.join(", ")
    );
    // This version's indexes not fitting its tables says the same as a
    // schema check that fails.
    conn.execute_batch(&statements).map_err(|error| {
        log::warn!("a backup of a newer version did not take this version's indexes: {error}");
        VaultimeError::Refused(NEWER_SCHEMA.into())
    })?;
    Ok(true)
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
        return Err(VaultimeError::Refused(FOREIGN_SCHEMA.into()));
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
        return Err(VaultimeError::Refused(
            "this backup database is damaged, so it was not used".into(),
        ));
    }
    Ok(())
}

/// Refuses a backup database with a row that points at a game, a session or
/// a device it does not hold once its stand-ins went in, which only a
/// foreign key no fill knows leaves, see `db::dangling`. A restore copies
/// tables with foreign keys off, so such a row would stay in the library,
/// where a later migration that rebuilds its table could not carry it over
/// and the database would no longer open.
fn check_references(database_path: &Path) -> Result<()> {
    let conn =
        Connection::open_with_flags(database_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(check_failed)?;
    let dangling = conn
        .prepare("PRAGMA foreign_key_check")
        .and_then(|mut check| check.exists([]))
        .map_err(check_failed)?;
    if dangling {
        return Err(VaultimeError::Refused(
            "this backup holds rows that point at games, sessions or devices it does not hold, so it was not used".into(),
        ));
    }
    Ok(())
}

/// Refuses a migrated backup database whose tables, indexes and other parts
/// differ from the ones this version creates. A column compared another way
/// or a key left out could let a copy take rows its check never saw.
fn check_same_schema(staged: &Database) -> Result<()> {
    if !staged.with_conn(has_fresh_schema)? {
        return Err(VaultimeError::Refused(FOREIGN_SCHEMA.into()));
    }
    Ok(())
}

/// Refuses a migrated backup database with a number of the logical clock
/// that is no whole number or lies past `clock::LIMIT`, as a merge or a
/// restore would carry it into the library, where the clock counts on from
/// the newest number any of its tables holds. A number past
/// `clock::TAKE_IN_LIMIT` it passes comes down, see `clock::bring_in_range`.
fn check_clocks(staged: &Database) -> Result<()> {
    if staged.with_conn(clock::holds_out_of_range)? {
        return Err(VaultimeError::Refused(
            "this backup holds dates far in the future or ones Vaultime cannot read, so it looks damaged and was not used".into(),
        ));
    }
    let set = staged.with_conn(clock::bring_in_range)?;
    if set > 0 {
        log::warn!("set {set} dates of a backup far in the future to the year 3000");
    }
    Ok(())
}

/// Whether the database of `conn` has every part a fresh one gets and no
/// other, see `schema_of`.
pub(crate) fn has_fresh_schema(conn: &Connection) -> Result<bool> {
    Ok(schema_of(conn)? == *fresh_schema()?)
}

/// The schema a fresh database gets, which never changes while the app runs.
fn fresh_schema() -> Result<&'static [SchemaPart]> {
    static FRESH: OnceLock<Vec<SchemaPart>> = OnceLock::new();
    if let Some(fresh) = FRESH.get() {
        return Ok(fresh);
    }
    let fresh = Database::open_in_memory()?.with_conn(schema_of)?;
    Ok(FRESH.get_or_init(|| fresh))
}

/// A part of a database: its type, name, table and statement.
type SchemaPart = (String, String, String, Option<String>);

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
        return Err(VaultimeError::Refused(
            "this backup holds a game id Vaultime cannot use, so it was not used".into(),
        ));
    }
    Ok(())
}
