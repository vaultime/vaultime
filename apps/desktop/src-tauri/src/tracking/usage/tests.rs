// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Recorded usage histories read into sessions, as a phone would hand them over.

use std::collections::BTreeMap;

use super::events::STRETCH_KINDS;
use super::events::testing::*;
use super::import::USAGE_SOURCE;
use super::*;
use crate::constants::{
    ANDROID_SOURCE, USAGE_JOIN_GAP_MS, USAGE_READ_UNTIL_SETTING, USAGE_REREAD_MARGIN_MS,
};
use crate::db::connection::Database;
use crate::db::models::{CreateGame, Session};
use crate::db::repo::{corrections, devices, games, session_events, sessions, settings};
use crate::integrity;

mod clock_set;
mod restart;

const PHONE: &str = "phone";
const GAME: &str = "com.example.game";
const PUZZLE: &str = "com.example.puzzle";
const CHAT: &str = "com.example.chat";
const MINUTE: i64 = 60_000;
/// 2026-11-30 20:00 UTC.
const EVENING: i64 = 1_796_068_800_000;
/// The id every install of Vaultime on this phone notes.
const PIXEL_ID: &str = "0123456789abcdef0123456789abcdef";
/// The clock log of a phone that keeps none, or of reads within one start.
const NO_LOG: ClockLog = ClockLog::EMPTY;

/// A phone with `packages` as its games. Returns the database and the game
/// ids in the same order.
fn phone_with(packages: &[&str]) -> (Database, Vec<String>) {
    integrity::ledger::act_as(Some(&integrity::ledger::test_pc(PHONE)));
    let db = Database::open_in_memory().unwrap();
    devices::ensure_device(&db, PHONE, "android", "0.8.0").unwrap();
    let ids = packages
        .iter()
        .map(|package| add_game(&db, package))
        .collect();
    (db, ids)
}

fn add_game(db: &Database, package: &str) -> String {
    let game = games::create_game(
        db,
        &CreateGame {
            title: package.into(),
            executable_path: None,
            install_folder: None,
            launcher_source: Some(ANDROID_SOURCE.into()),
        },
    )
    .unwrap();
    games::set_launcher_id(db, &game.id, package).unwrap();
    game.id
}

fn at(minutes: i64) -> i64 {
    EVENING + minutes * MINUTE
}

fn wall(minutes: i64) -> String {
    integrity::format_timestamp(chrono::DateTime::from_timestamp_millis(at(minutes)).unwrap())
}

/// An open session as a phone's usage read holds one, of `game_id` from
/// `minutes`, with no event after its start yet.
fn held_from(db: &Database, game_id: &str, minutes: i64) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    db.with_transaction(|conn| {
        conn.execute(
            "INSERT INTO sessions (id, game_id, device_id, started_at_wall)
                 VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![id, game_id, PHONE, wall(minutes)],
        )?;
        let payload =
            serde_json::json!({ "game_id": game_id, "device_id": PHONE, "source": USAGE_SOURCE });
        integrity::append_session_event(
            conn,
            &id,
            "started",
            &wall(minutes),
            Some(0),
            &payload.to_string(),
        )
    })
    .unwrap();
    id
}

/// What `session_id` counts, as the pages show it at `minutes`.
fn counted_at(db: &Database, session_id: &str, minutes: i64) -> i64 {
    let mut shown = all_sessions(db);
    let live = crate::tracking::live::LiveSessions::default();
    crate::playtime::totals::as_shown(db, &live, &mut shown, at(minutes)).unwrap();
    shown
        .into_iter()
        .find(|session| session.id == session_id)
        .unwrap()
        .counted_runtime_ms
}

#[test]
fn hand_play_beside_held_counts() {
    let (db, ids) = phone_with(&[GAME]);
    held_from(&db, &ids[0], 0);
    // Play added on another device after the held session's last event.
    devices::ensure_device(&db, "desktop", "linux", "0.8.0").unwrap();
    let added = corrections::add_manual_session(
        &db,
        &ids[0],
        "desktop",
        &wall(30),
        30 * MINUTE,
        "Couch",
        None,
    )
    .unwrap();
    assert_eq!(counted_at(&db, &added.id, 120), 30 * MINUTE);
}

#[test]
fn number_corrects_no_session() {
    let (db, ids) = phone_with(&[GAME]);
    // A closed session of play read before, its start naming a number where
    // a copy names the session it corrects, which no Vaultime writes.
    let id = uuid::Uuid::new_v4().to_string();
    let played_ms = 20 * MINUTE;
    db.with_transaction(|conn| {
        conn.execute(
            "INSERT INTO sessions (id, game_id, device_id, started_at_wall, ended_at_wall,
                                   elapsed_monotonic_ms, runtime_ms, active_ms, closed_cleanly)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?6, 1)",
            rusqlite::params![id, ids[0], PHONE, wall(0), wall(20), played_ms],
        )?;
        let mut start = serde_json::json!({
            "game_id": ids[0], "device_id": PHONE, "source": USAGE_SOURCE, "package": GAME,
        });
        start[CORRECTS_FIELD] = 5.into();
        let end = serde_json::json!({
            "runtime_ms": played_ms, "active_ms": played_ms, "idle_ms": 0,
            "integrity_status": integrity::STATUS_LOCAL, "closed_cleanly": true,
        });
        for (kind, minutes, payload) in [("started", 0, start), ("ended", 20, end)] {
            integrity::append_session_event(
                conn,
                &id,
                kind,
                &wall(minutes),
                Some(minutes * MINUTE),
                &payload.to_string(),
            )?;
        }
        Ok(())
    })
    .unwrap();
    assert!(db.with_conn(|conn| copies::sound(conn, &id)).unwrap());
    // So it covers the play it lies in whole, as any closed session does,
    // where a copy that corrects another covers only up to its end.
    let history = [resumed(at(0), GAME), paused(at(30), GAME)];
    assert_eq!(read_at(&db, &history, 40).sessions, 0);
    assert_eq!(all_sessions(&db).len(), 1);
}

/// A read of `events` on this phone, fetched from where the last read stopped.
fn read_at(db: &Database, events: &[RawUsageEvent], minutes: i64) -> UsageRead {
    read_as(db, PHONE, events, minutes)
}

/// A read of `events` as `device` would, of a phone that tells no clock.
fn read_as(db: &Database, device: &str, events: &[RawUsageEvent], minutes: i64) -> UsageRead {
    let start = read_start(db, None, &NO_LOG, at(minutes)).unwrap();
    read(db, device, start, None, events, at(minutes)).unwrap()
}

/// Where `session_id` began on the phone's timeline, as its start pins it:
/// the start of the phone and the time since it.
fn place_of(db: &Database, session_id: &str) -> Option<(i64, i64)> {
    let events = db
        .with_conn(|conn| crate::integrity::load_session_events(conn, session_id))
        .unwrap();
    let start: serde_json::Value = serde_json::from_str(&events[0].payload_json).unwrap();
    let place = &start[TIMELINE_FIELD];
    Some((place["boot"].as_i64()?, place["since_boot_ms"].as_i64()?))
}

fn all_sessions(db: &Database) -> Vec<Session> {
    let mut all = sessions::list_all_sessions(db).unwrap();
    all.sort_by(|a, b| a.started_at_wall.cmp(&b.started_at_wall));
    all
}

/// The events of a game's sessions, oldest first.
fn events_of(db: &Database, game_id: &str) -> Vec<crate::db::models::SessionEvent> {
    let mut events = session_events::list_events_for_game(db, game_id).unwrap();
    events.sort_by(|a, b| (&a.session_id, a.sequence).cmp(&(&b.session_id, b.sequence)));
    events
}

fn event_types(db: &Database, game_id: &str) -> Vec<String> {
    events_of(db, game_id)
        .into_iter()
        .map(|event| event.event_type)
        .collect()
}

/// The checks every session of this phone passes, and where its time landed.
fn assert_sound(db: &Database, session: &Session) {
    let problem = db
        .with_conn(|conn| integrity::validate_session_history(conn, session))
        .unwrap();
    assert_eq!(problem, None, "{session:?}");
    // An open session keeps its slices too, up to its last event.
    let placed: i64 = db
        .with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT COALESCE(SUM(runtime_ms), 0) FROM play_slices WHERE session_id = ?1",
                [&session.id],
                |row| row.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(
        placed, session.runtime_ms,
        "every minute lands in a quarter hour"
    );
}

