// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the library and a game's page show for each game: its time, its
//! sessions and their trust labels, every install that counts as it included.

use std::collections::{BTreeMap, HashMap};
use std::hash::BuildHasher;

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::constants::{SESSION_LEFT_RUNNING_MIN_MS, SESSION_LEFT_RUNNING_MIN_PERCENT};
use crate::db::models::Session;
use crate::integrity::{STATUS_RECOVERED, STATUS_SUSPICIOUS, format_timestamp};

/// One game's totals.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct GameTotals {
    /// The game shown, which installs linked to it count as.
    pub game_id: String,
    /// Time that counts, a stretch two installs shared counted once.
    pub runtime_ms: i64,
    pub active_ms: i64,
    pub idle_ms: i64,
    /// Sessions with play. One whose time was all taken out is none.
    pub sessions_count: i64,
    /// The runtime of the longest session whose length is settled: one that
    /// ended and that no other PC left running and no phone holds open, as
    /// such a one may still grow, and that is not Suspicious, as its length
    /// is in doubt. One left running is none, see `left_running`.
    pub longest_session_ms: i64,
    pub first_played_at: Option<String>,
    /// When the newest play ended, now while the game runs here.
    pub last_played_at: Option<String>,
    pub suspicious_count: i64,
    pub recovered_count: i64,
    /// Suspicious sessions that started from the cutoff on.
    pub recent_suspicious_count: i64,
    /// Recovered sessions that started from the cutoff on.
    pub recent_recovered_count: i64,
}

/// Whether a session is play, as every count of sessions takes it: one that
/// adds time to the totals, or an open one none of whose time counts with
/// another copy, as one that just started. A copy whose time all counts in
/// another copy is none, nor is a finished session whose time was all
/// taken out or set aside. `session` holds its parts as
/// `totals::show_counted` works them out, which notes this in
/// `Session::counts_as_play` for the pages.
pub fn counts_as_play(session: &Session) -> bool {
    session.counted_runtime_ms > 0
        || (session.ended_at_wall.is_none() && session.copy_overlap_ms == 0)
}

/// Whether `session`, as the pages get it, may be a longest session, see
/// `GameTotals::longest_session_ms`. One shown up to its last event ended
/// only for the pages.
pub(crate) fn may_be_longest(session: &Session) -> bool {
    session.ended_at_wall.is_some()
        && session.still_running_on.is_none()
        && session.held_on.is_none()
        && session.integrity_status != STATUS_SUSPICIOUS
        && !left_running(session)
}

/// Whether a game was left running while nobody played, as overnight: most
/// of the time that counts was idle. Same as `leftRunning` in
/// `lib/sessions.ts`.
pub(crate) fn left_running(session: &Session) -> bool {
    let counted = session.counted_runtime_ms;
    counted >= SESSION_LEFT_RUNNING_MIN_MS
        && session.counted_idle_ms * 100 >= counted * SESSION_LEFT_RUNNING_MIN_PERCENT
}

