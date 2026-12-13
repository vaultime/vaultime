// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The steps of the wall clock a session noted, checked against the rule
//! its tracker judged them by, so its label follows from its record.

use serde_json::Value;

use super::{
    CLOCK_OFFSET_MAX_FIELD, STATUS_SUSPICIOUS, parse_payload, parse_wall, payload_i64, payload_str,
    status_in_payload,
};
use crate::db::models::SessionEvent;

/// Why the steps of the wall clock a session noted disagree with the rule
/// its start names, how far they may move its clock in all: a step whose
/// walls do not differ by its size or whose offset is not the sum of the
/// steps up to it, those inside pauses too, is `clock_step_unreadable`, and
/// steps past the limit whose next event is no flag, in a session flagged
/// before by nothing, are `clock_step_unflagged`. A session whose start
/// names no limit, from before steps were noted, skips the rule.
pub(super) fn check_clock_steps(events: &[SessionEvent]) -> Option<&'static str> {
    let start = events
        .first()
        .filter(|event| event.event_type == "started")?;
    let limit = parse_payload(&start.payload_json)?
        .get(CLOCK_OFFSET_MAX_FIELD)
        .map(Value::as_i64)?;
    let Some(limit_ms) = limit
        .filter(|secs| *secs > 0)
        .and_then(|secs| secs.checked_mul(1_000))
    else {
        return Some("clock_step_unreadable");
    };
    let mut offset_ms: i64 = 0;
    let mut flagged = false;
    let mut flag_due = false;
    for event in events {
        if flag_due && event.event_type != "integrity_flagged" {
            return Some("clock_step_unflagged");
        }
        flag_due = false;
        let step = match event.event_type.as_str() {
            "clock_step" => match noted_step(event) {
                Some(step) => Some(step),
                None => return Some("clock_step_unreadable"),
            },
            "tracking_gap" => match step_in_pause(event) {
                Ok(step) => step.map(|step_ms| (step_ms, None)),
                Err(()) => return Some("clock_step_unreadable"),
            },
            _ => None,
        };
        if let Some((step_ms, noted_offset)) = step {
            let Some(sum) = offset_ms.checked_add(step_ms) else {
                return Some("clock_step_unreadable");
            };
            offset_ms = sum;
            if noted_offset.is_some_and(|noted| noted != offset_ms) {
                return Some("clock_step_unreadable");
            }
            flag_due = !flagged && offset_ms.unsigned_abs() > limit_ms.unsigned_abs();
        }
        flagged |= event.event_type == "integrity_flagged"
            || status_in_payload(&event.payload_json).as_deref() == Some(STATUS_SUSPICIOUS);
    }
    flag_due.then_some("clock_step_unflagged")
}

/// The size of a `clock_step` and the offset it names, None when it does
/// not read or its walls do not differ by its size, the later at its own
/// time.
fn noted_step(event: &SessionEvent) -> Option<(i64, Option<i64>)> {
    let payload = parse_payload(&event.payload_json)?;
    let step_ms = payload_i64(&payload, "step_ms")?;
    let offset_ms = payload_i64(&payload, "offset_ms")?;
    let before = parse_wall(payload_str(&payload, "wall_before")?)?;
    let after = parse_wall(payload_str(&payload, "wall_after")?)?;
    let moved_ms = after.signed_duration_since(before).num_milliseconds();
    (moved_ms == step_ms && Some(after) == parse_wall(&event.event_time_wall))
        .then_some((step_ms, Some(offset_ms)))
}

