// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The logical clock that orders the player's changes across devices:
//! status changes, notes, links between games, the removals of links and
//! the choices of a game, see `choices`.
//! A change takes a number above every one the library holds, so one made
//! after another came in by a merge counts as later on every device,
//! whatever their clocks say. Where the wall clock is ahead, the number
//! follows it, up to `WALL_LIMIT`, so changes made on two devices that
//! never saw each other keep the order they had in time, as far as the
//! clocks agree.

use std::sync::LazyLock;

use rusqlite::Connection;

use crate::constants::{CLOCK_COUNTER_BITS, USAGE_CLOCK_LIMIT_MS};
use crate::error::Result;

/// The tables whose rows carry a number of the clock, in a column `clock`.
pub(crate) const TABLES: [&str; 5] = [
    "game_status_changes",
    "session_notes",
    "game_links",
    "game_unlinks",
    "game_choices",
];

/// The furthest a change made here follows the wall clock, its number at
/// the start of the year 3000, see `USAGE_CLOCK_LIMIT_MS`, so a clock set
/// far ahead cannot take the numbers near `LIMIT`. A number a library takes
/// in past `TAKE_IN_LIMIT` becomes it, see `bring_in_range`, and so does one
/// migration 0029 repairs, the same value, which a test checks.
pub(crate) const WALL_LIMIT: i64 = of_wall_ms(USAGE_CLOCK_LIMIT_MS);

/// The latest number a backup may carry, half the range, as staging refuses
/// one past it, see `holds_out_of_range`. The clock takes the next number
/// above the newest it holds, so one near the end of the range would stop
/// it for good.
pub(crate) const LIMIT: i64 = i64::MAX / 2;

/// The latest number a library keeps of those it takes in, far below
/// `LIMIT`. A larger one comes in as `WALL_LIMIT`, see `bring_in_range`, so
/// a library never holds a number near `LIMIT`, and the numbers it makes,
/// one more per change than the newest it holds, stay below it for longer
/// than a library makes changes, so every device takes its backups.
pub(crate) const TAKE_IN_LIMIT: i64 = LIMIT / 2;
const _: () = assert!(WALL_LIMIT < TAKE_IN_LIMIT);

/// The number the wall clock at `ms` milliseconds since 1970 gives, with
/// room below it to count changes made within one millisecond.
pub(crate) const fn of_wall_ms(ms: i64) -> i64 {
    ms.saturating_mul(1 << CLOCK_COUNTER_BITS)
}

/// The number for a change made now in the library of `conn`.
pub(crate) fn next(conn: &Connection) -> Result<i64> {
    next_at(conn, chrono::Utc::now().timestamp_millis())
}

/// `next` with the wall clock at `wall_ms` milliseconds since 1970.
fn next_at(conn: &Connection, wall_ms: i64) -> Result<i64> {
    static NEWEST: LazyLock<String> = LazyLock::new(|| {
        let each = TABLES.map(|table| format!("SELECT MAX(clock) AS newest FROM {table}"));
        format!("SELECT MAX(newest) FROM ({})", each.join(" UNION ALL "))
    });
    let newest: Option<i64> = conn
        .prepare_cached(&NEWEST)?
        .query_row([], |row| row.get(0))?;
    let now = of_wall_ms(wall_ms).min(WALL_LIMIT);
    // Never 0 or less, which mark the choices from before the clock, also
    // where the wall clock reads before 1970.
    Ok(now.max(newest.unwrap_or(0).saturating_add(1)).max(1))
}

/// A filter in SQL for the rows whose `column` holds a number the clock
/// can count on from: a whole number no later than `LIMIT`.
pub(crate) fn in_range(column: &str) -> String {
    format!("(typeof({column}) = 'integer' AND {column} <= {LIMIT})")
}

/// Whether a table of `conn` holds a number the clock could not count on
/// from, see `in_range`. One that came into the library would stop the
/// clock for good, or make it fail.
pub(crate) fn holds_out_of_range(conn: &Connection) -> Result<bool> {
    let rows = TABLES.map(|table| format!("SELECT 1 FROM {table} WHERE NOT {}", in_range("clock")));
    let held = conn.query_row(
        &format!("SELECT EXISTS ({})", rows.join(" UNION ALL ")),
        [],
        |row| row.get(0),
    )?;
    Ok(held)
}

/// Sets every number of the clock of `conn`, the copy of a database a
/// library takes rows from, that is no whole number or lies past
/// `TAKE_IN_LIMIT` to `WALL_LIMIT`, as migration 0029 does, so the library
/// never holds a number near `LIMIT`. Such a row stays newer than every
/// change a device makes from a clock set before the year 3000, and every
/// device sets it alike. Returns how many rows it set.
pub(crate) fn bring_in_range(conn: &Connection) -> Result<usize> {
    let mut set = 0;
    for table in TABLES {
        set += bring_table_in_range(conn, "main", table)?;
    }
    Ok(set)
}

