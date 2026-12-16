// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Timings on a large made-up history, for the performance checks. Run with
//! `cargo test --release -- --ignored --nocapture large_history`, and those
//! of a long phone history with copies of its play with
//! `cargo test --release -- --ignored --nocapture phone_copies`.

use std::time::Instant;

use chrono::{DateTime, TimeDelta, Utc};
use rusqlite::params;
use serde_json::json;

use crate::db::connection::Database;
use crate::db::models::{CreateGame, EarlierPlaytime, Session};
use crate::db::repo::{devices, earlier_playtime, games, map_db, sessions};
use crate::integrity;
use crate::playtime::{slices, totals};
use crate::tracking::live::LiveSessions;

/// How a session of the perf library strays, see `extent::strays`.
#[derive(Clone, Copy)]
enum Stray {
    /// A step of a second ahead noted halfway.
    Step,
    /// A clock flag of an older version halfway.
    Flag,
}

/// Writes a closed session of `minutes`, with a timing event every
/// `step_secs`, as the tracker of that time would have, and where `place`
/// gives where it began on the PC's timeline, naming the places of its
/// start and checkpoints as this version does, and halfway what `stray`
/// names. Returns its id.
fn write_session(
    db: &Database,
    game_id: &str,
    start: DateTime<Utc>,
    (minutes, step_secs): (i64, i64),
    place: Option<i64>,
    stray: Option<Stray>,
) -> String {
    // The payload with the place `at` into the session, where it has one.
    let placed = |mut payload: serde_json::Value, at: i64| {
        if let Some(began_ms) = place {
            payload["place"] = json!({
                "boot": "0123456789abcdef",
                "machine": "fedcba9876543210",
                "ms": began_ms + at,
            });
        }
        payload.to_string()
    };
    let id = uuid::Uuid::new_v4().to_string();
    db.with_transaction(|conn| {
        let started = integrity::format_timestamp(start);
        conn.execute(
            "INSERT INTO sessions (id, game_id, device_id, started_at_wall, elapsed_monotonic_ms,
                 active_ms, idle_ms, runtime_ms, integrity_status, closed_cleanly)
             VALUES (?1, ?2, 'device', ?3, 0, 0, 0, 0, 'local', 0)",
            params![id, game_id, started],
        )?;
        integrity::append_session_event(
            conn,
            &id,
            "started",
            &started,
            Some(0),
            &placed(
                json!({ "game_id": game_id, "device_id": "device", "integrity_status": "local" }),
                0,
            ),
        )?;
        let total_ms = minutes * 60_000;
        let mut at = 0;
        // What a step moved the clock by from there on.
        let mut moved_ms = 0;
        let mut stray = stray;
        while at + step_secs * 1_000 < total_ms {
            at += step_secs * 1_000;
            if at >= total_ms / 2
                && let Some(stray) = stray.take()
            {
                moved_ms = write_stray(conn, &id, start + TimeDelta::milliseconds(at), at, stray)?;
            }
            let (active, idle) = (at * 4 / 5, at - at * 4 / 5);
            integrity::append_session_event(
                conn,
                &id,
                "heartbeat",
                &integrity::format_timestamp(start + TimeDelta::milliseconds(at + moved_ms)),
                Some(at),
                &placed(
                    json!({
                        "runtime_ms": at, "active_ms": active, "idle_ms": idle,
                        "wall_elapsed_ms": at, "drift_ms": 0, "integrity_status": "local",
                    }),
                    at,
                ),
            )?;
        }
        let (active, idle) = (total_ms * 4 / 5, total_ms - total_ms * 4 / 5);
        let end = integrity::format_timestamp(start + TimeDelta::milliseconds(total_ms + moved_ms));
        integrity::append_session_event(
            conn,
            &id,
            "ended",
            &end,
            Some(total_ms),
            &json!({
                "runtime_ms": total_ms, "active_ms": active, "idle_ms": idle,
                "integrity_status": "local", "closed_cleanly": true,
            })
            .to_string(),
        )?;
        conn.execute(
            "UPDATE sessions SET ended_at_wall = ?1, runtime_ms = ?2, elapsed_monotonic_ms = ?2,
                 active_ms = ?3, idle_ms = ?4, closed_cleanly = 1 WHERE id = ?5",
            params![end, total_ms, active, idle, id],
        )?;
        Ok(())
    })
    .unwrap();
    id
}

/// Writes into the session `id` what `stray` names at `wall`, `at` into
/// it, and returns how far it moved the clock.
fn write_stray(
    conn: &rusqlite::Connection,
    id: &str,
    wall: DateTime<Utc>,
    at: i64,
    stray: Stray,
) -> crate::error::Result<i64> {
    let (kind, payload, moved_ms) = match stray {
        Stray::Step => {
            let moved_ms = 1_000;
            let after = wall + TimeDelta::milliseconds(moved_ms);
            let payload = json!({
                "wall_before": integrity::format_timestamp(wall),
                "wall_after": integrity::format_timestamp(after),
                "step_ms": moved_ms,
                "offset_ms": moved_ms,
            });
            ("clock_step", payload, moved_ms)
        }
        Stray::Flag => {
            let payload = json!({ "reason": "wall_clock_drift_exceeded", "drift_ms": 180_000 });
            ("integrity_flagged", payload, 0)
        }
    };
    let time = integrity::format_timestamp(wall + TimeDelta::milliseconds(moved_ms));
    integrity::append_session_event(conn, id, kind, &time, Some(at), &payload.to_string())?;
    Ok(moved_ms)
}

/// Ten years, two sessions of 90 minutes a day over 20 games. The oldest
/// two years have a heartbeat every 5 s, the rest a checkpoint every 30 s.
/// Returns the game ids.
fn build_history(db: &Database) -> Vec<String> {
    devices::ensure_device(db, "device", "test", "0.0.0").unwrap();
    let game_ids: Vec<String> = (0..20)
        .map(|index| {
            games::create_game(
                db,
                &CreateGame {
                    title: format!("Game {index}"),
                    executable_path: Some(format!("game{index}.exe")),
                    install_folder: None,
                    launcher_source: None,
                },
            )
            .unwrap()
            .id
        })
        .collect();
    let years = 10;
    let first = Utc::now() - TimeDelta::days(365 * years);
    for day in 0..365 * years {
        for play in 0..2 {
            let start = first + TimeDelta::days(day) + TimeDelta::hours(18 + 2 * play);
            let step = if day < 365 * 2 { 5 } else { 30 };
            let game = &game_ids[usize::try_from((day * 7 + play * 3) % 20).unwrap()];
            write_session(db, game, start, (90, step), None, None);
        }
    }
    game_ids
}

