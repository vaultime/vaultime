// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! What this PC plays now and has played lately, as the tray shows it and
//! Game Mode's status socket answers it. The core works out every number
//! from one read, so they agree with each other and with the journal and
//! Home.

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

/// What Game Mode's status socket reads and answers, one JSON line each,
/// see `game_mode::socket`.
#[cfg(any(target_os = "linux", test))]
pub mod game_mode {
    use serde::{Deserialize, Serialize};

    use super::PlayStatus;
    use crate::constants::{GAME_MODE_PROTOCOL_VERSION, TRAY_RECENT_DAYS};
    use crate::error::Result;

    /// What a reader asks for the status.
    const STATUS_ASK: &str = "status";
    /// Every ask a reader may send.
    const ASKS: [&str; 1] = [STATUS_ASK];

    /// What a reader asks, as `{"v":1,"ask":"status"}`.
    #[derive(Debug, Deserialize, Serialize)]
    struct Request {
        v: u32,
        ask: String,
    }

    /// The answer to a request.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize)]
    #[cfg_attr(test, derive(ts_rs::TS), ts(export))]
    pub struct GameModeAnswer {
        /// The version of what this Vaultime speaks.
        pub v: u32,
        /// The status, null for a request of another version or one this
        /// Vaultime does not know.
        pub status: Option<GameModeStatus>,
    }

    /// What Vaultime plays now and has played lately, as the tray shows it.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize)]
    #[cfg_attr(test, derive(ts_rs::TS), ts(export))]
    pub struct GameModeStatus {
        /// The version of Vaultime that answers.
        pub version: String,
        /// The games running now, oldest first, two installs of one game
        /// once.
        pub running: Vec<GameModeGame>,
        /// Clock time with a game running today, games side by side counted
        /// once, as the journal counts it.
        pub played_today_ms: i64,
        /// The same over the last `recent_days` days, today included.
        pub played_recent_ms: i64,
        pub recent_days: u32,
        /// Whether this device's ledger key waits for the credential store
        /// or play waits to be signed, so nothing is shared meanwhile.
        pub key_waits: bool,
    }

    /// A game running now, with the time its session adds to totals.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize)]
    #[cfg_attr(test, derive(ts_rs::TS), ts(export))]
    pub struct GameModeGame {
        /// Its title, null for a game the player hid.
        pub title: Option<String>,
        pub runtime_ms: i64,
        pub active_ms: i64,
        pub idle_ms: i64,
    }

    /// The status of `play`, with whether the ledger key waits.
    pub fn status(play: PlayStatus, key_waits: bool) -> GameModeStatus {
        let mut running: Vec<super::RunningGame> = Vec::new();
        for game in play.running {
            if !running.iter().any(|shown| shown.game_id == game.game_id) {
                running.push(game);
            }
        }
        GameModeStatus {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            running: running
                .into_iter()
                .map(|game| GameModeGame {
                    title: (!game.hidden).then_some(game.title),
                    runtime_ms: game.runtime_ms,
                    active_ms: game.active_ms,
                    idle_ms: game.idle_ms,
                })
                .collect(),
            played_today_ms: play.played_today_ms,
            played_recent_ms: play.played_recent_ms,
            recent_days: TRAY_RECENT_DAYS,
            key_waits,
        }
    }

    /// The longest request line this Vaultime answers, in bytes with its
    /// line end: the longest ask at the highest version, with a space after
    /// each colon and comma, as Python's json module writes it.
    pub fn request_max_bytes() -> usize {
        let longest = ASKS.iter().max_by_key(|ask| ask.len()).copied();
        let largest = Request {
            v: u32::MAX,
            ask: longest.unwrap_or_default().to_owned(),
        };
        let compact = serde_json::to_string(&largest).unwrap_or_default();
        let spaces = compact.matches([':', ',']).count();
        compact.len() + spaces + "\n".len()
    }