#[test]
fn phone_journal_matches_core() {
    // The event kinds the phone reads and the journal it writes.
    use crate::constants::{
        USAGE_FIRST_READ_MS, USAGE_JOURNAL_DIR, USAGE_JOURNAL_EXTENSION, USAGE_PACKAGES_FILE,
    };
    let kotlin = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("gen/android/app/src/main/java/org/vaultime/app");
    let history = std::fs::read_to_string(kotlin.join("UsageHistory.kt")).unwrap();
    let kinds_of = |name: &str| -> Vec<i32> {
        let start = history.find(&format!("val {name} = setOf(")).unwrap();
        let list = &history[start..];
        let list = &list[list.find('(').unwrap() + 1..list.find(')').unwrap()];
        list.split(',')
            .map(|kind| kind.trim().parse().unwrap())
            .collect()
    };
    let mut read = [kinds_of("APP_KINDS"), kinds_of("SYSTEM_KINDS")].concat();
    read.sort_unstable();
    let mut counted = STRETCH_KINDS.to_vec();
    counted.sort_unstable();
    assert_eq!(read, counted);

    let worker = std::fs::read_to_string(kotlin.join("JournalCopy.kt")).unwrap();
    for (name, value) in [
        ("JOURNAL_DIR", USAGE_JOURNAL_DIR),
        ("JOURNAL_EXTENSION", USAGE_JOURNAL_EXTENSION),
        ("PACKAGES_FILE", USAGE_PACKAGES_FILE),
    ] {
        assert!(
            worker.contains(&format!("const val {name} = \"{value}\"")),
            "{name} is {value} on both sides"
        );
    }
    let kept_days = USAGE_FIRST_READ_MS / (24 * 60 * MINUTE);
    assert!(
        worker.contains(&format!("const val KEPT_DAYS = {kept_days}L")),
        "the worker copies as far back as the first read goes"
    );
    // The clock the worker notes on each line, as a read takes it.
    let copied = std::fs::read_to_string(kotlin.join("CopiedUntil.kt")).unwrap();
    let line = RawUsageEvent {
        copied_in: Some(PhoneClock {
            boot: 4,
            started_ms: 7,
        }),
        ..resumed(1, GAME)
    };
    let written = serde_json::to_string(&line).unwrap();
    for (name, value) in [
        ("COPIED_IN", "copied_in"),
        ("BOOT", "boot"),
        ("STARTED_MS", "started_ms"),
    ] {
        assert!(copied.contains(&format!("const val {name} = \"{value}\"")));
        assert!(written.contains(&format!("\"{value}\":")), "{value}");
    }
    assert_eq!(
        serde_json::from_str::<RawUsageEvent>(&written).unwrap(),
        line
    );
    let clock = std::fs::read_to_string(kotlin.join("PhoneClock.kt")).unwrap();
    assert!(
        clock.contains(&format!(
            "const val CLOCK_SET_MS = {}L",
            crate::constants::USAGE_CLOCK_SET_MS
        )),
        "the worker follows the clock as a read does"
    );
}

#[test]
fn evening_is_one_active_session() {
    let (db, ids) = phone_with(&[GAME]);
    let history = [resumed(at(2), GAME), paused(at(41), GAME)];
    let read = read_at(&db, &history, 60);
    assert_eq!(
        read,
        UsageRead {
            sessions: 1,
            read_until_ms: Some(at(60)),
            waiting: vec![],
            clock_guess: None,
        }
    );

    let [session] = &all_sessions(&db)[..] else {
        panic!("one session");
    };
    assert_eq!(session.game_id, ids[0]);
    assert_eq!(session.device_id, PHONE);
    assert_eq!(session.started_at_wall, wall(2));
    assert_eq!(session.ended_at_wall.as_deref(), Some(wall(41).as_str()));
    assert_eq!(
        (session.runtime_ms, session.active_ms, session.idle_ms),
        (39 * MINUTE, 39 * MINUTE, 0)
    );
    assert_eq!(session.integrity_status, integrity::STATUS_LOCAL);
    assert_eq!(event_types(&db, &ids[0]), ["started", "ended"]);
    assert_sound(&db, session);

    let started = &events_of(&db, &ids[0])[0];
    let payload: serde_json::Value = serde_json::from_str(&started.payload_json).unwrap();
    assert_eq!(payload["source"], USAGE_SOURCE);
    assert_eq!(payload["package"], GAME);
    assert_eq!(payload["read_at_wall"], wall(60));
}

#[test]
fn pauses_count_nowhere() {
    // The screen off and a call that takes the front.
    let (db, ids) = phone_with(&[GAME]);
    let history = [
        resumed(at(2), GAME),
        screen_off(at(41)),
        paused(at(41), GAME),
        resumed(at(47), GAME),
        // A call takes the front for four minutes.
        paused(at(75), GAME),
        resumed(at(75), CHAT),
        paused(at(79), CHAT),
        resumed(at(79), GAME),
        paused(at(118), GAME),
    ];
    read_at(&db, &history, 130);

    let [session] = &all_sessions(&db)[..] else {
        panic!("one session");
    };
    assert_eq!(session.started_at_wall, wall(2));
    assert_eq!(session.ended_at_wall.as_deref(), Some(wall(118).as_str()));
    assert_eq!(session.runtime_ms, (39 + 28 + 39) * MINUTE);
    assert_eq!(
        event_types(&db, &ids[0]),
        [
            "started",
            "heartbeat",
            "tracking_gap",
            "heartbeat",
            "tracking_gap",
            "ended"
        ]
    );
    assert_sound(&db, session);
    // Nothing lands in the quarter hour of the screen off alone.
    let spans: Vec<(i64, i64)> = db
        .with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT span_start, span_end FROM play_spans WHERE session_id = ?1 ORDER BY span_start",
            )?;
            let rows = stmt
                .query_map([&session.id], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .unwrap();
    assert_eq!(
        spans,
        [(at(2), at(41)), (at(47), at(75)), (at(79), at(118))]
    );
}

#[test]
fn join_gap_splits_sessions() {
    // Just under the gap stays one session, at the gap makes two.
    let gap = USAGE_JOIN_GAP_MS / MINUTE;
    let (db, _) = phone_with(&[GAME]);
    let under = [
        resumed(at(0), GAME),
        paused(at(10), GAME),
        resumed(at(10) + USAGE_JOIN_GAP_MS - 1, GAME),
        paused(at(30 + gap), GAME),
    ];
    read_at(&db, &under, 120);
    assert_eq!(all_sessions(&db).len(), 1);

    let (db, _) = phone_with(&[GAME]);
    let at_gap = [
        resumed(at(0), GAME),
        paused(at(10), GAME),
        resumed(at(10 + gap), GAME),
        paused(at(30 + gap), GAME),
    ];
    read_at(&db, &at_gap, 120);
    let two = all_sessions(&db);
    assert_eq!(two.len(), 2);
    for session in &two {
        assert_sound(&db, session);
    }
}

#[test]
fn game_in_front_waits_whole() {
    let (db, ids) = phone_with(&[GAME]);
    let mut history = vec![
        resumed(at(0), GAME),
        paused(at(20), GAME),
        resumed(at(25), GAME),
    ];
    let first = read_at(&db, &history, 40);
    assert_eq!(
        first,
        UsageRead {
            sessions: 1,
            read_until_ms: Some(at(0)),
            // Held open: the stretch that ended and the one still open.
            waiting: vec![WaitingPlay {
                game_id: ids[0].clone(),
                from_ms: at(0),
                until_ms: at(40),
                in_front_ms: (20 + 15) * MINUTE,
            }],
            clock_guess: None,
        }
    );
    let [held] = &all_sessions(&db)[..] else {
        panic!("one session, held open");
    };
    assert_eq!(held.ended_at_wall, None);
    assert_eq!(held.runtime_ms, (20 + 15) * MINUTE);

    history.extend([paused(at(70), GAME)]);
    // The next read hands over the history from where the first stopped.
    let second = read_at(&db, &history, 90);
    assert_eq!(
        second,
        UsageRead {
            sessions: 1,
            read_until_ms: Some(at(90)),
            waiting: vec![],
            clock_guess: None,
        }
    );
    let [session] = &all_sessions(&db)[..] else {
        panic!("one session");
    };
    assert_eq!(session.runtime_ms, (20 + 45) * MINUTE);
    assert_eq!(
        event_types(&db, &ids[0]),
        ["started", "heartbeat", "tracking_gap", "heartbeat", "ended"]
    );
    assert_sound(&db, session);
}

