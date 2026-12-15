// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Rows that point at a game, a session or a device the library does not
//! hold. Vaultime writes none, as it keeps foreign keys on, but a restore
//! copies tables with them off, and before backups were checked for such
//! rows, a restore of a damaged or made-up backup could leave some. Every
//! backup of such a library is refused, see `backup::checks`, and a
//! migration that rebuilds their table could not carry them over, so they
//! go once this device holds its ledger key, see `repair`: at a start, or as
//! soon as a key that waited reads, while Vaultime runs, see
//! `ledger::waiting`, and nothing is shared before. Backups and the merges
//! the player starts wait meanwhile, see `ensure_none`, as no restore would
//! take their backups.
//!
//! A session whose game or device is gone goes with a `removed` entry, as
//! its check reads neither, so this PC may have pinned or adopted it, and
//! the entry explains its absence as for a game the player removed. That
//! entry is why the repair waits for the key. The rows of a session or a
//! game that is gone hold no play and go without one: a session that went
//! before stays missing in the ledger, which an entry now would hide. All
//! of it goes in one transaction, so a library is never half repaired.

use std::collections::BTreeMap;

use log::warn;
use rusqlite::Connection;

use crate::db::connection::Database;
use crate::db::repo::settings;
use crate::error::{Result, VaultimeError};
use crate::integrity::{self, ledger};

/// Why the ledger notes a session removed whose game the library lacks.
const REMOVED_GAME_MISSING: &str = "game_missing";

/// Why the ledger notes a session removed whose device the library lacks.
const REMOVED_DEVICE_MISSING: &str = "device_missing";

