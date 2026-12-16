// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Rows that point at a game, a session or a device the library does not
//! hold. Vaultime writes none, as it keeps foreign keys on, but a restore
//! copies tables with them off, and before backups were checked for such
//! rows, a restore of a damaged or made-up backup could leave some. The
//! staged copy of a backup gets its stand-ins before its check, which then
//! refuses any left, see `backup::checks`, and a migration that rebuilds
//! their table could not carry them over, so each row gets what it names
//! in its place, see `fill`: a stand-in game for each game that
//! sessions name, and a stand-in device for each device that sessions name,
//! each with the id they name. Several stand-ins are told apart by a
//! number, see `number_stand_ins`.
//!
//! The check of a session compares the ids in its start event with its row
//! and reads neither its game nor its device, so every session keeps its
//! events, its pins and its trust label, and nothing is signed or noted as
//! the player's. A stand-in has no program, folder or launcher, so neither
//! the tracker nor discovery ever takes it for a game they find, and a
//! stand-in device counts as merged, so only that device changes its
//! sessions. A session whose row is gone comes back from its events where
//! they check against a pin of it, see `rebuild_sessions`, and one of this
//! PC that comes back open, which nothing tracks, is closed by the tracker
//! as a start closes one, see `tracking::engine`. Only rows that
//! still point at nothing go: the events, notes, slices and spans of a
//! session that does not come back, which nothing counts, the earlier
//! playtime of a game the library lacks, see `REFERENCES`, and the images,
//! statuses and links of a game nothing else names. The history of backups
//! names no device the library lacks.
//!
//! The library is filled at every start, before anything reads or shares
//! it, see `ledger::settle_at_start`, without waiting for the ledger key. A
//! fill that fails is tried again with each read of the key and at the next
//! start, and nothing is shared, backed up or merged meanwhile, see
//! `ensure_none`. A library that updates is filled on the schema of its
//! version before its migrations, see `fill_before_migrating`, and the
//! staged copy of every backup is filled too, on the schema of the version
//! that made it, before its check, see `fill_staged`, so no migration drops
//! a row a stand-in keeps, and a restore, a copied data folder and a merge
//! take a backup in with all its play. All of it goes in one transaction,
//! so nothing is ever half filled.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use log::warn;
use rusqlite::{Connection, ToSql, Transaction, TransactionBehavior, params};

use crate::constants::{PLAY_SLICES_VERSION_SETTING, STAND_IN_PLATFORM};
use crate::db::connection::Database;
use crate::db::models::GameMetadata;
use crate::db::repo::clock;
use crate::error::{Result, VaultimeError};
use crate::integrity::{self, ledger};

/// The title of a stand-in game, which says why it has no other.
pub(crate) const STAND_IN_TITLE: &str = "Game not in the backup";

/// The app version of a stand-in device, which nothing tells.
const STAND_IN_APP_VERSION: &str = "";

/// The name of a stand-in device, see `stand_in_device_name`.
const STAND_IN_DEVICE_NAME: &str = concat!(any_device!(), " not in the backup");

/// What the fill does with a row whose key names nothing.
#[derive(Clone, Copy)]
enum Fix {
    /// Gives a session the rows name its row back from them where they
    /// check, see `rebuild_sessions`, and removes the rest, which holds
    /// nothing that counts.
    Rebuild,
    /// Gives the key a stand-in game, see `insert_games`.
    Game,
    /// Gives the key a stand-in device, see `insert_devices`.
    Device,
    /// Removes the row, which holds nothing that counts.
    Remove,
    /// Clears the key, as the row says more than whom it names.
    Clear,
}

/// A foreign key of the schema: the table and column that hold it, the
/// table whose `id` it names, and what the fill does where it names none.
struct Reference {
    table: &'static str,
    column: &'static str,
    parent: &'static str,
    fix: Fix,
}

const fn reference(
    table: &'static str,
    column: &'static str,
    parent: &'static str,
    fix: Fix,
) -> Reference {
    Reference {
        table,
        column,
        parent,
        fix,
    }
}

/// Every foreign key, the stand-ins first, so the rows that name what they
/// stand in for stay. Earlier playtime is a launcher's total that its next
/// import brings again, so the time of a game the library lacks goes before
/// any stand-in, also one for the sessions given back from their events,
/// as a stand-in's would never be read again and would count beside the
/// real game once that comes. The sessions given back come next, so the
/// stand-ins of their games and devices come with them.
const REFERENCES: &[Reference] = &[
    reference("earlier_playtime", "game_id", "games", Fix::Remove),
    reference("session_events", "session_id", "sessions", Fix::Rebuild),
    reference("sessions", "game_id", "games", Fix::Game),
    reference("sessions", "device_id", "devices", Fix::Device),
    reference("session_notes", "session_id", "sessions", Fix::Remove),
    reference("play_slices", "session_id", "sessions", Fix::Remove),
    reference("play_spans", "session_id", "sessions", Fix::Remove),
    reference("game_assets", "game_id", "games", Fix::Remove),
    reference("game_status_changes", "game_id", "games", Fix::Remove),
    reference("game_links", "game_id", "games", Fix::Remove),
    reference("game_links", "linked_game_id", "games", Fix::Remove),
    reference(
        "backup_snapshots",
        "source_device_id",
        "devices",
        Fix::Clear,
    ),
];

impl Reference {
    /// The rows of the table whose key names nothing, also where the
    /// parent table holds a row without an id.
    fn dangling(&self) -> String {
        let Self {
            table,
            column,
            parent,
            ..
        } = self;
        format!(
            "{table}.{column} IS NOT NULL
             AND NOT EXISTS (SELECT 1 FROM {parent} WHERE {parent}.id = {table}.{column})"
        )
    }

    /// Whether the table holds the column, which a backup of an older
    /// version may lack with its table.
    fn present(&self, conn: &Connection) -> Result<bool> {
        Ok(columns_of(conn, self.table)?.contains(self.column))
    }

    /// Whether `conn` holds the column and a row of it names nothing.
    fn dangles(&self, conn: &Connection) -> Result<bool> {
        Ok(self.present(conn)? && self.names_nothing(conn)?)
    }

    /// Whether a row of the table names nothing. It steps from key to key
    /// along the index on the column, so a long history costs a lookup per
    /// key, as per session for the events, not one per row as SQLite's own
    /// check takes. The history of backups has no such index and stays short.
    fn names_nothing(&self, conn: &Connection) -> Result<bool> {
        let Self {
            table,
            column,
            parent,
            ..
        } = self;
        let sql = format!(
            "WITH RECURSIVE keys(key) AS (
                 SELECT MIN({column}) FROM {table}
                 UNION ALL
                 SELECT (SELECT MIN({column}) FROM {table} WHERE {column} > key)
                 FROM keys WHERE key IS NOT NULL)
             SELECT EXISTS (SELECT 1 FROM keys WHERE key IS NOT NULL
                 AND NOT EXISTS (SELECT 1 FROM {parent} WHERE {parent}.id = key))"
        );
        Ok(conn.query_row(&sql, [], |row| row.get(0))?)
    }

    /// Applies the fix to every row of the table whose key names nothing,
    /// noting the stand-ins it adds in `added`. Returns how many rows it
    /// added, removed or cleared.
    fn fix(&self, conn: &Connection, this: Option<&str>, added: &mut Added) -> Result<usize> {
        let (table, column, dangling) = (self.table, self.column, self.dangling());
        Ok(match self.fix {
            Fix::Rebuild => {
                let rebuilt = rebuild_sessions(conn, this, added)?;
                added.sessions += rebuilt;
                conn.execute(&format!("DELETE FROM {table} WHERE {dangling}"), [])?
            }
            Fix::Game => {
                let ids = missing(conn, self)?;
                insert_games(conn, &ids)?;
                place_games(conn, &ids, this)?;
                added.games.extend_from_slice(&ids);
                ids.len()
            }
            Fix::Device => {
                let ids = missing(conn, self)?;
                insert_devices(conn, &ids, this)?;
                added.devices.extend_from_slice(&ids);
                ids.len()
            }
            Fix::Remove => conn.execute(&format!("DELETE FROM {table} WHERE {dangling}"), [])?,
            Fix::Clear => conn.execute(
                &format!("UPDATE {table} SET {column} = NULL WHERE {dangling}"),
                [],
            )?,
        })
    }

    /// The table whose rows the fix adds, removes or changes.
    fn fixed_table(&self) -> &'static str {
        match self.fix {
            Fix::Game | Fix::Device => self.parent,
            Fix::Rebuild | Fix::Remove | Fix::Clear => self.table,
        }
    }
}