#[test]
fn ended_session_waits_out_gap() {
    // It waits until nothing can join it.
    let (db, ids) = phone_with(&[GAME]);
    let history = [resumed(at(0), GAME), paused(at(30), GAME)];
    let soon = read_at(&db, &history, 35);
    assert_eq!(
        soon,
        UsageRead {
            sessions: 1,
            read_until_ms: Some(at(0)),
            waiting: vec![WaitingPlay {
                game_id: ids[0].clone(),
                from_ms: at(0),
                until_ms: at(30),
                in_front_ms: 30 * MINUTE,
            }],
            clock_guess: None,
        }
    );

    let later = read_at(&db, &history, 30 + USAGE_JOIN_GAP_MS / MINUTE);
    assert_eq!(later.sessions, 1);
    assert!(later.waiting.is_empty(), "ended, no longer held");
    let [session] = &all_sessions(&db)[..] else {
        panic!("the session held open, now ended");
    };
    assert_eq!(session.ended_at_wall.as_deref(), Some(wall(30).as_str()));
}

/// Every quarter hour's runtime of the sessions of `db`.
fn quarter_hours(db: &Database) -> Vec<(i64, i64)> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT slice_start, SUM(runtime_ms) FROM play_slices
                 GROUP BY slice_start ORDER BY slice_start",
        )?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })
    .unwrap()
}

#[test]
fn held_play_written_continued_ended() {
    let (db, ids) = phone_with(&[GAME]);
    // Played from 20:00 to 20:30 and read at 20:35, when the game could
    // still come back.
    let mut history = vec![resumed(at(0), GAME), paused(at(30), GAME)];
    assert_eq!(read_at(&db, &history, 35).sessions, 1);
    let [held] = &all_sessions(&db)[..] else {
        panic!("one session, held open");
    };
    assert_eq!(
        (held.ended_at_wall.clone(), held.runtime_ms),
        (None, 30 * MINUTE)
    );
    assert_eq!(event_types(&db, &ids[0]), ["started", "heartbeat"]);
    assert_sound(&db, held);
    let mut shown = all_sessions(&db);
    sessions::show_running_elsewhere(&db, PHONE, &mut shown).unwrap();
    assert_eq!(shown[0].ended_at_wall.as_deref(), Some(wall(30).as_str()));
    let week = crate::playtime::journal::journal_week(
        &db,
        &crate::tracking::live::LiveSessions::default(),
        &chrono::Utc,
        chrono::NaiveDate::from_ymd_opt(2026, 11, 30).unwrap(),
        at(35),
    )
    .unwrap();
    let parts: Vec<(i64, i64, bool)> = week
        .days
        .iter()
        .flat_map(|day| &day.parts)
        .map(|part| (part.start_ms, part.end_ms, part.open_end))
        .collect();
    assert_eq!(
        parts,
        [(at(0), at(30), false)],
        "drawn up to where it is counted, never up to now"
    );
    assert!(
        shown[0].held_on.is_some(),
        "shown up to where it is counted"
    );
    assert_eq!(shown[0].still_running_on, None);
    assert!(
        sessions::get_active_sessions(&db, PHONE)
            .unwrap()
            .is_empty(),
        "no live view counts it as running"
    );

    // Back at 20:38 and still in front at the read at 20:50.
    history.push(resumed(at(38), GAME));
    let read = read_at(&db, &history, 50);
    assert_eq!(read.sessions, 1);
    assert_eq!(read.read_until_ms, Some(at(0)));
    let [held] = &all_sessions(&db)[..] else {
        panic!("still one session");
    };
    assert_eq!(
        (held.ended_at_wall.clone(), held.runtime_ms),
        (None, 42 * MINUTE)
    );
    assert_sound(&db, held);

    // Left at 21:10 and read at 21:25, which ends it.
    history.push(paused(at(70), GAME));
    let read = read_at(&db, &history, 85);
    assert_eq!((read.sessions, read.waiting.clone()), (1, vec![]));
    let [ended] = all_sessions(&db).try_into().unwrap();
    assert_sound(&db, &ended);
    assert_eq!(
        event_types(&db, &ids[0]),
        ["started", "heartbeat", "tracking_gap", "heartbeat", "ended"]
    );
    assert_eq!(read_at(&db, &history, 100).sessions, 0, "nothing twice");

    // The same evening read once it was over.
    let (whole, _) = phone_with(&[GAME]);
    assert_eq!(read_at(&whole, &history, 85).sessions, 1);
    let [once] = all_sessions(&whole).try_into().unwrap();
    let totals = |session: &Session| {
        (
            session.started_at_wall.clone(),
            session.ended_at_wall.clone(),
            session.runtime_ms,
            session.active_ms,
            session.idle_ms,
            session.elapsed_monotonic_ms,
        )
    };
    assert_eq!(totals(&ended), totals(&once));
    assert_eq!(totals(&ended).2, (30 + 32) * MINUTE);
    assert_eq!(quarter_hours(&db), quarter_hours(&whole));
}

/// A phone that held play from 20:00 to 20:30 open at 20:35 and backed up
/// then, with that backup.
fn phone_holding_play_backed_up() -> (crate::backup::testing::Pc, std::path::PathBuf) {
    let phone = crate::backup::testing::Pc::phone(PHONE);
    phone.pick(GAME);
    let evening = [resumed(at(0), GAME), paused(at(30), GAME)];
    assert_eq!(phone.read_usage(&evening, at(35)).sessions, 1);
    let backup = phone.back_up();
    (phone, backup)
}

fn restore_own(phone: &crate::backup::testing::Pc, backup: &std::path::Path) {
    phone.act();
    crate::backup::import_local_backup(&phone.db, &phone.assets, &phone.context, backup, false)
        .unwrap();
}

#[test]
fn hand_play_after_left_open() {
    // A read session that a restore left open.
    let (phone, backup) = phone_holding_play_backed_up();
    restore_own(&phone, &backup);
    let [held] = all_sessions(&phone.db).try_into().unwrap();
    let add = |minutes: i64| {
        phone.act();
        corrections::add_manual_session_here(
            &phone.db,
            &held.game_id,
            &wall(minutes),
            10 * MINUTE,
            "Train",
            None,
        )
    };
    // The session the restore left open ends at 20:30 for good.
    assert!(add(10).is_err());
    assert!(add(40).is_ok());
}

fn shown(phone: &crate::backup::testing::Pc) -> Vec<Session> {
    phone.act();
    let mut shown = all_sessions(&phone.db);
    sessions::show_running_elsewhere(&phone.db, PHONE, &mut shown).unwrap();
    shown
}

#[test]
fn restore_leaves_held_play() {
    let (phone, backup) = phone_holding_play_backed_up();
    // The game came back at 20:38, and a read at 20:50 went on with the
    // session, which another device may keep.
    let later = [
        resumed(at(0), GAME),
        paused(at(30), GAME),
        resumed(at(38), GAME),
    ];
    assert_eq!(phone.read_usage(&later, at(50)).sessions, 1);
    restore_own(&phone, &backup);
    let [held] = all_sessions(&phone.db).try_into().unwrap();
    assert_eq!(held.ended_at_wall, None, "never closed as Recovered");
    assert_eq!(phone.status(&held.id), integrity::STATUS_LOCAL);
    let restored = phone.events(&held.id);

    // No read ends it or adds to it, so a longer copy elsewhere stays one
    // that only goes on from it, though the game never came back.
    let evening = [resumed(at(0), GAME), paused(at(30), GAME)];
    for minutes in [50, 200] {
        let read = phone.read_usage(&evening, at(minutes));
        assert_eq!((read.sessions, read.waiting), (0, vec![]));
        assert_eq!(phone.events(&held.id), restored);
    }
    let [left] = shown(&phone).try_into().unwrap();
    assert_eq!(left.ended_at_wall.as_deref(), Some(wall(30).as_str()));
    assert_eq!(
        (left.held_on, left.left_open_on.as_deref()),
        (None, Some(PHONE))
    );
    assert_eq!(phone.status(&held.id), integrity::STATUS_LOCAL);
}

#[test]
fn restored_held_play_gets_follower() {
    let (phone, backup) = phone_holding_play_backed_up();
    restore_own(&phone, &backup);
    let [held] = all_sessions(&phone.db).try_into().unwrap();
    let restored = phone.events(&held.id);

    // Back at 20:38 until 21:10, read at 21:25: the play after the session
    // the restore brought back counts as a session of its own.
    let history = [
        resumed(at(0), GAME),
        paused(at(30), GAME),
        resumed(at(38), GAME),
        paused(at(70), GAME),
    ];
    assert_eq!(phone.read_usage(&history, at(85)).sessions, 1);
    assert_eq!(phone.events(&held.id), restored);
    let all = all_sessions(&phone.db);
    let left = all.iter().find(|session| session.id == held.id).unwrap();
    let rest = all.iter().find(|session| session.id != held.id).unwrap();
    assert_eq!(left.ended_at_wall, None);
    assert_eq!(rest.started_at_wall, wall(38));
    assert_eq!(rest.ended_at_wall.as_deref(), Some(wall(70).as_str()));
    assert_eq!(left.runtime_ms + rest.runtime_ms, (30 + 32) * MINUTE);
    for session in &all {
        assert_sound(&phone.db, session);
    }
    assert_eq!(
        phone.read_usage(&history, at(100)).sessions,
        0,
        "nothing twice"
    );
    assert_eq!(all_sessions(&phone.db).len(), 2);
}