/// Steam playtime from before Vaultime for every fourth game, last played
/// two years into the history, and statuses for every game spread over the
/// years, a finish taken back among them, so the marks and the journal read
/// what a long library holds.
fn add_earlier_and_statuses(db: &Database, game_ids: &[String]) {
    const STATUSES: [(&str, i64, i64); 6] = [
        ("backlog", 0, 12),
        ("playing", 300, 12),
        ("finished", 1200, 12),
        // Taken back an hour later, before any play.
        ("playing", 1200, 13),
        ("finished", 2400, 12),
        ("on_hold", 3000, 12),
    ];
    let first = Utc::now() - TimeDelta::days(365 * 10);
    let entries: Vec<EarlierPlaytime> = game_ids
        .iter()
        .step_by(4)
        .map(|game_id| EarlierPlaytime {
            game_id: game_id.clone(),
            source: "steam".into(),
            launcher_minutes: 6000,
            tracked_before_ms: 0,
            earlier_ms: 0,
            last_played_at: Some(integrity::format_timestamp(first + TimeDelta::days(730))),
            imported_at: integrity::format_timestamp(first + TimeDelta::days(900)),
        })
        .collect();
    earlier_playtime::replace_earlier_playtime(db, &entries).unwrap();
    db.with_transaction(|conn| {
        let mut clock = 0;
        for (index, game_id) in game_ids.iter().enumerate() {
            for (status, days, hour) in STATUSES {
                clock += 1;
                let shift = i64::try_from(index * 17).unwrap_or(0);
                let at = first + TimeDelta::days(days + shift) + TimeDelta::hours(hour);
                conn.execute(
                    "INSERT INTO game_status_changes (id, game_id, status, changed_at, clock)
                         VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        format!("status-{clock}"),
                        game_id,
                        status,
                        integrity::format_timestamp(at),
                        clock
                    ],
                )
                .map_err(map_db)?;
            }
        }
        Ok(())
    })
    .unwrap();
}

/// The session row and events of `minutes` of play from `start` with a
/// checkpoint every `step_secs`, without a database.
fn session_in_memory(
    start: DateTime<Utc>,
    minutes: i64,
    step_secs: i64,
) -> (
    crate::db::models::Session,
    Vec<crate::db::models::SessionEvent>,
) {
    let total_ms = minutes * 60_000;
    let event = |sequence: i64, kind: &str, at_ms: i64, payload: serde_json::Value| {
        crate::db::models::SessionEvent {
            id: format!("event-{sequence}"),
            session_id: "session".into(),
            sequence,
            event_type: kind.into(),
            event_time_wall: integrity::format_timestamp(start + TimeDelta::milliseconds(at_ms)),
            event_time_monotonic: Some(at_ms),
            payload_json: payload.to_string(),
            hash_prev: None,
            hash_self: None,
            signature: None,
        }
    };
    let counters =
        |at: i64| json!({ "runtime_ms": at, "active_ms": at * 4 / 5, "idle_ms": at - at * 4 / 5 });
    let mut events = vec![event(0, "started", 0, json!({}))];
    let mut at = step_secs * 1_000;
    while at < total_ms {
        events.push(event(
            i64::try_from(events.len()).unwrap(),
            "heartbeat",
            at,
            counters(at),
        ));
        at += step_secs * 1_000;
    }
    events.push(event(
        i64::try_from(events.len()).unwrap(),
        "ended",
        total_ms,
        counters(total_ms),
    ));
    let session = crate::db::models::Session {
        id: "session".into(),
        game_id: "game".into(),
        device_id: "device".into(),
        started_at_wall: integrity::format_timestamp(start),
        ended_at_wall: Some(integrity::format_timestamp(
            start + TimeDelta::milliseconds(total_ms),
        )),
        elapsed_monotonic_ms: total_ms,
        active_ms: total_ms * 4 / 5,
        idle_ms: total_ms - total_ms * 4 / 5,
        runtime_ms: total_ms,
        integrity_status: "local".into(),
        closed_cleanly: true,
        set_aside_ms: 0,
        set_aside_active_ms: 0,
        set_aside_idle_ms: 0,
        copy_overlap_ms: 0,
        copy_overlap_active_ms: 0,
        copy_overlap_idle_ms: 0,
        copy_overlap_device: None,
        counted_runtime_ms: 0,
        counted_active_ms: 0,
        counted_idle_ms: 0,
        counts_as_play: false,
        recorded_game_id: None,
        still_running_on: None,
        held_on: None,
        left_open_on: None,
        left_by_a_restore: false,
    };
    (session, events)
}

/// Times slice building alone, without the database:
/// `cargo test --release -- --ignored --nocapture slice_building`.
#[test]
#[ignore = "prints timings"]
fn slice_building() {
    const ROUNDS: u32 = 200;
    let start = Utc::now() - TimeDelta::days(1);
    for (label, step_secs, aside) in [
        ("5 s heartbeats", 5, false),
        ("30 s checkpoints", 30, false),
        ("30 s checkpoints, set aside", 30, true),
    ] {
        let (session, events) = session_in_memory(start, 90, step_secs);
        let begin = start.timestamp_millis();
        let stretches: Vec<(i64, i64)> = if aside {
            (0..3)
                .map(|index| {
                    let from = begin + index * 30 * 60_000 + 7 * 60_000;
                    (from, from + 11 * 60_000)
                })
                .collect()
        } else {
            Vec::new()
        };
        let mut placed = 0;
        let started = Instant::now();
        for _ in 0..ROUNDS {
            placed += slices::slices_of(&session, &events, None, &stretches).len();
        }
        println!(
            "{label}: {:?} per session of {} events, {} slices",
            started.elapsed() / ROUNDS,
            events.len(),
            placed / ROUNDS as usize
        );
    }
}

/// A session of `game_id` running for the last three hours, with a
/// checkpoint every 30 s, at the latest tick in `live`.
fn start_running(db: &Database, game_id: &str, live: &LiveSessions) {
    const MINUTES: i64 = 180;
    const STEP_MS: i64 = 30_000;
    let start = Utc::now() - TimeDelta::minutes(MINUTES);
    let session = sessions::create_session_at(db, game_id, "device", start).unwrap();
    db.with_transaction(|conn| {
        let mut at = STEP_MS;
        while at < MINUTES * 60_000 {
            integrity::append_session_event(
                conn,
                &session.id,
                "heartbeat",
                &integrity::format_timestamp(start + TimeDelta::milliseconds(at)),
                Some(at),
                &json!({
                    "runtime_ms": at, "active_ms": at, "idle_ms": 0,
                    "wall_elapsed_ms": at, "drift_ms": 0, "integrity_status": "local",
                })
                .to_string(),
            )?;
            at += STEP_MS;
        }
        Ok(())
    })
    .unwrap();
    live.update(
        &session.id,
        crate::tracking::live::LiveCounters {
            runtime_ms: MINUTES * 60_000,
            active_ms: MINUTES * 60_000,
            idle_ms: 0,
        },
        chrono::Utc::now(),
    );
}

