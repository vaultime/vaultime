// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Forward-only migration runner.
//!
//! Migrations are embedded from `migrations/` and applied in order, each in its
//! own transaction. Applied names are recorded in `_migrations`.

use log::info;
use rusqlite::Connection;

use crate::db::repo::{busy, is_busy};
use crate::error::{Result, VaultimeError};

use super::connection::Database;

const MIGRATIONS: &[(&str, &str)] = &[
    (
        "0001_initial_schema",
        include_str!("../../migrations/0001_initial_schema.sql"),
    ),
    (
        "0002_cloud_sync",
        include_str!("../../migrations/0002_cloud_sync.sql"),
    ),
    (
        "0003_cloud_backup_state",
        include_str!("../../migrations/0003_cloud_backup_state.sql"),
    ),
    (
        "0004_drop_cloud_sync",
        include_str!("../../migrations/0004_drop_cloud_sync.sql"),
    ),
    (
        "0005_earlier_playtime",
        include_str!("../../migrations/0005_earlier_playtime.sql"),
    ),
    (
        "0006_game_status_and_notes",
        include_str!("../../migrations/0006_game_status_and_notes.sql"),
    ),
    (
        "0007_play_slices",
        include_str!("../../migrations/0007_play_slices.sql"),
    ),
    (
        "0008_ignored_programs",
        include_str!("../../migrations/0008_ignored_programs.sql"),
    ),
    (
        "0009_pc_ledgers",
        include_str!("../../migrations/0009_pc_ledgers.sql"),
    ),
    (
        "0010_merged_pcs",
        include_str!("../../migrations/0010_merged_pcs.sql"),
    ),
    (
        "0011_offered_programs",
        include_str!("../../migrations/0011_offered_programs.sql"),
    ),
    (
        "0012_session_event_indexes",
        include_str!("../../migrations/0012_session_event_indexes.sql"),
    ),
    (
        "0013_play_spans",
        include_str!("../../migrations/0013_play_spans.sql"),
    ),
    (
        "0014_notable_event_index",
        include_str!("../../migrations/0014_notable_event_index.sql"),
    ),
    (
        "0015_seen_programs",
        include_str!("../../migrations/0015_seen_programs.sql"),
    ),
    (
        "0016_drop_unread_settings",
        include_str!("../../migrations/0016_drop_unread_settings.sql"),
    ),
    (
        "0017_session_end_indexes",
        include_str!("../../migrations/0017_session_end_indexes.sql"),
    ),
    (
        "0018_logical_clock",
        include_str!("../../migrations/0018_logical_clock.sql"),
    ),
    (
        "0019_device_phone_id",
        include_str!("../../migrations/0019_device_phone_id.sql"),
    ),
    (
        "0020_read_start_index",
        include_str!("../../migrations/0020_read_start_index.sql"),
    ),
    (
        "0021_stray_event_index",
        include_str!("../../migrations/0021_stray_event_index.sql"),
    ),
    (
        "0022_play_span_real_time",
        include_str!("../../migrations/0022_play_span_real_time.sql"),
    ),
    (
        "0023_play_span_yields",
        include_str!("../../migrations/0023_play_span_yields.sql"),
    ),
    (
        "0024_read_start_index_guarded",
        include_str!("../../migrations/0024_read_start_index_guarded.sql"),
    ),
    (
        "0025_offered_removals",
        include_str!("../../migrations/0025_offered_removals.sql"),
    ),
    (
        "0026_on_hold_status",
        include_str!("../../migrations/0026_on_hold_status.sql"),
    ),
    (
        "0027_offered_launcher_games",
        include_str!("../../migrations/0027_offered_launcher_games.sql"),
    ),
    (
        "0028_game_choices",
        include_str!("../../migrations/0028_game_choices.sql"),
    ),
    (
        "0029_clock_range",
        include_str!("../../migrations/0029_clock_range.sql"),
    ),
];

