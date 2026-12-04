// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The phone's clock as a read of the usage history needs it. Android moves
//! its whole stored usage history by the difference whenever the clock is set
//! while the phone runs, and nothing across a restart, so a read tells how
//! far by when the phone started on its clock.

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::constants::{USAGE_CLOCK_SET_MS, USAGE_READ_CLOCK_SETTING};
use crate::db::repo::settings;
use crate::error::{Result, VaultimeError};

/// Which start of the phone a read ran in, and when the phone started by
/// its clock at that read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneClock {
    /// Android's count of the phone's starts.
    pub boot: i64,
    /// The wall clock less the time since the start, in milliseconds since
    /// 1970, which only setting the clock moves.
    pub started_ms: i64,
}

impl PhoneClock {
    /// The clock from the wall clock and the time since the phone started,
    /// read together.
    pub fn new(boot: i64, wall_ms: i64, since_boot_ms: i64) -> Self {
        Self {
            boot,
            started_ms: wall_ms.saturating_sub(since_boot_ms),
        }
    }

    /// How far the clock was set since `earlier`, as far as Android moved
    /// its stored history: nothing for a change Android leaves alone. None
    /// when the phone started again since, as nothing tells how far then.
    pub(super) fn set_since(self, earlier: Self) -> Option<i64> {
        self.moved_since(earlier).map(|set| {
            if set.abs() > USAGE_CLOCK_SET_MS {
                set
            } else {
                0
            }
        })
    }

    /// How far Android moved what it recorded while the clock was
    /// `earlier`: every change since, as it applies each in turn. None when
    /// the phone started again since.
    pub(super) fn moved_since(self, earlier: Self) -> Option<i64> {
        (self.boot == earlier.boot).then(|| self.started_ms.saturating_sub(earlier.started_ms))
    }
}

/// The clock of the read that set where the last read stopped, None when
/// that read had none.
pub(super) fn stored_in(conn: &Connection) -> Result<Option<PhoneClock>> {
    let value: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [USAGE_READ_CLOCK_SETTING],
            |row| row.get(0),
        )
        .optional()?;
    Ok(value.and_then(|value| serde_json::from_str(&value).ok()))
}

/// Keeps `clock` beside where a read stopped, or drops the one kept before
/// when the read had none.
pub(super) fn store_in(conn: &Connection, clock: Option<PhoneClock>) -> Result<()> {
    let Some(clock) = clock else {
        conn.execute(
            "DELETE FROM settings WHERE key = ?1",
            [USAGE_READ_CLOCK_SETTING],
        )?;
        return Ok(());
    };
    let value = serde_json::to_string(&clock)
        .map_err(|error| VaultimeError::Tracking(error.to_string()))?;
    settings::put_setting(conn, USAGE_READ_CLOCK_SETTING, &value)
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: i64 = 1_796_000_000_000;

    #[test]
    fn follows_a_set_clock_within_one_start_only() {
        let clock = PhoneClock::new(7, START + 5_000, 5_000);
        assert_eq!(clock.started_ms, START);
        let later = |boot, wall_ms, since_boot_ms| {
            PhoneClock::new(boot, wall_ms, since_boot_ms).set_since(clock)
        };
        assert_eq!(later(7, START + 65_000, 65_000), Some(0), "no change");
        assert_eq!(
            later(7, START + 65_000 + USAGE_CLOCK_SET_MS, 65_000),
            Some(0),
            "a change Android leaves alone"
        );
        assert_eq!(later(7, START + 3_600_000, 60_000), Some(3_540_000));
        assert_eq!(later(7, START - 3_600_000, 60_000), Some(-3_660_000));
        assert_eq!(later(8, START + 9_000_000, 1_000), None, "a restart");

        // What Android recorded moves by every change, small ones included.
        let moved = |boot, started_ms| PhoneClock { boot, started_ms }.moved_since(clock);
        assert_eq!(moved(7, START + 1_500), Some(1_500));
        assert_eq!(moved(7, START - 3_600_000), Some(-3_600_000));
        assert_eq!(moved(8, START), None, "a restart");
    }

    #[test]
    fn keeps_the_clock_beside_the_place_and_drops_it_without_one() {
        let db = crate::db::connection::Database::open_in_memory().unwrap();
        let clock = PhoneClock::new(3, START, 1_000);
        db.with_conn(|conn| {
            assert_eq!(stored_in(conn)?, None);
            store_in(conn, Some(clock))?;
            assert_eq!(stored_in(conn)?, Some(clock));
            store_in(conn, None)?;
            assert_eq!(stored_in(conn)?, None);
            settings::put_setting(conn, USAGE_READ_CLOCK_SETTING, "not a clock")?;
            assert_eq!(stored_in(conn)?, None);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn the_phone_hands_over_the_clocks_the_core_reads() {
        // The names `Clocks` in phone/usage.rs reads, which builds for Android only.
        let plugin = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("gen/android/app/src/main/java/org/vaultime/app/UsagePlugin.kt"),
        )
        .unwrap();
        for name in ["boot", "wallMs", "sinceBootMs"] {
            assert!(plugin.contains(&format!(".put(\"{name}\"")), "{name}");
        }
    }
}