/// The events the journal reads for a week a year back: before, every
/// notable event of the week's games, now those of its sessions alone.
fn week_event_timings(db: &Database, timed: &dyn Fn(&str, &mut dyn FnMut() -> String)) {
    use crate::playtime::{journal, summaries};
    let tz = chrono::Local;
    let now_ms = Utc::now().timestamp_millis();
    let today = summaries::today_of(&tz, now_ms);
    let monday = today
        - TimeDelta::days(i64::from(
            chrono::Datelike::weekday(&today).num_days_from_monday(),
        ));
    let week = journal::journal_week(
        db,
        &LiveSessions::default(),
        &tz,
        monday - TimeDelta::days(364),
        now_ms,
    )
    .unwrap();
    let parts = || week.days.iter().flat_map(|day| day.parts.iter());
    let week_games: std::collections::BTreeSet<&str> =
        parts().map(|part| part.game_id.as_str()).collect();
    let week_sessions: Vec<String> = parts().map(|part| part.session_id.clone()).collect();
    timed("notable events of a week's games", &mut || {
        let events: Vec<_> = week_games
            .iter()
            .flat_map(|game| {
                crate::db::repo::session_events::list_notable_events_for_game(db, game).unwrap()
            })
            .collect();
        format!(
            "{} games, {} events, {} bytes",
            week_games.len(),
            events.len(),
            serde_json::to_string(&events).unwrap().len()
        )
    });
    timed("notable events of a week's sessions", &mut || {
        let events =
            crate::db::repo::session_events::list_notable_events_for_sessions(db, &week_sessions)
                .unwrap();
        format!(
            "{} sessions, {} events, {} bytes",
            week_sessions.len(),
            events.len(),
            serde_json::to_string(&events).unwrap().len()
        )
    });
}

/// What each page asks the core for, timed on the large history, first
/// with nothing running and then with a game running.
fn page_timings(
    db: &Database,
    game_ids: &[String],
    timed: &dyn Fn(&str, &mut dyn FnMut() -> String),
) -> LiveSessions {
    use crate::playtime::{journal, summaries};
    let tz = chrono::Local;
    let now_ms = Utc::now().timestamp_millis();
    let today = summaries::today_of(&tz, now_ms);
    let monday = today
        - TimeDelta::days(i64::from(
            chrono::Datelike::weekday(&today).num_days_from_monday(),
        ));
    let spans: i64 = db
        .with_conn(|conn| {
            conn.query_row("SELECT COUNT(*) FROM play_spans", [], |row| row.get(0))
                .map_err(map_db)
        })
        .unwrap();
    println!("{spans} stretches kept");
    timed("notable events of a game", &mut || {
        let events =
            crate::db::repo::session_events::list_notable_events_for_game(db, &game_ids[1])
                .unwrap();
        format!(
            "{} events, {} bytes",
            events.len(),
            serde_json::to_string(&events).unwrap().len()
        )
    });
    timed("every event of a game", &mut || {
        let events =
            crate::db::repo::session_events::list_events_for_game(db, &game_ids[1]).unwrap();
        format!(
            "{} events, {} bytes",
            events.len(),
            serde_json::to_string(&events).unwrap().len()
        )
    });
    let live = LiveSessions::default();
    for running in [false, true] {
        if running {
            start_running(db, &game_ids[2], &live);
        }
        let label = |what: &str| format!("{what}{}", if running { ", a game running" } else { "" });
        let now_ms = Utc::now().timestamp_millis();
        timed(&label("journal week"), &mut || {
            let week = journal::journal_week(db, &live, &tz, monday, now_ms).unwrap();
            format!(
                "{} days, {} bytes",
                week.days.len(),
                serde_json::to_string(&week).unwrap().len()
            )
        });
        timed(&label("journal week a year back"), &mut || {
            let week = journal::journal_week(db, &live, &tz, monday - TimeDelta::days(364), now_ms)
                .unwrap();
            format!("{} days", week.days.len())
        });
        stats_timings(db, &live, (today, now_ms), &label, timed);
        timed(&label("recent play"), &mut || {
            let recent = summaries::recent_play(db, &live, &tz, 7, today, now_ms).unwrap();
            format!("{} sessions", recent.sessions_count)
        });
        timed(&label("played today"), &mut || {
            format!(
                "{} ms",
                db.with_conn(|conn| summaries::played_on(conn, &live, &tz, today, now_ms))
                    .unwrap()
            )
        });
    }
    timed("steps aside hint", &mut || {
        format!(
            "{:?}",
            crate::playtime::beside::steps_aside_hint(db, &game_ids[3], "device", now_ms).unwrap()
        )
    });
    live
}

/// The stats page's year and month as of `today` at `now_ms`, each named by
/// `label`.
fn stats_timings(
    db: &Database,
    live: &LiveSessions,
    (today, now_ms): (chrono::NaiveDate, i64),
    label: &dyn Fn(&str) -> String,
    timed: &dyn Fn(&str, &mut dyn FnMut() -> String),
) {
    use crate::playtime::summaries;
    let tz = chrono::Local;
    let year = chrono::Datelike::year(&today);
    timed(&label("year play"), &mut || {
        let play = summaries::year_play(db, live, &tz, year, today, now_ms).unwrap();
        format!(
            "{} day rows, streak {}",
            play.days.len(),
            play.current_streak
        )
    });
    timed(&label("month play"), &mut || {
        let month = (year, chrono::Datelike::month(&today));
        let play = summaries::month_play(db, live, &tz, month, today, now_ms).unwrap();
        format!(
            "{} day rows, {} new games",
            play.play.days.len(),
            play.new_games.len()
        )
    });
}