/// Names of all migrations this build knows about.
pub fn known_migrations() -> impl Iterator<Item = &'static str> {
    MIGRATIONS.iter().map(|(name, _)| *name)
}

/// Applies every migration that has not run yet.
pub(crate) fn run_migrations(db: &Database) -> Result<()> {
    db.with_conn(apply_pending)
}

/// The first migration of the database this build does not know, which a
/// newer Vaultime applied. None for a database without migrations.
pub fn newer_migration(conn: &Connection) -> Result<Option<String>> {
    let has_table: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = '_migrations')",
            [],
            |row| row.get(0),
        )
        .map_err(|error| VaultimeError::Database(format!("failed to read migrations: {error}")))?;
    if !has_table {
        return Ok(None);
    }
    let mut statement = conn
        .prepare("SELECT name FROM _migrations ORDER BY name")
        .map_err(|error| VaultimeError::Database(format!("failed to read migrations: {error}")))?;
    let applied = statement
        .query_map([], |row| row.get::<_, String>(0))
        .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
        .map_err(|error| VaultimeError::Database(format!("failed to read migrations: {error}")))?;
    let known: Vec<&str> = known_migrations().collect();
    Ok(applied
        .into_iter()
        .find(|name| !known.contains(&name.as_str())))
}

fn apply_pending(conn: &Connection) -> Result<()> {
    apply(conn, MIGRATIONS)
}

/// Applies the migrations before `name` to `conn`, as a database of the
/// version they made up to, for tests of what reads one.
#[cfg(test)]
pub(crate) fn apply_before(conn: &Connection, name: &str) -> Result<()> {
    let ran: Vec<(&str, &str)> = MIGRATIONS
        .iter()
        .copied()
        .take_while(|(each, _)| *each < name)
        .collect();
    apply(conn, &ran)
}

