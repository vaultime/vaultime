// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Whether a game looks like a launcher left open while other games ran, so
//! its page can suggest the switch that sets that time aside.

use std::collections::{HashMap, HashSet};

use rusqlite::Connection;
use serde::Serialize;

use crate::constants::{
    STEPS_ASIDE_HINT_MIN_MS, STEPS_ASIDE_HINT_MIN_OPENED_FIRST_SHARE, STEPS_ASIDE_HINT_MIN_SHARE,
};
use crate::db::connection::Database;
use crate::db::repo::games;
use crate::error::Result;
use crate::playtime::slices::{STEPS_ASIDE, steps_aside, wall_ms};

/// Why a game's page suggests stepping aside.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct StepsAsideHint {
    /// How long other games ran beside it.
    pub beside_ms: i64,
    /// Which share of its time on the clock that was.
    pub share: f64,
}

/// A session on the clock.
#[derive(Debug, Clone)]
struct Run {
    /// The game it counts as.
    game_id: String,
    device_id: String,
    start_ms: i64,
    end_ms: i64,
    /// Whether its game steps aside.
    stepping: bool,
}

/// How long other games ran beside a game, which share of its time on the
/// clock that was, and which share of that came from games started while
/// it was already open.
struct Measured {
    beside_ms: i64,
    share: f64,
    opened_first_share: f64,
}

/// Every session that counts as play on the clock, those the tracker here
/// runs up to `now_ms`, and other open ones where their stretches lie, up
/// to their last event without what a copy of a phone's play yields to
/// copies of its play, see `slices::place_session`.
fn runs(conn: &Connection, this_device: &str, now_ms: i64) -> Result<Vec<Run>> {
    let links = games::links_in(conn)?;
    let stepping: HashSet<String> = {
        let mut stmt = conn.prepare_cached(&format!("SELECT id FROM games WHERE {STEPS_ASIDE}"))?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let running: HashSet<String> = crate::db::repo::sessions::running_here(conn)?
        .into_iter()
        .filter(|session| session.device_id == this_device)
        .map(|session| session.id)
        .collect();
    let mut stored = conn.prepare_cached(
        "SELECT span_start, span_end FROM play_spans
             WHERE session_id = ?1 AND runtime_ms > 0 ORDER BY span_start",
    )?;
    let mut stmt = conn.prepare_cached(
        "SELECT id, game_id, device_id, started_at_wall, ended_at_wall FROM sessions
             WHERE ended_at_wall IS NULL OR runtime_ms > 0",
    )?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut runs = Vec::with_capacity(rows.len());
    for (id, game_id, device_id, start, end) in rows {
        let Some(start_ms) = wall_ms(&start) else {
            continue;
        };
        let pieces = match end {
            Some(end) => vec![(start_ms, wall_ms(&end).unwrap_or(start_ms))],
            None if running.contains(&id) => vec![(start_ms, now_ms)],
            // Copies of one play a phone read twice count once.
            None => stored
                .query_map([&id], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?,
        };
        let steps = stepping.contains(&game_id);
        let game_id = links.get(&game_id).cloned().unwrap_or(game_id);
        for (start_ms, end_ms) in pieces {
            runs.push(Run {
                stepping: steps,
                game_id: game_id.clone(),
                device_id: device_id.clone(),
                start_ms,
                end_ms,
            });
        }
    }
    Ok(runs)
}

/// How `game_id` ran beside other games among `runs`. Only games that do not
/// step aside count, and only on the same PC.
#[allow(
    clippy::cast_precision_loss,
    reason = "milliseconds of play fit f64 exactly"
)]
fn beside_others(game_id: &str, runs: &[Run]) -> Measured {
    let own: Vec<&Run> = runs.iter().filter(|run| run.game_id == game_id).collect();
    let own_ms: i64 = own
        .iter()
        .map(|run| (run.end_ms - run.start_ms).max(0))
        .sum();
    // Where other games ran on each PC, by start.
    let mut others: HashMap<&str, Vec<(i64, i64)>> = HashMap::new();
    for run in runs
        .iter()
        .filter(|run| run.game_id != game_id && !run.stepping && run.end_ms > run.start_ms)
    {
        others
            .entry(run.device_id.as_str())
            .or_default()
            .push((run.start_ms, run.end_ms));
    }
    for list in others.values_mut() {
        list.sort_unstable();
    }
    // The same stretches joined, so overlaps count once.
    let covered: HashMap<&str, Vec<(i64, i64)>> = others
        .iter()
        .map(|(device, list)| {
            let mut joined: Vec<(i64, i64)> = Vec::new();
            for &(start, end) in list {
                match joined.last_mut() {
                    Some(last) if start <= last.1 => last.1 = last.1.max(end),
                    _ => joined.push((start, end)),
                }
            }
            (*device, joined)
        })
        .collect();
    let mut beside_ms = 0;
    let mut opened_first_ms = 0;
    for run in &own {
        let (start, end) = (run.start_ms, run.end_ms);
        if end <= start {
            continue;
        }
        let device = run.device_id.as_str();
        let joined = covered.get(device).map_or(&[][..], Vec::as_slice);
        let first = joined.partition_point(|&(_, to)| to <= start);
        for &(from, to) in joined[first..].iter().take_while(|(from, _)| *from < end) {
            beside_ms += (to.min(end) - from.max(start)).max(0);
        }
        // Games that started while it was open.
        let later = others.get(device).map_or(&[][..], Vec::as_slice);
        let first = later.partition_point(|&(from, _)| from < start);
        let mut cursor = start;
        for &(from, to) in later[first..].iter().take_while(|(from, _)| *from < end) {
            let to = to.min(end);
            opened_first_ms += (to - cursor.max(from)).max(0);
            cursor = cursor.max(to);
        }
    }
    Measured {
        beside_ms,
        share: if own_ms > 0 {
            beside_ms as f64 / own_ms as f64
        } else {
            0.0
        },
        opened_first_share: if beside_ms > 0 {
            (opened_first_ms as f64 / beside_ms as f64).min(1.0)
        } else {
            0.0
        },
    }
}