/// The phone of `phone_holding_play_backed_up` after it restored its backup,
/// with the session the restore left open, held from 20:00 to 20:30.
fn left_open_after_restore() -> (crate::backup::testing::Pc, Session) {
    let (phone, backup) = phone_holding_play_backed_up();
    restore_own(&phone, &backup);
    let [left] = all_sessions(&phone.db).try_into().unwrap();
    (phone, left)
}

/// The copies of phone play on `db` folded as the list of every session at
/// `at(60)` folds them, see `journal::fold_listed`.
fn listed_folds(db: &Database) -> crate::playtime::journal::Folded {
    let mut listed = all_sessions(db);
    let live = crate::tracking::live::LiveSessions::default();
    crate::playtime::totals::as_shown(db, &live, &mut listed, at(60)).unwrap();
    db.with_conn(|conn| crate::playtime::journal::fold_listed(conn, &listed))
        .unwrap()
}

/// The first event of `session_id`, its start, as JSON.
fn start_of(db: &Database, session_id: &str) -> serde_json::Value {
    let events = db
        .with_conn(|conn| integrity::load_session_events(conn, session_id))
        .unwrap();
    serde_json::from_str(&events[0].payload_json).unwrap()
}

#[test]
fn left_open_correction_writes_copy() {
    let (phone, left) = left_open_after_restore();
    let restored = phone.events(&left.id);
    phone.act();
    let preview = corrections::preview_trim(&phone.db, &left.id, &wall(12), None).unwrap();
    assert_eq!(preview.runtime_ms, 12 * MINUTE);
    let copy = corrections::trim_session(&phone.db, &left.id, &wall(12), "Put it down").unwrap();
    assert_ne!(copy.id, left.id);
    assert_eq!(copy.runtime_ms, 12 * MINUTE);
    assert_eq!(copy.ended_at_wall.as_deref(), Some(wall(12).as_str()));
    assert_eq!(copy.integrity_status, integrity::STATUS_EDITED);
    // The session the restore brought back stays as it was, and yields.
    assert_eq!(phone.events(&left.id), restored);
    let start = start_of(&phone.db, &copy.id);
    assert_eq!(start[CORRECTS_FIELD], left.id.as_str());
    assert_eq!(start["package"], GAME);
    let all = all_sessions(&phone.db);
    assert_eq!(all.len(), 2);
    for session in &all {
        let problem = phone
            .db
            .with_conn(|conn| integrity::validate_session_history(conn, session))
            .unwrap();
        assert_eq!(problem, None, "{session:?}");
    }
    assert_sound(&phone.db, &copy);
    assert_eq!(counted_at(&phone.db, &left.id, 60), 0);
    assert_eq!(counted_at(&phone.db, &copy.id, 60), 12 * MINUTE);

    // Its line folds into the copy's, which names it as corrected, in the
    // list and in the week, and a second correction takes more out of the
    // copy, never time back.
    let folded = listed_folds(&phone.db);
    let lines = BTreeMap::from([(copy.id.clone(), vec![left.id.clone()])]);
    let corrects = BTreeMap::from([(copy.id.clone(), left.id.clone())]);
    assert_eq!((&folded.lines, &folded.corrects), (&lines, &corrects));
    let week = crate::playtime::journal::journal_week(
        &phone.db,
        &crate::tracking::live::LiveSessions::default(),
        &chrono::Utc,
        chrono::DateTime::from_timestamp_millis(at(0))
            .unwrap()
            .date_naive(),
        at(60),
    )
    .unwrap();
    assert_eq!((week.copies, week.corrects), (lines, corrects));
    assert!(corrections::trim_session(&phone.db, &left.id, &wall(20), "Later").is_err());
    let again = corrections::trim_session(&phone.db, &left.id, &wall(5), "Earlier").unwrap();
    assert_eq!(
        (again.id.as_str(), again.runtime_ms),
        (copy.id.as_str(), 5 * MINUTE)
    );
    let discarded = corrections::discard_session(&phone.db, &left.id, "No play").unwrap();
    assert_eq!((discarded.id, discarded.runtime_ms), (copy.id, 0));
    assert_eq!(all_sessions(&phone.db).len(), 2);
}

#[test]
fn month_counts_copies_once() {
    // The copy a correction wrote of play a restore left open.
    let (phone, left) = left_open_after_restore();
    phone.act();
    corrections::trim_session(&phone.db, &left.id, &wall(12), "Put it down").unwrap();
    let today = chrono::DateTime::from_timestamp_millis(at(60))
        .unwrap()
        .date_naive();
    let month = crate::playtime::summaries::month_play(
        &phone.db,
        &crate::tracking::live::LiveSessions::default(),
        &chrono::Utc,
        (2026, 11),
        today,
        at(60),
    )
    .unwrap();
    assert_eq!(month.play.played_ms, 12 * MINUTE);
    assert_eq!((month.play.sessions_count, month.play.days_played), (1, 1));
    assert_eq!(month.top_game_hours[20], 12 * MINUTE);
}

#[test]
fn read_after_copy_writes_later() {
    // Corrected before the read that finds the play after it.
    let (phone, left) = left_open_after_restore();
    phone.act();
    let copy = corrections::trim_session(&phone.db, &left.id, &wall(12), "Put it down").unwrap();
    let history = [
        resumed(at(0), GAME),
        paused(at(30), GAME),
        resumed(at(38), GAME),
        paused(at(70), GAME),
    ];
    assert_eq!(phone.read_usage(&history, at(85)).sessions, 1);
    let all = all_sessions(&phone.db);
    let later = all
        .iter()
        .find(|session| session.id != left.id && session.id != copy.id)
        .unwrap();
    assert_eq!(later.started_at_wall, wall(38));
    assert_eq!(later.ended_at_wall.as_deref(), Some(wall(70).as_str()));
    assert_sound(&phone.db, later);
    for (id, counted) in [(&left.id, 0), (&copy.id, 12), (&later.id, 32)] {
        assert_eq!(counted_at(&phone.db, id, 100), counted * MINUTE);
    }
    assert_eq!(
        phone.read_usage(&history, at(100)).sessions,
        0,
        "nothing twice"
    );
    assert_eq!(all_sessions(&phone.db).len(), 3);
}

#[test]
fn failing_copy_folds_into_left() {
    // The copy changed outside Vaultime, so the session it corrects ranks
    // above it and holds the line.
    let (phone, left) = left_open_after_restore();
    phone.act();
    let copy = corrections::trim_session(&phone.db, &left.id, &wall(12), "Put it down").unwrap();
    phone
        .db
        .with_conn(|conn| {
            Ok(conn.execute(
                "UPDATE sessions SET runtime_ms = runtime_ms + 1 WHERE id = ?1",
                [&copy.id],
            )?)
        })
        .unwrap();
    crate::playtime::slices::notice_outside_writes(&phone.db).unwrap();
    assert!(crate::playtime::slices::ensure_current(&phone.db).unwrap() > 0);
    let folded = listed_folds(&phone.db);
    assert_eq!(
        folded.lines,
        BTreeMap::from([(left.id.clone(), vec![copy.id.clone()])])
    );
    assert_eq!(folded.corrects, BTreeMap::from([(copy.id, left.id)]));
}