/// What the live bar, the tray and a game's page ask for again and again,
/// while a game runs.
fn poll_timings(
    db: &Database,
    game_ids: &[String],
    live: &LiveSessions,
    timed: &dyn Fn(&str, &mut dyn FnMut() -> String),
) {
    let tz = chrono::Local;
    let now_ms = Utc::now().timestamp_millis();
    let today = crate::playtime::summaries::today_of(&tz, now_ms);
    timed("running sessions", &mut || {
        let running = sessions::get_active_sessions(db, "device").unwrap();
        format!("{} running", running.len())
    });
    #[cfg(desktop)]
    timed("tray status", &mut || {
        let (_, running) = crate::tray::status_lines(db, live, "device", Utc::now()).unwrap();
        format!("{} running", running.len())
    });
    timed("a game's hours of the week", &mut || {
        let rows = totals::play_totals(
            db,
            live,
            &tz,
            today - TimeDelta::days(365 * 10),
            today + TimeDelta::days(1),
            totals::Bucket::HourOfWeek,
            Some(&game_ids[2]),
            now_ms,
        )
        .unwrap();
        format!("{} rows", rows.len())
    });
    timed("a game counted up to now", &mut || {
        let links = games::links(db).unwrap();
        let counted = db.with_conn(|conn| {
            totals::counted_until(conn, live, &links, &game_ids[2], now_ms, now_ms)
        });
        format!("{} ms", counted.unwrap())
    });
}

/// What the player's switch and link of a game take, which build the
/// slices of its whole history again, each label with `note`, and both as
/// they were after.
fn game_write_timings(
    db: &Database,
    game_ids: &[String],
    note: &str,
    timed: &dyn Fn(&str, &mut dyn FnMut() -> String),
) {
    let (game, other) = (&game_ids[6], &game_ids[7]);
    for (what, on) in [("a game steps aside", true), ("it always counts", false)] {
        timed(&format!("{what}{note}"), &mut || {
            crate::library::set_steps_aside(db, game, on).unwrap();
            String::new()
        });
    }
    for (what, to) in [("link a game", Some(other.as_str())), ("unlink it", None)] {
        timed(&format!("{what}{note}"), &mut || {
            crate::library::link_game(db, game, to).unwrap();
            String::new()
        });
    }
}

/// The stats page's year and month right after a start, before the
/// library checked a chain, each read with the checks forgotten first, beside
/// the same reads warm.
fn cold_stats_timings(db: &Database, timed: &dyn Fn(&str, &mut dyn FnMut() -> String)) {
    use crate::playtime::summaries;
    let tz = chrono::Local;
    let live = LiveSessions::default();
    let now_ms = Utc::now().timestamp_millis();
    let today = summaries::today_of(&tz, now_ms);
    let month = (
        chrono::Datelike::year(&today),
        chrono::Datelike::month(&today),
    );
    for warm in [false, true] {
        let note = if warm { "warm" } else { "checks forgotten" };
        if !warm {
            integrity::forget_checks();
        }
        timed(&format!("year play, {note}"), &mut || {
            let play = summaries::year_play(db, &live, &tz, month.0, today, now_ms).unwrap();
            format!("{} games with a longest", play.longest_by_game.len())
        });
        if !warm {
            integrity::forget_checks();
        }
        timed(&format!("month play, {note}"), &mut || {
            let play = summaries::month_play(db, &live, &tz, month, today, now_ms).unwrap();
            format!("{} games with a longest", play.play.longest_by_game.len())
        });
    }
}

/// Sessions of three hours, longer than the longest of the week before,
/// which a journal right after a start checks before it weighs a record.
const LONG_SESSIONS: i64 = 300;

/// The journal of the week before right after a start, before the library
/// checked a chain, when the records of its days wait for the checks of the
/// sessions that may weigh against them: first with sessions shorter than
/// a record, then with `LONG_SESSIONS` earlier ones longer than the week's
/// longest, beside the same read warm.
fn cold_journal_timings(
    db: &Database,
    game_ids: &[String],
    timed: &dyn Fn(&str, &mut dyn FnMut() -> String),
) {
    use crate::playtime::{journal, summaries};
    let tz = chrono::Local;
    let live = LiveSessions::default();
    let now_ms = Utc::now().timestamp_millis();
    let today = summaries::today_of(&tz, now_ms);
    let monday = today
        - TimeDelta::days(i64::from(
            chrono::Datelike::weekday(&today).num_days_from_monday(),
        ))
        - TimeDelta::days(7);
    let week = |what: &str| {
        let label = format!("journal week before, {what}");
        timed(&label, &mut || {
            let week = journal::journal_week(db, &live, &tz, monday, now_ms).unwrap();
            format!("{} marks", week.milestones.len())
        });
    };
    integrity::forget_checks();
    week("checks forgotten");
    week("warm");
    let morning = |date: chrono::NaiveDate| date.and_hms_opt(8, 0, 0).unwrap().and_utc();
    let first = today - TimeDelta::days(365 * 9);
    for at in 0..LONG_SESSIONS {
        write_session(
            db,
            &game_ids[0],
            morning(first + TimeDelta::days(at * 9)),
            (180, 30),
            None,
            None,
        );
    }
    write_session(db, &game_ids[0], morning(monday), (150, 30), None, None);
    slices::rebuild_all(db).unwrap();
    integrity::forget_checks();
    week("long sessions, checks forgotten");
    week("long sessions, warm");
}

/// The list of every session with each game's marks, which the library and
/// a game's page read, with nothing running and with a game running in
/// `live`, beside the list without them for the cost of the marks, and the
/// checked list the library reads again every minute while that game runs.
fn marks_timings(
    db: &Database,
    live: &LiveSessions,
    timed: &dyn Fn(&str, &mut dyn FnMut() -> String),
) {
    for (note, live) in [("", &LiveSessions::default()), (", a game running", live)] {
        timed(
            &format!("list sessions with their marks{note}"),
            &mut || {
                let list = crate::commands::sessions::session_list(db, live, 7, false).unwrap();
                let marks: usize = list
                    .milestones
                    .values()
                    .map(|game| game.reached.len())
                    .sum();
                format!("{} games, {marks} marks", list.milestones.len())
            },
        );
    }
    // What the library reads every minute while a game runs.
    timed("a running game's time read again", &mut || {
        let list = crate::commands::sessions::session_list(db, live, 7, true).unwrap();
        format!("{} games", list.milestones.len())
    });
}

