// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! What this PC plays now and has played lately, as the tray shows it. The
//! core works out every number from one read, so they agree with each
//! other and with the journal and Home.

use chrono::{DateTime, Local, Utc};

use crate::constants::TRAY_RECENT_DAYS;
use crate::db::connection::Database;
use crate::db::repo::{map_db, sessions};
use crate::error::Result;
use crate::playtime::{summaries, totals};
use crate::tracking::live::LiveSessions;

/// The running games and the play of today and the recent days.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlayStatus {
    /// The sessions running on this PC, oldest first.
    pub running: Vec<RunningGame>,
    /// Clock time with a game running today, games side by side counted
    /// once, as the journal counts it.
    pub played_today_ms: i64,
    /// The same over the last `TRAY_RECENT_DAYS` days, today included.
    pub played_recent_ms: i64,
}

/// A session running on this PC, with the time it adds to totals.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningGame {
    pub session_id: String,
    /// The game it shows as, through its link.
    pub game_id: String,
    pub title: String,
    /// Whether the player hid that game, so it shows by no title.
    pub hidden: bool,
    /// Runtime, active and idle time as the live bar counts them: the
    /// record without the time set aside or counted with another copy.
    pub runtime_ms: i64,
    pub active_ms: i64,
    pub idle_ms: i64,
}

impl PlayStatus {
    /// The ids of the running sessions, sorted.
    pub fn running_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .running
            .iter()
            .map(|game| game.session_id.clone())
            .collect();
        ids.sort();
        ids
    }
}

/// What `device_id` plays at `now` and played today and lately.
pub fn read(
    db: &Database,
    live: &LiveSessions,
    device_id: &str,
    now: DateTime<Utc>,
) -> Result<PlayStatus> {
    let now_ms = now.timestamp_millis();
    let today = summaries::today_of(&Local, now_ms);
    // One copy of the counters, so a tick meanwhile moves no part of it.
    let live = &live.snapshot();
    // One read, so the running time and the play of the days agree.
    db.with_transaction(|conn| {
        let running = sessions::running_on_in(conn, device_id)?;
        // The time the live bar shows, what counts.
        let mut stored = running
            .iter()
            .map(|session| sessions::stored_session(conn, &session.session_id).map_err(map_db))
            .collect::<Result<Vec<_>>>()?;
        for session in &mut stored {
            live.apply(session);
        }
        totals::show_counted_in(conn, live, &mut stored, now_ms)?;
        let running = running
            .into_iter()
            .zip(&stored)
            .map(|(shown, session)| RunningGame {
                session_id: shown.session_id,
                game_id: shown.game_id,
                title: shown.game_title,
                hidden: shown.hidden,
                runtime_ms: session.counted_runtime_ms,
                active_ms: session.counted_active_ms,
                idle_ms: session.counted_idle_ms,
            })
            .collect();
        let played_today_ms = summaries::played_on(conn, live, &Local, today, now_ms)?;
        let played_recent_ms =
            summaries::played_in_last(conn, live, &Local, TRAY_RECENT_DAYS, today, now_ms)?;
        Ok(PlayStatus {
            running,
            played_today_ms,
            played_recent_ms,
        })
    })
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;

    use super::*;
    use crate::playtime::testing::{Mark, database, game, recorded, utc};
    use crate::tracking::live::LiveCounters;

    const MINUTE_MS: i64 = 60_000;

    #[test]
    fn launcher_hides_set_aside_time() {
        // The PC the tests act as.
        let here = crate::integrity::ledger::this_device().unwrap();
        let db = database();
        crate::db::repo::devices::ensure_device(&db, &here, "test", "0.1.0").unwrap();
        let (client, match_game) = (game(&db, "Client"), game(&db, "Match"));
        crate::db::repo::games::set_steps_aside(&db, &client, true).unwrap();
        let start = utc("2026-10-02T09:00:00Z");
        let session = sessions::create_session_at(&db, &client, &here, start).unwrap();
        // A match beside it for the last hour of its three.
        recorded(
            &db,
            &match_game,
            &here,
            "2026-10-02T11:00:00Z",
            &[Mark::Check(60, 60, 60)],
        );
        let live = LiveSessions::default();
        let runtime_ms = 180 * MINUTE_MS;
        live.update(
            &session.id,
            LiveCounters {
                runtime_ms,
                active_ms: 150 * MINUTE_MS,
                idle_ms: 30 * MINUTE_MS,
            },
            start + TimeDelta::minutes(180),
        );
        let status = read(&db, &live, &here, start + TimeDelta::minutes(180)).unwrap();
        let running = &status.running[0];
        assert_eq!(running.title, "Client");
        assert_eq!(running.runtime_ms, 120 * MINUTE_MS);
        assert_eq!(running.runtime_ms, running.active_ms + running.idle_ms);
        assert!(
            running.active_ms < 150 * MINUTE_MS,
            "set aside time left out"
        );
        assert_eq!(status.running_ids(), [session.id]);
    }

    #[test]
    fn nothing_running_reads_empty() {
        let here = crate::integrity::ledger::this_device().unwrap();
        let db = database();
        let status = read(&db, &LiveSessions::default(), &here, Utc::now()).unwrap();
        assert_eq!(status, PlayStatus::default());
    }
}