#[test]
fn all_taken_out_folds_into_copy() {
    // The copy counts nothing, and the session it corrects yields it all.
    let (phone, left) = left_open_after_restore();
    phone.act();
    let copy = corrections::discard_session(&phone.db, &left.id, "No play").unwrap();
    assert_ne!(copy.id, left.id);
    let listed: BTreeMap<String, (i64, i64)> = {
        let mut listed = all_sessions(&phone.db);
        let live = crate::tracking::live::LiveSessions::default();
        crate::playtime::totals::as_shown(&phone.db, &live, &mut listed, at(60)).unwrap();
        listed
            .into_iter()
            .map(|each| (each.id, (each.counted_runtime_ms, each.copy_overlap_ms)))
            .collect()
    };
    assert_eq!(listed[&copy.id], (0, 0));
    assert_eq!(listed[&left.id], (0, 30 * MINUTE));
    // No copy that counts holds it, so it folds into the copy's line, in
    // the list and in the week, which shows that line.
    let folded = listed_folds(&phone.db);
    let lines = BTreeMap::from([(copy.id.clone(), vec![left.id.clone()])]);
    assert_eq!(folded.lines, lines);
    assert!(folded.unshown.is_empty());
    let corrects = BTreeMap::from([(copy.id.clone(), left.id.clone())]);
    assert_eq!(folded.corrects, corrects);
    let week = crate::playtime::journal::journal_week(
        &phone.db,
        &crate::tracking::live::LiveSessions::default(),
        &chrono::Utc,
        chrono::DateTime::from_timestamp_millis(at(0))
            .unwrap()
            .date_naive(),
        at(60),
    )
    .unwrap();
    assert_eq!(week.copies, lines);
    let shown: Vec<&String> = week.days.iter().flat_map(|day| &day.session_ids).collect();
    assert_eq!(shown, [&copy.id]);
}

#[test]
fn two_corrections_pair_with_read() {
    // The phone corrects, restores a backup from before and corrects anew,
    // and a PC merges both of its backups.
    let (phone, left) = left_open_after_restore();
    let open = phone.back_up();
    phone.act();
    let earlier = corrections::trim_session(&phone.db, &left.id, &wall(20), "Earlier").unwrap();
    let desktop = crate::backup::testing::Pc::new("desktop");
    desktop.merge(&phone.back_up(), &[]);
    restore_own(&phone, &open);
    phone.act();
    let later = corrections::trim_session(&phone.db, &left.id, &wall(12), "Later").unwrap();
    desktop.merge(&phone.back_up(), &[]);
    desktop.act();
    // One line holds the other two, and each correction names the read.
    let folded = listed_folds(&desktop.db);
    let [(line, copies)]: [_; 1] = folded
        .lines
        .into_iter()
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let mut shown: Vec<String> = copies.into_iter().chain([line]).collect();
    shown.sort();
    let mut all = [&earlier.id, &later.id, &left.id].map(String::clone);
    all.sort();
    assert_eq!(shown, all);
    assert_eq!(
        folded.corrects,
        BTreeMap::from([(earlier.id, left.id.clone()), (later.id, left.id)])
    );
}

#[test]
fn held_session_refuses_correction() {
    // The phone's read still holds it, as its game may come back.
    let (db, _) = phone_with(&[GAME]);
    assert_eq!(read_at(&db, &[resumed(at(0), GAME)], 20).sessions, 1);
    let [held] = all_sessions(&db).try_into().unwrap();
    for refused in [
        corrections::trim_session(&db, &held.id, &wall(10), "Put it down"),
        corrections::discard_session(&db, &held.id, "No play"),
    ] {
        let message = refused.unwrap_err().to_string();
        assert!(message.contains("once the game stays away"), "{message}");
    }
    assert!(corrections::preview_trim(&db, &held.id, &wall(10), None).is_err());
    assert_eq!(all_sessions(&db).len(), 1);
}

#[test]
fn failing_left_session_not_copied() {
    let (phone, left) = left_open_after_restore();
    phone
        .db
        .with_conn(|conn| {
            Ok(conn.execute(
                "UPDATE sessions SET runtime_ms = runtime_ms + 1 WHERE id = ?1",
                [&left.id],
            )?)
        })
        .unwrap();
    phone.act();
    assert!(corrections::discard_session(&phone.db, &left.id, "No play").is_err());
    assert_eq!(all_sessions(&phone.db).len(), 1);
}

#[test]
fn copy_frees_corrected_time() {
    // As every corrected session frees the time a correction took out.
    let (phone, left) = left_open_after_restore();
    let add = |minutes: i64, length: i64| {
        phone.act();
        corrections::add_manual_session_here(
            &phone.db,
            &left.game_id,
            &wall(minutes),
            length * MINUTE,
            "Train",
            None,
        )
    };
    phone.act();
    corrections::trim_session(&phone.db, &left.id, &wall(12), "Put it down").unwrap();
    // The copy keeps 20:00 to 20:12.
    assert!(add(5, 5).is_err());
    let added = add(15, 10).unwrap();
    assert_eq!(counted_at(&phone.db, &added.id, 60), 10 * MINUTE);
    phone.act();
    corrections::discard_session(&phone.db, &left.id, "No play").unwrap();
    assert!(add(0, 10).is_ok());
}

#[test]
fn failing_copy_refuses_correction() {
    // The copy fails its check here only, as after a break of the ledger.
    let (phone, left) = left_open_after_restore();
    phone.act();
    let copy = corrections::trim_session(&phone.db, &left.id, &wall(12), "Put it down").unwrap();
    phone
        .db
        .with_conn(|conn| {
            Ok(conn.execute(
                "UPDATE sessions SET runtime_ms = runtime_ms + 1 WHERE id = ?1",
                [&copy.id],
            )?)
        })
        .unwrap();
    phone.act();
    for refused in [
        corrections::trim_session(&phone.db, &left.id, &wall(20), "Later"),
        corrections::discard_session(&phone.db, &left.id, "No play"),
    ] {
        let message = refused.unwrap_err().to_string();
        assert!(message.contains("fails its check here"), "{message}");
    }
    assert!(corrections::preview_trim(&phone.db, &left.id, &wall(20), None).is_err());
    assert_eq!(all_sessions(&phone.db).len(), 2, "no second copy");
}

#[test]
fn held_play_without_history_ends() {
    let (db, ids) = phone_with(&[GAME]);
    assert_eq!(read_at(&db, &[resumed(at(0), GAME)], 20).sessions, 1);
    // A read before the gap passed keeps it open, one after ends it, though
    // the history no longer holds it, as after a restore weeks later.
    let soon = read_at(&db, &[], 25);
    assert_eq!(soon.sessions, 0);
    assert_eq!(soon.read_until_ms, Some(at(0)));
    assert_eq!(soon.waiting.len(), 1);
    let later = read_at(&db, &[], 20 + USAGE_JOIN_GAP_MS / MINUTE);
    assert_eq!(later.sessions, 1);
    let [ended] = all_sessions(&db).try_into().unwrap();
    assert_eq!(ended.game_id, ids[0]);
    assert_eq!(ended.ended_at_wall.as_deref(), Some(wall(20).as_str()));
    assert_eq!(ended.runtime_ms, 20 * MINUTE);
    assert_sound(&db, &ended);
}

#[test]
fn rereading_days_writes_nothing_twice() {
    let (db, ids) = phone_with(&[GAME, PUZZLE]);
    let history = [
        resumed(at(0), GAME),
        paused(at(30), GAME),
        resumed(at(40), PUZZLE),
        paused(at(60), PUZZLE),
        // Still in front at the first read.
        resumed(at(100), GAME),
    ];
    read_at(&db, &history, 110);
    assert_eq!(
        all_sessions(&db).len(),
        3,
        "the game's first session, the puzzle and the game held open"
    );
    let read_until = read_until(&db).unwrap();
    assert_eq!(read_until, Some(at(100)));

    // As after a restore of an older backup, or a journal and the live
    // history both holding the same events.
    settings::set_setting(&db, USAGE_READ_UNTIL_SETTING, &at(0).to_string()).unwrap();
    let mut twice = history.to_vec();
    twice.extend(history.iter().cloned());
    twice.push(paused(at(120), GAME));
    let again = read_at(&db, &twice, 200);
    assert_eq!(again.sessions, 1, "only the session held open, now ended");
    let all = all_sessions(&db);
    assert_eq!(all.len(), 3);
    assert_eq!(
        all.iter()
            .filter(|session| session.game_id == ids[0])
            .count(),
        2
    );
    for session in &all {
        assert_sound(&db, session);
    }
}

#[test]
fn hand_session_blocks_no_reads() {
    // A session the player added over play the phone read.
    let (db, ids) = phone_with(&[GAME]);
    corrections::add_manual_session(
        &db,
        &ids[0],
        PHONE,
        &wall(10),
        10 * MINUTE,
        "On the bus",
        None,
    )
    .unwrap();
    let read = read_at(&db, &[resumed(at(0), GAME), paused(at(30), GAME)], 60);
    assert_eq!(
        read.sessions, 1,
        "the play read beside the session added by hand"
    );
    assert_eq!(all_sessions(&db).len(), 2);
}