/// `bring_in_range` for `table`, one of `TABLES`, of the database attached
/// as `schema`.
pub(crate) fn bring_table_in_range(conn: &Connection, schema: &str, table: &str) -> Result<usize> {
    Ok(conn.execute(
        &format!(
            "UPDATE {schema}.{table} SET clock = {WALL_LIMIT}
             WHERE NOT (typeof(clock) = 'integer' AND clock <= {TAKE_IN_LIMIT})"
        ),
        [],
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::connection::Database;

    #[test]
    fn clock_passes_every_held_change() {
        let db = Database::open_in_memory().unwrap();
        db.with_conn(|conn| {
            let now = of_wall_ms(chrono::Utc::now().timestamp_millis());
            let first = next(conn)?;
            assert!(first >= now);
            // A change from a device whose clock runs a year ahead.
            let ahead = of_wall_ms(chrono::Utc::now().timestamp_millis() + 365 * 86_400_000);
            conn.execute(
                "INSERT INTO game_unlinks (game_id, other_game_id, clock, device_id)
                 VALUES ('a', 'b', ?1, 'laptop')",
                [ahead],
            )?;
            assert_eq!(next(conn)?, ahead + 1);
            // A game's choice from that device, made later.
            conn.execute(
                "INSERT INTO game_choices (game_id, choice, value, clock)
                 VALUES ('a', 'favorite', '1', ?1)",
                [ahead + 7],
            )?;
            assert_eq!(next(conn)?, ahead + 8);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn far_wall_clock_stays_in_range() {
        let db = Database::open_in_memory().unwrap();
        db.with_conn(|conn| {
            // A wall clock set to the end of its range.
            assert_eq!(next_at(conn, i64::MAX)?, WALL_LIMIT);
            conn.execute(
                "INSERT INTO game_unlinks (game_id, other_game_id, clock, device_id)
                 VALUES ('a', 'b', ?1, 'laptop')",
                [WALL_LIMIT],
            )?;
            // Changes made there count on, far below what a merge takes.
            assert_eq!(next_at(conn, i64::MAX)?, WALL_LIMIT + 1);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn clock_stays_above_zero() {
        let db = Database::open_in_memory().unwrap();
        db.with_conn(|conn| {
            // A wall clock before 1970 in an empty library.
            assert_eq!(next_at(conn, -1)?, 1);
            // A library whose newest number is a choice of a game's own.
            conn.execute(
                "INSERT INTO game_choices (game_id, choice, value, clock)
                 VALUES ('a', 'favorite', '1', ?1)",
                [crate::constants::CHOICE_OWN_CLOCK],
            )?;
            assert_eq!(next_at(conn, i64::MIN)?, 1);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn every_table_checks_its_clocks() {
        use rusqlite::types::Value;
        let db = Database::open_in_memory().unwrap();
        db.with_conn(|conn| {
            conn.execute_batch(
                "PRAGMA foreign_keys = OFF;
                 INSERT INTO game_status_changes (id, game_id, status, changed_at)
                     VALUES ('s', 'a', 'finished', '');
                 INSERT INTO session_notes (session_id, note, updated_at) VALUES ('s', 'Note', '');
                 INSERT INTO game_links (game_id, linked_game_id) VALUES ('a', 'b');
                 INSERT INTO game_unlinks (game_id, other_game_id, clock, device_id)
                     VALUES ('a', 'b', 0, 'laptop');
                 INSERT INTO game_choices (game_id, choice, value, clock)
                     VALUES ('a', 'favorite', '1', 0);",
            )?;
            assert!(!holds_out_of_range(conn)?);
            for table in TABLES {
                let set = |clock: Value| {
                    conn.execute(&format!("UPDATE {table} SET clock = ?1"), [clock])?;
                    holds_out_of_range(conn)
                };
                // Past the limit, and no whole numbers.
                assert!(set(Value::Integer(LIMIT + 1))?, "{table}");
                assert!(set(Value::Real(1.5))?, "{table}");
                assert!(set(Value::Text("soon".into()))?, "{table}");
                assert!(!set(Value::Integer(LIMIT))?, "{table}");
            }
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn migration_clock_matches_wall_time() {
        // Rows from before the clock take theirs from their time.
        let db = Database::open_in_memory().unwrap();
        db.with_conn(|conn| {
            let time = "2026-10-02T18:10:00.123Z";
            let ms = chrono::DateTime::parse_from_rfc3339(time)
                .unwrap()
                .timestamp_millis();
            // What the migration writes for a row of that time.
            let migrated: i64 = conn.query_row(
                "SELECT CAST(ROUND((julianday(?1) - 2440587.5) * 86400000) AS INTEGER) * 65536",
                [time],
                |row| row.get(0),
            )?;
            assert_eq!(migrated, of_wall_ms(ms));
            Ok(())
        })
        .unwrap();
    }
}