/// What the repair does with a row whose key names nothing.
#[derive(Clone, Copy)]
enum Fix {
    /// Removes the session with its events, note, slices and spans, noted
    /// in the ledger with this reason.
    Session(&'static str),
    /// Removes the row.
    Remove,
    /// Clears the key, as the row says more than whom it names.
    Clear,
}

/// A foreign key of the schema: the table and column that hold it, the
/// table whose `id` it names, and what the repair does where it names none.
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

/// Every foreign key, sessions first, so the rows they hold go with them.
const REFERENCES: &[Reference] = &[
    reference(
        "sessions",
        "game_id",
        "games",
        Fix::Session(REMOVED_GAME_MISSING),
    ),
    reference(
        "sessions",
        "device_id",
        "devices",
        Fix::Session(REMOVED_DEVICE_MISSING),
    ),
    reference("session_events", "session_id", "sessions", Fix::Remove),
    reference("session_notes", "session_id", "sessions", Fix::Remove),
    reference("play_slices", "session_id", "sessions", Fix::Remove),
    reference("play_spans", "session_id", "sessions", Fix::Remove),
    reference("game_assets", "game_id", "games", Fix::Remove),
    reference("earlier_playtime", "game_id", "games", Fix::Remove),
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
}

/// What a look for rows that point at nothing found and did.
#[derive(Debug, PartialEq, Eq)]
pub enum Repair {
    /// None was there.
    Clean,
    /// Some are there, and this device's ledger key waits, so all stay.
    Waits,
    /// Removed them: by table, the rows it removed, or for the history of
    /// backups the rows that name no device any more.
    Done(BTreeMap<&'static str, usize>),
}

/// Removes every row that points at nothing, see the module docs, in one
/// transaction with the slices built again for what is left, as removed
/// sessions and links change what counts beside them. A clean library pays
/// one look along the index of each foreign key. The removals are signed,
/// so while this device's ledger key waits, nothing changes until it reads,
/// whose read runs this again, see `ledger::waiting`.
pub fn repair(db: &Database) -> Result<Repair> {
    if !db.with_conn(points_at_nothing)? {
        return Ok(Repair::Clean);
    }
    if !ledger::holds_key()? {
        warn!(
            "rows that point at a game, a session or a device the library lacks wait for the ledger key"
        );
        return Ok(Repair::Waits);
    }
    // The removals are signed with this device's key, which a restore swaps.
    let _ledger = crate::backup::ledger_moves(db);
    let removed = db.with_transaction(remove_dangling);
    // Remembered checks go by row numbers, which removed rows give up, also
    // where the slices read them before a rollback.
    integrity::forget_checks();
    let removed = removed?;
    let listed: Vec<String> = removed
        .iter()
        .map(|(table, count)| format!("{table} {count}"))
        .collect();
    warn!(
        "removed rows that pointed at a game, a session or a device the library lacks: {}",
        listed.join(", ")
    );
    Ok(Repair::Done(removed))
}

/// Whether a row of `conn` points at nothing, by every foreign key.
fn points_at_nothing(conn: &Connection) -> Result<bool> {
    for reference in REFERENCES {
        if reference.names_nothing(conn)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// What a backup says while rows point at nothing.
const BACKUP_WAITS: &str = "The library holds rows that point at a game, a session or a device it lacks, which no restore takes, so backups wait until they go.";

/// How they go while this device's ledger key waits.
const GO_WITH_KEY: &str = concat!(
    "They go once this ",
    device!(),
    "'s ledger key reads. Unlock it under Settings, This ",
    device!(),
    "."
);

/// Fails while a row of the library points at nothing, as every check
/// refuses a backup that holds one, this device's own restore included.
/// So the automatic backups, those the player saves and the merges the
/// player starts, whose backup before undoes them, wait for `repair`
/// instead of making backups that never restore. It pays the look a start
/// pays. The backup before a restore goes without it, as a restore is the
/// way out of a repair that keeps failing.
pub(crate) fn ensure_none(db: &Database) -> Result<()> {
    if !db.with_conn(points_at_nothing)? {
        return Ok(());
    }
    if ledger::holds_key()? {
        // Its removal failed, which is why the key still owes it.
        return Err(VaultimeError::Integrity(ledger::REPAIR_OWED.into()));
    }
    Err(VaultimeError::Locked(format!(
        "{BACKUP_WAITS} {GO_WITH_KEY}"
    )))
}

/// Reads this device's ledger key as the player asked while it waits and
/// rows that point at nothing wait for it, so a backup the player saves
/// goes on once the read removed them. Fails as `ensure_none` does while
/// the key still waits. A store that would ask is asked only then, as a
/// clean library needs no key for a backup.
pub(crate) fn repair_as_player(db: &Database) -> Result<()> {
    if ledger::holds_key()? {
        return Ok(());
    }
    match ensure_none(db) {
        Err(waits) if waits.kind() == "locked" => match ledger::read_key(db, true)? {
            ledger::KeyState::Waiting => Err(waits),
            _ => Ok(()),
        },
        checked => checked,
    }
}

/// Whether `message`, as the page shows an error, is one of `ensure_none`'s,
/// which say themselves how the rows go.
pub(crate) fn waits_for_repair(message: &str) -> bool {
    message.starts_with(BACKUP_WAITS) || message == ledger::REPAIR_OWED
}

/// Whether SQLite's own check finds a row of `conn` that points at nothing,
/// which reads every row and so looks only after a repair.
fn sqlite_finds_any(conn: &Connection) -> Result<bool> {
    Ok(conn.prepare("PRAGMA foreign_key_check")?.exists([])?)
}

/// `repair` in the caller's transaction. Fails, which takes it all back,
/// where a row still points at nothing.
fn remove_dangling(conn: &Connection) -> Result<BTreeMap<&'static str, usize>> {
    let mut removed = BTreeMap::new();
    for reference in REFERENCES {
        let (table, column, dangling) = (reference.table, reference.column, reference.dangling());
        let count = match reference.fix {
            Fix::Session(reason) => remove_sessions(conn, &dangling, reason)?,
            Fix::Remove => conn.execute(&format!("DELETE FROM {table} WHERE {dangling}"), [])?,
            Fix::Clear => conn.execute(
                &format!("UPDATE {table} SET {column} = NULL WHERE {dangling}"),
                [],
            )?,
        };
        if count > 0 {
            *removed.entry(table).or_default() += count;
        }
    }
    if sqlite_finds_any(conn)? {
        return Err(VaultimeError::Database(
            "rows that point at nothing are left after the repair".into(),
        ));
    }
    if !removed.is_empty() {
        integrity::forget_checks();
        crate::playtime::slices::rebuild_all_in(conn)?;
    }
    Ok(removed)
}

/// Removes the sessions `dangling` picks, each noted in the ledger with
/// `reason`, and their rows with them. Returns how many went.
fn remove_sessions(conn: &Connection, dangling: &str, reason: &str) -> Result<usize> {
    let found: Vec<(i64, Option<String>, Option<String>)> = {
        let mut stmt = conn.prepare(&format!(
            "SELECT rowid, id, device_id FROM sessions WHERE {dangling}
             ORDER BY started_at_wall, rowid"
        ))?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let this = ledger::this_device()?;
    for (rowid, id, _) in &found {
        // A session without an id carries no pin to explain.
        if let Some(id) = id {
            ledger::record_removed(conn, id, reason)?;
        }
        conn.execute("DELETE FROM sessions WHERE rowid = ?1", [rowid])?;
    }
    // Play this device recorded keeps its backups worth sharing, as when the
    // player removes a game, so the next one takes the place of those that
    // every device refuses.
    if found
        .iter()
        .any(|(_, _, device)| device.as_deref() == Some(this.as_str()))
    {
        settings::note_player_change(conn)?;
    }
    Ok(found.len())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::backup::testing::Pc;
    use crate::constants::DATABASE_FILE;
    use crate::db::repo::{games, map_db};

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

    /// The reasons of the `removed` entries of `session`.
    fn removals(pc: &Pc, session: &str) -> Vec<String> {
        pc.db
            .with_conn(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT json_extract(payload_json, '$.reason') FROM ledger_entries
                     WHERE session_id = ?1 AND entry_type = 'removed'",
                )?;
                let rows = stmt.query_map([session], |row| row.get(0))?;
                rows.collect::<rusqlite::Result<_>>().map_err(map_db)
            })
            .unwrap()
    }

    #[test]
    fn every_kind_goes() {
        let laptop = Pc::new("laptop-dangling");
        let theirs = laptop.game("Tunic", None);
        let foreign = laptop.play(&theirs, 15);
        let pc = Pc::new("desktop-dangling");
        pc.merge(&laptop.back_up(), &[]);
        let hades = pc.game("Hades", None);
        let kept = pc.play(&hades, 30);
        let celeste = pc.game("Celeste", None);
        let own = pc.play(&celeste, 20);
        let vanished = pc.play(&hades, 10);
        let inscryption = pc.game("Inscryption", None);
        let kept_before = stored(&pc.db, &kept);
        // As a restore of an older version copied them, with foreign keys
        // off: a game, a device and a session gone without what points at
        // them, and rows of a game, a session and a device never there.
        execute(
            &pc.db,
            &format!(
                "PRAGMA foreign_keys=OFF;
                 DELETE FROM games WHERE id = '{celeste}';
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
                     VALUES ('gone', 'steam', 60, 0, '2026-12-01T20:00:00.000Z');
                 INSERT INTO game_status_changes (id, game_id, status, changed_at)
                     VALUES ('status', 'gone', 'playing', '2026-12-01T20:00:00.000Z');
                 INSERT INTO game_links (game_id, linked_game_id) VALUES ('gone', '{hades}');
                 INSERT INTO game_links (game_id, linked_game_id) VALUES ('{inscryption}', 'gone');
                 INSERT INTO backup_snapshots (id, source_device_id, checksum)
                     VALUES ('snapshot', 'gone', 'sum');
                 PRAGMA foreign_keys=ON;"
            ),
        );
        let report = || pc.db.with_conn(ledger::report).unwrap();
        assert_eq!(report().missing_sessions, 1);
        // Each look finds its kind.
        for reference in REFERENCES {
            let found = pc.db.with_conn(|conn| reference.names_nothing(conn));
            assert!(found.unwrap(), "{}.{}", reference.table, reference.column);
        }
        // A copy of it is refused, so the player saves none.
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
        let refused = crate::backup::open_staged_database(&copy);
        assert!(refused.err().unwrap().to_string().contains("point at"));
        let saved = crate::backup::export_local_backup(&pc.db, &pc.assets, &pc.context, &exports);
        assert_eq!(saved.unwrap_err().user_message(), ledger::REPAIR_OWED);

        pc.act();
        let Repair::Done(removed) = repair(&pc.db).unwrap() else {
            panic!("rows point at nothing");
        };
        assert_eq!(removed.get("sessions"), Some(&2));
        let tables: BTreeSet<&str> = REFERENCES.iter().map(|each| each.table).collect();
        assert_eq!(removed.keys().copied().collect::<BTreeSet<_>>(), tables);
        assert!(!pc.db.with_conn(points_at_nothing).unwrap());
        assert!(!pc.db.with_conn(sqlite_finds_any).unwrap());
        // Byte for byte, and still counted.
        assert_eq!(stored(&pc.db, &kept), kept_before);
        assert_eq!(pc.status(&kept), integrity::STATUS_LOCAL);
        let slices = format!("SELECT SUM(runtime_ms) FROM play_slices WHERE session_id = '{kept}'");
        assert_eq!(count(&pc.db, &slices), 30 * crate::test_support::MINUTE);
        // The ledger explains what went, and a session that went before
        // stays missing.
        assert_eq!(pc.status(&own), "missing");
        assert_eq!(pc.status(&foreign), "missing");
        assert_eq!(removals(&pc, &own), [REMOVED_GAME_MISSING]);
        assert_eq!(removals(&pc, &foreign), [REMOVED_DEVICE_MISSING]);
        assert!(removals(&pc, &vanished).is_empty());
        assert_eq!(report().missing_sessions, 1);
        // The game shows as itself, and the history of backups keeps its row.
        assert!(games::links(&pc.db).unwrap().is_empty());
        let snapshot = "SELECT COUNT(*) FROM backup_snapshots
                        WHERE id = 'snapshot' AND source_device_id IS NULL";
        assert_eq!(count(&pc.db, snapshot), 1);
        crate::backup::open_staged_database(&pc.back_up().join(DATABASE_FILE)).unwrap();
        assert_eq!(repair(&pc.db).unwrap(), Repair::Clean);
    }

    #[test]
    fn clean_library_only_checks() {
        let pc = Pc::new("desktop-clean");
        let game = pc.game("Hades", None);
        pc.play(&game, 10);
        let (takes, revision) = (pc.db.takes(), pc.db.revision());
        assert_eq!(repair(&pc.db).unwrap(), Repair::Clean);
        assert_eq!(pc.db.takes(), takes + 1);
        assert_eq!(pc.db.revision(), revision);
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

    #[test]
    fn waiting_key_changes_nothing() {
        let (pc, session) = orphaned("desktop-waits");
        let entries = "SELECT COUNT(*) FROM ledger_entries";
        let before = count(&pc.db, entries);
        ledger::let_key_wait();
        assert_eq!(repair(&pc.db).unwrap(), Repair::Waits);
        assert_eq!(count(&pc.db, entries), before);
        assert!(pc.db.with_conn(points_at_nothing).unwrap());
        // No backup takes them meanwhile.
        let waits = ensure_none(&pc.db).unwrap_err();
        assert_eq!(waits.kind(), "locked");
        assert!(waits.to_string().contains(GO_WITH_KEY), "{waits}");
        // The read of the key removes them, and the backups of a device
        // whose only play went stay worth sharing.
        ledger::read_key(&pc.db, false).unwrap();
        assert_eq!(repair(&pc.db).unwrap(), Repair::Clean);
        assert_eq!(removals(&pc, &session), [REMOVED_GAME_MISSING]);
        assert!(crate::backup::holds_own(&pc.db).unwrap());
        ensure_none(&pc.db).unwrap();
    }

    #[test]
    fn every_late_read_repairs() {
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
            ledger::let_key_wait();
            assert!(!ledger::may_share().unwrap(), "{read}");
            assert_eq!(run(&pc.db).unwrap(), ledger::KeyState::Ready, "{read}");
            assert_eq!(removals(&pc, &session), [REMOVED_GAME_MISSING], "{read}");
            assert!(!pc.db.with_conn(points_at_nothing).unwrap(), "{read}");
            assert!(ledger::may_share().unwrap(), "{read}");
        }
    }

    #[test]
    fn failed_repair_shares_nothing() {
        let (pc, session) = orphaned("desktop-repair-fails");
        ledger::let_key_wait();
        execute(
            &pc.db,
            "CREATE TRIGGER refused BEFORE DELETE ON sessions
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        );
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
        execute(&pc.db, "DROP TRIGGER refused");
        assert!(crate::boot::read_key_again(&pc.db));
        assert_eq!(removals(&pc, &session), [REMOVED_GAME_MISSING]);
        assert!(ledger::may_share().unwrap());
    }

    #[test]
    fn failed_repair_refuses_merges() {
        let laptop = Pc::new("laptop-merge-refused");
        let tunic = laptop.game("Tunic", None);
        laptop.play(&tunic, 15);
        let theirs = laptop.back_up();
        let (pc, _) = orphaned("desktop-merge-refused");
        ledger::let_key_wait();
        execute(
            &pc.db,
            "CREATE TRIGGER refused BEFORE DELETE ON sessions
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        );
        // The player's merge reads the key, whose repair fails again.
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
        // It left no backup to undo it, which no restore would take.
        assert_eq!(saved("vaultime-"), 0);

        // A restore stays the way out while the rows wait, and keeps what it
        // replaces, once what failed the removal, which would fail the
        // restore too, is gone.
        execute(&pc.db, "DROP TRIGGER refused");
        assert!(pc.db.with_conn(points_at_nothing).unwrap());
        crate::backup::import_local_backup(&pc.db, &pc.assets, &pc.context, &theirs, false)
            .unwrap();
        assert_eq!(saved("vaultime-before-restore"), 1);
        assert!(!pc.db.with_conn(points_at_nothing).unwrap());
        assert!(crate::boot::read_key_again(&pc.db));
        assert!(ledger::may_share().unwrap());
    }

    #[test]
    fn saving_reads_key_first() {
        // A clean library needs no key, so the store is not asked.
        let clean = Pc::new("desktop-save-clean");
        ledger::let_key_wait();
        repair_as_player(&clean.db).unwrap();
        assert_eq!(ledger::key_state().unwrap(), ledger::KeyState::Waiting);

        let (pc, session) = orphaned("desktop-save-reads");
        ledger::let_key_wait();
        // A keyring that answers the player alone.
        crate::secure_storage::lock_quietly(true);
        let exports = pc.context.app_dir.join("saved");
        std::fs::create_dir_all(&exports).unwrap();
        let save = || crate::backup::export_local_backup(&pc.db, &pc.assets, &pc.context, &exports);
        assert_eq!(save().unwrap_err().kind(), "locked");
        // Save backup reads it as the player, which removes them first.
        repair_as_player(&pc.db).unwrap();
        crate::secure_storage::lock_quietly(false);
        assert_eq!(removals(&pc, &session), [REMOVED_GAME_MISSING]);
        let saved = save().unwrap();
        let saved = std::path::Path::new(&saved.backup_path).join(DATABASE_FILE);
        crate::backup::open_staged_database(&saved).unwrap();
    }

    #[test]
    fn backups_wait_for_repair() {
        let (pc, _) = orphaned("desktop-backup-waits");
        ledger::let_key_wait();
        let backup = || {
            crate::backup::auto::back_up_if_due(
                &pc.db,
                &pc.assets,
                &pc.context,
                std::time::Duration::ZERO,
            )
        };
        let waits = backup().unwrap_err();
        assert!(waits.to_string().contains(BACKUP_WAITS), "{waits}");
        // The history says how they go, and no other folder helps.
        let failed = crate::backup::auto::failed_check(&pc.db, &pc.context.app_dir);
        let shown = failed.unwrap().restore_point_label.unwrap();
        assert!(shown.ends_with(GO_WITH_KEY), "{shown}");
        let folder = pc.context.app_dir.join(crate::constants::AUTO_BACKUP_DIR);
        let written = || std::fs::read_dir(&folder).map_or(0, Iterator::count);
        assert_eq!(written(), 0);
        ledger::read_key(&pc.db, false).unwrap();
        let made = backup().unwrap().unwrap();
        let made = std::path::Path::new(&made.backup_path).join(DATABASE_FILE);
        crate::backup::open_staged_database(&made).unwrap();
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
                    assert_eq!(to, "id", "a repair names the parent's id");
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