#[test]
fn trimmed_read_stays_trimmed() {
    // A read session shortened by hand, and a later read over it.
    let (db, ids) = phone_with(&[GAME]);
    let history = [
        resumed(at(0), GAME),
        paused(at(50), GAME),
        resumed(at(58), GAME),
        paused(at(60), GAME),
    ];
    read_at(&db, &history, 80);
    let [session] = all_sessions(&db).try_into().unwrap();
    assert_eq!(session.runtime_ms, 52 * MINUTE);
    corrections::trim_session(&db, &session.id, &wall(30), "Left it in front").unwrap();
    // A later read that starts after the trimmed end meets the last stretch alone.
    let margin = USAGE_REREAD_MARGIN_MS / MINUTE;
    settings::set_setting(&db, USAGE_READ_UNTIL_SETTING, &at(52 + margin).to_string()).unwrap();
    let again = read_at(&db, &history, 90 + margin);
    assert_eq!(again.sessions, 0);
    let [trimmed] = all_sessions(&db).try_into().unwrap();
    assert_eq!(trimmed.game_id, ids[0]);
    assert_eq!(trimmed.runtime_ms, 30 * MINUTE);
}

#[test]
fn only_this_phones_games_count() {
    let (db, _) = phone_with(&[GAME]);
    let other = add_game(&db, PUZZLE);
    db.with_conn(|conn| {
        Ok(conn.execute(
            "UPDATE games SET origin_device_id = 'another-phone' WHERE id = ?1",
            [&other],
        )?)
    })
    .unwrap();
    let history = [
        resumed(at(0), CHAT),
        paused(at(10), CHAT),
        resumed(at(10), PUZZLE),
        paused(at(20), PUZZLE),
    ];
    read_at(&db, &history, 60);
    assert!(all_sessions(&db).is_empty());
}

#[test]
fn first_picks_bring_earlier_history() {
    // A read before any game is picked moves nothing.
    let (db, _) = phone_with(&[]);
    let history = [resumed(at(0), GAME), paused(at(20), GAME)];
    let nothing = read_at(&db, &history, 60);
    assert_eq!(
        nothing,
        UsageRead {
            sessions: 0,
            read_until_ms: None,
            waiting: vec![],
            clock_guess: None,
        }
    );
    assert_eq!(
        read_until(&db).unwrap(),
        None,
        "a read without games moves nothing"
    );

    let id = add_game(&db, GAME);
    let history = [
        resumed(at(0), GAME),
        paused(at(20), GAME),
        resumed(at(70), GAME),
        paused(at(90), GAME),
    ];
    read_at(&db, &history, 120);
    let all = all_sessions(&db);
    assert_eq!(all.len(), 2);
    assert!(all.iter().all(|session| session.game_id == id));
}

#[test]
fn later_pick_reads_kept_history() {
    use crate::constants::USAGE_FIRST_READ_MS;
    let margin = USAGE_REREAD_MARGIN_MS / MINUTE;
    let (db, ids) = phone_with(&[GAME]);
    let earlier = [
        resumed(at(0), PUZZLE),
        paused(at(20), PUZZLE),
        resumed(at(30), GAME),
        paused(at(40), GAME),
    ];
    assert_eq!(read_at(&db, &earlier, 60 + margin).sessions, 1);
    assert_eq!(read_until(&db).unwrap(), Some(at(60 + margin)));

    // The puzzle picked a day later reads back as far as Android keeps the
    // history, the game from where the last read stopped.
    let id = add_game(&db, PUZZLE);
    let later = 24 * 60 + 60 + margin;
    let start = read_start(&db, None, &NO_LOG, at(later)).unwrap();
    assert_eq!(start.from_ms, at(60));
    assert_eq!(start.fetch_from_ms(), at(later) - USAGE_FIRST_READ_MS);
    let mut history = earlier.to_vec();
    history.extend([
        resumed(at(later - 50), PUZZLE),
        paused(at(later - 30), PUZZLE),
    ]);
    assert_eq!(read_at(&db, &history, later).sessions, 2);
    let mut puzzle: Vec<String> = all_sessions(&db)
        .into_iter()
        .filter(|session| session.game_id == id)
        .map(|session| session.started_at_wall)
        .collect();
    puzzle.sort();
    assert_eq!(puzzle, [wall(0), wall(later - 50)]);
    assert_eq!(
        all_sessions(&db)
            .iter()
            .filter(|session| session.game_id == ids[0])
            .count(),
        1,
        "the game read before is not read again"
    );

    // Read since, it starts from the place like every game.
    assert_eq!(
        read_start(&db, None, &NO_LOG, at(later + 60))
            .unwrap()
            .fetch_from_ms(),
        at(later) - USAGE_REREAD_MARGIN_MS
    );
}

#[test]
fn pick_during_fetch_read_next() {
    let (db, _) = phone_with(&[GAME]);
    read_at(&db, &[], 60);
    let fetched = read_start(&db, None, &NO_LOG, at(120)).unwrap();
    add_game(&db, PUZZLE);
    let history = [resumed(at(0), PUZZLE), paused(at(20), PUZZLE)];
    // The history fetched lacks the puzzle, so the read writes nothing.
    let stale = read(&db, PHONE, fetched, None, &[], at(120)).unwrap();
    assert_eq!(stale.sessions, 0);
    assert_eq!(read_at(&db, &history, 130).sessions, 1);
}

#[test]
fn history_outside_read_left_alone() {
    // History before the last read and after now.
    let margin = USAGE_REREAD_MARGIN_MS / MINUTE;
    let (db, _) = phone_with(&[GAME]);
    settings::set_setting(&db, USAGE_READ_UNTIL_SETTING, &at(50 + margin).to_string()).unwrap();
    let history = [
        // Read before, more than the margin before the last read stopped.
        resumed(at(0), GAME),
        paused(at(40), GAME),
        // Recorded after the moment of this read, as by a clock that moved.
        resumed(at(200 + margin), GAME),
        paused(at(230 + margin), GAME),
    ];
    let read = read_at(&db, &history, 120 + margin);
    assert_eq!(
        read,
        UsageRead {
            sessions: 0,
            read_until_ms: Some(at(120 + margin)),
            waiting: vec![],
            clock_guess: None,
        }
    );
    assert!(all_sessions(&db).is_empty());
}

#[test]
fn set_back_keeps_waiting_play() {
    const SECOND: i64 = 1_000;
    let (db, ids) = phone_with(&[GAME]);
    // Played from 20:00 to 20:30 and read at 20:35, while it could still join.
    let first = read_at(&db, &[resumed(at(0), GAME), paused(at(30), GAME)], 35);
    assert_eq!(first.read_until_ms, Some(at(0)));

    // The network sets the clock back three seconds, and Android moves its
    // stored history with it, so the start lies before where the read waits.
    let moved = [
        resumed(at(0) - 3 * SECOND, GAME),
        paused(at(30) - 3 * SECOND, GAME),
    ];
    let later = read_at(&db, &moved, 41);
    assert_eq!(later.sessions, 1);
    let [session] = &all_sessions(&db)[..] else {
        panic!("one session");
    };
    assert_eq!(session.game_id, ids[0]);
    assert_eq!(session.runtime_ms, 30 * MINUTE);
    assert_eq!(read_until(&db).unwrap(), Some(at(41)));

    // Moved once more and read again within the margin, it is not written
    // twice.
    let again = [
        resumed(at(0) - 5 * SECOND, GAME),
        paused(at(30) - 5 * SECOND, GAME),
    ];
    assert_eq!(read_at(&db, &again, 60).sessions, 0);
    assert_eq!(all_sessions(&db).len(), 1);
}

#[test]
fn ahead_clock_leaves_nothing_unread() {
    let (db, ids) = phone_with(&[GAME]);
    // A read while the clock was set a week ahead.
    read_at(&db, &[], 7 * 24 * 60);
    assert_eq!(read_until(&db).unwrap(), Some(at(7 * 24 * 60)));

    let history = [resumed(at(0), GAME), paused(at(30), GAME)];
    let back = read_at(&db, &history, 60);
    assert_eq!(
        back,
        UsageRead {
            sessions: 1,
            read_until_ms: Some(at(60)),
            waiting: vec![],
            clock_guess: None,
        }
    );
    let [session] = &all_sessions(&db)[..] else {
        panic!("one session");
    };
    assert_eq!(session.game_id, ids[0]);
}

#[test]
fn reboot_ends_where_record_ends() {
    let (db, _) = phone_with(&[GAME]);
    let history = [
        resumed(at(0), GAME),
        resumed_activity(at(25), GAME, "Battle"),
        startup(at(80)),
    ];
    read_at(&db, &history, 120);
    let [session] = &all_sessions(&db)[..] else {
        panic!("one session");
    };
    assert_eq!(session.runtime_ms, 25 * MINUTE);
    assert_sound(&db, session);
}