/// A session of `game_id` that another PC left open `years` back after an
/// hour of play, as a restored backup brings it.
fn leave_open_elsewhere(db: &Database, game_id: &str, years: i64) {
    const MINUTES: i64 = 60;
    const STEP_MS: i64 = 30_000;
    devices::ensure_device(db, "other", "test", "0.0.0").unwrap();
    let start = Utc::now() - TimeDelta::days(365 * years) + TimeDelta::hours(3);
    db.with_transaction(|conn| {
        let id = uuid::Uuid::new_v4().to_string();
        let started = integrity::format_timestamp(start);
        let total_ms = MINUTES * 60_000;
        conn.execute(
            "INSERT INTO sessions (id, game_id, device_id, started_at_wall, elapsed_monotonic_ms,
                 active_ms, idle_ms, runtime_ms, integrity_status, closed_cleanly)
             VALUES (?1, ?2, 'other', ?3, ?4, ?4, 0, ?4, 'local', 0)",
            params![id, game_id, started, total_ms],
        )?;
        integrity::append_session_event(
            conn,
            &id,
            "started",
            &started,
            Some(0),
            &json!({ "game_id": game_id, "device_id": "other", "integrity_status": "local" })
                .to_string(),
        )?;
        let mut at = STEP_MS;
        while at <= total_ms {
            integrity::append_session_event(
                conn,
                &id,
                "heartbeat",
                &integrity::format_timestamp(start + TimeDelta::milliseconds(at)),
                Some(at),
                &json!({
                    "runtime_ms": at, "active_ms": at, "idle_ms": 0,
                    "wall_elapsed_ms": at, "drift_ms": 0, "integrity_status": "local",
                })
                .to_string(),
            )?;
            at += STEP_MS;
        }
        // As the merge that brings it stores it.
        slices::rebuild_session_and_around(conn, &id)
    })
    .unwrap();
}

/// A launcher that steps aside, open around both evenings of every day of
/// the history. Returns its id.
fn add_launcher(db: &Database, years: i64) -> String {
    const MINUTES: i64 = 270;
    const STEP_SECS: i64 = 300;
    let launcher = games::create_game(
        db,
        &CreateGame {
            title: "Launcher".into(),
            executable_path: Some("launcher.exe".into()),
            install_folder: None,
            launcher_source: None,
        },
    )
    .unwrap()
    .id;
    games::set_steps_aside(db, &launcher, true).unwrap();
    let first = Utc::now() - TimeDelta::days(365 * years);
    for day in 0..365 * years {
        let start = first + TimeDelta::days(day) + TimeDelta::minutes(17 * 60 + 30);
        write_session(db, &launcher, start, (MINUTES, STEP_SECS), None, None);
    }
    launcher
}

/// Timings with a launcher that steps aside over the whole history and a
/// session another PC left open years back, which stays open by design.
fn launcher_and_open_elsewhere_timings(
    db: &Database,
    game_ids: &[String],
    live: &LiveSessions,
    timed: &dyn Fn(&str, &mut dyn FnMut() -> String),
) -> String {
    use crate::playtime::summaries;
    game_write_timings(db, game_ids, "", timed);
    let years = 10;
    let launcher = add_launcher(db, years);
    leave_open_elsewhere(db, &game_ids[2], years - 1);
    let tz = chrono::Local;
    timed("rebuild all slices, a launcher steps aside", &mut || {
        format!("{} sessions", slices::rebuild_all(db).unwrap())
    });
    timed("rebuild for a game inside the launcher", &mut || {
        slices::rebuild_for_game(db, &game_ids[5]).unwrap();
        String::new()
    });
    timed("rebuild for the launcher", &mut || {
        slices::rebuild_for_game(db, &launcher).unwrap();
        String::new()
    });
    timed(
        "slices of a game's sessions as a merge brings them",
        &mut || {
            let ids: Vec<String> = db
                .with_conn(|conn| {
                    let mut stmt = conn.prepare("SELECT id FROM sessions WHERE game_id = ?1")?;
                    let rows = stmt.query_map([&game_ids[5]], |row| row.get(0))?;
                    rows.collect::<rusqlite::Result<_>>().map_err(map_db)
                })
                .unwrap();
            let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
            db.with_transaction(|conn| slices::rebuild_merged_in(conn, &ids, &[], &[]))
                .unwrap();
            format!("{} sessions", ids.len())
        },
    );
    game_write_timings(db, game_ids, ", inside the launcher", timed);
    one_session_timings(db, game_ids, &launcher, timed);
    let now_ms = Utc::now().timestamp_millis();
    let today = summaries::today_of(&tz, now_ms);
    timed("live bar, open elsewhere", &mut || {
        let active = crate::commands::sessions::active_sessions(db, live).unwrap();
        format!(
            "{} running, {} ms today",
            active.sessions.len(),
            active.played_today_ms
        )
    });
    timed("live bar, nothing running, open elsewhere", &mut || {
        let idle = LiveSessions::default();
        let played = db
            .with_conn(|conn| summaries::played_on(conn, &idle, &tz, today, now_ms))
            .unwrap();
        format!("{played} ms today")
    });
    timed("year play, open elsewhere", &mut || {
        let year =
            summaries::year_play(db, live, &tz, chrono::Datelike::year(&today), today, now_ms)
                .unwrap();
        format!("streak {}", year.current_streak)
    });
    timed("totals for a week, open elsewhere", &mut || {
        let rows = totals::play_totals(
            db,
            live,
            &tz,
            today - TimeDelta::days(6),
            today + TimeDelta::days(1),
            totals::Bucket::Day,
            None,
            now_ms,
        )
        .unwrap();
        format!("{} rows", rows.len())
    });
    launcher
}

/// Strays every fifth day of the history at noon, sessions with a noted
/// step and with a clock flag of an older version in turn, and time added
/// by hand inside the launcher every thirtieth evening, then what builds
/// again with them.
fn stray_and_by_hand_timings(
    db: &Database,
    game_ids: &[String],
    launcher: &str,
    timed: &dyn Fn(&str, &mut dyn FnMut() -> String),
) {
    let years = 10;
    let first = Utc::now() - TimeDelta::days(365 * years);
    timed("write strays", &mut || {
        let mut written = 0;
        for day in (0..365 * years).step_by(5) {
            let stray = if day % 2 == 0 {
                Stray::Step
            } else {
                Stray::Flag
            };
            let start = first + TimeDelta::days(day) + TimeDelta::hours(12);
            write_session(db, &game_ids[8], start, (60, 30), None, Some(stray));
            written += 1;
        }
        format!("{written} strays")
    });
    let mut added = Vec::new();
    timed("add time by hand inside the launcher", &mut || {
        for day in (0..365 * years).step_by(30) {
            let start = first + TimeDelta::days(day) + TimeDelta::minutes(19 * 60 + 35);
            let session = crate::db::repo::corrections::add_manual_session(
                db,
                &game_ids[7],
                "device",
                &integrity::format_timestamp(start),
                20 * 60_000,
                "Played",
                None,
            )
            .unwrap();
            added.push(session.id);
        }
        format!("{} sessions", added.len())
    });
    timed(
        "rebuild all slices, strays and time added by hand",
        &mut || format!("{} sessions", slices::rebuild_all(db).unwrap()),
    );
    let last = added.last().cloned().unwrap_or_default();
    let around: String = db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT launcher.id FROM sessions launcher, sessions added
                     WHERE added.id = ?1 AND launcher.game_id = ?2
                       AND launcher.started_at_wall < added.started_at_wall
                     ORDER BY launcher.started_at_wall DESC LIMIT 1",
                params![last, launcher],
                |row| row.get(0),
            )
            .map_err(map_db)
        })
        .unwrap();
    let rebuilt = |id: &str| {
        db.with_transaction(|conn| slices::rebuild_session_and_around(conn, id))
            .unwrap();
        String::new()
    };
    timed(
        "rebuild the launcher around time added by hand, strays",
        &mut || rebuilt(&around),
    );
    timed("rebuild time added by hand, strays", &mut || rebuilt(&last));
}

