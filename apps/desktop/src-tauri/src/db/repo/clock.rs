// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The logical clock that orders the player's changes across devices:
//! status changes, notes, links between games, the removals of links and
//! the choices of a game, see `choices`.
//! A change takes a number above every one the library holds, so one made
//! after another came in by a merge counts as later on every device,
//! whatever their clocks say. Where the wall clock is ahead, the number
//! follows it, so changes made on two devices that never saw each other
//! keep the order they had in time, as far as the clocks agree.

use rusqlite::Connection;

use crate::constants::CLOCK_COUNTER_BITS;
use crate::error::Result;

/// The number the wall clock at `ms` milliseconds since 1970 gives, with
/// room below it to count changes made within one millisecond.
pub(crate) fn of_wall_ms(ms: i64) -> i64 {
    ms.saturating_mul(1 << CLOCK_COUNTER_BITS)
}

/// The number for a change made now in the library of `conn`.
pub(crate) fn next(conn: &Connection) -> Result<i64> {
    let newest: Option<i64> = conn
        .prepare_cached(
            "SELECT MAX(newest) FROM (
                 SELECT MAX(clock) AS newest FROM game_status_changes
                 UNION ALL SELECT MAX(clock) FROM session_notes
                 UNION ALL SELECT MAX(clock) FROM game_links
                 UNION ALL SELECT MAX(clock) FROM game_unlinks
                 UNION ALL SELECT MAX(clock) FROM game_choices)",
        )?
        .query_row([], |row| row.get(0))?;
    let now = of_wall_ms(chrono::Utc::now().timestamp_millis());
    Ok(now.max(newest.unwrap_or(0).saturating_add(1)))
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
