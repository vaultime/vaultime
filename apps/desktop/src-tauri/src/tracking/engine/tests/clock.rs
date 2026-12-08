// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Steps of the wall clock while a game runs, against the clock that counts
//! through sleep.

use super::*;

fn seconds(count: i64) -> chrono::Duration {
    chrono::Duration::seconds(count)
}

fn poll() -> chrono::Duration {
    chrono::Duration::from_std(POLL_INTERVAL).unwrap()
}

/// The steps a session noted, each with how far its clock moved in all.
fn noted(d: &Driven) -> Vec<(i64, i64)> {
    d.payloads("clock_step")
        .iter()
        .map(|step| {
            (
                step["step_ms"].as_i64().unwrap(),
                step["offset_ms"].as_i64().unwrap(),
            )
        })
        .collect()
}

fn is_local(d: &Driven) -> bool {
    d.session.integrity_status == integrity::STATUS_LOCAL
}

#[test]
fn sleep_notes_step_inside() {
    let mut d = driven().with_boot_clock();
    d.awake_ticks(2);
    // Two hours asleep, which the wall clock shows forty seconds longer.
    let slept = Duration::from_hours(2);
    let wall = chrono::Duration::from_std(slept + POLL_INTERVAL).unwrap() + seconds(40);
    d.clock_tick(POLL_INTERVAL, slept + POLL_INTERVAL, slept, wall)
        .unwrap();
    d.awake_ticks(12);

    let [gap] = &d.payloads("tracking_gap")[..] else {
        panic!("one pause");
    };
    assert_eq!(gap["clock_step_ms"], 40_000);
    assert_eq!(gap["since_boot_gap_ms"], 7_205_000);
    // Left out, and the ticks after it measure from the new clock.
    assert_eq!(d.session.runtime_ms, 70_000);
    assert!(is_local(&d));
    assert!(d.events("integrity_flagged").is_empty());
    assert!(d.events("clock_step").is_empty());
    assert_eq!(d.session.clock_offset_ms, 40_000);
}

#[test]
fn sleep_drift_stays_unnoted() {
    let mut d = driven().with_boot_clock();
    d.awake_ticks(2);
    // Hours of standby whose wall clock runs 100 ppm ahead of the clock
    // that counts through sleep, which would add up past the limit.
    let slept = Duration::from_hours(1);
    let drift = chrono::Duration::milliseconds(360);
    let wall = chrono::Duration::from_std(slept + POLL_INTERVAL).unwrap();
    for _ in 0..400 {
        d.clock_tick(POLL_INTERVAL, slept + POLL_INTERVAL, slept, wall + drift)
            .unwrap();
        d.awake_ticks(1);
    }
    assert!(
        d.payloads("tracking_gap")
            .iter()
            .all(|gap| gap["clock_step_ms"].is_null())
    );
    assert!(d.events("clock_step").is_empty());
    assert_eq!(d.session.clock_offset_ms, 0);
    assert!(is_local(&d));

    // A step past what a pause may drift is noted.
    let allowed = drift_allowed_ms(5_000 + 3_600_000) as i64;
    let past = chrono::Duration::milliseconds(allowed + 1);
    d.clock_tick(POLL_INTERVAL, slept + POLL_INTERVAL, slept, wall + past)
        .unwrap();
    let gaps = d.payloads("tracking_gap");
    assert_eq!(gaps.last().unwrap()["clock_step_ms"], allowed + 1);
    assert_eq!(d.session.clock_offset_ms, allowed + 1);
}

