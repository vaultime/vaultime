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
use crate::db::models::{CreateGame, Session};
use crate::db::repo::{devices, games, map_db, sessions};
use crate::integrity;
use crate::playtime::{slices, totals};
use crate::tracking::live::LiveSessions;

/// Writes a closed session of `minutes`, with a timing event every
/// `step_secs`, as the tracker of that time would have.
fn write_session(db: &Database, game_id: &str, start: DateTime<Utc>, minutes: i64, step_secs: i64) {
    db.with_transaction(|conn| {
        let id = uuid::Uuid::new_v4().to_string();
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
            &json!({ "game_id": game_id, "device_id": "device", "integrity_status": "local" })
                .to_string(),
        )?;
        let total_ms = minutes * 60_000;
        let mut at = 0;
        while at + step_secs * 1_000 < total_ms {
            at += step_secs * 1_000;
            let (active, idle) = (at * 4 / 5, at - at * 4 / 5);
            integrity::append_session_event(
                conn,
                &id,
                "heartbeat",
                &integrity::format_timestamp(start + TimeDelta::milliseconds(at)),
                Some(at),
                &json!({
                    "runtime_ms": at, "active_ms": active, "idle_ms": idle,
                    "wall_elapsed_ms": at, "drift_ms": 0, "integrity_status": "local",
                })
                .to_string(),
            )?;
        }
        let (active, idle) = (total_ms * 4 / 5, total_ms - total_ms * 4 / 5);
        let end = integrity::format_timestamp(start + TimeDelta::milliseconds(total_ms));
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
            write_session(db, game, start, 90, step);
        }
    }
    game_ids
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
        timed(&label("year play"), &mut || {
            let year = summaries::year_play(
                db,
                &live,
                &tz,
                chrono::Datelike::year(&today),
                today,
                now_ms,
            )
            .unwrap();
            format!(
                "{} day rows, streak {}",
                year.days.len(),
                year.current_streak
            )
        });
        timed(&label("recent play"), &mut || {
            let recent = summaries::recent_play(db, &live, &tz, 7, today, now_ms).unwrap();
            format!("{} sessions", recent.sessions_count)
        });
        timed(&label("played today"), &mut || {
            format!(
                "{} ms",
                summaries::played_on(db, &live, &tz, today, now_ms).unwrap()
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
        let counted = totals::counted_until(db, live, &links, &game_ids[2], now_ms, now_ms);
        format!("{} ms", counted.unwrap())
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
        write_session(db, &launcher, start, MINUTES, STEP_SECS);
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
) {
    use crate::playtime::summaries;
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
    let now_ms = Utc::now().timestamp_millis();
    let today = summaries::today_of(&tz, now_ms);
    timed("live bar, open elsewhere", &mut || {
        let mut active = sessions::get_active_sessions(db, "device").unwrap();
        for session in &mut active {
            live.apply(session);
        }
        totals::show_counted(db, live, &mut active, now_ms).unwrap();
        let played = summaries::played_on(db, live, &tz, today, now_ms).unwrap();
        format!("{} running, {played} ms today", active.len())
    });
    timed("live bar, nothing running, open elsewhere", &mut || {
        let idle = LiveSessions::default();
        let mut active = Vec::new();
        totals::show_counted(db, &idle, &mut active, now_ms).unwrap();
        let played = summaries::played_on(db, &idle, &tz, today, now_ms).unwrap();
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

/// What the pages take on a history with copies of phone play in `db`.
fn copies_page_timings(db: &Database, timed: &dyn Fn(&str, &mut dyn FnMut() -> String)) {
    let today = Utc::now().date_naive();
    let now_ms = Utc::now().timestamp_millis();
    let monday = today
        - TimeDelta::days(i64::from(
            chrono::Datelike::weekday(&today).num_days_from_monday(),
        ));
    timed("journal week", &mut || {
        let week = crate::playtime::journal::journal_week(
            db,
            &LiveSessions::default(),
            &Utc,
            monday,
            now_ms,
        )
        .unwrap();
        format!(
            "{} sessions, {} folded",
            week.sessions_count,
            week.copies.len()
        )
    });
    timed("year of stats", &mut || {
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
    timed("totals for a year by day", &mut || {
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
    timed("fill set aside, one stepping game", &mut || {
        games::set_steps_aside(&db, &game_ids[0], true).unwrap();
        let mut copy = listed.clone();
        totals::fill_set_aside(
            &db,
            &LiveSessions::default(),
            &mut copy,
            Utc::now().timestamp_millis(),
        )
        .unwrap();
        String::new()
    });
    timed("fill copy overlap", &mut || {
        let mut copy = listed.clone();
        totals::fill_copy_overlap(
            &db,
            &LiveSessions::default(),
            &mut copy,
            Utc::now().timestamp_millis(),
        )
        .unwrap();
        String::new()
    });
    week_event_timings(&db, &timed);
    let live = page_timings(&db, &game_ids, &timed);
    poll_timings(&db, &game_ids, &live, &timed);
    launcher_and_open_elsewhere_timings(&db, &game_ids, &live, &timed);
    let bytes = std::fs::metadata(&path).map_or(0, |meta| meta.len());
    println!("database file: {} MB", bytes / 1_000_000);
    drop(db);
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}
