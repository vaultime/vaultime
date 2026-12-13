// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Reads around a phone clock set by hand, after which Android lists its
//! whole stored history moved by the same amount.

use super::*;

const BOOT: i64 = 4;
const DAY: i64 = 24 * 60;

/// The phone's clock in its start `boot`, set `set` minutes away from where
/// it was at 20:00.
fn clock(boot: i64, set: i64) -> PhoneClock {
    PhoneClock {
        boot,
        started_ms: at(set - DAY),
    }
}

/// A line of the clock log noted `name` with `clock` at `minutes` of real
/// time, in a start that began at `began`.
fn line(name: &str, clock: PhoneClock, began: i64, minutes: i64) -> String {
    let since_boot_ms = (minutes - began) * MINUTE;
    format!(
        "{name} {} {} {since_boot_ms} .",
        clock.boot, clock.started_ms
    )
}

/// The clock log of the phone started in `BOOT` a day before 20:00 with its
/// clock right, whose clock was set at each of `sets`: the minute of real
/// time and the clock after it.
fn log(sets: &[(i64, PhoneClock)]) -> ClockLog {
    let mut lines = vec![line("start", clock(BOOT, 0), -DAY, -DAY)];
    lines.extend(
        sets.iter()
            .map(|&(minutes, set)| line("set", set, -DAY, minutes)),
    );
    ClockLog::parse(&lines.join("\n"))
}

/// A read at `minutes` on the phone's clock, which tells the read `clock`,
/// with the clock log `log`.
fn read_on(
    db: &Database,
    clock: PhoneClock,
    log: &ClockLog,
    events: &[RawUsageEvent],
    minutes: i64,
) -> UsageRead {
    let start = read_start(db, Some(clock), log, at(minutes)).unwrap();
    read(db, PHONE, start, Some(clock), events, at(minutes)).unwrap()
}

/// `events` as Android lists them after the clock was set `minutes` away.
fn moved(events: &[RawUsageEvent], minutes: i64) -> Vec<RawUsageEvent> {
    events
        .iter()
        .map(|event| RawUsageEvent {
            at_ms: event.at_ms + minutes * MINUTE,
            ..event.clone()
        })
        .collect()
}

/// Whether one of `session_id`'s events says its times are a guess.
fn guessed(db: &Database, session_id: &str) -> bool {
    let events = db
        .with_conn(|conn| crate::integrity::load_session_events(conn, session_id))
        .unwrap();
    events.iter().any(|event| {
        serde_json::from_str::<serde_json::Value>(&event.payload_json).unwrap()["clock_guessed"]
            == true
    })
}

/// What the start of `session_id` notes.
fn start_of(db: &Database, session_id: &str) -> serde_json::Value {
    let events = db
        .with_conn(|conn| crate::integrity::load_session_events(conn, session_id))
        .unwrap();
    serde_json::from_str(&events[0].payload_json).unwrap()
}

fn starts(db: &Database) -> Vec<String> {
    all_sessions(db)
        .into_iter()
        .map(|session| session.started_at_wall)
        .collect()
}

#[test]
fn day_skip_writes_play_once() {
    // A clock set a day ahead for a time skip and back again.
    let (db, _) = phone_with(&[GAME, PUZZLE]);
    // Played from 20:00 to 20:30 and read at 20:45.
    let evening = [resumed(at(0), GAME), paused(at(30), GAME)];
    assert_eq!(
        read_on(&db, clock(BOOT, 0), &log(&[]), &evening, 45).sessions,
        1
    );

    // At 20:50 the phone is set a day ahead, as a time skip in a game asks
    // for. Read at 21:00 and, with the skip played, again at 21:30, when
    // the hour before the place still holds the evening.
    let ahead = clock(BOOT, DAY);
    let mut sets = vec![(50, ahead)];
    let mut history = moved(&evening, DAY);
    assert_eq!(
        read_on(&db, ahead, &log(&sets), &history, DAY + 60).sessions,
        0
    );
    history.extend([resumed(at(DAY + 65), PUZZLE), paused(at(DAY + 75), PUZZLE)]);
    assert_eq!(
        read_on(&db, ahead, &log(&sets), &history, DAY + 90).sessions,
        1
    );

    // Set back at 21:35 and read at 21:50, the place lies ahead of now on
    // the clock and the history moved back the same.
    sets.push((95, clock(BOOT, 0)));
    let back = moved(&history, -DAY);
    assert_eq!(
        read_on(&db, clock(BOOT, 0), &log(&sets), &back, 110).sessions,
        0
    );
    assert_eq!(read_until(&db).unwrap(), Some(at(110)));

    // The skip keeps the time the phone's clock gave it when it was read.
    assert_eq!(starts(&db), [wall(0), wall(DAY + 65)]);
    for session in all_sessions(&db) {
        assert_sound(&db, &session);
    }
}