#[test]
fn sync_after_sleep_counts_as_drift() {
    // Eight hours asleep, then time sync sets the clock right by what the
    // hardware clock drifted meanwhile, each night after the first minute,
    // which adds up past the limit.
    let night = Duration::from_hours(8);
    let allowed = drift_allowed_ms(night.as_millis() as i64) as i64;
    let correction = allowed / 2;
    let mut d = driven().with_boot_clock();
    for _ in 0..30 {
        d.awake_ticks(2);
        let wall = chrono::Duration::from_std(night + POLL_INTERVAL).unwrap();
        d.clock_tick(POLL_INTERVAL, night + POLL_INTERVAL, night, wall)
            .unwrap();
        d.awake_ticks(12);
        d.set_clock(chrono::Duration::milliseconds(-correction))
            .unwrap();
    }
    assert!(d.events("clock_step").is_empty());
    assert_eq!(d.session.clock_offset_ms, 0);
    assert!(is_local(&d));

    // One past what the night may drift, or long after it, is a step.
    for (late, step) in [(0, allowed + 2_000), (200, 2_000)] {
        let mut d = driven().with_boot_clock();
        d.awake_ticks(2);
        let wall = chrono::Duration::from_std(night + POLL_INTERVAL).unwrap();
        d.clock_tick(POLL_INTERVAL, night + POLL_INTERVAL, night, wall)
            .unwrap();
        d.awake_ticks(late);
        d.set_clock(chrono::Duration::milliseconds(-step)).unwrap();
        assert_eq!(noted(&d), [(-step, -step)], "{late} ticks later");
    }
}

#[test]
fn step_back_in_sleep_flags_at_once() {
    let mut d = driven().with_boot_clock();
    d.awake_ticks(2);
    // An hour asleep, and the clock set three hours back meanwhile.
    let slept = Duration::from_hours(1);
    let wall =
        chrono::Duration::from_std(slept + POLL_INTERVAL).unwrap() - chrono::Duration::hours(3);
    d.clock_tick(POLL_INTERVAL, slept + POLL_INTERVAL, slept, wall)
        .unwrap();

    assert!(!is_local(&d));
    let gap = &d.events("tracking_gap")[0];
    let [flag] = &d.events("integrity_flagged")[..] else {
        panic!("one flag");
    };
    assert_eq!(flag.sequence, gap.sequence + 1);
    let payload = &d.payloads("integrity_flagged")[0];
    assert_eq!(payload["reason"], REASON_CLOCK_SET_BACK);
    assert_eq!(payload["offset_ms"], -10_800_000);
}

#[test]
fn small_corrections_stay_local() {
    let mut d = driven().with_boot_clock();
    d.awake_ticks(3);
    d.set_clock(seconds(-3)).unwrap();
    d.awake_ticks(3);
    d.set_clock(seconds(3)).unwrap();
    d.awake_ticks(2);

    assert_eq!(noted(&d), [(-3_000, -3_000), (3_000, 0)]);
    // The start names the limit they were judged by.
    let started = &d.payloads("started")[0];
    assert_eq!(started[integrity::CLOCK_OFFSET_MAX_FIELD], 120);
    // Counted by the monotonic clock, in full.
    assert_eq!(d.session.runtime_ms, 10 * 5_000);
    assert!(is_local(&d));
    // After a checkpoint at the last tick on the clock before it, and the
    // tick that showed it counts on the new one.
    let first = &d.events("clock_step")[0];
    assert_eq!(first.event_time_wall, "2026-10-02T18:00:12.000Z");
    assert_eq!(first.event_time_monotonic, Some(15_000));
    let payload = &d.payloads("clock_step")[0];
    assert_eq!(payload["wall_before"], "2026-10-02T18:00:15.000Z");
    assert_eq!(payload["wall_after"], "2026-10-02T18:00:12.000Z");
    let before = d
        .events("heartbeat")
        .into_iter()
        .rfind(|event| event.sequence < first.sequence)
        .unwrap();
    assert_eq!(before.sequence + 1, first.sequence);
    assert_eq!(before.event_time_wall, "2026-10-02T18:00:15.000Z");
    assert_eq!(counters(&before), (15_000, 15_000, 0));
}