/// Why `game_id`'s page should suggest that it steps aside, or None when it
/// does already or does not look like a launcher left open. Read in one
/// transaction, so a change meanwhile never weighs a run under another game.
pub fn steps_aside_hint(
    db: &Database,
    game_id: &str,
    this_device: &str,
    now_ms: i64,
) -> Result<Option<StepsAsideHint>> {
    db.with_transaction(|conn| {
        if steps_aside(conn, game_id)? {
            return Ok(None);
        }
        let beside = beside_others(game_id, &runs(conn, this_device, now_ms)?);
        let suggest = beside.share >= STEPS_ASIDE_HINT_MIN_SHARE
            && beside.beside_ms >= STEPS_ASIDE_HINT_MIN_MS
            && beside.opened_first_share >= STEPS_ASIDE_HINT_MIN_OPENED_FIRST_SHARE;
        Ok(suggest.then_some(StepsAsideHint {
            beside_ms: beside.beside_ms,
            share: beside.share,
        }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::test_support::MINUTE;

    fn run(game: &str, start_minute: i64, minutes: i64) -> Run {
        Run {
            game_id: game.into(),
            device_id: "pc".into(),
            start_ms: start_minute * MINUTE,
            end_ms: (start_minute + minutes) * MINUTE,
            stepping: false,
        }
    }

    #[test]
    fn phone_copies_count_once() {
        // Two installs on a phone read copies of one play that overlap.
        use crate::db::repo::{devices, games};
        use crate::tracking::usage::testing::{paused, resumed};
        use crate::tracking::usage::{ClockLog, read, read_start};
        const PACKAGE: &str = "com.example.game";
        // 2026-11-30 20:00 UTC.
        const EVENING: i64 = 1_796_068_800_000;
        let at = |minutes: i64| EVENING + minutes * MINUTE;
        crate::integrity::ledger::act_as(Some(&crate::integrity::ledger::test_pc("phone")));
        let db = Database::open_in_memory().unwrap();
        for device in ["phone", "earlier"] {
            devices::ensure_device(&db, device, "android", "0.8.0").unwrap();
            devices::note_phone_id(&db, device, "0123456789abcdef0123456789abcdef").unwrap();
        }
        let game = games::create_game(
            &db,
            &crate::db::models::CreateGame {
                title: PACKAGE.into(),
                executable_path: None,
                install_folder: None,
                launcher_source: Some(crate::constants::ANDROID_SOURCE.into()),
            },
        )
        .unwrap()
        .id;
        games::set_launcher_id(&db, &game, PACKAGE).unwrap();
        let read_as = |device: &str, events: &[_], minutes: i64| {
            let start = read_start(&db, None, &ClockLog::EMPTY, at(minutes)).unwrap();
            read(&db, device, start, None, events, at(minutes)).unwrap();
        };
        // The earlier install's copy reaches 20:45, and the later one of the
        // same play runs from 20:35 to 20:50.
        read_as("earlier", &[resumed(at(0), PACKAGE)], 35);
        read_as("phone", &[resumed(at(0), PACKAGE)], 40);
        read_as("earlier", &[resumed(at(0), PACKAGE)], 45);
        read_as(
            "phone",
            &[resumed(at(0), PACKAGE), paused(at(50), PACKAGE)],
            70,
        );
        let own: i64 = db
            .with_conn(|conn| runs(conn, "phone", at(70)))
            .unwrap()
            .iter()
            .filter(|run| run.game_id == game)
            .map(|run| run.end_ms - run.start_ms)
            .sum();
        assert_eq!(own, 50 * MINUTE);
    }

    #[test]
    fn measures_time_beside_other_games() {
        let runs = [run("client", 0, 120), run("match", 30, 90)];
        let beside = beside_others("client", &runs);
        assert_eq!(beside.beside_ms, 90 * MINUTE);
        assert!((beside.share - 0.75).abs() < f64::EPSILON);
        assert!((beside.opened_first_share - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn tells_launcher_from_inner_game() {
        let runs = [run("client", 0, 180), run("match", 60, 60)];
        // The match ran beside the client all its time, but the client was there first.
        let inside = beside_others("match", &runs);
        assert!((inside.share - 1.0).abs() < f64::EPSILON);
        assert!(inside.opened_first_share.abs() < f64::EPSILON);
        assert!((beside_others("client", &runs).opened_first_share - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn skips_other_pcs_and_launchers() {
        // A match on another PC and a store that steps aside run beside the client.
        let mut elsewhere = run("match", 30, 60);
        elsewhere.device_id = "laptop".into();
        let mut store = run("store", 30, 60);
        store.stepping = true;
        let beside = beside_others("client", &[run("client", 0, 120), elsewhere, store]);
        assert_eq!(beside.beside_ms, 0);
    }
}