#[test]
fn beside_play_covered_where_moved() {
    // Play read beside a stretch the read waits on, then the clock set ahead.
    let (db, _) = phone_with(&[GAME, PUZZLE]);
    // The game stays in front from 20:00 while the puzzle is played beside
    // it from 20:10 to 20:20, read at 20:40, so the read waits at 20:00.
    let evening = [
        resumed(at(0), GAME),
        resumed(at(10), PUZZLE),
        paused(at(20), PUZZLE),
    ];
    assert_eq!(
        read_on(&db, clock(BOOT, 0), &log(&[]), &evening, 40).sessions,
        2
    );
    assert_eq!(read_until(&db).unwrap(), Some(at(0)));

    // Set forty minutes ahead at 20:45 and read at 21:30 on the clock. The
    // game held open ends where the clock was set, and goes on from 21:25 on
    // the clock in a session of its own.
    let set = log(&[(45, clock(BOOT, 40))]);
    let ahead = moved(&evening, 40);
    assert_eq!(read_on(&db, clock(BOOT, 40), &set, &ahead, 90).sessions, 2);
    assert_eq!(read_until(&db).unwrap(), Some(at(40)));

    // Read again at 21:45 with the clock as it was at 21:30, the game still
    // in front, so the puzzle is read again where Android moved it.
    assert_eq!(read_on(&db, clock(BOOT, 40), &set, &ahead, 105).sessions, 1);
    assert_eq!(read_until(&db).unwrap(), Some(at(40)));
    assert_eq!(starts(&db), [wall(0), wall(10), wall(85)]);
    let [before, _, after] = all_sessions(&db).try_into().unwrap();
    assert_eq!(
        (before.ended_at_wall.as_deref(), before.runtime_ms),
        (Some(wall(45).as_str()), 45 * MINUTE)
    );
    assert_eq!(
        (after.ended_at_wall.clone(), after.runtime_ms),
        (None, 20 * MINUTE)
    );
    assert_eq!(start_of(&db, &after.id)["clock_set_ms"], 40 * MINUTE);
    assert_sound(&db, &before);
    assert_sound(&db, &after);
}

#[test]
fn held_play_ends_at_set() {
    let (db, ids) = phone_with(&[GAME]);
    // Played from 20:00 to 20:30 and read at 20:35, so it is held open.
    let evening = [resumed(at(0), GAME), paused(at(30), GAME)];
    assert_eq!(
        read_on(&db, clock(BOOT, 0), &log(&[]), &evening, 35).sessions,
        1
    );

    // Set an hour ahead at 20:36, played again from 20:38 to 20:50, which
    // the clock shows as 21:38 to 21:50, and read at 21:10, shown as 22:10.
    let set = log(&[(36, clock(BOOT, 60))]);
    let mut history = moved(&evening, 60);
    history.extend([resumed(at(98), GAME), paused(at(110), GAME)]);
    // The evening ends at its last checkpoint, and the play after the set
    // is a session of its own that says the clock was set an hour ahead.
    assert_eq!(
        read_on(&db, clock(BOOT, 60), &set, &history, 130).sessions,
        2
    );
    let [evening, later] = all_sessions(&db).try_into().unwrap();
    assert_eq!(
        (evening.ended_at_wall.as_deref(), evening.runtime_ms),
        (Some(wall(30).as_str()), 30 * MINUTE)
    );
    assert!(!guessed(&db, &evening.id) && !guessed(&db, &later.id));
    assert_eq!(later.started_at_wall, wall(98));
    assert_eq!(later.ended_at_wall.as_deref(), Some(wall(110).as_str()));
    assert_eq!(later.runtime_ms, 12 * MINUTE);
    assert_eq!(start_of(&db, &later.id)["clock_set_ms"], 60 * MINUTE);
    // On the phone's timeline it lies 38 minutes after the evening began.
    assert_eq!(place_of(&db, &evening.id), Some((BOOT, DAY * MINUTE)));
    assert_eq!(place_of(&db, &later.id), Some((BOOT, (DAY + 38) * MINUTE)));
    assert_eq!(
        event_types(&db, &ids[0]).len(),
        5,
        "started, checkpoint and end, then started and end"
    );
    assert_sound(&db, &evening);
    assert_sound(&db, &later);

    // Read again later, the evening is not written a second time.
    assert_eq!(
        read_on(&db, clock(BOOT, 60), &set, &history, 150).sessions,
        0
    );
    assert_eq!(all_sessions(&db).len(), 2);
}