/// The columns of `table` in `conn`, none for a table it lacks.
fn columns_of(conn: &Connection, table: &str) -> Result<HashSet<String>> {
    let mut stmt = conn.prepare_cached("SELECT name FROM pragma_table_info(?1)")?;
    let columns = stmt.query_map([table], |row| row.get(0))?;
    Ok(columns.collect::<rusqlite::Result<_>>()?)
}

/// The metadata of a stand-in game.
fn stand_in_metadata() -> Result<String> {
    let metadata = GameMetadata {
        stand_in: true,
        ..GameMetadata::default()
    };
    serde_json::to_string(&metadata)
        .map_err(|error| VaultimeError::Database(format!("invalid metadata json: {error}")))
}

/// The name of the first stand-in device, which the others add their
/// number to, see `number_stand_ins`.
pub(crate) fn stand_in_device_name() -> String {
    let mut name = STAND_IN_DEVICE_NAME.to_owned();
    if let Some(first) = name.get(..1).map(str::to_uppercase) {
        name.replace_range(..1, &first);
    }
    name
}

/// What `number_stand_ins` names: the stand-in games by their title, or the
/// stand-in devices by their name.
#[derive(Clone, Copy)]
pub(crate) enum Numbered {
    Games,
    Devices,
}

impl Numbered {
    /// The table, the column that names its rows, and the column of the
    /// sessions that names them.
    fn columns(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Games => ("games", "title", "game_id"),
            Self::Devices => ("devices", "name", "device_id"),
        }
    }

    /// The name of the first stand-in.
    fn first(self) -> String {
        match self {
            Self::Games => STAND_IN_TITLE.to_owned(),
            Self::Devices => stand_in_device_name(),
        }
    }
}

/// `first`, and from the second stand-in on with its `number` after it.
fn numbered(first: &str, number: u64) -> String {
    if number > 1 {
        format!("{first} {number}")
    } else {
        first.to_owned()
    }
}

/// The number `numbered` gave `name`, if it is one of its names.
fn number_of(name: &str, first: &str) -> Option<u64> {
    if name == first {
        return Some(1);
    }
    let number: u64 = name.strip_prefix(first)?.strip_prefix(' ')?.parse().ok()?;
    (number > 1).then_some(number)
}