/// What builds again once one session changed, in the history with a
/// launcher over all of it: a game's session inside the launcher, a
/// launcher's, and a day before the history a launcher evening with places,
/// a game in it and time added by hand beside them, which the records of
/// the other two place.
fn one_session_timings(
    db: &Database,
    game_ids: &[String],
    launcher: &str,
    timed: &dyn Fn(&str, &mut dyn FnMut() -> String),
) {
    let latest = |game_id: &str| -> String {
        db.with_conn(|conn| {
            conn.query_row(
                "SELECT id FROM sessions WHERE game_id = ?1 ORDER BY started_at_wall DESC LIMIT 1",
                [game_id],
                |row| row.get(0),
            )
            .map_err(map_db)
        })
        .unwrap()
    };
    let (game_session, launcher_session) = (latest(&game_ids[5]), latest(launcher));
    let evening = Utc::now() - TimeDelta::days(365 * 10 + 1);
    let since_boot_ms = 60 * 60_000;
    let placed_launcher =
        write_session(db, launcher, evening, (270, 300), Some(since_boot_ms), None);
    write_session(
        db,
        &game_ids[5],
        evening + TimeDelta::minutes(30),
        (90, 30),
        Some(since_boot_ms + 30 * 60_000),
        None,
    );
    let by_hand = crate::db::repo::corrections::add_manual_session(
        db,
        &game_ids[6],
        "device",
        &integrity::format_timestamp(evening + TimeDelta::minutes(150)),
        60 * 60_000,
        "Played",
        None,
    )
    .unwrap()
    .id;
    let rebuilt = |id: &str| {
        db.with_transaction(|conn| slices::rebuild_session_and_around(conn, id))
            .unwrap();
        String::new()
    };
    timed("rebuild one session inside the launcher", &mut || {
        rebuilt(&game_session)
    });
    timed("rebuild one launcher session", &mut || {
        rebuilt(&launcher_session)
    });
    timed("rebuild the session added by hand", &mut || {
        rebuilt(&by_hand)
    });
    timed(
        "rebuild a launcher session with time added by hand beside it",
        &mut || rebuilt(&placed_launcher),
    );
}

/// The fills of a whole listing `listed`: the time set aside for a game
/// that steps aside, and the overlap of copies.
fn fill_timings(
    db: &Database,
    game_ids: &[String],
    listed: &[Session],
    timed: &dyn Fn(&str, &mut dyn FnMut() -> String),
) {
    timed("fill set aside, one stepping game", &mut || {
        games::set_steps_aside(db, &game_ids[0], true).unwrap();
        let mut copy = listed.to_vec();
        totals::fill_set_aside(
            db,
            &LiveSessions::default(),
            &mut copy,
            Utc::now().timestamp_millis(),
        )
        .unwrap();
        String::new()
    });
    timed("fill copy overlap", &mut || {
        let mut copy = listed.to_vec();
        totals::fill_copy_overlap(
            db,
            &LiveSessions::default(),
            &mut copy,
            Utc::now().timestamp_millis(),
        )
        .unwrap();
        String::new()
    });
}