#[test]
fn clockless_read_writes_nothing_twice() {
    // A read without the phone's clock between two reads.
    let (db, ids) = phone_with(&[GAME]);
    let evening = [resumed(at(0), GAME), paused(at(30), GAME)];
    assert_eq!(
        read_on(&db, clock(BOOT, 0), &log(&[]), &evening, 45).sessions,
        1
    );
    let started = &events_of(&db, &ids[0])[0];
    let payload: serde_json::Value = serde_json::from_str(&started.payload_json).unwrap();
    assert_eq!(
        serde_json::from_value::<PhoneClock>(payload["read_clock"].clone()).unwrap(),
        clock(BOOT, 0),
        "the start notes the clock it was read in"
    );

    // The phone tells no clock at 21:00, so that read keeps none.
    let start = read_start(&db, None, &NO_LOG, at(60)).unwrap();
    let read = read(&db, PHONE, start, None, &evening, at(60)).unwrap();
    assert_eq!(read.sessions, 0);

    // Set forty minutes ahead at 21:05 and read at 21:50 on the clock. With
    // no clock kept the read rereads the hour before its place, where the
    // evening lies moved by as far as the clock it was read in.
    let ahead = moved(&evening, 40);
    let set = log(&[(65, clock(BOOT, 40))]);
    assert_eq!(read_on(&db, clock(BOOT, 40), &set, &ahead, 110).sessions, 0);
    assert_eq!(starts(&db), [wall(0)]);
}

#[test]
fn set_back_follows_moved_history() {
    // The clock set back past the place the read waits at.
    let (db, _) = phone_with(&[GAME, PUZZLE]);
    // The game from 20:00 to 20:30, and the puzzle in front from 20:40 at the
    // read at 20:45, so the read waits on it.
    let evening = [
        resumed(at(0), GAME),
        paused(at(30), GAME),
        resumed(at(40), PUZZLE),
    ];
    assert_eq!(
        read_on(&db, clock(BOOT, 0), &log(&[]), &evening, 45).sessions,
        2
    );
    assert_eq!(read_until(&db).unwrap(), Some(at(40)));

    // Set two hours back at 20:50, the puzzle left at 21:00 and read at
    // 21:20, which the clock shows as 19:20.
    let set = log(&[(50, clock(BOOT, -120))]);
    let mut history = moved(&evening, -120);
    history.push(paused(at(-60), PUZZLE));
    assert_eq!(
        read_on(&db, clock(BOOT, -120), &set, &history, -40).sessions,
        2
    );

    // Held open before the clock was set, it ends where the clock was set,
    // and the rest shows from 18:50 to 19:00, where the clock put it.
    assert_eq!(starts(&db), [wall(-70), wall(0), wall(40)]);
    let [rest, _, puzzle] = all_sessions(&db).try_into().unwrap();
    assert_eq!(
        (puzzle.ended_at_wall.as_deref(), puzzle.runtime_ms),
        (Some(wall(50).as_str()), 10 * MINUTE)
    );
    assert_eq!(
        (rest.ended_at_wall.as_deref(), rest.runtime_ms),
        (Some(wall(-60).as_str()), 10 * MINUTE)
    );
    assert_eq!(start_of(&db, &rest.id)["clock_set_ms"], -120 * MINUTE);
    assert!(!guessed(&db, &puzzle.id) && !guessed(&db, &rest.id));
    assert_sound(&db, &puzzle);
    assert_sound(&db, &rest);
}