#[test]
fn restart_ends_session_before_log() {
    // A phone that keeps no clock log yet restarted at 20:22, between play
    // from 20:00 to 20:20 and from 20:25 to 20:40.
    let (db, _) = phone_with(&[GAME]);
    let history = [
        resumed(at(0), GAME),
        paused(at(20), GAME),
        startup(at(22)),
        resumed(at(25), GAME),
        paused(at(40), GAME),
    ];
    assert_eq!(read_at(&db, &history, 60).sessions, 2);
    let ends: Vec<(String, Option<String>)> = all_sessions(&db)
        .into_iter()
        .map(|session| (session.started_at_wall, session.ended_at_wall))
        .collect();
    assert_eq!(
        ends,
        [(wall(0), Some(wall(20))), (wall(25), Some(wall(40)))]
    );

    // Play a read held open goes on in a session of its own after one.
    let (db, _) = phone_with(&[GAME]);
    assert_eq!(read_at(&db, &[resumed(at(0), GAME)], 20).sessions, 1);
    let later = [
        resumed(at(0), GAME),
        startup(at(22)),
        resumed(at(25), GAME),
        paused(at(40), GAME),
    ];
    read_at(&db, &later, 60);
    let ends: Vec<(String, Option<String>)> = all_sessions(&db)
        .into_iter()
        .map(|session| (session.started_at_wall, session.ended_at_wall))
        .collect();
    assert_eq!(
        ends,
        [(wall(0), Some(wall(20))), (wall(25), Some(wall(40)))]
    );
    for session in all_sessions(&db) {
        assert_sound(&db, &session);
    }
}

#[test]
fn midnight_play_is_one_session() {
    let (db, _) = phone_with(&[GAME]);
    // 23:30 to 00:40 in UTC, and in every other zone some hour.
    let history = [resumed(at(210), GAME), paused(at(280), GAME)];
    read_at(&db, &history, 300);
    let [session] = &all_sessions(&db)[..] else {
        panic!("one session");
    };
    assert_eq!(session.runtime_ms, 70 * MINUTE);
    assert_sound(&db, session);
}

#[test]
fn stale_read_writes_nothing() {
    // Its place moved since its events were fetched.
    let (db, ids) = phone_with(&[GAME]);
    read_at(&db, &[], -60);
    assert_eq!(read_until(&db).unwrap(), Some(at(-60)));
    let fetched = read_start(&db, None, &NO_LOG, at(0)).unwrap();
    let history = [resumed(at(-90), GAME), paused(at(-70), GAME)];

    // A restore dropped the place while the events were on their way, so
    // they leave out the play the restored history lacks.
    drop_read_until(&db);
    let late = read(&db, PHONE, fetched.clone(), None, &history[1..], at(0)).unwrap();
    assert_eq!(
        late,
        UsageRead {
            sessions: 0,
            read_until_ms: None,
            waiting: vec![],
            clock_guess: None,
        }
    );
    assert!(all_sessions(&db).is_empty());
    assert_eq!(read_until(&db).unwrap(), None);

    // The next read starts over and finds it.
    assert_eq!(read_at(&db, &history, 0).sessions, 1);
    assert_eq!(all_sessions(&db)[0].game_id, ids[0]);

    // Another read that moved the place on first leaves it where it put it.
    let moved = read_until(&db).unwrap();
    let stale = read(&db, PHONE, fetched, None, &history, at(10)).unwrap();
    assert_eq!(stale.sessions, 0);
    assert_eq!(stale.read_until_ms, moved);
    assert_eq!(read_until(&db).unwrap(), moved);
}

/// Drops where the last read stopped, as a restore does.
fn drop_read_until(db: &Database) {
    db.with_conn(|conn| {
        conn.execute(
            "DELETE FROM settings WHERE key = ?1",
            [USAGE_READ_UNTIL_SETTING],
        )?;
        Ok(())
    })
    .unwrap();
}

#[test]
fn reinstall_skips_earlier_play() {
    const EARLIER: &str = "earlier-install";
    const OTHER: &str = "other-phone";
    let (db, _) = phone_with(&[GAME]);
    // The earlier install on this phone went by another name, and another
    // phone of the same model by this one's.
    for (device, name, phone) in [
        (PHONE, "Google Pixel 8", PIXEL_ID),
        (EARLIER, "My phone", PIXEL_ID),
        (OTHER, "Google Pixel 8", "another-phone-id"),
    ] {
        devices::ensure_device(&db, device, "android", "0.8.0").unwrap();
        devices::rename_device(&db, device, name).unwrap();
        devices::note_phone_id(&db, device, phone).unwrap();
    }
    // The earlier install read the game from 20:00 to 20:40, and its backup
    // came here with its game and that session.
    let earlier = [resumed(at(0), GAME), paused(at(40), GAME)];
    assert_eq!(read_as(&db, EARLIER, &earlier, 60).sessions, 1);
    // The other phone played it later, which keeps none of this phone's play out.
    let other = [resumed(at(95), GAME), paused(at(105), GAME)];
    assert_eq!(read_as(&db, OTHER, &other, 120).sessions, 1);
    db.with_conn(|conn| {
        conn.execute("UPDATE games SET origin_device_id = ?1", [EARLIER])?;
        Ok(())
    })
    .unwrap();
    drop_read_until(&db);

    // Set up again, the player picks the game anew and the puzzle too.
    let game = add_game(&db, GAME);
    let puzzle = add_game(&db, PUZZLE);
    let mut history = vec![resumed(at(-60), PUZZLE), paused(at(-30), PUZZLE)];
    history.extend(earlier);
    history.extend([
        resumed(at(70), GAME),
        paused(at(90), GAME),
        resumed(at(100), GAME),
        paused(at(110), GAME),
    ]);
    assert_eq!(read_at(&db, &history, 130).sessions, 3);
    let mut mine: Vec<(String, String)> = all_sessions(&db)
        .into_iter()
        .filter(|session| session.device_id == PHONE)
        .map(|session| (session.game_id, session.started_at_wall))
        .collect();
    mine.sort();
    let mut expected = vec![
        (game.clone(), wall(70)),
        (game, wall(100)),
        (puzzle, wall(-60)),
    ];
    expected.sort();
    assert_eq!(mine, expected);
}

#[test]
fn restore_rereads_own_days() {
    // A restore on a phone that read play itself.
    const TABLET: &str = "tablet";
    let (db, ids) = phone_with(&[GAME]);
    devices::ensure_device(&db, TABLET, "android", "0.8.0").unwrap();
    let first = [resumed(at(0), GAME), paused(at(20), GAME)];
    assert_eq!(read_at(&db, &first, 60).sessions, 1);
    // The tablet's later play of the same game, as a merge brings it.
    let tablet = [resumed(at(100), GAME), paused(at(130), GAME)];
    assert_eq!(read_as(&db, TABLET, &tablet, 150).sessions, 1);

    // A restore drops the place while play from 21:10 to 21:30 here is not
    // read yet. It is read, and the session read before is not read twice.
    drop_read_until(&db);
    let mut history = first.to_vec();
    history.extend([resumed(at(70), GAME), paused(at(90), GAME)]);
    assert_eq!(read_at(&db, &history, 160).sessions, 1);
    let mine: Vec<String> = all_sessions(&db)
        .into_iter()
        .filter(|session| session.device_id == PHONE && session.game_id == ids[0])
        .map(|session| session.started_at_wall)
        .collect();
    assert_eq!(mine, [wall(0), wall(70)]);
}

#[test]
fn open_copy_covers_to_checkpoint() {
    // A copy that an earlier install left open.
    const EARLIER: &str = "earlier-install";
    let (db, _) = phone_with(&[GAME]);
    for device in [PHONE, EARLIER] {
        devices::ensure_device(&db, device, "android", "0.8.0").unwrap();
        devices::note_phone_id(&db, device, PIXEL_ID).unwrap();
    }
    // The earlier install held play from 20:00 open at 20:35 and was gone
    // before its next read, while the game ran on to 20:50.
    assert_eq!(
        read_as(&db, EARLIER, &[resumed(at(0), GAME)], 35).sessions,
        1
    );
    let history = [resumed(at(0), GAME), paused(at(50), GAME)];
    assert_eq!(read_at(&db, &history, 70).sessions, 1);
    let [mine] = all_sessions(&db)
        .into_iter()
        .filter(|session| session.device_id == PHONE)
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    assert_eq!(mine.started_at_wall, wall(35));
    assert_eq!(mine.runtime_ms, 15 * MINUTE);
    assert_sound(&db, &mine);
    assert_eq!(read_at(&db, &history, 90).sessions, 0, "nothing twice");
}