#[test]
fn large_step_back_flags_in_one_write() {
    let mut d = driven().with_boot_clock();
    // An hour of play, then the clock set half an hour back.
    d.awake_ticks(720);
    d.set_clock(chrono::Duration::minutes(-30)).unwrap();
    d.awake_ticks(6);

    let [step] = &d.events("clock_step")[..] else {
        panic!("one step");
    };
    let [flag] = &d.events("integrity_flagged")[..] else {
        panic!("one flag");
    };
    assert_eq!(flag.sequence, step.sequence + 1);
    assert_eq!(flag.event_time_wall, step.event_time_wall);
    assert_eq!(
        d.payloads("integrity_flagged")[0]["reason"],
        REASON_CLOCK_SET_BACK
    );
    assert_eq!(noted(&d), [(-1_800_000, -1_800_000)]);
    // Runtime goes by the clock that counts through sleep, so every tick
    // counts, those in the half hour the clock shows a second time too.
    assert_eq!(d.session.runtime_ms, 727 * 5_000);
}

#[test]
fn step_ahead_judged_by_size() {
    for (step, flagged) in [(seconds(40), false), (chrono::Duration::hours(2), true)] {
        let mut d = driven().with_boot_clock();
        d.awake_ticks(2);
        d.set_clock(step).unwrap();
        d.awake_ticks(2);

        let ms = step.num_milliseconds();
        assert_eq!(noted(&d), [(ms, ms)]);
        assert_eq!(!is_local(&d), flagged);
        assert_eq!(d.session.runtime_ms, 25_000);
        if flagged {
            let flag = &d.payloads("integrity_flagged")[0];
            assert_eq!(flag["reason"], REASON_CLOCK_SET_AHEAD);
        }
    }
}

#[test]
fn two_steps_back_add_up() {
    let mut d = driven().with_boot_clock();
    d.awake_ticks(2);
    d.set_clock(seconds(-90)).unwrap();
    d.awake_ticks(2);
    assert!(is_local(&d));
    d.set_clock(seconds(-90)).unwrap();

    assert!(!is_local(&d));
    let flag = &d.payloads("integrity_flagged")[0];
    assert_eq!(flag["reason"], REASON_CLOCK_SET_BACK);
    assert_eq!(flag["offset_ms"], -180_000);
}

#[test]
fn back_and_ahead_net_out() {
    let mut d = driven().with_boot_clock();
    d.awake_ticks(2);
    d.set_clock(chrono::Duration::minutes(-2)).unwrap();
    assert!(is_local(&d));
    d.awake_ticks(2);
    d.set_clock(chrono::Duration::minutes(2)).unwrap();
    d.awake_ticks(2);

    assert!(is_local(&d));
    assert_eq!(noted(&d), [(-120_000, -120_000), (120_000, 0)]);
    assert!(d.events("integrity_flagged").is_empty());
}

#[test]
fn small_steps_add_up() {
    let mut d = driven().with_boot_clock();
    let mut ticks = 0;
    // Just under a second back at every tick.
    while is_local(&d) {
        d.set_clock(chrono::Duration::milliseconds(-900)).unwrap();
        ticks += 1;
        assert!(ticks <= 200, "flagged in the end");
    }

    // Noted each time they add up past a second and the drift allowed.
    let steps = noted(&d);
    assert!(steps.iter().all(|(step, _)| *step == -1_800));
    assert_eq!(steps.len(), 67);
    assert_eq!(ticks, 134);
    assert_eq!(d.payloads("integrity_flagged")[0]["offset_ms"], -120_600);
}

#[test]
fn monotonic_jump_flags() {
    let mut d = driven().with_boot_clock();
    d.awake_ticks(2);
    // Fifty seconds ahead of both other clocks.
    d.clock_tick(
        Duration::from_secs(55),
        POLL_INTERVAL,
        Duration::ZERO,
        poll(),
    )
    .unwrap();

    assert!(!is_local(&d));
    let flag = &d.payloads("integrity_flagged")[0];
    assert_eq!(flag["reason"], REASON_MONOTONIC_JUMPED);
    // It counts as before, and the wall clock took no step.
    assert_eq!(d.session.runtime_ms, 65_000);
    assert!(d.events("clock_step").is_empty());
}

