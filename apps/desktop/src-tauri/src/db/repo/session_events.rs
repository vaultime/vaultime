// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Read access to the append-only session event log.

use rusqlite::{Connection, Row};
use serde::Serialize;
use serde_json::Value;

use crate::constants::CLOCK_OFFSET_MAX_MS;
use crate::db::connection::Database;
use crate::db::models::SessionEvent;
use crate::error::Result;

/// The columns `row_to_session_event` reads, in its order, from a table
/// named `se`. Read by position, since a chain check reads every event.
pub(crate) const SESSION_EVENT_COLUMNS: &str = "se.id, se.session_id, se.sequence, se.event_type,
    se.event_time_wall, se.event_time_monotonic, se.payload_json, se.hash_prev, se.hash_self,
    se.signature";

pub(crate) fn row_to_session_event(row: &Row) -> rusqlite::Result<SessionEvent> {
    Ok(SessionEvent {
        id: row.get(0)?,
        session_id: row.get(1)?,
        sequence: row.get(2)?,
        event_type: row.get(3)?,
        event_time_wall: row.get(4)?,
        event_time_monotonic: row.get(5)?,
        payload_json: row.get(6)?,
        hash_prev: row.get(7)?,
        hash_self: row.get(8)?,
        signature: row.get(9)?,
    })
}

/// Events of a game's sessions, also of those of the games linked to it,
/// newest first, those `filter` keeps.
#[cfg(test)]
fn events_for_game(db: &Database, game_id: &str, filter: &str) -> Result<Vec<SessionEvent>> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {SESSION_EVENT_COLUMNS}
                 FROM session_events se
                 INNER JOIN sessions s ON s.id = se.session_id
                 WHERE (s.game_id = ?1
                    OR s.game_id IN (SELECT game_id FROM game_links WHERE linked_game_id = ?1))
                   AND {filter}
                 ORDER BY se.event_time_wall DESC, se.sequence DESC"
        ))?;

        let rows = stmt.query_map([game_id], row_to_session_event)?;

        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(crate::db::repo::map_db)
    })
}

/// Every event of a game's sessions, also of those of the games linked to
/// it, newest first.
#[cfg(test)]
pub fn list_events_for_game(db: &Database, game_id: &str) -> Result<Vec<SessionEvent>> {
    events_for_game(db, game_id, "1")
}

/// A session event that says something, with what the core works out for
/// the pages.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct NotableEvent {
    #[serde(flatten)]
    pub event: SessionEvent,
    /// For a flag of a clock check from before Vaultime noted the steps of
    /// the clock, how far the clock moved.
    pub earlier_clock: Option<EarlierClockCheck>,
}

/// How far the clock moved where a clock check of an older Vaultime flagged
/// a session, worked out from the times of its events, as the drift an older
/// Vaultime noted stops at the start of the session: for a step, the jump
/// since the checkpoint before the flag, for a drift over the session, all
/// of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct EarlierClockCheck {
    pub moved_ms: i64,
    /// Whether how far the clock had moved in all stays within
    /// `CLOCK_OFFSET_MAX_MS` at the flag and every checkpoint after it, so
    /// Vaultime now notes such a change and keeps a session Local.
    pub within_limit: bool,
}

/// The reasons of the clock checks of an older Vaultime.
const OLDER_CLOCK_REASONS: [&str; 3] = [
    "wall_clock_moved_backwards",
    "wall_clock_step_mismatch",
    "wall_clock_drift_exceeded",
];

/// A notable event, its earlier clock worked out later, see
/// `with_earlier_clocks`.
fn row_to_notable_event(row: &Row) -> rusqlite::Result<NotableEvent> {
    Ok(NotableEvent {
        event: row_to_session_event(row)?,
        earlier_clock: None,
    })
}

/// The reason of a flag of an older clock check, None for any other event.
fn older_clock_reason(event: &SessionEvent) -> Option<String> {
    if event.event_type != "integrity_flagged" {
        return None;
    }
    let payload: Value = serde_json::from_str(&event.payload_json).ok()?;
    let reason = payload.get("reason")?.as_str()?;
    OLDER_CLOCK_REASONS
        .contains(&reason)
        .then(|| reason.to_owned())
}