#[test]
fn set_within_margin_writes_once() {
    // Less than the reread margin, then a second that Android leaves alone.
    const SECOND: i64 = 1_000;
    let (db, _) = phone_with(&[GAME]);
    let evening = [resumed(at(0), GAME), paused(at(30), GAME)];
    assert_eq!(
        read_on(&db, clock(BOOT, 0), &log(&[]), &evening, 60).sessions,
        1
    );

    // Forty minutes ahead at 21:05, less than the margin but more than the
    // session, so the moved copy meets none of the session read before.
    let mut sets = vec![(65, clock(BOOT, 40))];
    let ahead = moved(&evening, 40);
    assert_eq!(
        read_on(&db, clock(BOOT, 40), &log(&sets), &ahead, 110).sessions,
        0
    );
    assert_eq!(read_until(&db).unwrap(), Some(at(110)));

    // A second, which Android leaves alone, moves nothing either.
    let nudged = PhoneClock {
        started_ms: clock(BOOT, 40).started_ms + SECOND,
        ..clock(BOOT, 40)
    };
    sets.push((72, nudged));
    let later = [resumed(at(115), GAME), paused(at(125), GAME)];
    let mut history = ahead.clone();
    history.extend(later);
    assert_eq!(read_on(&db, nudged, &log(&sets), &history, 140).sessions, 1);
    assert_eq!(starts(&db), [wall(0), wall(115)]);
}

#[test]
fn drift_keeps_android_clock() {
    // Seconds of drift, below and past what Android applies.
    const SECOND: i64 = 1_000;
    let (db, ids) = phone_with(&[GAME]);
    let steady = clock(BOOT, 0);
    let drifted = |ms| PhoneClock {
        started_ms: steady.started_ms + ms,
        ..steady
    };
    assert_eq!(read_on(&db, steady, &log(&[]), &[], 20).sessions, 0);

    // The clock drifts a second and a half, which Android leaves alone, so
    // the read counts in the clock kept before and notes that one.
    let evening = [resumed(at(25), GAME), paused(at(30), GAME)];
    assert_eq!(
        read_on(&db, drifted(1_500), &log(&[]), &evening, 45).sessions,
        1
    );
    let started = &events_of(&db, &ids[0])[0];
    let payload: serde_json::Value = serde_json::from_str(&started.payload_json).unwrap();
    assert_eq!(payload["read_clock"], serde_json::json!(steady));
    let kept = db.with_conn(super::clock::stored_in).unwrap().unwrap();
    assert_eq!(kept.clock, steady);

    // Another second and a half makes three, which Android applies to its
    // whole history, and the read follows from the clock it kept.
    assert_eq!(
        read_start(&db, Some(drifted(3_000)), &log(&[]), at(60))
            .unwrap()
            .from_ms,
        at(45) + 3 * SECOND - crate::constants::USAGE_REREAD_FOLLOWED_MS
    );
}

#[test]
fn restart_between_reads_moves_nothing() {
    let (db, _) = phone_with(&[GAME]);
    // Started at 19:20, played from 20:00 to 20:30 and read at 20:45.
    let before = PhoneClock {
        boot: BOOT,
        started_ms: at(-40),
    };
    let evening = [resumed(at(0), GAME), paused(at(30), GAME)];
    let mut lines = vec![line("start", before, -40, -40)];
    let started = |lines: &[String]| ClockLog::parse(&lines.join("\n"));
    assert_eq!(
        read_on(&db, before, &started(&lines), &evening, 45).sessions,
        1
    );

    // Started again at 20:50, which moves when the phone started by an hour
    // and a half without anyone setting the clock, then played from 21:00
    // to 21:10 and read at 22:30.
    let after = PhoneClock {
        boot: BOOT + 1,
        started_ms: at(50),
    };
    lines.push(line("start", after, 50, 50));
    let mut history = evening.to_vec();
    history.extend([startup(at(50)), resumed(at(60), GAME), paused(at(70), GAME)]);
    assert_eq!(
        read_on(&db, after, &started(&lines), &history, 150).sessions,
        1
    );
    assert_eq!(starts(&db), [wall(0), wall(60)]);
}