#[test]
fn hand_play_beside_cut_counts() {
    const EARLIER: &str = "earlier-install";
    let (db, ids) = phone_with(&[GAME]);
    for device in [PHONE, EARLIER] {
        devices::ensure_device(&db, device, "android", "0.8.0").unwrap();
        devices::note_phone_id(&db, device, PIXEL_ID).unwrap();
    }
    devices::ensure_device(&db, "desktop", "linux", "0.8.0").unwrap();
    let added = corrections::add_manual_session(
        &db,
        &ids[0],
        "desktop",
        &wall(40),
        5 * MINUTE,
        "Couch",
        None,
    )
    .unwrap();
    // The earlier install's copy reaches 20:45, the later one of the same
    // play here runs from 20:35 and pauses from 20:38 to 20:47.
    assert_eq!(
        read_as(&db, EARLIER, &[resumed(at(0), GAME)], 35).sessions,
        1
    );
    assert_eq!(read_at(&db, &[resumed(at(0), GAME)], 40).sessions, 1);
    assert_eq!(
        read_as(&db, EARLIER, &[resumed(at(0), GAME)], 45).sessions,
        1
    );
    let history = [
        resumed(at(0), GAME),
        paused(at(38), GAME),
        resumed(at(47), GAME),
        paused(at(55), GAME),
    ];
    assert_eq!(read_at(&db, &history, 75).sessions, 1);
    // The earlier copy counts up to 20:35, so the pause is free.
    assert_eq!(counted_at(&db, &added.id, 120), 5 * MINUTE);
}

#[test]
fn open_copy_yields_to_later() {
    const EARLIER: &str = "earlier-install";
    let (db, _) = phone_with(&[GAME]);
    for device in [PHONE, EARLIER] {
        devices::ensure_device(&db, device, "android", "0.8.0").unwrap();
        devices::note_phone_id(&db, device, PIXEL_ID).unwrap();
    }
    // The earlier install held play from 20:00 open at 20:35, this one wrote
    // the play after it from there, and a longer copy of the earlier
    // install's session, as a merge brings one, reaches 20:45.
    assert_eq!(
        read_as(&db, EARLIER, &[resumed(at(0), GAME)], 35).sessions,
        1
    );
    assert_eq!(read_at(&db, &[resumed(at(0), GAME)], 40).sessions, 1);
    assert_eq!(
        read_as(&db, EARLIER, &[resumed(at(0), GAME)], 45).sessions,
        1
    );
    let history = [resumed(at(0), GAME), paused(at(50), GAME)];
    assert_eq!(read_at(&db, &history, 70).sessions, 1);

    let all = all_sessions(&db);
    let earlier = all
        .iter()
        .find(|session| session.device_id == EARLIER)
        .unwrap();
    let mine = all
        .iter()
        .find(|session| session.device_id == PHONE)
        .unwrap();
    assert_eq!(earlier.ended_at_wall, None);
    assert_eq!(
        earlier.runtime_ms,
        45 * MINUTE,
        "its record keeps all it holds"
    );
    assert_eq!(
        (mine.started_at_wall.clone(), mine.runtime_ms),
        (wall(35), 15 * MINUTE)
    );
    let live = crate::tracking::live::LiveSessions::default();
    let placed: i64 = db
        .with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT COALESCE(SUM(runtime_ms), 0) FROM play_slices WHERE session_id = ?1",
                [&earlier.id],
                |row| row.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(placed, 35 * MINUTE, "up to where the later copy starts");
    let day = chrono::DateTime::from_timestamp_millis(at(0))
        .unwrap()
        .date_naive();
    let totals = crate::playtime::totals::day_totals(
        &db,
        &live,
        &chrono::Utc,
        day,
        day.succ_opt().unwrap(),
        at(70),
    )
    .unwrap();
    let evening: i64 = totals.games.iter().map(|total| total.runtime_ms).sum();
    assert_eq!(evening, 50 * MINUTE, "the evening once");

    // Shown left open, its record whole and what the later copy holds
    // counted once with it.
    let mut shown = all.clone();
    crate::playtime::totals::as_shown(&db, &live, &mut shown, at(70)).unwrap();
    sessions::show_running_elsewhere(&db, PHONE, &mut shown).unwrap();
    let earlier = shown
        .iter()
        .find(|session| session.device_id == EARLIER)
        .unwrap();
    assert_eq!(earlier.ended_at_wall.as_deref(), Some(wall(45).as_str()));
    assert_eq!(
        (earlier.runtime_ms, earlier.counted_runtime_ms),
        (45 * MINUTE, 35 * MINUTE)
    );
    assert_eq!(
        (earlier.held_on.as_deref(), earlier.left_open_on.is_some()),
        (None, true)
    );
}

#[test]
fn later_play_marks_left_open() {
    const EARLIER: &str = "earlier-install";
    let (db, _) = phone_with(&[GAME]);
    for device in [PHONE, EARLIER] {
        devices::ensure_device(&db, device, "android", "0.8.0").unwrap();
        devices::note_phone_id(&db, device, PIXEL_ID).unwrap();
    }
    let earlier = || {
        let mut shown = all_sessions(&db);
        sessions::show_running_elsewhere(&db, PHONE, &mut shown).unwrap();
        shown
            .into_iter()
            .find(|session| session.device_id == EARLIER)
            .unwrap()
    };
    // The earlier install held play open at 20:35 and was gone.
    assert_eq!(
        read_as(&db, EARLIER, &[resumed(at(0), GAME)], 35).sessions,
        1
    );
    assert!(earlier().held_on.is_some());
    // The next evening's play of the game here tells that nothing ends it.
    let next = [resumed(at(24 * 60), GAME), paused(at(24 * 60 + 30), GAME)];
    assert_eq!(read_at(&db, &next, 24 * 60 + 60).sessions, 1);
    let left = earlier();
    assert_eq!((left.held_on, left.left_open_on.is_some()), (None, true));
    assert_eq!(left.ended_at_wall.as_deref(), Some(wall(35).as_str()));
}

#[test]
fn earlier_install_covers_own_time() {
    const EARLIER: &str = "earlier-install";
    let (db, ids) = phone_with(&[GAME]);
    for device in [PHONE, EARLIER] {
        devices::ensure_device(&db, device, "android", "0.8.0").unwrap();
        devices::note_phone_id(&db, device, PIXEL_ID).unwrap();
    }
    let first = [resumed(at(0), GAME), paused(at(20), GAME)];
    assert_eq!(read_at(&db, &first, 30).sessions, 1);
    // The earlier install read the game up to 21:40, as a merge brings it.
    let earlier = [resumed(at(80), GAME), paused(at(100), GAME)];
    assert_eq!(read_as(&db, EARLIER, &earlier, 120).sessions, 1);

    // After a restore, play from 20:40 to 21:00 here is read, though it lies
    // before where the earlier install stopped.
    drop_read_until(&db);
    let mut history = first.to_vec();
    history.extend([resumed(at(40), GAME), paused(at(60), GAME)]);
    assert_eq!(read_at(&db, &history, 130).sessions, 1);
    let mine: Vec<String> = all_sessions(&db)
        .into_iter()
        .filter(|session| session.device_id == PHONE && session.game_id == ids[0])
        .map(|session| session.started_at_wall)
        .collect();
    assert_eq!(mine, [wall(0), wall(40)]);
}

#[test]
fn read_waits_while_ledger_moves() {
    let phone = integrity::ledger::test_pc(PHONE);
    let (db, _) = phone_with(&[GAME]);
    let history = [resumed(at(0), GAME), paused(at(30), GAME)];
    // As a restore holds it while it swaps this device's key.
    let moving = crate::backup::ledger_moves(&db);
    std::thread::scope(|scope| {
        let reading = scope.spawn(|| {
            integrity::ledger::act_as(Some(&phone));
            read_at(&db, &history, 60)
        });
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(!reading.is_finished());
        assert!(all_sessions(&db).is_empty());
        drop(moving);
        assert_eq!(reading.join().unwrap().sessions, 1);
    });
}

#[test]
fn long_session_passes_ledger_check() {
    // A session longer than a pin interval.
    let (db, _) = phone_with(&[GAME]);
    let history = [
        resumed(at(0), GAME),
        paused(at(90), GAME),
        resumed(at(95), GAME),
        paused(at(200), GAME),
    ];
    read_at(&db, &history, 260);
    let [session] = &all_sessions(&db)[..] else {
        panic!("one session");
    };
    assert_sound(&db, session);
    let report = db.with_conn(integrity::ledger::report).unwrap();
    assert!(!report.broken, "{report:?}");
    assert_eq!((report.covered_sessions, report.missing_sessions), (1, 0));
}