/// Works out `earlier_clock` for the flags of older clock checks among
/// `notable`, from the timed events of their sessions, which are few.
fn with_earlier_clocks(conn: &Connection, notable: &mut [NotableEvent]) -> Result<()> {
    let flagged: std::collections::BTreeSet<String> = notable
        .iter()
        .filter(|notable| older_clock_reason(&notable.event).is_some())
        .map(|notable| notable.event.session_id.clone())
        .collect();
    let mut timed = conn.prepare_cached(
        "SELECT sequence, event_type, event_time_wall, event_time_monotonic, payload_json
             FROM session_events
             WHERE session_id = ?1 AND event_type IN
                 ('started', 'heartbeat', 'tracking_gap', 'integrity_flagged', 'ended')
             ORDER BY sequence",
    )?;
    for session_id in &flagged {
        let rows = timed.query_map([session_id], |row| {
            Ok(Timed {
                sequence: row.get(0)?,
                event_type: row.get(1)?,
                wall: row.get(2)?,
                monotonic: row.get(3)?,
                payload: row.get(4)?,
            })
        })?;
        let timeline: Vec<Timed> = rows.collect::<rusqlite::Result<_>>()?;
        for notable in notable
            .iter_mut()
            .filter(|notable| &notable.event.session_id == session_id)
        {
            notable.earlier_clock = earlier_clock_check(&notable.event, &timeline);
        }
    }
    Ok(())
}

/// A timed event of a session, as `with_earlier_clocks` reads it.
struct Timed {
    sequence: i64,
    event_type: String,
    wall: String,
    monotonic: Option<i64>,
    payload: String,
}

/// How far the clock moved where `event` is a flag of an older clock check,
/// with `timeline`, the timed events of its session in order. How far the
/// clock had moved in all at an event is its time since the start, less the
/// runtime until then and the pauses left out before it, which the wall
/// clock ran through, each at least nothing, as the older check took them,
/// so a step back inside a pause shows. None for any other event and for
/// one whose times do not read.
fn earlier_clock_check(event: &SessionEvent, timeline: &[Timed]) -> Option<EarlierClockCheck> {
    let reason = older_clock_reason(event)?;
    let start = timeline
        .first()
        .filter(|timed| timed.event_type == "started")?;
    let start_ms = wall_ms(&start.wall)?;
    let mut paused_ms: i64 = 0;
    // How far the clock had moved in all at each event, with its index.
    let mut moved = Vec::with_capacity(timeline.len());
    for timed in timeline {
        if timed.event_type == "tracking_gap" {
            let payload: Value = serde_json::from_str(&timed.payload).ok()?;
            paused_ms = paused_ms.checked_add(payload.get("wall_gap_ms")?.as_i64()?.max(0))?;
        }
        let since_start = wall_ms(&timed.wall)?.checked_sub(start_ms)?;
        moved.push(
            since_start
                .checked_sub(timed.monotonic?)?
                .checked_sub(paused_ms)?,
        );
    }
    let at = timeline
        .iter()
        .position(|timed| timed.sequence == event.sequence)?;
    let before = timeline[..at]
        .iter()
        .rposition(|timed| timed.event_type == "heartbeat")
        .unwrap_or(0);
    let moved_ms = match reason.as_str() {
        "wall_clock_drift_exceeded" => moved[at],
        _ => moved[at].checked_sub(moved[before])?,
    };
    let farthest = std::iter::once(moved[at])
        .chain(
            timeline
                .iter()
                .zip(&moved)
                .skip(at + 1)
                .filter(|(timed, _)| matches!(timed.event_type.as_str(), "heartbeat" | "ended"))
                .map(|(_, moved)| *moved),
        )
        .map(i64::unsigned_abs)
        .max()?;
    Some(EarlierClockCheck {
        moved_ms,
        within_limit: farthest <= CLOCK_OFFSET_MAX_MS.unsigned_abs(),
    })
}

/// Milliseconds since 1970 of a stored time, None where it does not read.
fn wall_ms(value: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|time| time.timestamp_millis())
}