/// Applies each of `migrations` that has not run yet, in order.
fn apply(conn: &Connection, migrations: &[(&str, &str)]) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS _migrations (
            name TEXT PRIMARY KEY,
            applied_at TEXT NOT NULL DEFAULT (datetime('now'))
        );",
    )
    .map_err(|error| {
        if is_busy(&error) {
            return busy();
        }
        VaultimeError::Database(format!("failed to create _migrations table: {error}"))
    })?;

    // A newer Vaultime may rely on what it added, so an older one must not
    // write to its database.
    if let Some(newer) = newer_migration(conn)? {
        return Err(VaultimeError::Database(format!(
            "this database was written by a newer version of Vaultime (migration {newer}). Install that version again or a later one."
        )));
    }

    let mut pending = Vec::new();
    for &(name, sql) in migrations {
        let applied: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM _migrations WHERE name = ?1)",
                [name],
                |row| row.get(0),
            )
            .map_err(|error| {
                VaultimeError::Database(format!("failed to check migration {name}: {error}"))
            })?;
        if !applied {
            pending.push((name, sql));
        }
    }
    let (Some(&(first, _)), Some(&(last, _))) = (pending.first(), pending.last()) else {
        return Ok(());
    };
    // A library that took in rows pointing at nothing keeps them, as a
    // migration that makes their table anew would drop them, so none runs
    // where the fill failed.
    let migrated_before = conn
        .query_row("SELECT EXISTS(SELECT 1 FROM _migrations)", [], |row| {
            row.get::<_, bool>(0)
        })
        .map_err(|error| VaultimeError::Database(format!("failed to read migrations: {error}")))?;
    if migrated_before {
        crate::db::dangling::fill_before_migrating(conn).map_err(|error| match error {
            VaultimeError::Database(problem) => {
                VaultimeError::Database(format!("migration {first} failed: {problem}"))
            }
            error => error,
        })?;
    }
    let this = crate::integrity::ledger::this_device().ok();

    for (name, sql) in pending {
        info!("applying migration: {name}");
        let escaped_name = name.replace('\'', "''");
        let failed = |error: VaultimeError| {
            let _ = conn.execute_batch("ROLLBACK;");
            error
        };
        conn.execute_batch(&format!(
            "BEGIN;\n{sql}\nINSERT INTO _migrations (name) VALUES ('{escaped_name}');"
        ))
        .map_err(|error| {
            if is_busy(&error) {
                return failed(busy());
            }
            failed(VaultimeError::Database(format!(
                "migration {name} failed: {error}"
            )))
        })?;
        // Stand-ins a fill gave a version that kept no mark or name of
        // devices get them with the last migration, so none stays without.
        if name == last {
            crate::db::dangling::merge_stand_in_devices(conn, this.as_deref()).map_err(failed)?;
        }
        conn.execute_batch("COMMIT;").map_err(|error| {
            failed(VaultimeError::Database(format!(
                "migration {name} failed: {error}"
            )))
        })?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_migration_file_is_listed() {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
        let mut files: Vec<String> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "sql"))
            .map(|path| path.file_stem().unwrap().to_string_lossy().into_owned())
            .collect();
        files.sort();
        assert_eq!(files, known_migrations().collect::<Vec<_>>());
    }

    /// Whether a migration writes rows, which may change what they mean. Any
    /// word that writes counts, so a statement behind WITH or in a trigger
    /// does too, and a foreign key's ON DELETE asks no more than the table
    /// change it comes with.
    fn writes_rows(sql: &str) -> bool {
        let mut code = String::new();
        let mut rest = sql;
        while let Some(start) = rest.find("/*") {
            code.push_str(&rest[..start]);
            let comment = &rest[start..];
            rest = comment.find("*/").map_or("", |end| &comment[end + 2..]);
        }
        code.push_str(rest);
        code.lines()
            .map(|line| line.split("--").next().unwrap_or_default())
            .flat_map(|line| line.split(|c: char| !c.is_ascii_alphanumeric() && c != '_'))
            .any(|word| {
                ["INSERT", "UPDATE", "DELETE", "REPLACE"]
                    .iter()
                    .any(|verb| word.eq_ignore_ascii_case(verb))
            })
    }

    #[test]
    fn finds_row_writes_however_started() {
        // A migration that writes rows, behind a comment or a WITH clause.
        assert!(writes_rows(
            "WITH stale AS (SELECT key FROM settings) DELETE FROM settings WHERE key IN stale;"
        ));
        assert!(writes_rows(
            "/* fix the ends */ UPDATE sessions SET ended_at = NULL;"
        ));
        assert!(writes_rows(
            "insert into settings (key, value) values ('a', 'b');"
        ));
        assert!(!writes_rows(
            "CREATE INDEX by_change ON sessions (updated_at); -- delete it later"
        ));
        assert!(!writes_rows(
            "/* insert none */ CREATE INDEX by_game ON sessions (game_id);"
        ));
    }

    /// An older Vaultime reads backups of a newer one with the same backup
    /// version, so every migration that changes a table raises it, and one
    /// that writes rows raises it or says why their meaning stays.
    #[test]
    fn changes_raise_backup_version() {
        // Everything up to here shipped as backup version 1.
        const LAST_OF_VERSION_1: &str = "0017_session_end_indexes";
        // Each later migration that raised it, with the version it raised it to.
        const RAISED_BY: &[(&str, u32)] = &[
            ("0018_logical_clock", 2),
            ("0019_device_phone_id", 3),
            ("0022_play_span_real_time", 4),
            ("0023_play_span_yields", 5),
            ("0025_offered_removals", 6),
            ("0026_on_hold_status", 7),
            ("0027_offered_launcher_games", 8),
            ("0028_game_choices", 9),
        ];
        // Each later migration that writes rows but keeps what they mean,
        // like one that removes settings nothing reads any more.
        const KEEPS_MEANING: &[&str] = &[
            // Numbers of the clock out of range come back, still an order.
            "0029_clock_range",
        ];
        assert!(known_migrations().any(|name| name == LAST_OF_VERSION_1));
        let tables = |conn: &Connection| -> Vec<(String, Option<String>)> {
            let mut stmt = conn
                .prepare("SELECT name, sql FROM sqlite_master WHERE type = 'table' ORDER BY name")
                .unwrap();
            stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        let conn = Connection::open_in_memory().unwrap();
        let mut version = 1;
        let mut shipped = true;
        for &(name, sql) in MIGRATIONS {
            let before = tables(&conn);
            conn.execute_batch(sql).unwrap();
            let raised = RAISED_BY
                .iter()
                .find(|(raiser, _)| *raiser == name)
                .map(|&(_, to)| to);
            if !shipped {
                if tables(&conn) != before {
                    assert!(
                        raised.is_some(),
                        "{name} changes tables, so it raises BACKUP_VERSION"
                    );
                }
                if writes_rows(sql) {
                    assert!(
                        raised.is_some() || KEEPS_MEANING.contains(&name),
                        "{name} writes rows, so it raises BACKUP_VERSION or keeps their meaning"
                    );
                }
                if let Some(to) = raised {
                    assert_eq!(to, version + 1, "{name} raises it by one");
                    version = to;
                }
            }
            shipped &= name != LAST_OF_VERSION_1;
        }
        assert_eq!(version, crate::constants::BACKUP_VERSION);
    }

    #[test]
    fn newer_migrated_database_left_alone() {
        // A database a newer Vaultime migrated.
        let conn = Connection::open_in_memory().unwrap();
        assert_eq!(newer_migration(&conn).unwrap(), None);
        apply_pending(&conn).unwrap();
        assert_eq!(newer_migration(&conn).unwrap(), None);

        conn.execute(
            "INSERT INTO _migrations (name) VALUES ('9999_from_a_newer_version')",
            [],
        )
        .unwrap();
        assert_eq!(
            newer_migration(&conn).unwrap().as_deref(),
            Some("9999_from_a_newer_version")
        );
        let refused = apply_pending(&conn).err().unwrap().to_string();
        assert!(refused.contains("newer version of Vaultime"), "{refused}");
        assert!(refused.contains("9999_from_a_newer_version"), "{refused}");
    }

    #[test]
    fn on_hold_keeps_older_statuses() {
        // A database of 0.8, whose changes keep their rows, order and clocks,
        // but for one whose game is gone.
        let ran: Vec<(&str, &str)> = MIGRATIONS
            .iter()
            .copied()
            .take_while(|(name, _)| *name < "0026")
            .collect();
        let conn = Connection::open_in_memory().unwrap();
        apply(&conn, &ran).unwrap();
        conn.execute_batch("INSERT INTO games (id, title) VALUES ('hades', 'Hades II');")
            .unwrap();
        let insert = |id: &str, status: &str, clock: i64| {
            conn.execute(
                "INSERT INTO game_status_changes (id, game_id, status, changed_at, clock)
                 VALUES (?1, 'hades', ?2, '2026-11-01T20:00:00Z', ?3)",
                rusqlite::params![id, status, clock],
            )
        };
        insert("b", "playing", 9).unwrap();
        insert("a", "finished", 4).unwrap();
        assert!(insert("c", "on_hold", 12).is_err(), "0.8 refuses it");
        // A change whose game is gone, as a restore with foreign keys off can
        // leave, and the foreign keys on as the app opens a database.
        conn.execute_batch(
            "PRAGMA foreign_keys=OFF;
             INSERT INTO game_status_changes (id, game_id, status, changed_at, clock)
                 VALUES ('gone', 'removed', 'playing', '2026-11-01T20:00:00Z', 10);
             PRAGMA foreign_keys=ON;",
        )
        .unwrap();

        apply_pending(&conn).unwrap();
        assert!(crate::backup::has_fresh_schema(&conn).unwrap());
        insert("c", "on_hold", 12).unwrap();
        assert!(insert("d", "won", 13).is_err());
        let mut stmt = conn
            .prepare("SELECT id, status, clock FROM game_status_changes ORDER BY rowid")
            .unwrap();
        let kept: Vec<(String, String, i64)> = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let expected = [
            ("b", "playing", 9),
            ("a", "finished", 4),
            ("c", "on_hold", 12),
        ];
        assert_eq!(
            kept,
            expected.map(|(id, status, clock)| (id.to_owned(), status.to_owned(), clock))
        );
    }

    /// Makes the empty database of `conn` a library of 0.8 whose restore lost
    /// the row of a game its sessions and statuses still name, as one with
    /// foreign keys off could.
    fn lose_game(conn: &Connection) {
        apply_before(conn, "0026_on_hold_status").unwrap();
        conn.execute_batch(
            "PRAGMA foreign_keys=OFF;
             INSERT INTO devices (id, platform, app_version) VALUES ('pc', 'windows', '0.8.0');
             INSERT INTO sessions (id, game_id, device_id, started_at_wall)
                 VALUES ('evening', 'lost', 'pc', '2026-11-30T20:00:00.000Z');
             INSERT INTO game_status_changes (id, game_id, status, changed_at, clock)
                 VALUES ('done', 'lost', 'finished', '2026-12-01T20:00:00Z', 4);
             INSERT INTO settings (key, value) VALUES ('play_slices_version', '1');
             PRAGMA foreign_keys=ON;",
        )
        .unwrap();
    }

    /// The status changes of the game `lose_game` lost.
    fn statuses_of_lost(conn: &Connection) -> Vec<String> {
        conn.prepare("SELECT id FROM game_status_changes WHERE game_id = 'lost'")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    #[test]
    fn lost_game_keeps_statuses() {
        use rusqlite::OptionalExtension;
        let conn = Connection::open_in_memory().unwrap();
        lose_game(&conn);
        apply_pending(&conn).unwrap();
        assert_eq!(statuses_of_lost(&conn), ["done"]);
        let metadata: String = conn
            .query_row(
                "SELECT metadata_json FROM games WHERE id = 'lost'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(metadata.contains("stand_in"), "{metadata}");
        // The start builds the slices again, with the session given its game.
        let version: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'play_slices_version'",
                [],
                |row| row.get(0),
            )
            .optional()
            .unwrap();
        assert_eq!(version, None);
    }

    #[test]
    fn failed_fill_stops_migrations() {
        let conn = Connection::open_in_memory().unwrap();
        lose_game(&conn);
        // No stand-in goes in, as on a full disk.
        conn.execute_batch(
            "CREATE TRIGGER full BEFORE INSERT ON games
             BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END;",
        )
        .unwrap();
        let failed = apply_pending(&conn).err().unwrap().to_string();
        assert!(
            failed.contains("migration 0026_on_hold_status failed: database or disk is full"),
            "{failed}"
        );
        // The next start tries again, with nothing lost.
        conn.execute_batch("DROP TRIGGER full;").unwrap();
        apply_pending(&conn).unwrap();
        assert_eq!(statuses_of_lost(&conn), ["done"]);
    }

    #[test]
    fn damage_stops_only_needed_fill() {
        let folder = crate::test_support::scratch("damaged-fill");
        std::fs::create_dir_all(&*folder).unwrap();
        for lost in [false, true] {
            let path = folder.join(format!("{lost}.db"));
            let conn = Connection::open(&path).unwrap();
            if lost {
                lose_game(&conn);
            } else {
                apply_before(&conn, "0026_on_hold_status").unwrap();
            }
            drop(conn);
            // The fill reads the events, the migrations from here on none.
            crate::test_support::spoil(&path, "session_events");
            let conn = Connection::open(&path).unwrap();
            assert_eq!(apply_pending(&conn).is_err(), lost);
            if lost {
                assert_eq!(statuses_of_lost(&conn), ["done"]);
            }
        }
    }

    #[test]
    fn held_library_fails_fill_busy() {
        let folder = crate::test_support::scratch("held-fill");
        std::fs::create_dir_all(&*folder).unwrap();
        let path = folder.join("vaultime.db");
        let conn = Connection::open(&path).unwrap();
        lose_game(&conn);
        conn.busy_timeout(std::time::Duration::ZERO).unwrap();
        let holder = Connection::open(&path).unwrap();
        holder.execute_batch("BEGIN IMMEDIATE;").unwrap();
        let failed = crate::db::dangling::fill_before_migrating(&conn);
        assert!(matches!(failed, Err(VaultimeError::Busy(_))), "{failed:?}");
    }

    #[test]
    fn clean_update_keeps_checks() {
        use crate::integrity::check_generation;
        // As the staged copy of an older backup updates. Other tests forget
        // checks too, so one try without any of them between tells.
        let kept = (0..20).any(|_| {
            let conn = Connection::open_in_memory().unwrap();
            apply_before(&conn, "0029_clock_range").unwrap();
            let before = check_generation();
            apply_pending(&conn).unwrap();
            check_generation() == before
        });
        assert!(kept);
    }

    #[test]
    fn drops_unread_seeded_settings() {
        let conn = Connection::open_in_memory().unwrap();
        apply_pending(&conn).unwrap();
        let left: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM settings WHERE key IN ('theme', 'preferred_image_mode')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn start_without_json_migrates() {
        // A database of 0.7.1 with a start whose payload is not JSON, as a
        // hand edit or a backup of a PC never seen may bring one.
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE _migrations (name TEXT PRIMARY KEY);")
            .unwrap();
        for &(name, sql) in MIGRATIONS.iter().take_while(|(name, _)| *name < "0020") {
            conn.execute_batch(sql).unwrap();
            conn.execute("INSERT INTO _migrations (name) VALUES (?1)", [name])
                .unwrap();
        }
        conn.execute_batch(
            "INSERT INTO devices (id, platform, app_version) VALUES ('phone', 'android', '0.7.1');
             INSERT INTO games (id, title) VALUES ('game', 'Game');
             INSERT INTO sessions (id, game_id, device_id, started_at_wall)
                 VALUES ('damaged', 'game', 'phone', '2026-11-30T20:00:00.000Z');
             INSERT INTO session_events
                 (id, session_id, sequence, event_type, event_time_wall, payload_json)
                 VALUES ('start', 'damaged', 1, 'started', '2026-11-30T20:00:00.000Z', 'not json');",
        )
        .unwrap();
        apply_pending(&conn).unwrap();
        // The reads of phone play pass it over, as no phone read it.
        assert!(!crate::db::repo::sessions::read_from_usage(&conn, "damaged").unwrap());
        let cuts = crate::tracking::usage::copies::cuts_for(&conn, None).unwrap();
        assert!(cuts.of("damaged").is_empty());
        let open = crate::db::repo::sessions::get_active_sessions_in(&conn, "phone").unwrap();
        assert_eq!(open.len(), 1);
    }

    #[test]
    fn first_read_start_index_rebuilt() {
        // 0020 as main first had it, which a build of main may have run.
        const FIRST_0020: &str = "CREATE INDEX idx_read_starts_by_app
            ON session_events(json_extract(payload_json, '$.package'))
            WHERE sequence = 1 AND json_extract(payload_json, '$.source') = 'android_usage';";
        let ran: Vec<(&str, &str)> = MIGRATIONS
            .iter()
            .take_while(|(name, _)| *name < "0024")
            .map(|&(name, sql)| match name {
                "0020_read_start_index" => (name, FIRST_0020),
                _ => (name, sql),
            })
            .collect();
        let conn = Connection::open_in_memory().unwrap();
        apply(&conn, &ran).unwrap();
        assert!(!crate::backup::has_fresh_schema(&conn).unwrap());
        apply_pending(&conn).unwrap();
        assert!(crate::backup::has_fresh_schema(&conn).unwrap());
        // So a start whose payload is not JSON goes in, as a merge brings it.
        conn.execute_batch(
            "INSERT INTO devices (id, platform, app_version) VALUES ('pc', 'windows', '0.7.1');
             INSERT INTO games (id, title) VALUES ('game', 'Game');
             INSERT INTO sessions (id, game_id, device_id, started_at_wall)
                 VALUES ('damaged', 'game', 'pc', '2026-11-30T20:00:00.000Z');
             INSERT INTO session_events
                 (id, session_id, sequence, event_type, event_time_wall, payload_json)
                 VALUES ('start', 'damaged', 1, 'started', '2026-11-30T20:00:00.000Z', 'not json');",
        )
        .unwrap();
    }

    #[test]
    fn far_clocks_come_back() {
        use crate::db::repo::clock::{LIMIT, TABLES, TAKE_IN_LIMIT, WALL_LIMIT};
        use rusqlite::types::Value;
        // A database before the repair that took clocks from backups
        // unchecked, as 0.8 did.
        let conn = Connection::open_in_memory().unwrap();
        apply_before(&conn, "0029_clock_range").unwrap();
        // With what their rows name, but for a game, whose stand-in goes in
        // before the repair.
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             INSERT INTO devices (id, platform, app_version) VALUES ('pc', 'windows', '0.8.0');
             INSERT INTO games (id, title) VALUES ('target', 'Target');
             WITH RECURSIVE row(number) AS
                 (SELECT 0 UNION ALL SELECT number + 1 FROM row WHERE number < 7)
             INSERT INTO games (id, title) SELECT 'k' || number, 'Copy' FROM row;
             INSERT INTO sessions (id, game_id, device_id, started_at_wall)
                 SELECT id, 'g', 'pc', '2026-11-30T20:00:00.000Z' FROM games WHERE id != 'target';",
        )
        .unwrap();
        // How a row of each table goes in, and the column that names it.
        let rows = |table: &str| match table {
            "game_status_changes" => (
                "INSERT INTO game_status_changes (id, game_id, status, changed_at, clock)
                 VALUES (?1, 'g', 'finished', '', ?2)",
                "id",
            ),
            "session_notes" => (
                "INSERT INTO session_notes (session_id, note, updated_at, clock)
                 VALUES (?1, 'Note', '', ?2)",
                "session_id",
            ),
            "game_links" => (
                "INSERT INTO game_links (game_id, linked_game_id, clock) VALUES (?1, 'target', ?2)",
                "game_id",
            ),
            "game_unlinks" => (
                "INSERT INTO game_unlinks (game_id, other_game_id, clock, device_id)
                 VALUES ('a', ?1, ?2, 'pc')",
                "other_game_id",
            ),
            "game_choices" => (
                "INSERT INTO game_choices (game_id, choice, value, clock)
                 VALUES (?1, 'favorite', '1', ?2)",
                "game_id",
            ),
            other => panic!("no rows for {other}"),
        };
        // Each clock, and what it is once migrated.
        let clocks = [
            (Value::Integer(i64::MAX), WALL_LIMIT),
            (Value::Integer(LIMIT + 1), WALL_LIMIT),
            (Value::Real(1.5), WALL_LIMIT),
            (Value::Text("soon".into()), WALL_LIMIT),
            (Value::Integer(LIMIT), WALL_LIMIT),
            (Value::Integer(TAKE_IN_LIMIT + 1), WALL_LIMIT),
            (Value::Integer(TAKE_IN_LIMIT), TAKE_IN_LIMIT),
            (Value::Integer(7), 7),
        ];
        for table in TABLES {
            for (row, (clock, _)) in clocks.iter().enumerate() {
                conn.execute(rows(table).0, rusqlite::params![format!("k{row}"), clock])
                    .unwrap();
            }
        }
        apply_pending(&conn).unwrap();
        for table in TABLES {
            let key = rows(table).1;
            for (row, (_, migrated)) in clocks.iter().enumerate() {
                let held: Value = conn
                    .query_row(
                        &format!("SELECT clock FROM {table} WHERE {key} = ?1"),
                        [format!("k{row}")],
                        |found| found.get(0),
                    )
                    .unwrap();
                assert_eq!(held, Value::Integer(*migrated), "{table} k{row}");
            }
        }
    }
}