/// The step of the wall clock a `tracking_gap` notes, None for a pause the
/// clock that counts through sleep did not measure or whose step lay within
/// what it may drift, an error for one whose step does not read or is not
/// the wall clock's part of the pause beyond that clock's.
fn step_in_pause(event: &SessionEvent) -> Result<Option<i64>, ()> {
    let payload = parse_payload(&event.payload_json).ok_or(())?;
    let Some(step) = payload.get("clock_step_ms").filter(|step| !step.is_null()) else {
        return Ok(None);
    };
    let step_ms = step.as_i64().ok_or(())?;
    let wall_ms = payload_i64(&payload, "wall_gap_ms").ok_or(())?;
    let since_boot_ms = payload_i64(&payload, "since_boot_gap_ms").ok_or(())?;
    if wall_ms.checked_sub(since_boot_ms) != Some(step_ms) {
        return Err(());
    }
    Ok(Some(step_ms))
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, Utc};
    use rusqlite::params;
    use serde_json::json;

    use crate::backup::testing::Pc;
    use crate::db::connection::Database;
    use crate::db::models::{CreateGame, Session};
    use crate::db::repo::sessions::{self, Checkpoint, ClockStep, Flag};
    use crate::db::repo::{devices, games, map_db};
    use crate::integrity::{self, STATUS_LOCAL, STATUS_SUSPICIOUS};
    use crate::playtime::slices;
    use crate::test_support::MINUTE;

    const DEVICE: &str = "test-device";

    fn at(value: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(value)
            .unwrap()
            .with_timezone(&Utc)
    }

    /// A database of this PC with one game. Returns the game's id.
    fn library() -> (Database, String) {
        let db = Database::open_in_memory().unwrap();
        devices::ensure_device(&db, DEVICE, "linux", "0.1.0").unwrap();
        let game = games::create_game(
            &db,
            &CreateGame {
                title: "Clock Game".into(),
                executable_path: Some("game.exe".into()),
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();
        (db, game.id)
    }

    /// Appends an event to `session_id` as the tracker would.
    fn append(
        db: &Database,
        session_id: &str,
        kind: &str,
        wall: &str,
        payload: &serde_json::Value,
    ) {
        db.with_transaction(|conn| {
            integrity::append_session_event(
                conn,
                session_id,
                kind,
                wall,
                Some(10 * MINUTE),
                &payload.to_string(),
            )
        })
        .unwrap();
    }

    fn check(db: &Database, session_id: &str) -> Option<String> {
        db.with_conn(|conn| {
            let session = sessions::stored_session(conn, session_id).map_err(map_db)?;
            integrity::validate_session_history(conn, &session)
        })
        .unwrap()
    }

    /// A running session from 18:00 with ten minutes up to 18:10.
    fn ten_minutes_in(db: &Database, game_id: &str) -> Session {
        let session =
            sessions::create_session_at(db, game_id, DEVICE, at("2026-10-02T18:00:00Z")).unwrap();
        let checkpoint = Checkpoint {
            runtime_ms: 10 * MINUTE,
            active_ms: 10 * MINUTE,
            idle_ms: 0,
            wall_elapsed_ms: 10 * MINUTE,
            drift_ms: 0,
        };
        sessions::record_checkpoint(
            db,
            &session.id,
            &checkpoint,
            STATUS_LOCAL,
            at("2026-10-02T18:10:00Z"),
        )
        .unwrap();
        session
    }

    fn step_payload(before: &str, after: &str, step_ms: i64, offset_ms: i64) -> serde_json::Value {
        json!({
            "wall_before": before, "wall_after": after,
            "step_ms": step_ms, "offset_ms": offset_ms,
        })
    }

    #[test]
    fn unflagged_step_past_limit_fails() {
        let (db, game_id) = library();
        let session = ten_minutes_in(&db, &game_id);
        let back = step_payload(
            "2026-10-02T18:10:00.000Z",
            "2026-10-02T18:07:00.000Z",
            -3 * MINUTE,
            -3 * MINUTE,
        );
        append(
            &db,
            &session.id,
            "clock_step",
            "2026-10-02T18:07:00.000Z",
            &back,
        );
        assert_eq!(
            check(&db, &session.id).as_deref(),
            Some("clock_step_unflagged")
        );
    }

    #[test]
    fn unbalanced_steps_fail() {
        // Clock steps whose walls or offsets do not add up.
        let (db, game_id) = library();
        // Walls a minute apart for a step of two.
        let apart = ten_minutes_in(&db, &game_id);
        let wrong = step_payload(
            "2026-10-02T18:10:00.000Z",
            "2026-10-02T18:09:00.000Z",
            -2 * MINUTE,
            -2 * MINUTE,
        );
        append(
            &db,
            &apart.id,
            "clock_step",
            "2026-10-02T18:09:00.000Z",
            &wrong,
        );
        assert_eq!(
            check(&db, &apart.id).as_deref(),
            Some("clock_step_unreadable")
        );

        // An offset that is not the sum of the steps.
        let summed = ten_minutes_in(&db, &game_id);
        let off = step_payload(
            "2026-10-02T18:10:00.000Z",
            "2026-10-02T18:09:00.000Z",
            -MINUTE,
            -2 * MINUTE,
        );
        append(
            &db,
            &summed.id,
            "clock_step",
            "2026-10-02T18:09:00.000Z",
            &off,
        );
        assert_eq!(
            check(&db, &summed.id).as_deref(),
            Some("clock_step_unreadable")
        );

        // A step in a pause that is not the wall clock's part beyond the
        // clock that counts through sleep.
        let paused = ten_minutes_in(&db, &game_id);
        let gap = json!({
            "wall_gap_ms": 60 * MINUTE, "monotonic_gap_ms": 0,
            "since_boot_gap_ms": 60 * MINUTE, "clock_step_ms": MINUTE,
        });
        append(
            &db,
            &paused.id,
            "tracking_gap",
            "2026-10-02T19:10:00.000Z",
            &gap,
        );
        assert_eq!(
            check(&db, &paused.id).as_deref(),
            Some("clock_step_unreadable")
        );
    }

    #[test]
    fn no_limit_skips_rule() {
        let (db, game_id) = library();
        // A start from before steps were noted, which names no limit.
        let id = uuid::Uuid::new_v4().to_string();
        let start = "2026-10-02T18:00:00.000Z";
        db.with_transaction(|conn| {
            conn.execute(
                "INSERT INTO sessions (id, game_id, device_id, started_at_wall)
                     VALUES (?1, ?2, ?3, ?4)",
                params![id, game_id, DEVICE, start],
            )?;
            let payload = json!({ "game_id": game_id, "device_id": DEVICE });
            integrity::append_session_event(
                conn,
                &id,
                "started",
                start,
                Some(0),
                &payload.to_string(),
            )
        })
        .unwrap();
        // Walls three minutes apart for a step of one, and no offset.
        let back = step_payload(start, "2026-10-02T17:57:00.000Z", -MINUTE, 0);
        append(&db, &id, "clock_step", "2026-10-02T17:57:00.000Z", &back);
        assert_eq!(check(&db, &id), None);
    }

    #[test]
    fn unknown_event_kind_changes_nothing() {
        let (db, game_id) = library();
        let session = ten_minutes_in(&db, &game_id);
        // A kind a later version may write, which this one does not know.
        append(
            &db,
            &session.id,
            "some_later_kind",
            "2026-10-02T18:12:00.000Z",
            &json!({ "anything": true }),
        );
        let end = sessions::end_session_at(
            &db,
            &session.id,
            (20 * MINUTE, 20 * MINUTE, 0),
            STATUS_LOCAL,
            "2026-10-02T18:20:00.000Z",
        )
        .unwrap();

        assert_eq!(check(&db, &session.id), None);
        let events = db
            .with_conn(|conn| integrity::load_session_events(conn, &session.id))
            .unwrap();
        let known: Vec<_> = events
            .iter()
            .filter(|event| event.event_type != "some_later_kind")
            .cloned()
            .collect();
        assert_eq!(known.len() + 1, events.len());
        assert_eq!(
            slices::slices_of(&end, &events, None, &[]),
            slices::slices_of(&end, &known, None, &[])
        );
    }

    #[test]
    fn step_back_merges_unchanged() {
        // A session with a clock set back comes in byte for byte.
        let desktop = Pc::new("desktop");
        let laptop = Pc::new("laptop");
        let game = laptop.game("Hades", None);
        laptop.act();
        // An hour from 18:00, the clock set half an hour back, and half a
        // minute more.
        let session =
            sessions::create_session_at(&laptop.db, &game, "laptop", at("2026-10-02T18:00:00Z"))
                .unwrap();
        let hour = Checkpoint {
            runtime_ms: 60 * MINUTE,
            active_ms: 60 * MINUTE,
            idle_ms: 0,
            wall_elapsed_ms: 60 * MINUTE,
            drift_ms: 0,
        };
        let step = ClockStep {
            wall_after: at("2026-10-02T18:30:00Z"),
            step_ms: -30 * MINUTE,
            monotonic_ms: 5_000,
            since_boot_ms: Some(5_000),
            slept_ms: Some(0),
            offset_ms: -30 * MINUTE,
            place: None,
        };
        let flag = Flag {
            reason: "clock_set_back",
            at: step.wall_after,
            wall_elapsed_ms: 30 * MINUTE,
            drift_ms: -30 * MINUTE,
            offset_ms: Some(step.offset_ms),
        };
        sessions::record_clock_step(
            &laptop.db,
            &session.id,
            hour.runtime_ms,
            Some((&hour, STATUS_LOCAL, at("2026-10-02T19:00:00Z"))),
            &step,
            Some(&flag),
        )
        .unwrap();
        let runtime_ms = 60 * MINUTE + 30_000;
        sessions::end_session_at(
            &laptop.db,
            &session.id,
            (runtime_ms, runtime_ms, 0),
            STATUS_SUSPICIOUS,
            "2026-10-02T18:30:30.000Z",
        )
        .unwrap();

        let backup = laptop.back_up();
        assert_eq!(desktop.preview(&backup).unwrap().failing, 0);
        desktop.merge(&backup, &[]);
        assert_eq!(desktop.events(&session.id), laptop.events(&session.id));
        assert!(desktop.adopted(&session.id));
        assert_eq!(desktop.status(&session.id), STATUS_SUSPICIOUS);
        // Its time lies where the laptop's clock showed it, all of it.
        let placed: i64 = desktop
            .db
            .with_conn(|conn| {
                conn.query_row(
                    "SELECT SUM(runtime_ms) FROM play_slices WHERE session_id = ?1",
                    [&session.id],
                    |row| row.get(0),
                )
                .map_err(map_db)
            })
            .unwrap();
        assert_eq!(placed, runtime_ms);
    }
}