/// The events of a game's sessions that say something, also of those of the
/// games linked to it, newest first. Checkpoints, which only place time and
/// are most of the events, stay out.
pub fn list_notable_events_for_game(db: &Database, game_id: &str) -> Result<Vec<NotableEvent>> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {SESSION_EVENT_COLUMNS}
                 FROM session_events se
                 INNER JOIN sessions s ON s.id = se.session_id
                 WHERE (s.game_id = ?1
                    OR s.game_id IN (SELECT game_id FROM game_links WHERE linked_game_id = ?1))
                   AND se.event_type != 'heartbeat'
                 ORDER BY se.event_time_wall DESC, se.sequence DESC"
        ))?;
        let rows = stmt.query_map([game_id], row_to_notable_event)?;
        let mut notable = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        with_earlier_clocks(conn, &mut notable)?;
        Ok(notable)
    })
}

/// The events of the sessions `session_ids` that say something, newest
/// first, as `list_notable_events_for_game` lists them.
pub fn list_notable_events_for_sessions(
    db: &Database,
    session_ids: &[String],
) -> Result<Vec<NotableEvent>> {
    let ids = serde_json::to_string(session_ids).unwrap_or_default();
    db.with_conn(|conn| {
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {SESSION_EVENT_COLUMNS}
                 FROM session_events se
                 WHERE se.session_id IN (SELECT value FROM json_each(?1))
                   AND se.event_type != 'heartbeat'
                 ORDER BY se.event_time_wall DESC, se.sequence DESC"
        ))?;
        let rows = stmt.query_map([ids], row_to_notable_event)?;
        let mut notable = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        with_earlier_clocks(conn, &mut notable)?;
        Ok(notable)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::repo::sessions::{self, Checkpoint, Flag};
    use crate::playtime::testing::{Mark, database, game, recorded};

    #[test]
    fn old_flags_say_how_far() {
        // Clock flags an older Vaultime raised.
        let db = database();
        let one = game(&db, "One");
        let start = chrono::DateTime::parse_from_rfc3339("2026-10-02T18:00:00Z")
            .unwrap()
            .to_utc();
        // A flag an older Vaultime raised, after a checkpoint or without one
        // and with checkpoints after it, each a time since the start and the
        // runtime then, in seconds.
        let flagged =
            |reason: &str, before: Option<(i64, i64)>, at: (i64, i64), after: &[(i64, i64)]| {
                let session = sessions::create_session_at(&db, &one, "device", start).unwrap();
                let checkpoint = |(secs, runtime): (i64, i64)| {
                    let checkpoint = Checkpoint {
                        runtime_ms: runtime * 1_000,
                        ..Checkpoint::default()
                    };
                    let wall = start + chrono::Duration::seconds(secs);
                    sessions::record_checkpoint(&db, &session.id, &checkpoint, "local", wall)
                        .unwrap();
                };
                before.into_iter().for_each(checkpoint);
                let flag = Flag {
                    reason,
                    at: start + chrono::Duration::seconds(at.0),
                    wall_elapsed_ms: 0,
                    drift_ms: 0,
                    offset_ms: None,
                };
                sessions::flag_session_suspicious(&db, &session.id, at.1 * 1_000, &flag).unwrap();
                after.iter().copied().for_each(checkpoint);
                let events = list_notable_events_for_sessions(&db, &[session.id]).unwrap();
                let started = events.iter().find(|n| n.event.event_type == "started");
                assert_eq!(started.unwrap().earlier_clock, None);
                events
                    .into_iter()
                    .find(|notable| notable.event.event_type == "integrity_flagged")
                    .unwrap()
                    .earlier_clock
            };
        let moved = |moved_ms, within_limit| {
            Some(EarlierClockCheck {
                moved_ms,
                within_limit,
            })
        };
        // A step is the jump since the checkpoint before, or since the start.
        assert_eq!(
            flagged("wall_clock_moved_backwards", Some((60, 60)), (62, 65), &[]),
            moved(-3_000, true)
        );
        assert_eq!(
            flagged("wall_clock_step_mismatch", None, (1_805, 5), &[]),
            moved(1_800_000, false)
        );
        // Set back before the start, where the drift an older Vaultime
        // noted stopped.
        assert_eq!(
            flagged(
                "wall_clock_moved_backwards",
                Some((60, 60)),
                (-1_735, 65),
                &[]
            ),
            moved(-1_800_000, false)
        );
        // A drift is all of it.
        assert_eq!(
            flagged(
                "wall_clock_drift_exceeded",
                Some((3_000, 2_960)),
                (3_646, 3_600),
                &[]
            ),
            moved(46_000, true)
        );
        // The clock moved on past the limit after the flag.
        assert_eq!(
            flagged(
                "wall_clock_moved_backwards",
                Some((60, 60)),
                (62, 65),
                &[(-60, 200)]
            ),
            moved(-3_000, false)
        );
        // Flags of this version say how far themselves.
        assert_eq!(
            flagged("clock_set_back", Some((60, 60)), (62, 65), &[]),
            None
        );
    }

    #[test]
    fn old_clock_flags_floor_pauses() {
        let db = database();
        let one = game(&db, "One");
        let start = chrono::DateTime::parse_from_rfc3339("2026-10-02T18:00:00Z")
            .unwrap()
            .to_utc();
        // An older Vaultime tracked play from 18:00 to 19:00, then the PC
        // slept an hour while the clock was set back three, so it woke at
        // 17:00 and the pause reads two hours back, which the older check
        // took as none and so flagged the drift.
        let session = sessions::create_session_at(&db, &one, "device", start).unwrap();
        let checkpoint = Checkpoint {
            runtime_ms: 3_600_000,
            ..Checkpoint::default()
        };
        let hour = chrono::Duration::hours(1);
        sessions::record_checkpoint(&db, &session.id, &checkpoint, "local", start + hour).unwrap();
        db.with_conn(|conn| {
            crate::integrity::append_session_event(
                conn,
                &session.id,
                "tracking_gap",
                &crate::integrity::format_timestamp(start - hour),
                Some(3_600_000),
                &serde_json::json!({ "wall_gap_ms": -7_200_000, "monotonic_gap_ms": 0 })
                    .to_string(),
            )
        })
        .unwrap();
        let flag = Flag {
            reason: "wall_clock_drift_exceeded",
            at: start - hour + chrono::Duration::seconds(5),
            wall_elapsed_ms: 0,
            drift_ms: 0,
            offset_ms: None,
        };
        sessions::flag_session_suspicious(&db, &session.id, 3_605_000, &flag).unwrap();
        let events = list_notable_events_for_sessions(&db, &[session.id]).unwrap();
        let drifted = events
            .into_iter()
            .find(|notable| notable.event.event_type == "integrity_flagged")
            .unwrap();
        assert_eq!(
            drifted.earlier_clock,
            Some(EarlierClockCheck {
                moved_ms: -7_200_000,
                within_limit: false,
            })
        );
    }

    #[test]
    fn notable_events_leave_checkpoints_out() {
        let db = database();
        let one = game(&db, "One");
        recorded(
            &db,
            &one,
            "device",
            "2026-10-02T18:00:00Z",
            &[
                Mark::Check(1, 1, 1),
                Mark::Check(2, 2, 2),
                Mark::Check(3, 3, 3),
            ],
        );
        let types = |events: Vec<SessionEvent>| -> Vec<String> {
            events.into_iter().map(|event| event.event_type).collect()
        };
        assert_eq!(
            types(list_events_for_game(&db, &one).unwrap()),
            ["ended", "heartbeat", "heartbeat", "started"]
        );
        let notable = list_notable_events_for_game(&db, &one).unwrap();
        assert_eq!(
            types(notable.into_iter().map(|notable| notable.event).collect()),
            ["ended", "started"]
        );
    }

    #[test]
    fn lists_notable_events_per_session() {
        let db = database();
        let one = game(&db, "One");
        let checks = [Mark::Check(1, 1, 1), Mark::Check(2, 2, 2)];
        let first = recorded(&db, &one, "device", "2026-10-02T18:00:00Z", &checks);
        let second = recorded(&db, &one, "device", "2026-10-03T18:00:00Z", &checks);
        let listed = |ids: &[String]| -> Vec<(String, String)> {
            list_notable_events_for_sessions(&db, ids)
                .unwrap()
                .into_iter()
                .map(|notable| (notable.event.session_id, notable.event.event_type))
                .collect()
        };
        assert_eq!(
            listed(std::slice::from_ref(&second)),
            [
                (second.clone(), "ended".to_owned()),
                (second.clone(), "started".to_owned())
            ]
        );
        assert_eq!(listed(&[first.clone(), second.clone()]).len(), 4);
        assert!(listed(&[]).is_empty());
    }
}