/// The session listings: quick, cold, warm, and warm after a checkpoint
/// pinned while playing, which adds to the ledger. Returns the sessions.
fn listing_timings(
    db: &Database,
    timed: &dyn Fn(&str, &mut dyn FnMut() -> String),
) -> Vec<Session> {
    timed("list sessions, quick, nothing checked", &mut || {
        let (listed, unchecked) =
            sessions::list_sessions_checked(db, sessions::Checks::Remembered).unwrap();
        format!("{} sessions, {} unchecked", listed.len(), unchecked.len())
    });
    let mut listed = Vec::new();
    timed("list sessions, cold", &mut || {
        listed = sessions::list_all_sessions(db).unwrap();
        format!("{} sessions", listed.len())
    });
    timed("list sessions, warm", &mut || {
        format!(
            "{} sessions",
            sessions::list_all_sessions(db).unwrap().len()
        )
    });
    db.with_conn(|conn| {
        let (session, hash): (String, String) = conn.query_row(
            "SELECT session_id, hash_self FROM session_events WHERE sequence = 1 LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        integrity::ledger::pin(conn, &session, 1, &hash, "started")
    })
    .unwrap();
    timed("ledger state after a new pin", &mut || {
        let claimed = db
            .with_conn(|conn| integrity::ledger::claimed_keys(conn, "test-pc"))
            .unwrap();
        format!("{} keys", claimed.len())
    });
    timed("list sessions, warm, after a new pin", &mut || {
        format!(
            "{} sessions",
            sessions::list_all_sessions(db).unwrap().len()
        )
    });
    listed
}

/// Five years of play on a phone, four plays a day over five games, read
/// by two installs of Vaultime on it, the first every week, the second
/// every third play, a quarter of all read sessions then copies.
fn read_phone_history() -> (
    crate::backup::testing::Pc,
    crate::backup::testing::Pc,
    usize,
) {
    use crate::backup::testing::Pc;
    use crate::tracking::usage::PhoneClock;
    use crate::tracking::usage::testing::{paused, resumed};
    const PHONE: &str = "0123456789abcdef0123456789abcdef";
    const DAY_MS: i64 = 24 * 60 * 60_000;
    const DAYS: i64 = 5 * 365;
    const READ_EVERY_DAYS: i64 = 7;
    let packages: Vec<String> = (0..5)
        .map(|game| format!("com.example.game{game}"))
        .collect();
    let first_ms = Utc::now().timestamp_millis() - (DAYS + 1) * DAY_MS;
    let first_ms = first_ms - first_ms.rem_euclid(DAY_MS);
    let clock = PhoneClock {
        boot: 1,
        started_ms: first_ms - DAY_MS,
    };
    // Each play: its package, start and end.
    let mut plays = Vec::new();
    for day in 0..DAYS {
        for (index, (hour, minutes)) in [(8, 25), (12, 40), (18, 55), (21, 30)].iter().enumerate() {
            let start = first_ms + day * DAY_MS + hour * 3_600_000;
            let package =
                &packages[usize::try_from((day + i64::try_from(index).unwrap()) % 5).unwrap()];
            plays.push((package.clone(), start, start + minutes * 60_000));
        }
    }
    let old = Pc::phone("pixel-old");
    let new = Pc::phone("pixel-new");
    for phone in [&old, &new] {
        devices::note_phone_id(&phone.db, &phone.context.device_id, PHONE).unwrap();
        for package in &packages {
            phone.pick(package);
        }
    }
    let mut sessions = 0;
    for (phone, every) in [(&old, 1), (&new, 3)] {
        let mut from_day = 0;
        while from_day < DAYS {
            let until_day = (from_day + READ_EVERY_DAYS).min(DAYS);
            let events: Vec<_> = plays
                .iter()
                .enumerate()
                .filter(|(index, (_, start, _))| {
                    index % every == 0
                        && (first_ms + from_day * DAY_MS..first_ms + until_day * DAY_MS)
                            .contains(start)
                })
                .flat_map(|(_, (package, start, end))| {
                    [resumed(*start, package), paused(*end, package)]
                })
                .collect();
            let now = first_ms + until_day * DAY_MS;
            sessions += phone.read_usage_in(clock, "", &events, now).sessions;
            from_day = until_day;
        }
    }
    (old, new, sessions)
}

#[test]
#[ignore = "reads a long phone history and prints timings"]
fn phone_copies() {
    use crate::backup::testing::Pc;
    let timed = |label: &str, run: &mut dyn FnMut() -> String| {
        let begin = Instant::now();
        let note = run();
        println!("{label}: {:?} {note}", begin.elapsed());
    };
    let begin = Instant::now();
    let (old, new, sessions) = read_phone_history();
    println!("read {sessions} sessions in {:?}", begin.elapsed());
    let (old_backup, new_backup) = (old.back_up(), new.back_up());
    let desktop = Pc::new("desktop");
    timed("merge the first install", &mut || {
        let summary = desktop.merge(&old_backup, &[]);
        format!("{} sessions in", summary.sessions_added)
    });
    timed("merge the second install, all copies", &mut || {
        let summary = desktop.merge(&new_backup, &[]);
        format!("{} sessions in", summary.sessions_added)
    });
    desktop.act();
    timed("weigh every copy", &mut || {
        let cuts = desktop
            .db
            .with_conn(|conn| crate::tracking::usage::copies::cuts_for(conn, None))
            .unwrap();
        format!("{cuts:?}").len().to_string() + " bytes of cuts"
    });
    timed("check every read session", &mut || {
        let ids: Vec<String> = desktop
            .db
            .with_conn(|conn| {
                let mut stmt = conn.prepare("SELECT id FROM sessions")?;
                let rows = stmt.query_map([], |row| row.get(0))?;
                Ok(rows.collect::<rusqlite::Result<_>>()?)
            })
            .unwrap();
        let sound = desktop
            .db
            .with_conn(|conn| {
                ids.iter().try_fold(0, |sound, id| {
                    Ok(sound + usize::from(crate::tracking::usage::copies::sound(conn, id)?))
                })
            })
            .unwrap();
        format!("{sound} of {} sound", ids.len())
    });
    timed("rebuild all slices", &mut || {
        format!("{} sessions", slices::rebuild_all(&desktop.db).unwrap())
    });
    timed("look at the trust at a start", &mut || {
        // A start remembers no check.
        integrity::forget_checks();
        let rebuilt = slices::ensure_current(&desktop.db).unwrap();
        format!("{rebuilt} sessions rebuilt")
    });
    timed("look after a trust write moved the choice", &mut || {
        crate::db::repo::settings::set_setting(
            &desktop.db,
            crate::constants::PLAY_SLICES_TRUST_SETTING,
            "",
        )
        .unwrap();
        let rebuilt = slices::ensure_current(&desktop.db).unwrap();
        format!("{rebuilt} sessions rebuilt")
    });
    copies_page_timings(&desktop.db, &timed);
}

/// What the pages take on a history with copies of phone play in `db`,
/// and again once its game counts only while no other game runs, so the
/// copies' time set aside counts too.
fn copies_page_timings(db: &Database, timed: &dyn Fn(&str, &mut dyn FnMut() -> String)) {
    copies_pages(db, "", timed);
    // The switch belongs to the game shown, so a game no link points away.
    let game: String = db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT id FROM games WHERE id NOT IN (SELECT game_id FROM game_links)
                     ORDER BY id LIMIT 1",
                [],
                |row| row.get(0),
            )
            .map_err(map_db)
        })
        .unwrap();
    timed("the game steps aside", &mut || {
        crate::library::set_steps_aside(db, &game, true).unwrap();
        let stepping: i64 = db
            .with_conn(|conn| {
                conn.query_row(
                    &format!(
                        "SELECT COUNT(*) FROM sessions
                             WHERE game_id IN (SELECT id FROM games WHERE {})",
                        slices::STEPS_ASIDE
                    ),
                    [],
                    |row| row.get(0),
                )
                .map_err(map_db)
            })
            .unwrap();
        format!("{stepping} sessions step aside")
    });
    copies_pages(db, ", the game steps aside", timed);
}