/// Each game's totals from `sessions` as the pages get them, each shown as
/// the game it counts as. Trust labels of sessions that started at or after
/// `recent_since` count as recent too. A session still running here was last
/// played `now`, and one whose clock went back ended no earlier than it
/// started.
pub fn game_totals(
    sessions: &[Session],
    recent_since: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Vec<GameTotals> {
    let now = format_timestamp(now);
    let mut by_game: BTreeMap<&str, GameTotals> = BTreeMap::new();
    for session in sessions.iter().filter(|session| session.counts_as_play) {
        let totals = by_game
            .entry(session.game_id.as_str())
            .or_insert_with(|| GameTotals {
                game_id: session.game_id.clone(),
                ..GameTotals::default()
            });
        totals.runtime_ms += session.counted_runtime_ms;
        totals.active_ms += session.counted_active_ms;
        totals.idle_ms += session.counted_idle_ms;
        totals.sessions_count += 1;
        if may_be_longest(session) {
            totals.longest_session_ms = totals.longest_session_ms.max(session.counted_runtime_ms);
        }
        let start = &session.started_at_wall;
        if totals
            .first_played_at
            .as_ref()
            .is_none_or(|first| start < first)
        {
            totals.first_played_at = Some(start.clone());
        }
        let end = session.ended_at_wall.as_ref().unwrap_or(&now).max(start);
        if totals.last_played_at.as_ref().is_none_or(|last| end > last) {
            totals.last_played_at = Some(end.clone());
        }
        let recent = DateTime::parse_from_rfc3339(start)
            .is_ok_and(|started| started.with_timezone(&Utc) >= recent_since);
        match session.integrity_status.as_str() {
            STATUS_SUSPICIOUS => {
                totals.suspicious_count += 1;
                totals.recent_suspicious_count += i64::from(recent);
            }
            STATUS_RECOVERED => {
                totals.recovered_count += 1;
                totals.recent_recovered_count += i64::from(recent);
            }
            _ => {}
        }
    }
    by_game.into_values().collect()
}

/// The time one launcher's copies of a game recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct LauncherTime {
    /// The game shown, which installs linked to it count as.
    pub game_id: String,
    /// Where the copies came from as their game names it, like `steam` or
    /// `folder_scan`, none for a game added by hand, see
    /// `games::launchers_in`.
    pub launcher: Option<String>,
    /// Time that counts, a stretch two copies shared counted once.
    pub runtime_ms: i64,
}