/// Names the new stand-ins `ids` of `kind` in the order of their first
/// session, those without one last: each with the number after the highest
/// one the other rows of its table use, so several stand-ins are told apart
/// and the name of one never changes once it has it.
pub(crate) fn number_stand_ins(conn: &Connection, kind: Numbered, ids: &[String]) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let (table, column, by) = kind.columns();
    let first = kind.first();
    let listed = serde_json::to_string(ids)
        .map_err(|error| VaultimeError::Database(format!("invalid id list: {error}")))?;
    let in_use: Vec<String> = {
        let mut stmt = conn.prepare(&format!(
            "SELECT {column} FROM {table}
             WHERE substr({column}, 1, length(?2)) = ?2
               AND id NOT IN (SELECT value FROM json_each(?1))"
        ))?;
        let rows = stmt.query_map(params![listed, first], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut number = in_use
        .iter()
        .filter_map(|name| number_of(name, &first))
        .max()
        .unwrap_or(0);
    let ordered: Vec<String> = {
        let mut stmt = conn.prepare(&format!(
            "WITH firsts AS (
                 SELECT ids.value AS id,
                        (SELECT rowid FROM sessions WHERE {by} = ids.value
                         ORDER BY started_at_wall, rowid LIMIT 1) AS session
                 FROM json_each(?1) AS ids)
             SELECT firsts.id FROM firsts LEFT JOIN sessions ON sessions.rowid = firsts.session
             ORDER BY firsts.session IS NULL, sessions.started_at_wall, sessions.rowid, firsts.id"
        ))?;
        let rows = stmt.query_map([&listed], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut name = conn.prepare(&format!("UPDATE {table} SET {column} = ?1 WHERE id = ?2"))?;
    for id in ordered {
        number += 1;
        name.execute(params![numbered(&first, number), id])?;
    }
    Ok(())
}

/// The ids the rows of `reference` name but its parent table lacks.
fn missing(conn: &Connection, reference: &Reference) -> Result<Vec<String>> {
    let Reference { table, column, .. } = reference;
    let mut stmt = conn.prepare(&format!(
        "SELECT DISTINCT {table}.{column} FROM {table} WHERE {}",
        reference.dangling()
    ))?;
    let rows = stmt.query_map([], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The stand-ins a fill adds, so it names them all at once, see
/// `number_stand_ins`, and how many sessions it gave back.
#[derive(Default)]
struct Added {
    games: Vec<String>,
    devices: Vec<String>,
    sessions: usize,
}

/// Adds a stand-in game with each of the ids `ids`: the title
/// `STAND_IN_TITLE`, which `number_stand_ins` numbers, no program, folder or
/// launcher, and the flag in its metadata. `place_games` says where it
/// comes from once its sessions are in.
fn insert_games(conn: &Connection, ids: &[String]) -> Result<()> {
    let metadata = stand_in_metadata()?;
    let mut insert =
        conn.prepare("INSERT INTO games (id, title, metadata_json) VALUES (?1, ?2, ?3)")?;
    for id in ids {
        insert.execute(params![id, STAND_IN_TITLE, metadata])?;
    }
    Ok(())
}

/// Sets where the stand-in games `ids` come from: the device of their first
/// session, as a game that came with a merge does, but this device, `this`,
/// where that played them, as its own games do.
fn place_games(conn: &Connection, ids: &[String], this: Option<&str>) -> Result<()> {
    // A backup of a version before games kept where they came from.
    if ids.is_empty() || !columns_of(conn, "games")?.contains("origin_device_id") {
        return Ok(());
    }
    let listed = serde_json::to_string(ids)
        .map_err(|error| VaultimeError::Database(format!("invalid id list: {error}")))?;
    conn.execute(
        "UPDATE games SET origin_device_id = CASE
             WHEN EXISTS (SELECT 1 FROM sessions WHERE game_id = games.id AND device_id IS ?2)
                 THEN NULL
             ELSE (SELECT device_id FROM sessions WHERE game_id = games.id
                   ORDER BY started_at_wall, rowid LIMIT 1) END
         WHERE id IN (SELECT value FROM json_each(?1))",
        params![listed, this],
    )?;
    Ok(())
}

/// Adds a stand-in device with each of the ids `ids`: the platform
/// `STAND_IN_PLATFORM`, a name `number_stand_ins` gives it, and merged now,
/// so only that device changes its sessions. This device, `this`, is never
/// merged, as it changes its own.
fn insert_devices(conn: &Connection, ids: &[String], this: Option<&str>) -> Result<()> {
    // A backup of a version before devices were merged.
    let merged = columns_of(conn, "devices")?.contains("merged_at");
    let sql = if merged {
        "INSERT INTO devices (id, platform, app_version, merged_at) VALUES (?1, ?2, ?3, ?4)"
    } else {
        "INSERT INTO devices (id, platform, app_version) VALUES (?1, ?2, ?3)"
    };
    let now = integrity::now_timestamp();
    let mut insert = conn.prepare(sql)?;
    for id in ids {
        let merged_at = (this != Some(id.as_str())).then_some(&now);
        let mut values: Vec<&dyn ToSql> = vec![id, &STAND_IN_PLATFORM, &STAND_IN_APP_VERSION];
        if merged {
            values.push(&merged_at);
        }
        insert.execute(values.as_slice())?;
    }
    Ok(())
}

/// What a look for rows that point at nothing found and did.
#[derive(Debug, PartialEq, Eq)]
pub enum Filled {
    /// None was there.
    Clean,
    /// Filled them: by table, the stand-ins it added to `games` and
    /// `devices`, the rows it removed, and for the history of backups the
    /// rows that name no device any more.
    Done(BTreeMap<&'static str, usize>),
}

/// Gives every row of the library that points at nothing what it names,
/// see the module docs, in one transaction with the slices built again, as
/// links that went change what counts beside them. A clean library pays one
/// look along the index of each foreign key. Nothing is signed, so it needs
/// no ledger key.
pub fn fill(db: &Database) -> Result<Filled> {
    if !db.with_conn(points_at_nothing)? {
        return Ok(Filled::Clean);
    }
    let this = ledger::this_device().ok();
    let filled = db.with_transaction(|conn| {
        let filled = fill_in(conn, this.as_deref())?;
        // Remembered checks go by row numbers, which removed rows give up.
        integrity::forget_checks();
        // A stand-in shows what was chosen for its game, hidden as it was.
        crate::db::repo::choices::show_all(conn)?;
        crate::playtime::slices::rebuild_all_in(conn)?;
        Ok(filled)
    });
    // Again, as the slices may have remembered checks of rows that rolled
    // back.
    integrity::forget_checks();
    let filled = filled?;
    let listed: Vec<String> = filled
        .iter()
        .map(|(table, count)| format!("{table} {count}"))
        .collect();
    warn!(
        "gave rows that pointed at a game, a session or a device the library lacks stand-ins and removed what still pointed at nothing: {}",
        listed.join(", ")
    );
    Ok(Filled::Done(filled))
}

/// Gives the rows of the staged copy of a backup at `path` that point at
/// nothing what they name, as `fill` does, on the tables and columns of
/// the version that made it, before its foreign key check and its
/// migrations, see `backup::checks`, as a migration that makes a table anew
/// takes only the rows whose parents are there. A copy without such rows
/// pays the look a start pays. A stand-in game is the own game of the
/// backup's device, `source`, where that played it, as that device's own
/// games are, else it comes from the device of its first session, and the
/// restore or merge places it as any game of the backup. Returns whether it
/// filled any, see `merge_staged`.
pub(crate) fn fill_staged(path: &Path, source: &str) -> Result<bool> {
    let mut conn = Connection::open(path)?;
    if !points_at_nothing(&conn)? {
        return Ok(false);
    }
    let transaction = conn.transaction()?;
    let filled = fill_in(&transaction, Some(source))?;
    transaction.commit()?;
    let listed: Vec<String> = filled
        .iter()
        .map(|(table, count)| format!("{table} {count}"))
        .collect();
    warn!(
        "gave rows of a backup that pointed at a game, a session or a device it lacks stand-ins and removed what still pointed at nothing: {}",
        listed.join(", ")
    );
    Ok(true)
}

/// Gives the rows of the library of `conn` that point at nothing what they
/// name, as `fill` does, on the tables and columns of its version, before
/// the migrations that bring it to this one, as `fill_staged` does for a
/// backup, since a migration that makes a table anew takes only the rows
/// whose parents are there. Its slices are built again at the start, as
/// their version goes with the fill, see `slices::ensure_version`, and a
/// library that holds the choices shows them on its stand-ins. A fill that
/// fails leaves the library as it was, and no migration may run over it. A
/// library without such rows, like the staged copy of a backup once filled,
/// keeps every remembered check.
pub(crate) fn fill_before_migrating(conn: &Connection) -> Result<()> {
    let mut dangling = false;
    for reference in REFERENCES {
        match reference.dangles(conn) {
            Ok(found) => dangling |= found,
            Err(VaultimeError::Busy(problem)) => return Err(VaultimeError::Busy(problem)),
            // A damaged page alone keeps no library from its update, as the
            // play a rescue brings would stay out with it. Where another
            // table holds such rows, the fill meets the page and fails.
            Err(problem) => warn!("{} did not read: {problem}", reference.table),
        }
    }
    if !dangling {
        return Ok(());
    }
    let this = ledger::this_device().ok();
    let fill = || {
        let transaction = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
        let filled = fill_in(&transaction, this.as_deref())?;
        if columns_of(&transaction, "game_choices")?.contains("clock") {
            // As migration 0029 does, which comes after, since one that is
            // no whole number does not read.
            clock::bring_table_in_range(&transaction, "main", "game_choices")?;
            crate::db::repo::choices::show_all(&transaction)?;
        }
        transaction.execute(
            "DELETE FROM settings WHERE key = ?1",
            [PLAY_SLICES_VERSION_SETTING],
        )?;
        transaction.commit()?;
        Ok(filled)
    };
    let filled: Result<BTreeMap<&'static str, usize>> = fill();
    // Remembered checks go by row numbers, which removed rows give up, also
    // where the fill rolled back.
    integrity::forget_checks();
    let listed: Vec<String> = filled?
        .iter()
        .map(|(table, count)| format!("{table} {count}"))
        .collect();
    warn!(
        "gave rows that pointed at a game, a session or a device the library lacks stand-ins before its update and removed what still pointed at nothing: {}",
        listed.join(", ")
    );
    Ok(())
}

/// Marks the stand-in devices of the staged backup `staged`, once its
/// migrations ran, as merged and names them, see `number_stand_ins`, where
/// `fill_staged` could not, as the version that made it kept no such mark
/// or name.
pub(crate) fn merge_staged(staged: &Database) -> Result<()> {
    staged.with_conn(|conn| merge_stand_in_devices(conn, None))
}

/// Marks the stand-in devices of `conn` but `this` as merged and names
/// them, see `number_stand_ins`, where the version that added them kept no
/// such mark or name. Each migration of a library leaves this done, see
/// `migrate`, after a fill before it.
pub(crate) fn merge_stand_in_devices(conn: &Connection, this: Option<&str>) -> Result<()> {
    // A database of a version before devices were merged and named.
    let columns = columns_of(conn, "devices")?;
    if !columns.contains("merged_at") || !columns.contains("name") {
        return Ok(());
    }
    conn.execute(
        "UPDATE devices SET merged_at = ?2
         WHERE platform = ?1 AND merged_at IS NULL AND id IS NOT ?3",
        rusqlite::params![STAND_IN_PLATFORM, integrity::now_timestamp(), this],
    )?;
    let unnamed: Vec<String> = {
        let mut stmt =
            conn.prepare("SELECT id FROM devices WHERE platform = ?1 AND name IS NULL")?;
        let rows = stmt.query_map([STAND_IN_PLATFORM], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    number_stand_ins(conn, Numbered::Devices, &unnamed)
}

/// Whether a row of `conn` points at nothing, by every foreign key its
/// tables hold.
fn points_at_nothing(conn: &Connection) -> Result<bool> {
    for reference in REFERENCES {
        if reference.dangles(conn)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Fails while a row of the library points at nothing, which only a fill
/// that failed leaves, see `fill`, after it tried that fill again, see
/// `ledger::fill_owed`. So the automatic backups, those the player saves
/// and the merges the player starts, whose backup before undoes them, each
/// try again and wait for it, and no other device gets such a row from
/// here. It pays the look a start pays. The backup before a restore goes
/// without it, as a restore is the way out of a fill that keeps failing.
pub(crate) fn ensure_none(db: &Database) -> Result<()> {
    if db.with_conn(points_at_nothing)? {
        ledger::fill_owed(db)?;
        if db.with_conn(points_at_nothing)? {
            return Err(VaultimeError::RepairOwed);
        }
    }
    Ok(())
}

/// Whether `message`, as the page shows an error, is `ensure_none`'s,
/// which says itself what to do.
pub(crate) fn waits_for_repair(message: &str) -> bool {
    message == ledger::REPAIR_OWED
}

/// Whether SQLite's own check finds a row of `conn` that points at nothing,
/// which reads every row and so looks only after a fill.
fn sqlite_finds_any(conn: &Connection) -> Result<bool> {
    Ok(conn.prepare("PRAGMA foreign_key_check")?.exists([])?)
}

/// Gives the sessions whose events stay but whose row is gone their rows
/// back, where the events check against a pin of the session, see
/// `integrity::session_from_events`, so no pinned play goes, with stand-ins
/// for the games and devices they name but the library lacks, noted in
/// `added`. The events of the others go with the rows that point at
/// nothing. Returns how many it gave back.
fn rebuild_sessions(conn: &Connection, this: Option<&str>, added: &mut Added) -> Result<usize> {
    let gone: Vec<String> = {
        let mut stmt = conn.prepare(
            "SELECT DISTINCT session_id FROM session_events
             WHERE NOT EXISTS (SELECT 1 FROM sessions WHERE sessions.id = session_events.session_id)",
        )?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut rebuilt = Vec::new();
    for id in gone {
        rebuilt.extend(integrity::session_from_events(conn, &id)?);
    }
    let absent = |table: &str, ids: Vec<&String>| -> Result<Vec<String>> {
        let mut found = conn.prepare(&format!(
            "SELECT EXISTS(SELECT 1 FROM {table} WHERE id = ?1)"
        ))?;
        let mut absent = Vec::new();
        for id in ids {
            if !absent.contains(id) && !found.query_row([id], |row| row.get::<_, bool>(0))? {
                absent.push(id.clone());
            }
        }
        Ok(absent)
    };
    // Their keys hold before they go in, as foreign keys are on.
    let games = absent(
        "games",
        rebuilt.iter().map(|session| &session.game_id).collect(),
    )?;
    let devices = absent(
        "devices",
        rebuilt.iter().map(|session| &session.device_id).collect(),
    )?;
    insert_games(conn, &games)?;
    insert_devices(conn, &devices, this)?;
    for session in &rebuilt {
        conn.execute(
            "INSERT INTO sessions (id, game_id, device_id, started_at_wall, ended_at_wall,
                 elapsed_monotonic_ms, active_ms, idle_ms, runtime_ms, integrity_status,
                 closed_cleanly)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                session.id,
                session.game_id,
                session.device_id,
                session.started_at_wall,
                session.ended_at_wall,
                session.elapsed_monotonic_ms,
                session.active_ms,
                session.idle_ms,
                session.runtime_ms,
                session.integrity_status,
                session.closed_cleanly,
            ],
        )?;
    }
    place_games(conn, &games, this)?;
    added.games.extend(games);
    added.devices.extend(devices);
    Ok(rebuilt.len())
}

/// `fill` in the caller's transaction, on the tables `conn` holds, with
/// `this` the device whose own games stand-ins of its play are. Fails,
/// which takes it all back, where a row still points at nothing.
fn fill_in(conn: &Connection, this: Option<&str>) -> Result<BTreeMap<&'static str, usize>> {
    let mut filled = BTreeMap::new();
    let mut added = Added::default();
    for reference in REFERENCES {
        if !reference.present(conn)? {
            continue;
        }
        let count = reference.fix(conn, this, &mut added)?;
        if count > 0 {
            *filled.entry(reference.fixed_table()).or_default() += count;
        }
    }
    for (table, count) in [
        ("games", added.games.len()),
        ("devices", added.devices.len()),
        ("sessions", added.sessions),
    ] {
        if count > 0 {
            filled.insert(table, count);
        }
    }
    number_stand_ins(conn, Numbered::Games, &added.games)?;
    // A backup of a version before devices had names.
    if columns_of(conn, "devices")?.contains("name") {
        number_stand_ins(conn, Numbered::Devices, &added.devices)?;
    }
    if sqlite_finds_any(conn)? {
        return Err(VaultimeError::Database(
            "rows that point at nothing are left after the fill".into(),
        ));
    }
    Ok(filled)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::backup::testing::Pc;
    use crate::constants::DATABASE_FILE;
    use crate::db::models::Game;
    use crate::db::repo::{games, map_db, settings};

    fn execute(db: &Database, sql: &str) {
        db.with_conn(|conn| conn.execute_batch(sql).map_err(map_db))
            .unwrap();
    }

    fn count(db: &Database, sql: &str) -> i64 {
        db.with_conn(|conn| conn.query_row(sql, [], |row| row.get(0)).map_err(map_db))
            .unwrap()
    }

    /// Session `id` with every column of its row and its events.
    fn stored(db: &Database, id: &str) -> serde_json::Value {
        db.with_conn(|conn| {
            let session = conn.query_row(
                "SELECT * FROM sessions WHERE id = ?1",
                [id],
                crate::db::repo::sessions::row_to_session,
            )?;
            let events = integrity::load_session_events(conn, id)?;
            Ok(serde_json::json!([session, events]))
        })
        .unwrap()
    }

    /// The game `id` of `pc`, with whether it is a stand-in.
    fn game(pc: &Pc, id: &str) -> (Game, bool) {
        let game = games::get_game(&pc.db, id).unwrap();
        let stand_in = games::is_stand_in(&game);
        (game, stand_in)
    }

    /// The platform, app version and whether it counts as merged, of the
    /// device `id` of `pc`.
    fn device(pc: &Pc, id: &str) -> (String, String, bool) {
        pc.db
            .with_conn(|conn| {
                conn.query_row(
                    "SELECT platform, app_version, merged_at IS NOT NULL FROM devices WHERE id = ?1",
                    [id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .map_err(map_db)
            })
            .unwrap()
    }

    /// Which device the library notes the player's changes on.
    fn noted_changes(pc: &Pc) -> Option<String> {
        pc.db
            .with_conn(|conn| {
                use rusqlite::OptionalExtension;
                conn.query_row(
                    "SELECT value FROM settings WHERE key = ?1",
                    [crate::constants::PLAYER_CHANGES_SETTING],
                    |row| row.get(0),
                )
                .optional()
                .map_err(map_db)
            })
            .unwrap()
    }

    /// Leaves rows in `db` that point at nothing, as a restore of an older
    /// version copied them, with foreign keys off: the `games`, the laptop
    /// and the session `vanished` gone without what points at them, and
    /// rows of a game, a session and a device never there, one of them a
    /// link from `inscryption` and one to `hades`.
    fn left_by_old_restore(
        db: &Database,
        games: [&str; 2],
        vanished: &str,
        hades: &str,
        inscryption: &str,
    ) {
        let [first, second] = games;
        execute(
            db,
            &format!(
                "PRAGMA foreign_keys=OFF;
                 DELETE FROM games WHERE id IN ('{first}', '{second}');
                 DELETE FROM devices WHERE id = 'laptop-dangling';
                 DELETE FROM sessions WHERE id = '{vanished}';
                 INSERT INTO session_events (id, session_id, sequence, event_type, event_time_wall)
                     VALUES ('stray', 'gone', 1, 'started', '2026-12-01T20:00:00.000Z');
                 INSERT INTO session_notes (session_id, note, updated_at)
                     VALUES ('gone', 'A note', '2026-12-01T20:00:00.000Z');
                 INSERT INTO play_slices (session_id, slice_start, runtime_ms, active_ms, idle_ms)
                     VALUES ('gone', 0, 1, 1, 0);
                 INSERT INTO play_spans (session_id, span_start, span_end, runtime_ms, active_ms, idle_ms)
                     VALUES ('gone', 0, 1, 1, 1, 0);
                 INSERT INTO game_assets (id, game_id, asset_type, source, file_path)
                     VALUES ('asset', 'gone', 'cover', 'local_import', 'cover.png');
                 INSERT INTO earlier_playtime
                     (game_id, source, launcher_minutes, tracked_before_ms, imported_at)
                     VALUES ('earlier', 'steam', 60, 0, '2026-12-01T20:00:00.000Z');
                 INSERT INTO game_status_changes (id, game_id, status, changed_at)
                     VALUES ('status', 'gone', 'playing', '2026-12-01T20:00:00.000Z');
                 INSERT INTO game_links (game_id, linked_game_id) VALUES ('gone', '{hades}');
                 INSERT INTO game_links (game_id, linked_game_id) VALUES ('{inscryption}', 'gone');
                 INSERT INTO backup_snapshots (id, source_device_id, checksum)
                     VALUES ('snapshot', 'gone', 'sum');
                 PRAGMA foreign_keys=ON;"
            ),
        );
    }

    /// Checks that `id` of `pc` is a stand-in from `origin` called `title`,
    /// which nothing the tracker or discovery reads could match.
    fn stands_in(pc: &Pc, id: &str, origin: Option<&str>, title: &str) {
        let (stand_in, flagged) = game(pc, id);
        assert!(flagged, "{id}");
        assert_eq!(stand_in.title, title);
        assert_eq!(stand_in.origin_device_id.as_deref(), origin, "{id}");
        assert_eq!(games::launcher_id(&stand_in), None);
        assert_eq!(
            (
                stand_in.executable_path,
                stand_in.install_folder,
                stand_in.launcher_source
            ),
            (None, None, None)
        );
    }

    #[test]
    fn every_kind_filled() {
        let laptop = Pc::new("laptop-dangling");
        let tunic = laptop.game("Tunic", None);
        let foreign = laptop.play(&tunic, 15);
        let pc = Pc::new("desktop-dangling");
        pc.merge(&laptop.back_up(), &[]);
        let hades = pc.game("Hades", None);
        let kept = pc.play(&hades, 30);
        let celeste = pc.game("Celeste", None);
        let own = pc.play(&celeste, 20);
        let vanished = pc.play(&hades, 10);
        let inscryption = pc.game("Inscryption", None);
        let before: Vec<serde_json::Value> = [&kept, &own, &foreign, &vanished]
            .iter()
            .map(|id| stored(&pc.db, id))
            .collect();
        let entries = "SELECT COUNT(*) FROM ledger_entries";
        let entries_before = count(&pc.db, entries);
        let noted_before = noted_changes(&pc);
        left_by_old_restore(&pc.db, [&celeste, &tunic], &vanished, &hades, &inscryption);
        let report = || pc.db.with_conn(ledger::report).unwrap();
        assert_eq!(report().missing_sessions, 1);
        // Each look finds its kind.
        for reference in REFERENCES {
            let found = pc.db.with_conn(|conn| reference.names_nothing(conn));
            assert!(found.unwrap(), "{}.{}", reference.table, reference.column);
        }
        // A copy of it gets the same stand-ins where it is taken in.
        let exports = pc.context.app_dir.join("copies");
        std::fs::create_dir_all(&exports).unwrap();
        let copy = crate::backup::export_backup_to(
            &pc.db,
            &pc.assets,
            &pc.context,
            &exports,
            "copy",
            None,
            None,
        )
        .unwrap();
        let copy = std::path::Path::new(&copy.backup_path).join(DATABASE_FILE);
        let staged = crate::backup::open_staged_database(&copy, &pc.context.device_id).unwrap();
        let copied = games::get_game(&staged, &celeste).unwrap();
        assert!(games::is_stand_in(&copied));
        drop(staged);

        pc.act();
        let Filled::Done(filled) = fill(&pc.db).unwrap() else {
            panic!("rows point at nothing");
        };
        // Stand-ins for the games of the sessions and for the laptop, the
        // pinned session back, and the earlier playtime of a game the
        // library lacks gone.
        assert_eq!(filled.get("games"), Some(&2));
        assert_eq!(filled.get("devices"), Some(&1));
        assert_eq!(filled.get("sessions"), Some(&1));
        assert_eq!(filled.get("earlier_playtime"), Some(&1));
        let mut tables: BTreeSet<&str> = REFERENCES.iter().map(Reference::fixed_table).collect();
        tables.insert("sessions");
        assert_eq!(filled.keys().copied().collect::<BTreeSet<_>>(), tables);
        assert!(!pc.db.with_conn(points_at_nothing).unwrap());
        assert!(!pc.db.with_conn(sqlite_finds_any).unwrap());
        // Every session stays or comes back byte for byte, and counts as
        // before, with nothing signed and nothing noted as the player's.
        for (id, before) in [&kept, &own, &foreign, &vanished].iter().zip(&before) {
            assert_eq!(stored(&pc.db, id), *before);
            assert_eq!(pc.status(id), integrity::STATUS_LOCAL);
        }
        assert_eq!(count(&pc.db, entries), entries_before);
        assert_eq!(noted_changes(&pc), noted_before);
        let slices = |session: &str| {
            count(
                &pc.db,
                &format!("SELECT SUM(runtime_ms) FROM play_slices WHERE session_id = '{session}'"),
            )
        };
        assert_eq!(slices(&kept), 30 * crate::test_support::MINUTE);
        assert_eq!(slices(&own), 20 * crate::test_support::MINUTE);
        assert_eq!(slices(&foreign), 15 * crate::test_support::MINUTE);
        assert_eq!(slices(&vanished), 10 * crate::test_support::MINUTE);
        assert_eq!(report().missing_sessions, 0);
        // The stand-ins: of this PC's play its own, of the laptop's the
        // laptop's, numbered as they were first played.
        stands_in(&pc, &tunic, Some("laptop-dangling"), STAND_IN_TITLE);
        stands_in(&pc, &celeste, None, &format!("{STAND_IN_TITLE} 2"));
        assert!(games::get_game(&pc.db, "earlier").is_err());
        assert!(!game(&pc, &hades).1);
        assert_eq!(
            device(&pc, "laptop-dangling"),
            (STAND_IN_PLATFORM.to_owned(), String::new(), true)
        );
        // Only the laptop corrects its session.
        let refused = crate::db::repo::corrections::discard_session(&pc.db, &foreign, "No play");
        let refused = refused.unwrap_err().to_string();
        assert!(
            refused.contains("not in the backup. Correct it there"),
            "{refused}"
        );
        // The game shows as itself, and the history of backups keeps its row.
        assert!(games::links(&pc.db).unwrap().is_empty());
        let snapshot = "SELECT COUNT(*) FROM backup_snapshots
                        WHERE id = 'snapshot' AND source_device_id IS NULL";
        assert_eq!(count(&pc.db, snapshot), 1);
        crate::backup::open_staged_database(
            &pc.back_up().join(DATABASE_FILE),
            &pc.context.device_id,
        )
        .unwrap();
        assert_eq!(fill(&pc.db).unwrap(), Filled::Clean);
    }

    #[test]
    fn clean_library_only_checks() {
        let pc = Pc::new("desktop-clean");
        let game = pc.game("Hades", None);
        pc.play(&game, 10);
        let (takes, revision) = (pc.db.takes(), pc.db.revision());
        assert_eq!(fill(&pc.db).unwrap(), Filled::Clean);
        assert_eq!(pc.db.takes(), takes + 1);
        assert_eq!(pc.db.revision(), revision);
    }

    #[test]
    fn pinned_play_rebuilt() {
        let pc = Pc::new("desktop-rebuilt");
        let hades = pc.game("Hades", None);
        let kept = pc.play(&hades, 25);
        let changed = pc.play(&hades, 15);
        let before = stored(&pc.db, &kept);
        // Both rows gone, as a restore of an older version left them, with
        // the game and its earlier playtime, and the newest event of one
        // changed outside Vaultime and hashed anew, so its chain holds but
        // no longer matches its pins.
        execute(
            &pc.db,
            &format!(
                "PRAGMA foreign_keys=OFF;
                 DELETE FROM sessions WHERE id IN ('{kept}', '{changed}');
                 DELETE FROM games WHERE id = '{hades}';
                 INSERT INTO earlier_playtime
                     (game_id, source, launcher_minutes, tracked_before_ms, imported_at)
                     VALUES ('{hades}', 'steam', 60, 0, '2026-12-01T20:00:00.000Z');
                 PRAGMA foreign_keys=ON;"
            ),
        );
        rehash_newest(&pc, &changed, "900000", "9000000");
        let entries = count(&pc.db, "SELECT COUNT(*) FROM ledger_entries");
        let Filled::Done(filled) = fill(&pc.db).unwrap() else {
            panic!("rows point at nothing");
        };
        assert_eq!(filled.get("sessions"), Some(&1));
        // The pinned one comes back as it was, under a stand-in of its game,
        // and counts as before, with nothing signed.
        assert_eq!(stored(&pc.db, &kept), before);
        assert_eq!(pc.status(&kept), integrity::STATUS_LOCAL);
        assert!(stand_in_of(&pc, &kept));
        assert_eq!(
            count(&pc.db, "SELECT COUNT(*) FROM ledger_entries"),
            entries
        );
        // The one that does not check against its pins goes, unsigned, so
        // the ledger misses it.
        let events = format!("SELECT COUNT(*) FROM session_events WHERE session_id = '{changed}'");
        assert_eq!(count(&pc.db, &events), 0);
        assert_eq!(pc.db.with_conn(ledger::report).unwrap().missing_sessions, 1);
        // The stand-in takes no earlier playtime, which the launcher's next
        // import brings again.
        assert_eq!(count(&pc.db, "SELECT COUNT(*) FROM earlier_playtime"), 0);
    }

    /// Changes `from` to `to` in the newest event of `session` of `pc`, in
    /// its payload and its time, and hashes it anew, as one who knew the
    /// chain could, so the chain holds.
    fn rehash_newest(pc: &Pc, session: &str, from: &str, to: &str) {
        pc.db
            .with_conn(|conn| {
                let (sequence, kind, wall, monotonic, payload, previous): (
                    i64,
                    String,
                    String,
                    Option<i64>,
                    String,
                    Option<String>,
                ) = conn.query_row(
                    "SELECT sequence, event_type, event_time_wall, event_time_monotonic,
                            payload_json, hash_prev
                     FROM session_events WHERE session_id = ?1 ORDER BY sequence DESC LIMIT 1",
                    [session],
                    |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                            row.get(5)?,
                        ))
                    },
                )?;
                let payload = payload.replace(from, to);
                let monotonic = monotonic.map(|ms| {
                    if ms.to_string() == from {
                        to.parse().unwrap()
                    } else {
                        ms
                    }
                });
                let hash = integrity::compute_event_hash(
                    session,
                    sequence,
                    &kind,
                    &wall,
                    monotonic,
                    &payload,
                    previous.as_deref(),
                );
                conn.execute(
                    "UPDATE session_events
                     SET payload_json = ?3, event_time_monotonic = ?4, hash_self = ?5
                     WHERE session_id = ?1 AND sequence = ?2",
                    rusqlite::params![session, sequence, payload, monotonic, hash],
                )?;
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn lost_tail_rebuilds_nothing() {
        let pc = Pc::new("desktop-lost-tail");
        let hades = pc.game("Hades", None);
        let session = pc.play(&hades, 25);
        // The row gone and the pinned end of its chain too, so what is left
        // would come back open or with time its end took away.
        execute(
            &pc.db,
            &format!(
                "PRAGMA foreign_keys=OFF;
                 DELETE FROM sessions WHERE id = '{session}';
                 DELETE FROM session_events WHERE session_id = '{session}'
                   AND sequence = (SELECT MAX(sequence) FROM session_events
                                   WHERE session_id = '{session}');
                 PRAGMA foreign_keys=ON;"
            ),
        );
        fill(&pc.db).unwrap();
        let events = format!("SELECT COUNT(*) FROM session_events WHERE session_id = '{session}'");
        assert_eq!(count(&pc.db, &events), 0);
        assert_eq!(count(&pc.db, "SELECT COUNT(*) FROM sessions"), 0);
    }

    #[test]
    fn manual_play_rebuilt() {
        let pc = Pc::new("desktop-manual");
        let hades = pc.game("Hades", None);
        pc.act();
        let added = crate::db::repo::corrections::add_manual_session_here(
            &pc.db,
            &hades,
            "2026-12-01T20:00:00.000Z",
            30 * crate::test_support::MINUTE,
            "Played offline",
            None,
        )
        .unwrap();
        let before = stored(&pc.db, &added.id);
        execute(
            &pc.db,
            &format!(
                "PRAGMA foreign_keys=OFF;
                 DELETE FROM sessions WHERE id = '{}';
                 PRAGMA foreign_keys=ON;",
                added.id
            ),
        );
        fill(&pc.db).unwrap();
        assert_eq!(stored(&pc.db, &added.id), before);
    }

    #[test]
    fn own_device_stays_unmerged() {
        let pc = Pc::new("desktop-own-row");
        let hades = pc.game("Hades", None);
        let session = pc.play(&hades, 25);
        // This PC's own row gone, as a restore of an older version left it.
        execute(
            &pc.db,
            "PRAGMA foreign_keys=OFF;
             DELETE FROM devices WHERE id = 'desktop-own-row';
             PRAGMA foreign_keys=ON;",
        );
        fill(&pc.db).unwrap();
        // Its stand-in is no merged PC, so this PC still corrects its play.
        assert!(!device(&pc, "desktop-own-row").2);
        pc.act();
        crate::db::repo::corrections::discard_session(&pc.db, &session, "No play").unwrap();
    }

    #[test]
    fn removed_session_stays_gone() {
        let pc = Pc::new("desktop-removed");
        let hades = pc.game("Hades", None);
        let session = pc.play(&hades, 25);
        // The ledger notes it removed, but its events stayed without its row.
        pc.act();
        pc.db
            .with_conn(|conn| ledger::record_removed(conn, &session, "game_deleted"))
            .unwrap();
        execute(
            &pc.db,
            &format!(
                "PRAGMA foreign_keys=OFF;
                 DELETE FROM sessions WHERE id = '{session}';
                 PRAGMA foreign_keys=ON;"
            ),
        );
        fill(&pc.db).unwrap();
        let events = format!("SELECT COUNT(*) FROM session_events WHERE session_id = '{session}'");
        assert_eq!(count(&pc.db, &events), 0);
        assert_eq!(count(&pc.db, "SELECT COUNT(*) FROM sessions"), 0);
    }

    #[test]
    fn unheld_pin_rebuilds_nothing() {
        let pc = Pc::new("desktop-unheld");
        let hades = pc.game("Hades", None);
        let session = pc.play(&hades, 25);
        // The row gone and its pins changed outside Vaultime, so they no
        // longer hold.
        execute(
            &pc.db,
            &format!(
                "PRAGMA foreign_keys=OFF;
                 DELETE FROM sessions WHERE id = '{session}';
                 UPDATE ledger_entries SET payload_json = payload_json || ' '
                 WHERE session_id = '{session}';
                 PRAGMA foreign_keys=ON;"
            ),
        );
        fill(&pc.db).unwrap();
        let events = format!("SELECT COUNT(*) FROM session_events WHERE session_id = '{session}'");
        assert_eq!(count(&pc.db, &events), 0);
        assert_eq!(count(&pc.db, "SELECT COUNT(*) FROM sessions"), 0);
    }

    /// Sessions of `pc` whose games and devices are gone, each as
    /// `(session, game, device, start)`.
    fn played_without_rows(pc: &Pc, sessions: &[(&str, &str, &str, &str)]) {
        let rows: Vec<String> = sessions
            .iter()
            .map(|(id, game, device, start)| format!("('{id}', '{game}', '{device}', '{start}')"))
            .collect();
        execute(
            &pc.db,
            &format!(
                "PRAGMA foreign_keys=OFF;
                 INSERT INTO sessions (id, game_id, device_id, started_at_wall) VALUES {};
                 PRAGMA foreign_keys=ON;",
                rows.join(", ")
            ),
        );
    }

    #[test]
    fn stand_ins_numbered() {
        let pc = Pc::new("desktop-numbered");
        played_without_rows(
            &pc,
            &[
                ("late", "game-late", "pc-late", "2026-12-03T20:00:00.000Z"),
                (
                    "early",
                    "game-early",
                    "pc-early",
                    "2026-12-01T20:00:00.000Z",
                ),
                (
                    "middle",
                    "game-middle",
                    "pc-early",
                    "2026-12-02T20:00:00.000Z",
                ),
            ],
        );
        fill(&pc.db).unwrap();
        let title = |id: &str| game(&pc, id).0.title;
        let named = |id: &str| -> String {
            pc.db
                .with_conn(|conn| crate::db::repo::devices::name_of(conn, id))
                .unwrap()
                .unwrap()
        };
        let second = |first: &str, number: u64| format!("{first} {number}");
        // In the order they were first played.
        assert_eq!(title("game-early"), STAND_IN_TITLE);
        assert_eq!(title("game-middle"), second(STAND_IN_TITLE, 2));
        assert_eq!(title("game-late"), second(STAND_IN_TITLE, 3));
        let first_pc = stand_in_device_name();
        assert_eq!(named("pc-early"), first_pc);
        assert_eq!(named("pc-late"), second(&first_pc, 2));

        // A later fill goes on after the highest number in use, even for
        // play from before, and leaves the names there as they are.
        played_without_rows(
            &pc,
            &[("next", "game-next", "pc-next", "2026-11-01T20:00:00.000Z")],
        );
        fill(&pc.db).unwrap();
        assert_eq!(title("game-next"), second(STAND_IN_TITLE, 4));
        assert_eq!(named("pc-next"), second(&first_pc, 3));
        assert_eq!(title("game-early"), STAND_IN_TITLE);
        assert_eq!(named("pc-early"), first_pc);
    }

    /// A PC named `name` whose only session lost its game, as a restore of
    /// an older version left it, and that session.
    fn orphaned(name: &str) -> (Pc, String) {
        let pc = Pc::new(name);
        let game = pc.game("Hades", None);
        let session = pc.play(&game, 10);
        execute(
            &pc.db,
            &format!(
                "PRAGMA foreign_keys=OFF;
                 DELETE FROM games WHERE id = '{game}';
                 PRAGMA foreign_keys=ON;"
            ),
        );
        (pc, session)
    }

    /// The stand-in of the game the session `id` of `pc` was played in, if
    /// it has one.
    fn stand_in_of(pc: &Pc, id: &str) -> bool {
        let game: String = pc
            .db
            .with_conn(|conn| {
                conn.query_row("SELECT game_id FROM sessions WHERE id = ?1", [id], |row| {
                    row.get(0)
                })
                .map_err(map_db)
            })
            .unwrap();
        games::get_game(&pc.db, &game).is_ok_and(|game| games::is_stand_in(&game))
    }

    /// Makes every insert of a game in the library of `pc` fail, as on a
    /// failing disk, until `writes_again`.
    fn refuse_games(pc: &Pc) {
        execute(
            &pc.db,
            "CREATE TRIGGER refused BEFORE INSERT ON games
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        );
    }

    fn writes_again(pc: &Pc) {
        execute(&pc.db, "DROP TRIGGER refused");
    }

    #[test]
    fn waiting_key_still_fills() {
        let (pc, session) = orphaned("desktop-waits");
        let entries = "SELECT COUNT(*) FROM ledger_entries";
        let before = count(&pc.db, entries);
        ledger::let_key_wait();
        assert!(matches!(fill(&pc.db).unwrap(), Filled::Done(_)));
        assert!(stand_in_of(&pc, &session));
        assert_eq!(count(&pc.db, entries), before);
        ensure_none(&pc.db).unwrap();
        // The key still owes its pins, so nothing is shared until it reads.
        assert!(!ledger::may_share().unwrap());
        ledger::read_key(&pc.db, false).unwrap();
        assert!(ledger::may_share().unwrap());
        assert_eq!(fill(&pc.db).unwrap(), Filled::Clean);
    }

    #[test]
    fn every_late_read_fills() {
        type Read = fn(&Database) -> Result<ledger::KeyState>;
        let reads: [(&str, Read); 3] = [
            // The quiet retries, the window in front and a phone's pass.
            ("quiet", |db| ledger::read_key(db, false)),
            // Unlock and every step of the player.
            ("player", |db| ledger::read_key(db, true)),
            // A new key in place of one the store lost.
            ("new-key", |db| ledger::begin_anew(db, true)),
        ];
        for (read, run) in reads {
            let (pc, session) = orphaned(&format!("desktop-read-{read}"));
            // A start whose store kept the key locked, and whose fill failed.
            ledger::let_key_wait();
            refuse_games(&pc);
            ledger::settle_at_start(&pc.db).unwrap();
            assert!(!stand_in_of(&pc, &session), "{read}");
            writes_again(&pc);
            assert_eq!(run(&pc.db).unwrap(), ledger::KeyState::Ready, "{read}");
            assert!(stand_in_of(&pc, &session), "{read}");
            assert!(ledger::may_share().unwrap(), "{read}");
        }
    }

    #[test]
    fn failed_fill_shares_nothing() {
        let (pc, session) = orphaned("desktop-fill-fails");
        ledger::let_key_wait();
        refuse_games(&pc);
        // The key reads and its pins go in, while the rows stay.
        let read = ledger::read_key(&pc.db, false).unwrap();
        assert_eq!(read, ledger::KeyState::Ready);
        assert!(!ledger::may_share().unwrap());
        let kept = ledger::ensure_shareable().unwrap_err();
        assert!(kept.to_string().contains(ledger::REPAIR_OWED), "{kept}");
        assert!(ledger::keeps_play(&kept));
        let waits = ensure_none(&pc.db).unwrap_err();
        assert_eq!(waits.user_message(), ledger::REPAIR_OWED);
        assert!(waits_for_repair(&waits.user_message()));

        // The next quiet read tries again, which the pages hear of.
        writes_again(&pc);
        assert!(crate::boot::read_key_again(&pc.db));
        assert!(stand_in_of(&pc, &session));
        assert!(ledger::may_share().unwrap());
    }

    #[test]
    fn failed_fill_refuses_merges() {
        let laptop = Pc::new("laptop-merge-refused");
        let tunic = laptop.game("Tunic", None);
        laptop.play(&tunic, 15);
        let theirs = laptop.back_up();
        let (pc, _) = orphaned("desktop-merge-refused");
        ledger::let_key_wait();
        refuse_games(&pc);
        // The player's merge reads the key, whose fill fails again.
        ledger::read_key_for_player(&pc.db).unwrap();
        let merged =
            crate::backup::merge::apply(&pc.db, &pc.assets, &pc.context, &theirs, &[], false);
        assert_eq!(merged.unwrap_err().user_message(), ledger::REPAIR_OWED);
        let folder = pc.context.app_dir.join(crate::constants::AUTO_BACKUP_DIR);
        let saved = |prefix: &str| {
            std::fs::read_dir(&folder).map_or(0, |entries| {
                entries
                    .flatten()
                    .filter(|entry| entry.file_name().to_string_lossy().starts_with(prefix))
                    .count()
            })
        };
        // It left no backup to undo it, which holds rows no other device
        // should get.
        assert_eq!(saved("vaultime-"), 0);

        // A restore stays the way out while the rows wait, and keeps what it
        // replaces, once what failed the fill, which would fail the restore
        // too, is gone.
        writes_again(&pc);
        assert!(pc.db.with_conn(points_at_nothing).unwrap());
        crate::backup::import_local_backup(&pc.db, &pc.assets, &pc.context, &theirs, false)
            .unwrap();
        assert_eq!(saved("vaultime-before-restore"), 1);
        assert!(!pc.db.with_conn(points_at_nothing).unwrap());
        assert!(crate::boot::read_key_again(&pc.db));
        assert!(ledger::may_share().unwrap());
    }

    #[test]
    fn backups_wait_for_fill() {
        let (pc, _) = orphaned("desktop-backup-waits");
        refuse_games(&pc);
        assert!(fill(&pc.db).is_err());
        let backup = || {
            crate::backup::auto::back_up_if_due(
                &pc.db,
                &pc.assets,
                &pc.context,
                std::time::Duration::ZERO,
            )
        };
        let waits = backup().unwrap_err();
        assert_eq!(waits.user_message(), ledger::REPAIR_OWED);
        // The history says what to do, and no other folder helps.
        let failed = crate::backup::auto::failed_check(&pc.db, &pc.context.app_dir);
        let shown = failed.unwrap().restore_point_label.unwrap();
        assert!(shown.ends_with(ledger::REPAIR_OWED), "{shown}");
        let folder = pc.context.app_dir.join(crate::constants::AUTO_BACKUP_DIR);
        let written = || std::fs::read_dir(&folder).map_or(0, Iterator::count);
        assert_eq!(written(), 0);
        let exports = pc.context.app_dir.join("copies");
        std::fs::create_dir_all(&exports).unwrap();
        let save = || crate::backup::export_local_backup(&pc.db, &pc.assets, &pc.context, &exports);
        assert_eq!(save().unwrap_err().user_message(), ledger::REPAIR_OWED);
        // Once the fill can go through, a save of the player tries it again
        // first, as every step that waits for it does.
        writes_again(&pc);
        save().unwrap();
        assert_eq!(fill(&pc.db).unwrap(), Filled::Clean);
        let made = backup().unwrap().unwrap();
        let made = std::path::Path::new(&made.backup_path).join(DATABASE_FILE);
        crate::backup::open_staged_database(&made, &pc.context.device_id).unwrap();
    }

    #[test]
    fn fill_notes_no_player_change() {
        // A PC that holds only the play of another, from before the note of
        // the player's changes, as a copied data folder may.
        let laptop = Pc::new("laptop-unchanged");
        let tunic = laptop.game("Tunic", None);
        laptop.play(&tunic, 15);
        let pc = Pc::new("desktop-unchanged");
        pc.merge(&laptop.back_up(), &[]);
        execute(
            &pc.db,
            &format!(
                "PRAGMA foreign_keys=OFF;
                 DELETE FROM games WHERE id = '{tunic}';
                 INSERT INTO earlier_playtime
                     (game_id, source, launcher_minutes, tracked_before_ms, imported_at)
                     VALUES ('earlier', 'steam', 60, 0, '2026-12-01T20:00:00.000Z');
                 PRAGMA foreign_keys=ON;
                 DELETE FROM settings WHERE key = '{}';",
                crate::constants::PLAYER_CHANGES_SETTING
            ),
        );
        fill(&pc.db).unwrap();
        // A stand-in is no game the player added by hand.
        pc.db
            .with_conn(|conn| settings::note_changes_from_before(conn, "desktop-unchanged"))
            .unwrap();
        assert_eq!(noted_changes(&pc).as_deref(), Some(""));
        assert!(!crate::backup::holds_own(&pc.db).unwrap());
    }

    #[test]
    fn foreign_session_survives_fill() {
        let laptop = Pc::new("laptop-survives");
        let tunic = laptop.game("Tunic", None);
        let first = laptop.play(&tunic, 15);
        let pc = Pc::new("desktop-survives");
        pc.merge(&laptop.back_up(), &[]);
        execute(
            &pc.db,
            &format!(
                "PRAGMA foreign_keys=OFF;
                 DELETE FROM games WHERE id = '{tunic}';
                 PRAGMA foreign_keys=ON;"
            ),
        );
        fill(&pc.db).unwrap();
        // The laptop's next backup brings its new play beside the old,
        // which this PC never noted as removed.
        let later = laptop.play(&tunic, 25);
        let backup = laptop.back_up();
        let preview = pc.preview(&backup).unwrap();
        assert_eq!(preview.removed_here, 0);
        assert_eq!(preview.new_sessions, 1);
        pc.merge(&backup, &[]);
        for session in [&first, &later] {
            assert_eq!(pc.status(session), integrity::STATUS_LOCAL);
        }
        // Which brings the row of its game too.
        let (tunic, stand_in) = game(&pc, &tunic);
        assert!(!stand_in);
        assert_eq!(tunic.title, "Tunic");
        assert_eq!(tunic.origin_device_id.as_deref(), Some("laptop-survives"));
    }

    #[test]
    fn stand_in_never_discovered() {
        let (pc, session) = orphaned("desktop-discovers");
        fill(&pc.db).unwrap();
        assert!(stand_in_of(&pc, &session));
        // Discovery finds a program of the same title, which is no other
        // install of it, and adds it as a game of its own.
        let found = crate::discovery::DiscoveredGame {
            title: STAND_IN_TITLE.into(),
            executable_path: "/games/stand-in/run.exe".into(),
            install_folder: Some("/games/stand-in".into()),
            source: "folder_scan".into(),
            source_id: None,
            already_added: false,
            same_game: None,
        };
        let marked = crate::discovery::mark_same_games(&pc.db, vec![found.clone()]).unwrap();
        assert!(!marked[0].already_added);
        assert_eq!(marked[0].same_game, None);
        let created = pc
            .db
            .with_transaction(|conn| {
                crate::discovery::create_in(conn, std::slice::from_ref(&found))
                    .map(|created| created.len())
            })
            .unwrap();
        assert_eq!(created, 1);
    }

    #[test]
    fn every_foreign_key_has_fix() {
        let db = Database::open_in_memory().unwrap();
        let keys: BTreeSet<(String, String, String)> = db
            .with_conn(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT m.name, k.\"from\", k.\"table\", k.\"to\"
                     FROM sqlite_master m, pragma_foreign_key_list(m.name) k
                     WHERE m.type = 'table'",
                )?;
                let rows = stmt.query_map([], |row| {
                    let to: String = row.get(3)?;
                    assert_eq!(to, "id", "a fill names the parent's id");
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })?;
                rows.collect::<rusqlite::Result<_>>().map_err(map_db)
            })
            .unwrap();
        let fixed: BTreeSet<(String, String, String)> = REFERENCES
            .iter()
            .map(|each| (each.table.into(), each.column.into(), each.parent.into()))
            .collect();
        assert_eq!(fixed, keys);
    }
}