/// The pages of `copies_page_timings`, each label with `note`.
fn copies_pages(db: &Database, note: &str, timed: &dyn Fn(&str, &mut dyn FnMut() -> String)) {
    let today = Utc::now().date_naive();
    let now_ms = Utc::now().timestamp_millis();
    // Last week, as the history ends before today.
    let monday = today
        - TimeDelta::days(7 + i64::from(chrono::Datelike::weekday(&today).num_days_from_monday()));
    let label = |what: &str| format!("{what}{note}");
    timed(&label("journal week"), &mut || {
        let week = crate::playtime::journal::journal_week(
            db,
            &LiveSessions::default(),
            &Utc,
            monday,
            now_ms,
        )
        .unwrap();
        format!(
            "{} sessions, {} lines with copies",
            week.sessions_count,
            week.copies.len()
        )
    });
    timed(&label("fold every session listed"), &mut || {
        let mut listed = sessions::list_all_sessions(db).unwrap();
        totals::as_shown(db, &LiveSessions::default(), &mut listed, now_ms).unwrap();
        let folded = db
            .with_conn(|conn| crate::playtime::journal::fold_listed(conn, &listed))
            .unwrap();
        format!(
            "{} lines with copies, {} corrections",
            folded.lines.len(),
            folded.corrects.len()
        )
    });
    timed(&label("year of stats"), &mut || {
        let year = crate::playtime::summaries::year_play(
            db,
            &LiveSessions::default(),
            &Utc,
            chrono::Datelike::year(&today),
            today,
            now_ms,
        )
        .unwrap();
        format!("{} sessions", year.sessions_count)
    });
    timed(&label("totals for a year by day"), &mut || {
        let rows = totals::play_totals(
            db,
            &LiveSessions::default(),
            &Utc,
            today - TimeDelta::days(365),
            today,
            totals::Bucket::Day,
            None,
            now_ms,
        )
        .unwrap();
        let minutes: i64 = rows.iter().map(|row| row.runtime_ms).sum::<i64>() / 60_000;
        format!("{} rows, {minutes} minutes", rows.len())
    });
}

/// Times working out the rows of a large library from its choices, and a
/// heart the player sets there:
/// `cargo test --release -- --ignored --nocapture choice_rows`.
#[test]
#[ignore = "prints timings"]
fn choice_rows() {
    use crate::db::repo::choices;
    const GAMES: usize = 5_000;
    const ROUNDS: u32 = 20;
    integrity::ledger::act_as(Some(&integrity::ledger::test_pc("device")));
    let db = Database::open_in_memory().unwrap();
    // Every tenth game an install of the one before, every third a heart.
    db.with_transaction(|conn| {
        for index in 0..GAMES {
            conn.execute(
                "INSERT INTO games (id, title, metadata_json) VALUES (?1, ?2, '{}')",
                params![format!("game-{index}"), format!("Game {index}")],
            )?;
            if index % 10 == 1 {
                conn.execute(
                    "INSERT INTO game_links (game_id, linked_game_id) VALUES (?1, ?2)",
                    params![format!("game-{index}"), format!("game-{}", index - 1)],
                )?;
            }
            if index % 3 == 0 {
                conn.execute(
                    "INSERT INTO game_choices (game_id, choice, value, clock)
                     VALUES (?1, 'favorite', '1', ?2)",
                    params![format!("game-{index}"), i64::try_from(index + 1).unwrap()],
                )?;
            }
        }
        Ok(())
    })
    .unwrap();
    let begin = Instant::now();
    for _ in 0..ROUNDS {
        db.with_conn(|conn| choices::show_all(conn).map(drop))
            .unwrap();
    }
    println!("rows of {GAMES} games: {:?} each", begin.elapsed() / ROUNDS);
    let begin = Instant::now();
    for round in 0..ROUNDS {
        games::set_favorite(&db, "game-2", round % 2 == 0).unwrap();
    }
    println!("a heart: {:?} each", begin.elapsed() / ROUNDS);
    integrity::ledger::act_as(None);
}

#[test]
#[ignore = "builds a large history and prints timings"]
fn large_history() {
    // The PC whose tracker runs the sessions of `device`.
    integrity::ledger::act_as(Some(&integrity::ledger::test_pc("device")));
    let scratch = crate::test_support::scratch("perf");
    std::fs::create_dir_all(&scratch).unwrap();
    let path = scratch.join("vaultime.db");
    let db = Database::open(&path).unwrap();
    let started = Instant::now();
    let game_ids = build_history(&db);
    add_earlier_and_statuses(&db, &game_ids);
    let events: i64 = db
        .with_conn(|conn| {
            conn.query_row("SELECT COUNT(*) FROM session_events", [], |row| row.get(0))
                .map_err(map_db)
        })
        .unwrap();
    println!("built {events} events in {:?}", started.elapsed());

    let timed = |label: &str, run: &mut dyn FnMut() -> String| {
        let begin = Instant::now();
        let note = run();
        println!("{label}: {:?} {note}", begin.elapsed());
    };
    timed("rebuild all slices", &mut || {
        format!("{} sessions", slices::rebuild_all(&db).unwrap())
    });
    timed("begin the ledger over the whole history", &mut || {
        db.with_conn(|conn| {
            conn.execute("DELETE FROM ledger_entries", [])
                .map_err(map_db)
        })
        .unwrap();
        let carried = db
            .with_transaction(|conn| integrity::ledger::begin_if_empty(conn, "first_start"))
            .unwrap();
        format!("{carried:?} sessions")
    });
    timed("ledger report", &mut || {
        let report = db.with_conn(integrity::ledger::report).unwrap();
        format!("{} sessions covered", report.covered_sessions)
    });
    // What every start pays for a library without such rows.
    timed("look for rows that point at nothing", &mut || {
        format!("{:?}", crate::db::dangling::fill(&db).unwrap())
    });
    let listed = listing_timings(&db, &timed);
    timed("backup fingerprint", &mut || {
        let artwork = std::env::temp_dir().join("vaultime-perf-no-artwork");
        crate::backup::fingerprint::of_backup(&db, &artwork).unwrap()[..8].to_owned()
    });
    timed("session list as JSON", &mut || {
        format!("{} bytes", serde_json::to_string(&listed).unwrap().len())
    });
    let today = Utc::now().date_naive();
    timed("totals for a year by day", &mut || {
        let rows = totals::play_totals(
            &db,
            &LiveSessions::default(),
            &chrono::Local,
            today - TimeDelta::days(365),
            today,
            totals::Bucket::Day,
            None,
            Utc::now().timestamp_millis(),
        )
        .unwrap();
        format!("{} rows", rows.len())
    });
    fill_timings(&db, &game_ids, &listed, &timed);
    week_event_timings(&db, &timed);
    let live = page_timings(&db, &game_ids, &timed);
    marks_timings(&db, &live, &timed);
    poll_timings(&db, &game_ids, &live, &timed);
    let launcher = launcher_and_open_elsewhere_timings(&db, &game_ids, &live, &timed);
    stray_and_by_hand_timings(&db, &game_ids, &launcher, &timed);
    cold_stats_timings(&db, &timed);
    cold_journal_timings(&db, &game_ids, &timed);
    let bytes = std::fs::metadata(&path).map_or(0, |meta| meta.len());
    println!("database file: {} MB", bytes / 1_000_000);
    drop(db);
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}