/// The time each launcher's copies of each game recorded, so a launcher's
/// page shows what was played through it. A session counts for the launcher
/// of the install that recorded it, which may be another install or a game
/// of another PC linked to the game shown. `launcher_of` maps every game to
/// its launcher.
pub fn launcher_times<S: BuildHasher>(
    sessions: &[Session],
    launcher_of: &HashMap<String, Option<String>, S>,
) -> Vec<LauncherTime> {
    let mut times: BTreeMap<(&str, Option<&str>), i64> = BTreeMap::new();
    for session in sessions.iter().filter(|session| session.counts_as_play) {
        let recorded = session
            .recorded_game_id
            .as_ref()
            .unwrap_or(&session.game_id);
        let launcher = launcher_of.get(recorded).and_then(Option::as_deref);
        *times
            .entry((session.game_id.as_str(), launcher))
            .or_default() += session.counted_runtime_ms;
    }
    times
        .into_iter()
        .map(|((game_id, launcher), runtime_ms)| LauncherTime {
            game_id: game_id.into(),
            launcher: launcher.map(Into::into),
            runtime_ms,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(time: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(time)
            .unwrap()
            .with_timezone(&Utc)
    }

    fn session(game: &str, start: &str, runtime_min: i64, status: &str) -> Session {
        let runtime_ms = runtime_min * 60_000;
        let end = at(start) + chrono::TimeDelta::milliseconds(runtime_ms);
        Session {
            id: format!("{game}-{start}"),
            game_id: game.into(),
            started_at_wall: start.into(),
            ended_at_wall: Some(format_timestamp(end)),
            runtime_ms,
            counted_runtime_ms: runtime_ms,
            counted_active_ms: runtime_ms,
            counts_as_play: runtime_ms > 0,
            integrity_status: status.into(),
            ..Session::default()
        }
    }

    fn cutoff() -> DateTime<Utc> {
        at("2026-10-01T00:00:00.000Z")
    }

    fn now() -> DateTime<Utc> {
        at("2026-10-07T12:00:00.000Z")
    }

    #[test]
    fn longest_skips_suspicious() {
        // Its length is in doubt, so a shorter session is the longest.
        let totals = game_totals(
            &[
                session("hades", "2026-09-20T19:00:00.000Z", 60, "local"),
                session("hades", "2026-10-05T19:00:00.000Z", 300, "suspicious"),
            ],
            cutoff(),
            now(),
        );
        assert_eq!(totals[0].longest_session_ms, 60 * 60_000);
    }

    #[test]
    fn longest_skips_left_running() {
        let left = |start: &str, minutes: i64, idle: i64| {
            let mut left = session("hades", start, minutes, "local");
            left.counted_idle_ms = idle * 60_000;
            left.counted_active_ms = (minutes - idle) * 60_000;
            left
        };
        let night = left("2026-10-05T21:00:00.000Z", 540, 520);
        // Mostly played, though some of it was idle.
        let evening = left("2026-10-04T18:00:00.000Z", 200, 119);
        let totals = game_totals(&[night.clone(), evening], cutoff(), now());
        assert_eq!(totals[0].longest_session_ms, 200 * 60_000);
        assert_eq!(totals[0].runtime_ms, 740 * 60_000);
        assert_eq!(
            game_totals(&[night], cutoff(), now())[0].longest_session_ms,
            0
        );
        // From three fifths on, and never a short one.
        assert!(left_running(&left("2026-10-04T18:00:00.000Z", 200, 120)));
        assert!(!left_running(&left("2026-10-04T18:00:00.000Z", 29, 29)));
    }

    #[test]
    fn longest_skips_unsettled() {
        // Running here, left running on another PC and held open by a phone,
        // each longer than the last session that ended.
        let mut running = session("hades", "2026-10-07T08:00:00.000Z", 240, "local");
        running.ended_at_wall = None;
        let mut elsewhere = session("hades", "2026-10-06T08:00:00.000Z", 200, "local");
        elsewhere.still_running_on = Some("laptop".into());
        let mut held = session("hades", "2026-10-05T08:00:00.000Z", 180, "local");
        held.held_on = Some("pixel".into());
        let ended = session("hades", "2026-10-04T19:00:00.000Z", 60, "local");
        let totals = game_totals(&[running, elsewhere, held, ended], cutoff(), now());
        assert_eq!(totals[0].longest_session_ms, 60 * 60_000);
    }

    #[test]
    fn sums_sessions_and_counts_labels() {
        let totals = game_totals(
            &[
                session("hades", "2026-09-20T19:00:00.000Z", 120, "local"),
                session("hades", "2026-10-05T19:00:00.000Z", 30, "suspicious"),
                session("hades", "2026-09-01T19:00:00.000Z", 45, "recovered"),
                session("celeste", "2026-10-06T08:00:00.000Z", 60, "local"),
            ],
            cutoff(),
            now(),
        );
        assert_eq!(totals.len(), 2);
        let hades = &totals[1];
        assert_eq!(hades.game_id, "hades");
        assert_eq!(hades.runtime_ms, 195 * 60_000);
        assert_eq!(hades.sessions_count, 3);
        assert_eq!(hades.longest_session_ms, 120 * 60_000);
        assert_eq!(
            hades.first_played_at.as_deref(),
            Some("2026-09-01T19:00:00.000Z")
        );
        assert_eq!(
            hades.last_played_at.as_deref(),
            Some("2026-10-05T19:30:00.000Z")
        );
        assert_eq!(
            (hades.suspicious_count, hades.recent_suspicious_count),
            (1, 1)
        );
        assert_eq!(
            (hades.recovered_count, hades.recent_recovered_count),
            (1, 0)
        );
    }

    #[test]
    fn copies_once_empty_session_skipped() {
        // Copies count once, and a discarded session without time is no play.
        let mut steam = session("cyberpunk", "2026-10-02T18:00:00.000Z", 60, "local");
        let mut gog = session("cyberpunk", "2026-10-02T18:30:00.000Z", 60, "local");
        // The half hour both ran counts once.
        steam.counted_runtime_ms = 30 * 60_000;
        gog.counted_runtime_ms = 60 * 60_000;
        let mut discarded = session("cyberpunk", "2026-10-03T18:00:00.000Z", 0, "edited");
        discarded.runtime_ms = 0;
        let totals = game_totals(&[steam, gog, discarded], cutoff(), now());
        assert_eq!(totals[0].runtime_ms, 90 * 60_000);
        assert_eq!(totals[0].sessions_count, 2);
        assert_eq!(
            totals[0].last_played_at.as_deref(),
            Some("2026-10-02T19:30:00.000Z")
        );
    }

    #[test]
    fn last_played_when_play_ended() {
        // A break inside a longer session, and a session still running.
        let evening = session("hades", "2026-10-02T18:00:00.000Z", 180, "local");
        let break_in_it = session("hades", "2026-10-02T19:00:00.000Z", 30, "local");
        let totals = game_totals(&[evening.clone(), break_in_it], cutoff(), now());
        assert_eq!(
            totals[0].last_played_at.as_deref(),
            Some("2026-10-02T21:00:00.000Z")
        );

        let mut running = session("hades", "2026-10-07T11:00:00.000Z", 0, "local");
        running.ended_at_wall = None;
        running.counts_as_play = true;
        let totals = game_totals(&[evening, running], cutoff(), now());
        assert_eq!(
            totals[0].last_played_at.as_deref(),
            Some("2026-10-07T12:00:00.000Z")
        );
    }

    #[test]
    fn launcher_gets_its_copies_time() {
        let launcher_of = HashMap::from([
            ("cyberpunk".to_string(), Some("steam".to_string())),
            ("cyberpunk-gog".to_string(), Some("gog".to_string())),
            ("celeste".to_string(), Some("folder_scan".to_string())),
            ("tetris".to_string(), None),
        ]);
        let steam = session("cyberpunk", "2026-10-02T18:00:00.000Z", 60, "local");
        let mut gog = session("cyberpunk", "2026-10-03T18:00:00.000Z", 45, "local");
        gog.recorded_game_id = Some("cyberpunk-gog".into());
        let mut shared = session("cyberpunk", "2026-10-04T18:00:00.000Z", 30, "local");
        shared.recorded_game_id = Some("cyberpunk-gog".into());
        // Its half hour ran beside the Steam copy and counts there.
        shared.counted_runtime_ms = 0;
        shared.counts_as_play = false;
        let mut discarded = session("cyberpunk", "2026-10-05T18:00:00.000Z", 0, "edited");
        discarded.runtime_ms = 0;
        let found = session("celeste", "2026-10-06T08:00:00.000Z", 20, "local");
        let by_hand = session("tetris", "2026-10-06T09:00:00.000Z", 10, "local");

        let times = launcher_times(
            &[steam, gog, shared, discarded, found, by_hand],
            &launcher_of,
        );
        let minutes = |game: &str, launcher: Option<&str>| {
            times
                .iter()
                .find(|time| time.game_id == game && time.launcher.as_deref() == launcher)
                .map(|time| time.runtime_ms / 60_000)
        };
        assert_eq!(minutes("cyberpunk", Some("steam")), Some(60));
        assert_eq!(minutes("cyberpunk", Some("gog")), Some(45));
        assert_eq!(minutes("celeste", Some("folder_scan")), Some(20));
        assert_eq!(minutes("tetris", None), Some(10));
        assert_eq!(times.len(), 4);
    }

    #[test]
    fn unknown_game_counts_without_launcher() {
        // The session's game is no longer known here.
        let gone = session("removed", "2026-10-02T18:00:00.000Z", 30, "local");
        let times = launcher_times(&[gone], &HashMap::new());
        assert_eq!(times[0].launcher, None);
        assert_eq!(times[0].runtime_ms, 30 * 60_000);
    }

    #[test]
    fn last_played_never_before_start() {
        // The clock was set back, so the wall clock end lies before the start.
        let mut clock_back = session("hades", "2026-10-03T18:00:00.000Z", 60, "local");
        clock_back.ended_at_wall = Some("2026-10-03T17:00:00.000Z".into());
        let totals = game_totals(&[clock_back], cutoff(), now());
        assert_eq!(
            totals[0].last_played_at.as_deref(),
            Some("2026-10-03T18:00:00.000Z")
        );
    }
}