#[test]
fn restart_keeps_play_before_place() {
    // A restart after the clock was set back, with play that waits.
    let (db, ids) = phone_with(&[GAME, PUZZLE]);
    assert_eq!(read_on(&db, clock(BOOT, 0), &log(&[]), &[], 45).sessions, 0);
    assert_eq!(read_until(&db).unwrap(), Some(at(45)));

    // Set half an hour back at 20:50, the puzzle played from 20:25 to 20:55
    // on the clock, the phone started again at 20:56 and read at 21:00, when
    // the puzzle could still join, so the read waits on it.
    let history = [
        resumed(at(25), PUZZLE),
        paused(at(55), PUZZLE),
        shutdown(at(55)),
        startup(at(56)),
    ];
    let after = PhoneClock {
        boot: BOOT + 1,
        started_ms: at(56),
    };
    let lines = [
        line("start", clock(BOOT, 0), -DAY, -DAY),
        line("set", clock(BOOT, -30), -DAY, 50),
        line("start", after, 86, 86),
    ];
    let restarted = ClockLog::parse(&lines.join("\n"));
    assert_eq!(read_on(&db, after, &restarted, &history, 60).sessions, 1);
    assert_eq!(read_until(&db).unwrap(), Some(at(25)));

    // The next read follows the clock, which moved no more, from a minute
    // before where the puzzle began.
    assert_eq!(read_on(&db, after, &restarted, &history, 80).sessions, 1);
    let puzzle = &all_sessions(&db)[0];
    assert_eq!(puzzle.game_id, ids[1]);
    assert_eq!(puzzle.started_at_wall, wall(25));
    assert_eq!(puzzle.runtime_ms, 30 * MINUTE);
}

#[test]
fn steady_clock_reads_from_place() {
    let (db, _) = phone_with(&[GAME, PUZZLE]);
    let steady = clock(BOOT, 0);
    let mut history = vec![
        resumed(at(0), GAME),
        paused(at(30), GAME),
        resumed(at(40), PUZZLE),
    ];
    assert_eq!(read_on(&db, steady, &log(&[]), &history, 45).sessions, 2);
    assert_eq!(read_until(&db).unwrap(), Some(at(40)));
    assert_eq!(
        read_start(&db, Some(steady), &log(&[]), at(70))
            .unwrap()
            .from_ms,
        at(40) - crate::constants::USAGE_REREAD_FOLLOWED_MS
    );

    history.push(paused(at(55), PUZZLE));
    assert_eq!(read_on(&db, steady, &log(&[]), &history, 70).sessions, 1);
    assert_eq!(read_on(&db, steady, &log(&[]), &history, 85).sessions, 0);
    assert_eq!(read_until(&db).unwrap(), Some(at(85)));
    let puzzle = all_sessions(&db)
        .into_iter()
        .find(|session| session.started_at_wall == wall(40))
        .expect("the puzzle whole, from where the read waited");
    assert_eq!(puzzle.runtime_ms, 15 * MINUTE);
}

#[test]
fn stale_clock_read_writes_nothing() {
    // Another read kept a clock since its events were fetched.
    let (db, _) = phone_with(&[GAME]);
    let history = [resumed(at(0), GAME), paused(at(30), GAME)];
    read_on(&db, clock(BOOT, 0), &log(&[]), &[resumed(at(0), GAME)], 20);
    let sets = log(&[(22, clock(BOOT, 30)), (40, clock(BOOT, 60))]);
    let fetched = read_start(&db, Some(clock(BOOT, 60)), &sets, at(110)).unwrap();

    // Another read meanwhile kept the clock as set half an hour ahead, so
    // the start the late read fetched from no longer holds.
    read_on(
        &db,
        clock(BOOT, 30),
        &log(&[(22, clock(BOOT, 30))]),
        &moved(&[resumed(at(0), GAME)], 30),
        55,
    );
    let late = read(
        &db,
        PHONE,
        fetched,
        Some(clock(BOOT, 60)),
        &moved(&history, 60),
        at(110),
    )
    .unwrap();
    assert_eq!(late.sessions, 0);
    // As the read between left them: ended where the clock was set, and
    // going on after it.
    let [ended, held] = all_sessions(&db).try_into().unwrap();
    assert_eq!(
        (ended.ended_at_wall.as_deref(), ended.runtime_ms),
        (Some(wall(22).as_str()), 22 * MINUTE)
    );
    assert_eq!((held.ended_at_wall, held.runtime_ms), (None, 3 * MINUTE));
}