    /// The answer to the request `line`, which reads `status` only for a
    /// request of this version for it.
    pub fn answer(
        line: &[u8],
        status: impl FnOnce() -> Result<GameModeStatus>,
    ) -> Result<GameModeAnswer> {
        let asks_status = serde_json::from_slice::<Request>(line).is_ok_and(|request| {
            request.v == GAME_MODE_PROTOCOL_VERSION && request.ask == STATUS_ASK
        });
        Ok(GameModeAnswer {
            v: GAME_MODE_PROTOCOL_VERSION,
            status: if asks_status { Some(status()?) } else { None },
        })
    }

    #[cfg(test)]
    mod tests {
        use super::super::RunningGame;
        use super::*;

        fn running(game_id: &str, hidden: bool, minutes: i64) -> RunningGame {
            RunningGame {
                session_id: format!("{game_id}-{minutes}"),
                game_id: game_id.into(),
                title: game_id.into(),
                hidden,
                runtime_ms: minutes * 60_000,
                active_ms: minutes * 45_000,
                idle_ms: minutes * 15_000,
            }
        }

        fn sample() -> GameModeStatus {
            status(PlayStatus::default(), false)
        }

        #[test]
        fn largest_request_fits() {
            // Python's json.dumps writes a space after each colon and comma.
            let largest = format!("{{\"v\": {}, \"ask\": \"status\"}}\n", u32::MAX);
            assert_eq!(largest.len(), request_max_bytes());
            let answered = answer(
                format!("{{\"v\": {GAME_MODE_PROTOCOL_VERSION}, \"ask\": \"status\"}}\n")
                    .as_bytes(),
                || Ok(sample()),
            )
            .unwrap();
            assert_eq!(answered.status, Some(sample()));
            let compact = answer(b"{\"v\":1,\"ask\":\"status\"}", || Ok(sample())).unwrap();
            assert_eq!(compact.status, Some(sample()));
        }

        #[test]
        fn unknown_requests_get_null() {
            let never =
                || -> Result<GameModeStatus> { panic!("read for a request it does not answer") };
            for line in [
                &b"{\"v\":2,\"ask\":\"status\"}"[..],
                b"{\"v\":1,\"ask\":\"stop\"}",
                b"status",
                b"",
            ] {
                let answered = answer(line, never).unwrap();
                assert_eq!(answered.v, GAME_MODE_PROTOCOL_VERSION);
                assert_eq!(answered.status, None);
            }
        }

        #[test]
        fn hidden_game_has_no_title() {
            let play = PlayStatus {
                running: vec![
                    running("Celeste", false, 20),
                    running("Secret", true, 10),
                    // A second install of Celeste.
                    running("Celeste", false, 5),
                ],
                played_today_ms: 30 * 60_000,
                played_recent_ms: 90 * 60_000,
            };
            let shown = status(play, true);
            let titles: Vec<_> = shown
                .running
                .iter()
                .map(|game| game.title.as_deref())
                .collect();
            assert_eq!(titles, [Some("Celeste"), None]);
            assert_eq!(shown.running[0].active_ms, 15 * 60_000);
            assert_eq!(shown.played_recent_ms, 90 * 60_000);
            assert_eq!(shown.recent_days, TRAY_RECENT_DAYS);
            assert!(shown.key_waits);
        }

        #[test]
        fn docs_name_the_limits() {
            use crate::constants::GAME_MODE_STATUS_TIMEOUT;

            let docs = include_str!("../../../../docs/site/docs/game-mode-plugins.md");
            assert!(docs.contains(&format!("at most {} bytes", request_max_bytes())));
            assert!(docs.contains(&format!("`\"v\": {}`", u32::MAX)));
            let timeout = GAME_MODE_STATUS_TIMEOUT.as_secs();
            assert!(docs.contains(&format!("within {timeout} seconds")));
        }

        #[test]
        fn answer_is_one_line() {
            let line = serde_json::to_string(
                &answer(b"{\"v\":1,\"ask\":\"status\"}", || Ok(sample())).unwrap(),
            )
            .unwrap();
            assert!(!line.contains('\n'));
            assert!(
                line.starts_with("{\"v\":1,\"status\":{\"version\":"),
                "{line}"
            );
        }
    }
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
