// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The phone's clock as a read of the usage history keeps it. Android moves
//! its whole stored usage history by the difference whenever the clock is set
//! while the phone runs, and nothing across a restart, so a read keeps which
//! start of the phone it ran in and when the phone started on its clock.

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::constants::USAGE_READ_CLOCK_SETTING;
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
    fn keeps_the_clock_beside_the_place_and_drops_it_without_one() {
        let db = crate::db::connection::Database::open_in_memory().unwrap();
        let clock = PhoneClock::new(3, START + 1_000, 1_000);
        assert_eq!(clock.started_ms, START);
        let kept = || settings::get_setting(&db, USAGE_READ_CLOCK_SETTING).unwrap();
        db.with_conn(|conn| store_in(conn, Some(clock))).unwrap();
        let stored: PhoneClock = serde_json::from_str(&kept().unwrap()).unwrap();
        assert_eq!(stored, clock);
        db.with_conn(|conn| store_in(conn, None)).unwrap();
        assert_eq!(kept(), None);
    }
}