#[test]
fn steps_measured_by_monotonic_without_boot_clock() {
    let mut d = driven();
    d.ticks(2, true);
    d.set_clock(seconds(-3)).unwrap();
    d.ticks(1, true);
    assert!(is_local(&d));
    d.set_clock(seconds(-90)).unwrap();
    assert!(is_local(&d));
    d.set_clock(seconds(-90)).unwrap();

    assert!(!is_local(&d));
    assert_eq!(
        noted(&d),
        [(-3_000, -3_000), (-90_000, -93_000), (-90_000, -183_000)]
    );
    let flag = &d.payloads("integrity_flagged")[0];
    assert_eq!(flag["reason"], REASON_CLOCK_SET_BACK);
}

#[test]
fn refused_step_noted_once() {
    let mut d = driven().with_boot_clock();
    d.awake_ticks(2);
    run_sql(
        &d,
        "CREATE TEMP TRIGGER refuse_step BEFORE INSERT ON session_events
         WHEN NEW.event_type = 'clock_step'
         BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    );
    let before = (d.session.last_wall_at, d.session.runtime_ms);
    assert!(d.set_clock(seconds(-3)).is_err());
    assert_eq!((d.session.last_wall_at, d.session.runtime_ms), before);

    run_sql(&d, "DROP TRIGGER refuse_step");
    d.awake_ticks(2);
    assert_eq!(noted(&d), [(-3_000, -3_000)]);
    // The refused tick counts with the one that took it again.
    assert_eq!(d.session.runtime_ms, 25_000);
}

#[test]
fn step_kept_when_tick_fails_later() {
    let mut d = driven().with_boot_clock();
    d.awake_ticks(2);
    refuse_flags(&d);
    // Three seconds back in a tick the monotonic clock alone stretched, so
    // its flag fails after the step went in.
    let jumped = d.clock_tick(
        Duration::from_secs(50),
        POLL_INTERVAL,
        Duration::ZERO,
        poll() + seconds(-3),
    );
    assert!(jumped.is_err());
    assert_eq!(noted(&d), [(-3_000, -3_000)]);

    allow_flags(&d);
    d.awake_ticks(1);
    assert_eq!(noted(&d), [(-3_000, -3_000)], "noted once");
    let flag = &d.payloads("integrity_flagged")[0];
    assert_eq!(flag["reason"], REASON_MONOTONIC_JUMPED);
}

#[test]
fn missing_after_step_ends_on_new_clock() {
    let mut d = driven().with_boot_clock();
    d.awake_ticks(12);
    d.set_clock(seconds(-30)).unwrap();
    let gone = Clocks {
        now: d.now + POLL_INTERVAL,
        wall: d.wall + poll(),
        since_boot_ms: d.since_boot_ms.map(|ms| ms + 5_000),
        asleep_ms: d.asleep_ms,
        waited_ms: d.waited_ms,
    };
    let live = LiveSessions::default();
    let mut active = HashMap::from([(d.f.game_id.clone(), d.session)]);
    for _ in 0..MISSED_TICKS_BEFORE_END {
        end_finished_sessions(&d.f.db, &live, &mut active, &HashMap::new(), &gone);
    }

    assert!(active.is_empty());
    assert_eq!(ended_at(&d.f).as_deref(), Some("2026-10-02T18:00:40.000Z"));
    let stored =
        d.f.db
            .with_conn(|conn| {
                let session = sessions::stored_session(conn, &d.f.session_id)
                    .map_err(crate::db::repo::map_db)?;
                sessions::attach_validated_status(conn, session)
            })
            .unwrap();
    assert_eq!(stored.integrity_status, integrity::STATUS_LOCAL);
}
