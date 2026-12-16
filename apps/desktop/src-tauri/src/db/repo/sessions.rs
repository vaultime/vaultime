// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Queries for the `sessions` table. Every write also appends a session event.

use std::collections::{HashMap, HashSet};
use std::sync::PoisonError;

use chrono::{DateTime, Utc};
use log::{info, warn};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::json;

use crate::constants::{CHAIN_CHECK_THREADS_MAX, CHAIN_CHECKS_PER_THREAD_MIN, CLOCK_OFFSET_MAX_MS};
use crate::db::connection::Database;
use crate::db::models::Session;
use crate::db::repo::map_db;
use crate::error::{Result, VaultimeError};
use crate::integrity;
use crate::playtime::slices;
use crate::tracking::timeline::{PLACE_FIELD, Place};
use crate::tracking::usage::READ_START;

/// The condition on `sessions` that leaves out a session a phone's read of
/// its usage history holds open, as the game may still come back. No
/// tracker runs it, and only the next read of that phone continues or ends
/// it, so nothing closes it as left over.
fn not_held_by_a_read() -> String {
    format!(
        "NOT EXISTS (SELECT 1 FROM session_events AS started
             WHERE started.session_id = sessions.id AND {READ_START})"
    )
}

/// Whether a phone's read of its usage history wrote `session_id`, which
/// that phone's reads alone continue and end.
pub(crate) fn read_from_usage(conn: &Connection, session_id: &str) -> Result<bool> {
    Ok(conn
        .prepare_cached(&format!(
            "SELECT EXISTS(SELECT 1 FROM session_events AS started
                 WHERE started.session_id = ?1 AND {READ_START})"
        ))?
        .query_row([session_id], |row| row.get(0))?)
}

pub(crate) fn row_to_session(row: &Row) -> rusqlite::Result<Session> {
    Ok(Session {
        id: row.get("id")?,
        game_id: row.get("game_id")?,
        device_id: row.get("device_id")?,
        started_at_wall: row.get("started_at_wall")?,
        ended_at_wall: row.get("ended_at_wall")?,
        elapsed_monotonic_ms: row.get("elapsed_monotonic_ms")?,
        active_ms: row.get("active_ms")?,
        idle_ms: row.get("idle_ms")?,
        runtime_ms: row.get("runtime_ms")?,
        integrity_status: row.get("integrity_status")?,
        closed_cleanly: row.get("closed_cleanly")?,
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
    })
}

/// The row of a session as stored, without its check.
pub(crate) fn stored_session(conn: &Connection, session_id: &str) -> rusqlite::Result<Session> {
    conn.prepare_cached("SELECT * FROM sessions WHERE id = ?1")?
        .query_row([session_id], row_to_session)
}

pub(crate) fn attach_validated_status(conn: &Connection, mut session: Session) -> Result<Session> {
    if let Some(reason) = integrity::validate_session_history(conn, &session)? {
        warn!("session {} failed validation: {reason}", session.id);
        session.integrity_status = integrity::STATUS_SUSPICIOUS.into();
    }

    Ok(session)
}

/// Creates a new open session for a game on a device, starting now.
#[cfg(test)]
pub fn create_session(db: &Database, game_id: &str, device_id: &str) -> Result<Session> {
    create_session_at(db, game_id, device_id, chrono::Utc::now())
}

/// Creates a new open session that started at `started_at`, at no place
/// on the PC's timeline, as a session of an older version.
#[cfg(test)]
pub fn create_session_at(
    db: &Database,
    game_id: &str,
    device_id: &str,
    started_at: chrono::DateTime<chrono::Utc>,
) -> Result<Session> {
    start_session(db, game_id, device_id, started_at, None)
}

/// Creates a new open session that started at `started_at`, at `place` on
/// the PC's own timeline, see `timeline::Place`, None where the clock does
/// not read. The tracker reads both together with its monotonic clock,
/// before the database lock, which a backup can hold for a while.
pub fn start_session(
    db: &Database,
    game_id: &str,
    device_id: &str,
    started_at: chrono::DateTime<chrono::Utc>,
    place: Option<&Place>,
) -> Result<Session> {
    let id = uuid::Uuid::new_v4().to_string();
    let started_at_wall = integrity::format_timestamp(started_at);

    db.with_transaction(|conn| {
        conn.execute(
            "INSERT INTO sessions
                (id, game_id, device_id, started_at_wall,
                 elapsed_monotonic_ms, active_ms, idle_ms, runtime_ms,
                 integrity_status, closed_cleanly)
             VALUES (?1, ?2, ?3, ?4, 0, 0, 0, 0, ?5, 0)",
            params![
                id,
                game_id,
                device_id,
                started_at_wall,
                integrity::STATUS_LOCAL
            ],
        )?;

        // The start names how often its checkpoints are pinned and how far
        // its clock may step, so the rules it was recorded under stay known,
        // and where it began on the PC's timeline.
        let mut payload = json!({
            "game_id": game_id,
            "device_id": device_id,
            "integrity_status": integrity::STATUS_LOCAL,
            (integrity::CLOCK_OFFSET_MAX_FIELD): CLOCK_OFFSET_MAX_MS / 1_000,
        });
        if let Some(place) = place {
            payload[PLACE_FIELD] = json!(place);
        }
        integrity::ledger::note_start(&mut payload)?;
        integrity::append_session_event(
            conn,
            &id,
            "started",
            &started_at_wall,
            Some(0),
            &payload.to_string(),
        )?;

        stored_session(conn, &id).map_err(map_db)
    })
}

/// Closes an open session now, recording its final timing data.
#[cfg(test)]
pub fn end_session(
    db: &Database,
    session_id: &str,
    runtime_ms: i64,
    active_ms: i64,
    idle_ms: i64,
    integrity_status: &str,
) -> Result<Session> {
    end_session_at(
        db,
        session_id,
        (runtime_ms, active_ms, idle_ms),
        integrity_status,
        &integrity::now_timestamp(),
    )
}

/// Closes an open session as of `ended_at_wall`, with its runtime, active
/// and idle time.
pub fn end_session_at(
    db: &Database,
    session_id: &str,
    (runtime_ms, active_ms, idle_ms): (i64, i64, i64),
    integrity_status: &str,
    ended_at_wall: &str,
) -> Result<Session> {
    db.with_transaction(|conn| {
        let updated = conn.execute(
            "UPDATE sessions
                 SET ended_at_wall = ?1,
                     elapsed_monotonic_ms = ?2,
                     active_ms = ?3,
                     idle_ms = ?4,
                     runtime_ms = ?2,
                     integrity_status = ?5,
                     closed_cleanly = 1
                 WHERE id = ?6 AND ended_at_wall IS NULL",
            params![
                ended_at_wall,
                runtime_ms,
                active_ms,
                idle_ms,
                integrity_status,
                session_id
            ],
        )?;

        if updated == 0 {
            return Err(VaultimeError::Tracking(
                "session not found or already closed".into(),
            ));
        }

        let mut payload = json!({
            "runtime_ms": runtime_ms,
            "active_ms": active_ms,
            "idle_ms": idle_ms,
            "integrity_status": integrity_status,
            "closed_cleanly": true,
        });
        // A run that quits before the key reads leaves its end to sign late.
        integrity::ledger::note_later(&mut payload)?;
        integrity::append_session_event(
            conn,
            session_id,
            "ended",
            ended_at_wall,
            Some(runtime_ms),
            &payload.to_string(),
        )?;
        slices::rebuild_session_and_around(conn, session_id)?;

        stored_session(conn, session_id).map_err(map_db)
    })
}

/// The counters of an open session at one moment, as a checkpoint stores them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Checkpoint {
    pub runtime_ms: i64,
    pub active_ms: i64,
    pub idle_ms: i64,
    /// Wall time since the session started.
    pub wall_elapsed_ms: i64,
    /// Wall time minus pauses minus runtime.
    pub drift_ms: i64,
}

/// Stores the counters of an open session as they were at `at`, with a
/// `heartbeat` event, at no place on the PC's timeline, as a checkpoint of
/// an older version.
#[cfg(test)]
pub fn record_checkpoint(
    db: &Database,
    session_id: &str,
    checkpoint: &Checkpoint,
    integrity_status: &str,
    at: DateTime<Utc>,
) -> Result<()> {
    record_placed_checkpoint(db, session_id, checkpoint, integrity_status, at, None)
}

/// Stores the counters of an open session as they were at `at`, with a
/// `heartbeat` event, at `place` on the PC's own timeline, see
/// `timeline::Place`, None where the clock does not read. The tracker
/// writes one whenever the time switches between active and idle and at
/// least every `CHECKPOINT_INTERVAL`.
pub fn record_placed_checkpoint(
    db: &Database,
    session_id: &str,
    checkpoint: &Checkpoint,
    integrity_status: &str,
    at: DateTime<Utc>,
    place: Option<&Place>,
) -> Result<()> {
    db.with_transaction(|conn| {
        store_checkpoint(conn, session_id, checkpoint, integrity_status, at, place)
    })
}

/// `record_placed_checkpoint` inside the caller's transaction.
fn store_checkpoint(
    conn: &Connection,
    session_id: &str,
    checkpoint: &Checkpoint,
    integrity_status: &str,
    at: DateTime<Utc>,
    place: Option<&Place>,
) -> Result<()> {
    let Checkpoint {
        runtime_ms,
        active_ms,
        idle_ms,
        wall_elapsed_ms,
        drift_ms,
    } = *checkpoint;
    let updated = conn.execute(
        "UPDATE sessions
             SET elapsed_monotonic_ms = ?1,
                 active_ms = ?2,
                 idle_ms = ?3,
                 runtime_ms = ?1,
                 integrity_status = ?4
             WHERE id = ?5 AND ended_at_wall IS NULL",
        params![runtime_ms, active_ms, idle_ms, integrity_status, session_id],
    )?;

    if updated == 0 {
        return Err(VaultimeError::Tracking(
            "session not found or already closed".into(),
        ));
    }

    let mut payload = json!({
        "runtime_ms": runtime_ms,
        "active_ms": active_ms,
        "idle_ms": idle_ms,
        "wall_elapsed_ms": wall_elapsed_ms,
        "drift_ms": drift_ms,
        "integrity_status": integrity_status,
    });
    if let Some(place) = place {
        payload[PLACE_FIELD] = json!(place);
    }
    integrity::ledger::note_checkpoint(conn, session_id, &mut payload)?;
    integrity::append_session_event(
        conn,
        session_id,
        "heartbeat",
        &integrity::format_timestamp(at),
        Some(runtime_ms),
        &payload.to_string(),
    )
}

/// Refuses a write to a session that is gone or closed, after whose end only
/// corrections may follow.
fn ensure_open(conn: &Connection, session_id: &str) -> Result<()> {
    let open: Option<bool> = conn
        .prepare_cached("SELECT ended_at_wall IS NULL FROM sessions WHERE id = ?1")?
        .query_row([session_id], |row| row.get(0))
        .optional()?;
    if open != Some(true) {
        return Err(VaultimeError::Tracking(
            "session not found or already closed".into(),
        ));
    }
    Ok(())
}

/// Why and when a running session turns Suspicious, with its clocks then.
#[derive(Debug, Clone, Copy)]
pub struct Flag<'a> {
    pub reason: &'a str,
    /// The tick that found it.
    pub at: DateTime<Utc>,
    pub wall_elapsed_ms: i64,
    pub drift_ms: i64,
    /// How far the steps of the wall clock the session noted moved its
    /// clock, for a flag they raised.
    pub offset_ms: Option<i64>,
}

/// Marks a session as suspicious and records the reason in the event log.
pub fn flag_session_suspicious(
    db: &Database,
    session_id: &str,
    runtime_ms: i64,
    flag: &Flag,
) -> Result<()> {
    db.with_transaction(|conn| {
        ensure_open(conn, session_id)?;
        store_flag(conn, session_id, runtime_ms, flag)
    })
}

/// `flag_session_suspicious` inside the caller's transaction.
fn store_flag(conn: &Connection, session_id: &str, runtime_ms: i64, flag: &Flag) -> Result<()> {
    let updated = conn.execute(
        "UPDATE sessions
             SET integrity_status = ?1
             WHERE id = ?2 AND integrity_status != ?1",
        params![integrity::STATUS_SUSPICIOUS, session_id],
    )?;

    if updated == 0 {
        return Ok(());
    }

    let mut payload = json!({
        "reason": flag.reason,
        "wall_elapsed_ms": flag.wall_elapsed_ms,
        "drift_ms": flag.drift_ms,
        "integrity_status": integrity::STATUS_SUSPICIOUS,
    });
    if let Some(offset_ms) = flag.offset_ms {
        payload["offset_ms"] = json!(offset_ms);
    }
    integrity::append_session_event(
        conn,
        session_id,
        "integrity_flagged",
        &integrity::format_timestamp(flag.at),
        Some(runtime_ms),
        &payload.to_string(),
    )
}

/// A pause between two ticks, as each clock measured it.
#[derive(Debug, Clone)]
pub struct Pause {
    pub wall_ms: i64,
    pub monotonic_ms: i64,
    /// By the clock that counts through sleep, None where it does not read.
    pub since_boot_ms: Option<i64>,
    /// Where the tick after it lies on the PC's timeline, None where the
    /// clock does not read.
    pub place: Option<Place>,
    /// The step of the wall clock inside it that the session notes, the
    /// wall clock's part of the pause beyond the clock that counts through
    /// sleep. None where that clock did not measure it or it lies within
    /// what the pause may drift.
    pub clock_step_ms: Option<i64>,
}

/// Logs a pause between ticks, such as system sleep, that was left out of the
/// session time. `at` is the tick tracking resumed at. It notes the step of
/// the wall clock inside it that the pause gives, and `flag` goes in with it
/// when that step moved the session's clock too far.
pub fn record_tracking_gap(
    db: &Database,
    session_id: &str,
    runtime_ms: i64,
    pause: &Pause,
    at: DateTime<Utc>,
    flag: Option<&Flag>,
) -> Result<()> {
    let mut payload = json!({
        "wall_gap_ms": pause.wall_ms,
        "monotonic_gap_ms": pause.monotonic_ms,
    });
    if let Some(since_boot_ms) = pause.since_boot_ms {
        payload["since_boot_gap_ms"] = json!(since_boot_ms);
    }
    if let Some(place) = &pause.place {
        payload[PLACE_FIELD] = json!(place);
    }
    if let Some(step_ms) = pause.clock_step_ms {
        payload["clock_step_ms"] = json!(step_ms);
    }

    // The event and its pin go in together, so a failed pin cannot leave an
    // event that the next tick records a second time.
    db.with_transaction(|conn| {
        ensure_open(conn, session_id)?;
        integrity::append_session_event(
            conn,
            session_id,
            "tracking_gap",
            &integrity::format_timestamp(at),
            Some(runtime_ms),
            &payload.to_string(),
        )?;
        flag.map_or(Ok(()), |flag| {
            store_flag(conn, session_id, runtime_ms, flag)
        })
    })
}

/// A step of the wall clock that a running session notes.
#[derive(Debug, Clone)]
pub struct ClockStep {
    /// The moment of the last counted tick on the clock after the step.
    pub wall_after: DateTime<Utc>,
    /// How far the steps it notes moved the clock, signed: the step of one
    /// tick, or the small ones since the session's start that no event
    /// noted, added up.
    pub step_ms: i64,
    /// How far the monotonic clock, the clock that counts through sleep and
    /// the sleep reading moved in the tick that showed it.
    pub monotonic_ms: i64,
    pub since_boot_ms: Option<i64>,
    pub slept_ms: Option<i64>,
    /// How far the steps the session noted moved its clock with this one.
    pub offset_ms: i64,
    /// Where the last counted tick lies on the PC's timeline, None where the
    /// clock does not read.
    pub place: Option<Place>,
}

/// Notes a step of the wall clock in a running session with `runtime_ms`,
/// in one write with the checkpoint `before` it, as of the last counted
/// tick on the clock before the step and so at the step's place, and with
/// the `flag` it raised. It
/// states no counters and no status, so the session's totals keep matching
/// its newest checkpoint. Refuses a session that is gone or closed.
pub fn record_clock_step(
    db: &Database,
    session_id: &str,
    runtime_ms: i64,
    before: Option<(&Checkpoint, &str, DateTime<Utc>)>,
    step: &ClockStep,
    flag: Option<&Flag>,
) -> Result<()> {
    let wall_before = step.wall_after - chrono::Duration::milliseconds(step.step_ms);
    let wall_after = integrity::format_timestamp(step.wall_after);
    let mut payload = json!({
        "wall_before": integrity::format_timestamp(wall_before),
        "wall_after": wall_after,
        "step_ms": step.step_ms,
        "monotonic_ms": step.monotonic_ms,
        "since_boot_ms": step.since_boot_ms,
        "slept_ms": step.slept_ms,
        "offset_ms": step.offset_ms,
    });
    if let Some(place) = &step.place {
        payload[PLACE_FIELD] = json!(place);
    }
    db.with_transaction(|conn| {
        ensure_open(conn, session_id)?;
        if let Some((checkpoint, status, at)) = before {
            store_checkpoint(
                conn,
                session_id,
                checkpoint,
                status,
                at,
                step.place.as_ref(),
            )?;
        }
        integrity::append_session_event(
            conn,
            session_id,
            "clock_step",
            &wall_after,
            Some(runtime_ms),
            &payload.to_string(),
        )?;
        flag.map_or(Ok(()), |flag| {
            store_flag(conn, session_id, runtime_ms, flag)
        })
    })
}

/// Closes a session nothing tracks any more, for example after a crash. It
/// ends where its record ends, the last moment the tracker saw it, not now.
/// Time past its newest pinned checkpoint counts up to one pin interval, and
/// a session that ran further, or was flagged, is Suspicious. A session a
/// phone's usage read holds open is refused, as only that phone's next read
/// knows its end. The log names what it kept, as nothing else shows what a
/// crash cost.
pub fn recover_session(db: &Database, session_id: &str, reason: &str) -> Result<Session> {
    let recovered_at = integrity::now_timestamp();

    let (recovered, recorded_runtime_ms) = db.with_transaction(|conn| {
        if read_from_usage(conn, session_id)? {
            return Err(VaultimeError::Tracking(
                "a session a phone's usage read holds open is never recovered".into(),
            ));
        }
        let session = attach_validated_status(conn, stored_session(conn, session_id)?)?;
        let status = if session.integrity_status == integrity::STATUS_SUSPICIOUS {
            integrity::STATUS_SUSPICIOUS
        } else {
            integrity::STATUS_RECOVERED
        };
        let events = integrity::load_session_events(conn, session_id)?;
        let mut ended_at_wall = events.last().map_or_else(
            || session.started_at_wall.clone(),
            |last| last.event_time_wall.clone(),
        );
        let recorded = [session.runtime_ms, session.active_ms, session.idle_ms];
        let limit = integrity::ledger::own_tail_limit(conn, session_id, &events)?;
        let [runtime_ms, active_ms, idle_ms] =
            limit.as_ref().map_or(recorded, |limit| limit.cap(recorded));
        // A capped session ends where its record's runtime reached the cap,
        // so a sleep or a step of the clock past the vouched checkpoint
        // moves the end with it.
        if limit.is_some_and(|limit| limit.exceeded_by(recorded))
            && let Some(end) = slices::wall_at_runtime(&events, runtime_ms)
                .and_then(chrono::DateTime::from_timestamp_millis)
        {
            ended_at_wall = integrity::format_timestamp(end);
        }

        let updated = conn.execute(
            "UPDATE sessions
                 SET ended_at_wall = ?1,
                     integrity_status = ?2,
                     closed_cleanly = 0,
                     runtime_ms = ?4,
                     elapsed_monotonic_ms = ?4,
                     active_ms = ?5,
                     idle_ms = ?6
                 WHERE id = ?3 AND ended_at_wall IS NULL",
            params![
                ended_at_wall,
                status,
                session_id,
                runtime_ms,
                active_ms,
                idle_ms
            ],
        )?;

        if updated == 0 {
            return Err(VaultimeError::Tracking(
                "session not found or already closed".into(),
            ));
        }

        let mut payload = json!({
            "reason": reason,
            "ended_at_wall": ended_at_wall,
            "runtime_ms": runtime_ms,
            "active_ms": active_ms,
            "idle_ms": idle_ms,
            "integrity_status": status,
            "closed_cleanly": false,
        });
        integrity::ledger::note_later(&mut payload)?;
        integrity::append_session_event(
            conn,
            session_id,
            "recovered",
            &recovered_at,
            Some(runtime_ms),
            &payload.to_string(),
        )?;
        slices::rebuild_session_and_around(conn, session_id)?;

        Ok((
            stored_session(conn, session_id).map_err(map_db)?,
            recorded[0],
        ))
    })?;
    let capped = if recovered.runtime_ms < recorded_runtime_ms {
        format!(
            ", capped from {recorded_runtime_ms}ms at one pin interval past its newest pinned checkpoint"
        )
    } else {
        String::new()
    };
    info!(
        "recovered session {session_id} ({reason}): ends {}, runtime {}ms, active {}ms, idle {}ms, {}{capped}",
        recovered.ended_at_wall.as_deref().unwrap_or("?"),
        recovered.runtime_ms,
        recovered.active_ms,
        recovered.idle_ms,
        recovered.integrity_status,
    );
    Ok(recovered)
}

/// The sessions `device_id` recorded that have not been closed yet, those
/// a tracker runs or ran. Those of other PCs stay open until a merge brings
/// their end, as only the PC that recorded a session may close it, and so do
/// those a phone's usage read holds open, see `not_held_by_a_read`.
pub fn get_active_sessions(db: &Database, device_id: &str) -> Result<Vec<Session>> {
    db.with_conn(|conn| get_active_sessions_in(conn, device_id))
}

/// `get_active_sessions` on `conn`, as in the transaction of the page that
/// asks.
pub(crate) fn get_active_sessions_in(conn: &Connection, device_id: &str) -> Result<Vec<Session>> {
    tracked_open_in(conn, device_id)?
        .into_iter()
        .map(|session| attach_validated_status(conn, session))
        .collect()
}

/// The ids of every session `device_id` recorded.
pub(crate) fn ids_of_device(db: &Database, device_id: &str) -> Result<HashSet<String>> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare("SELECT id FROM sessions WHERE device_id = ?1")?;
        let rows = stmt.query_map([device_id], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    })
}

/// The open sessions a tracker of `device_id` runs or ran, as stored and
/// unchecked, see `get_active_sessions`, for the tracker, which looks for
/// those it does not run each time the library changed.
pub(crate) fn left_open(db: &Database, device_id: &str) -> Result<Vec<Session>> {
    db.with_conn(|conn| tracked_open_in(conn, device_id))
}

/// The open sessions a tracker of `device_id` runs or ran, as stored, see
/// `get_active_sessions`.
fn tracked_open_in(conn: &Connection, device_id: &str) -> Result<Vec<Session>> {
    // Named, so a lost index fails loudly instead of slowing every poll.
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT * FROM sessions INDEXED BY idx_sessions_running
             WHERE ended_at_wall IS NULL AND device_id = ?1 AND {}
             ORDER BY started_at_wall DESC",
        not_held_by_a_read()
    ))?;
    let rows = stmt.query_map([device_id], row_to_session)?;
    let sessions = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    // Those the PC this one took over left running run nowhere here.
    let left = if sessions.is_empty() {
        HashSet::new()
    } else {
        integrity::ledger::left_by_takeover(conn, device_id)?
    };
    Ok(sessions
        .into_iter()
        .filter(|session| !left.contains(&session.id))
        .collect())
}

/// The open sessions the tracker of this device runs, see
/// `get_active_sessions`, which a read places up to its latest tick, or up
/// to their last event before it resumed them. Every other session keeps
/// its time in the play slices, see `slices::place_session`. None where
/// this device has no id yet.
pub(crate) fn running_here(conn: &Connection) -> Result<Vec<Session>> {
    match integrity::ledger::this_device() {
        Ok(this) => tracked_open_in(conn, &this),
        Err(_) => Ok(Vec::new()),
    }
}

/// Whether the tracker of this device runs `session`, see `running_here`.
pub(crate) fn runs_here(conn: &Connection, session: &Session) -> Result<bool> {
    if session.ended_at_wall.is_some()
        || integrity::ledger::this_device().ok().as_deref() != Some(session.device_id.as_str())
    {
        return Ok(false);
    }
    Ok(running_here(conn)?.iter().any(|open| open.id == session.id))
}

/// Shows an open session no tracker of `this_device` runs up to its last
/// event: one of another PC as it was when the backup it came with was
/// made, with the PC it was still running on, and so one the PC this one
/// took over left running, and one a phone's usage read holds open, here
/// or on another device, with that phone. One that phone never adds to
/// again is shown as left open there: one a restore brought back there, as
/// this phone's ledger or the phone's in the backups merged here shows, and
/// one another copy of its play took over from or that later play
/// follows, see `usage::copies::beside_copies`. Only what is shown changes,
/// the session stays open.
#[cfg(test)]
pub fn show_running_elsewhere(
    db: &Database,
    this_device: &str,
    sessions: &mut [Session],
) -> Result<()> {
    db.with_conn(|conn| show_running_elsewhere_in(conn, this_device, sessions))
}

/// `show_running_elsewhere` on `conn`, as in a transaction of the caller.
pub(crate) fn show_running_elsewhere_in(
    conn: &Connection,
    this_device: &str,
    sessions: &mut [Session],
) -> Result<()> {
    if sessions
        .iter()
        .all(|session| session.ended_at_wall.is_some())
    {
        return Ok(());
    }
    let left_elsewhere = crate::backup::merge::left_open_elsewhere(conn)?;
    {
        let left = integrity::ledger::left_by_takeover(conn, this_device)?;
        let mut last_event = conn.prepare_cached(
            "SELECT event_time_wall FROM session_events
                 WHERE session_id = ?1 ORDER BY sequence DESC LIMIT 1",
        )?;
        let mut pc_name =
            conn.prepare_cached("SELECT COALESCE(name, id) FROM devices WHERE id = ?1")?;
        for session in sessions
            .iter_mut()
            .filter(|session| session.ended_at_wall.is_none())
        {
            let held = read_from_usage(conn, &session.id)?;
            if !held && session.device_id == this_device && !left.contains(&session.id) {
                continue;
            }
            let last: Option<String> = last_event
                .query_row([&session.id], |row| row.get(0))
                .optional()?;
            let name: Option<String> = pc_name
                .query_row([&session.device_id], |row| row.get(0))
                .optional()?;
            let name = name.unwrap_or_else(|| session.device_id.clone());
            session.ended_at_wall = Some(last.unwrap_or_else(|| session.started_at_wall.clone()));
            let beside = if held {
                crate::tracking::usage::copies::beside_copies(conn, &session.id)?
            } else {
                None
            };
            let left_by_a_restore = held
                && if session.device_id == this_device {
                    integrity::ledger::pinned_before_a_handover(conn, &session.id)?
                } else {
                    left_elsewhere.contains(&session.id)
                };
            let left_open = held
                && (left_by_a_restore
                    || beside
                        .is_some_and(|beside| beside.later_copy || beside.taken_over_at.is_some()));
            if left_open {
                session.left_open_on = Some(name);
                session.left_by_a_restore = left_by_a_restore;
            } else if held {
                session.held_on = Some(name);
            } else {
                session.still_running_on = Some(name);
            }
        }
        Ok(())
    }
}

/// Takes into `session` what `show_running_elsewhere_in` set on `shown`, a
/// copy of it shown in the same read, so a page that read the copy shows
/// the session alike without working it out again.
pub(crate) fn take_shown(session: &mut Session, shown: &Session) {
    if shown.ended_at_wall.is_some() {
        session.ended_at_wall.clone_from(&shown.ended_at_wall);
    }
    if shown.left_open_on.is_some() {
        session.left_open_on.clone_from(&shown.left_open_on);
        session.left_by_a_restore = shown.left_by_a_restore;
    }
    if shown.held_on.is_some() {
        session.held_on.clone_from(&shown.held_on);
    }
    if shown.still_running_on.is_some() {
        session.still_running_on.clone_from(&shown.still_running_on);
    }
}

/// A session running on this PC, with the title of the game it is shown as.
#[derive(Debug, Clone)]
pub struct RunningSession {
    pub session_id: String,
    /// The game it shows as, through its link.
    pub game_id: String,
    pub game_title: String,
    /// Whether the player hid that game, so it shows by no title.
    pub hidden: bool,
    pub runtime_ms: i64,
}

/// The sessions running on `device_id`, oldest first, without those a
/// phone's usage read holds open. It skips the integrity check, so it stays
/// cheap to call often.
#[cfg(test)]
pub fn running_on(db: &Database, device_id: &str) -> Result<Vec<RunningSession>> {
    db.with_conn(|conn| running_on_in(conn, device_id))
}

/// `running_on` on `conn`, as in a transaction of the caller.
#[cfg(any(desktop, test))]
pub(crate) fn running_on_in(
    conn: &rusqlite::Connection,
    device_id: &str,
) -> Result<Vec<RunningSession>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT sessions.id, games.id, games.title, games.is_hidden, sessions.runtime_ms
             FROM sessions INDEXED BY idx_sessions_running
             JOIN games ON games.id = COALESCE(
                 (SELECT linked_game_id FROM game_links
                  WHERE game_links.game_id = sessions.game_id),
                 sessions.game_id)
             WHERE sessions.ended_at_wall IS NULL AND sessions.device_id = ?1 AND {}
             ORDER BY sessions.started_at_wall",
        not_held_by_a_read()
    ))?;
    let rows = stmt.query_map([device_id], |row| {
        Ok(RunningSession {
            session_id: row.get(0)?,
            game_id: row.get(1)?,
            game_title: row.get(2)?,
            hidden: row.get(3)?,
            runtime_ms: row.get(4)?,
        })
    })?;
    let mut running = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    if !running.is_empty() {
        let left = integrity::ledger::left_by_takeover(conn, device_id)?;
        running.retain(|session| !left.contains(&session.session_id));
    }
    Ok(running)
}

/// Runtime of one game that a launcher may have counted as well.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LauncherRuntime {
    /// Tracked sessions, each at the length the tracker recorded before any
    /// correction, since the launcher saw the game run that long. They count
    /// only for a copy of the game that launcher started.
    pub tracked_ms: i64,
    /// Sessions added by hand that the player said that launcher counted.
    pub manual_ms: i64,
}

/// Runtime per game id that `launcher` may have counted as well, for each
/// game as it was recorded, links left to the caller. Only sessions that
/// ended by `ended_by` count, as a launcher's number is a snapshot. Nearly
/// all have, so the index on the end is left out of the read. An event
/// whose payload is not JSON names no earlier length and no launcher.
pub fn launcher_runtime_by_game(
    db: &Database,
    launcher: &str,
    ended_by: &str,
) -> Result<std::collections::HashMap<String, LauncherRuntime>> {
    db.with_conn(|conn| launcher_runtime_by_game_in(conn, launcher, ended_by))
}

/// `launcher_runtime_by_game` on `conn`, as in a transaction of the caller.
pub(crate) fn launcher_runtime_by_game_in(
    conn: &rusqlite::Connection,
    launcher: &str,
    ended_by: &str,
) -> Result<std::collections::HashMap<String, LauncherRuntime>> {
    let mut stmt = conn.prepare_cached(
        "SELECT sessions.game_id,
                 SUM(CASE WHEN manual.id IS NULL THEN COALESCE(
                     (SELECT CASE WHEN json_valid(first.payload_json)
                          THEN json_extract(first.payload_json, '$.previous.runtime_ms') END
                      FROM session_events AS first
                      WHERE first.session_id = sessions.id
                        AND first.event_type = 'corrected'
                      ORDER BY first.sequence LIMIT 1),
                     sessions.runtime_ms) ELSE 0 END),
                 SUM(CASE WHEN manual.id IS NOT NULL THEN sessions.runtime_ms ELSE 0 END)
             FROM sessions
             LEFT JOIN session_events AS manual
                 ON manual.session_id = sessions.id AND manual.event_type = 'added_manually'
             WHERE (manual.id IS NULL
                OR CASE WHEN json_valid(manual.payload_json)
                    THEN json_extract(manual.payload_json, '$.launcher') END = ?1)
                AND +sessions.ended_at_wall <= ?2
             GROUP BY sessions.game_id",
    )?;
    let rows = stmt.query_map([launcher, ended_by], |row| {
        Ok((
            row.get::<_, String>(0)?,
            LauncherRuntime {
                tracked_ms: row.get(1)?,
                manual_ms: row.get(2)?,
            },
        ))
    })?;
    rows.collect::<rusqlite::Result<_>>().map_err(map_db)
}

/// Newest first.
#[cfg(test)]
pub fn list_sessions_for_game(db: &Database, game_id: &str) -> Result<Vec<Session>> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT * FROM sessions
                 WHERE game_id = ?1
                 ORDER BY started_at_wall DESC",
        )?;

        let rows = stmt.query_map([game_id], row_to_session)?;
        let sessions = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        sessions
            .into_iter()
            .map(|session| attach_validated_status(conn, session))
            .collect()
    })
}

/// Newest first.
pub fn list_all_sessions(db: &Database) -> Result<Vec<Session>> {
    Ok(list_sessions_checked(db, Checks::All)?.0)
}

/// What a listing does with closed sessions whose check it does not remember.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checks {
    /// Checks their chains.
    All,
    /// Leaves them unchecked, with their stored status, for a quick first look.
    Remembered,
}

/// Every session, newest first, with the ids of those whose chain is not
/// checked yet, which only `Checks::Remembered` leaves. A session whose check
/// fails shows as Suspicious.
pub fn list_sessions_checked(db: &Database, checks: Checks) -> Result<(Vec<Session>, Vec<String>)> {
    // One full listing at a time, so a second one waits for the checks of
    // the first and takes them as remembered.
    let _full = (checks == Checks::All).then(|| {
        db.listing_lock()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    });
    let mut listing = db.with_conn(listed_in)?;
    if checks == Checks::All {
        check_listed(db, &mut listing)?;
    }
    Ok((listing.sessions, listing.unchecked))
}

/// Every session, newest first, as `listed_in` reads them.
pub(crate) struct Listing {
    pub(crate) sessions: Vec<Session>,
    /// Those whose chain is not checked yet, with their stored status.
    pub(crate) unchecked: Vec<String>,
    /// Their rows as the listing read them, to tell one that changed
    /// before a reader checked it.
    read: HashMap<String, Session>,
    /// The generation of the checks the listing read.
    generation: u64,
}

/// Every session, newest first, with the checks remembered for them, so a
/// row and its check are compared as of the same moment, on `conn`, as in
/// the transaction of the page that lists them. The tracker waits for this
/// read, tens of milliseconds even for a history of years. An open
/// session's chain grows with every checkpoint, so it is checked every
/// time.
pub(crate) fn listed_in(conn: &Connection) -> Result<Listing> {
    let mut stmt = conn.prepare_cached("SELECT * FROM sessions ORDER BY started_at_wall DESC")?;
    let mut sessions = stmt
        .query_map([], row_to_session)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut reasons = integrity::remembered_checks(conn, &sessions)?;
    for (session, reason) in sessions.iter().zip(&mut reasons) {
        if session.ended_at_wall.is_none() {
            *reason = Some(integrity::validate_session_history(conn, session)?);
        }
    }
    let mut unchecked = Vec::new();
    let mut read = HashMap::new();
    for (session, reason) in sessions.iter_mut().zip(reasons) {
        if let Some(reason) = reason {
            let checked_now = session.ended_at_wall.is_none();
            show_check(session, reason, checked_now);
        } else {
            unchecked.push(session.id.clone());
            read.insert(session.id.clone(), session.clone());
        }
    }
    Ok(Listing {
        sessions,
        unchecked,
        read,
        generation: integrity::check_generation(),
    })
}

/// Checks the chains `listing` left unchecked, on the readers of `db` side
/// by side, see `check_chains`, after the read of the page, so the tracker
/// never waits for them, and shows each as it came out. One whose row
/// changed or went meanwhile keeps its stored status and stays unchecked,
/// as the listing shows it as read, and the change moves the library's
/// revision, which brings a new listing.
pub(crate) fn check_listed(db: &Database, listing: &mut Listing) -> Result<()> {
    if listing.unchecked.is_empty() {
        return Ok(());
    }
    let ids: Vec<&str> = listing.unchecked.iter().map(String::as_str).collect();
    let mut checked = check_chains(db, &ids, listing.generation)?;
    let mut changed = Vec::new();
    for session in &mut listing.sessions {
        let Some(found) = checked.remove(&session.id) else {
            continue;
        };
        let read = listing.read.get(&session.id);
        match found {
            Some((now, reason)) if read.is_some_and(|read| integrity::reads_alike(read, &now)) => {
                show_check(session, reason, true);
            }
            _ => changed.push(session.id.clone()),
        }
    }
    listing.unchecked = changed;
    listing.read.clear();
    Ok(())
}

/// Why each of the sessions `read` fails its check, None for one that
/// passes, checked on the readers of `db` side by side after the read of a
/// page, as of the checks of `generation` it read, see `check_chains`. One
/// whose row changed or went meanwhile is left out, as the page shows it as
/// read. A write the library loads moves its revision, which brings a new
/// read, but a checkpoint of a session the tracker here runs does not, so
/// that one stays unchecked until the page reads again.
pub(crate) fn check_read(
    db: &Database,
    read: &[Session],
    generation: u64,
) -> Result<HashMap<String, Option<String>>> {
    let ids: Vec<&str> = read.iter().map(|session| session.id.as_str()).collect();
    let mut checked = check_chains(db, &ids, generation)?;
    Ok(read
        .iter()
        .filter_map(|session| match checked.remove(&session.id)? {
            Some((now, reason)) if integrity::reads_alike(session, &now) => {
                Some((session.id.clone(), reason))
            }
            _ => None,
        })
        .collect())
}

/// Shows each of `sessions`, as stored, Suspicious where its check fails:
/// a closed one as remembered while its row and the history stay as they
/// were, else checked now on `conn` and remembered, as a page that shows a
/// few sessions reads them in one transaction.
pub(crate) fn show_checks_in(conn: &Connection, sessions: &mut [Session]) -> Result<()> {
    let remembered = integrity::remembered_checks(conn, sessions)?;
    let generation = integrity::check_generation();
    for (session, remembered) in sessions.iter_mut().zip(remembered) {
        let (reason, checked_now) = match remembered {
            Some(reason) if session.ended_at_wall.is_some() => (reason, false),
            _ => (
                integrity::check_and_remember(conn, session, generation)?,
                true,
            ),
        };
        show_check(session, reason, checked_now);
    }
    Ok(())
}

/// Shows a failed check as Suspicious, and logs why when it was checked just now.
fn show_check(session: &mut Session, reason: Option<String>, checked_now: bool) {
    if let Some(reason) = reason {
        if checked_now {
            warn!("session {} failed validation: {reason}", session.id);
        }
        session.integrity_status = integrity::STATUS_SUSPICIOUS.into();
    }
}

/// A session as checked, or `None` when it was removed meanwhile.
type CheckedSession = Option<(Session, Option<String>)>;

/// Why each of the sessions `ids` fails its check, None for one that
/// passes, by id: a closed one as remembered while its row and the history
/// stay as they were, the others checked on the readers of `db` side by
/// side, see `check_chains`. A session removed meanwhile is left out.
pub(crate) fn chain_checks(
    db: &Database,
    ids: &[String],
) -> Result<HashMap<String, Option<String>>> {
    let (sessions, remembered, generation) = db.with_conn(|conn| {
        let mut sessions = Vec::with_capacity(ids.len());
        for id in ids {
            sessions.extend(stored_session(conn, id).optional()?);
        }
        let remembered = integrity::remembered_checks(conn, &sessions)?;
        Ok((sessions, remembered, integrity::check_generation()))
    })?;
    let mut reasons = HashMap::with_capacity(sessions.len());
    let mut unchecked = Vec::new();
    for (session, remembered) in sessions.iter().zip(remembered) {
        match remembered {
            Some(reason) if session.ended_at_wall.is_some() => {
                reasons.insert(session.id.clone(), reason);
            }
            _ => unchecked.push(session.id.as_str()),
        }
    }
    for (id, checked) in check_chains(db, &unchecked, generation)? {
        if let Some((_, reason)) = checked {
            reasons.insert(id, reason);
        }
    }
    Ok(reasons)
}

/// Checks the chains of the sessions `ids` and remembers the results. On a
/// database file they are shared out among read-only connections, which
/// read the history while the app goes on writing, each session with its
/// chain in one read transaction.
fn check_chains(
    db: &Database,
    ids: &[&str],
    generation: u64,
) -> Result<HashMap<String, CheckedSession>> {
    let check = |conn: &Connection, id: &str| -> Result<CheckedSession> {
        let Some(session) = stored_session(conn, id).optional()? else {
            return Ok(None);
        };
        let reason = integrity::check_and_remember(conn, &session, generation)?;
        Ok(Some((session, reason)))
    };
    let mut checked = HashMap::with_capacity(ids.len());
    // The first on the app's connection, which works out the state of the
    // ledgers once for all readers.
    let Some((first, rest)) = ids.split_first() else {
        return Ok(checked);
    };
    checked.insert(
        (*first).to_owned(),
        db.with_conn(|conn| check(conn, first))?,
    );

    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(CHAIN_CHECK_THREADS_MAX)
        .min(rest.len().div_ceil(CHAIN_CHECKS_PER_THREAD_MIN));
    // Without readers, a database in memory or one that fails to open, the
    // app's connection checks the rest.
    let readers: Option<Vec<Connection>> = if threads > 1 {
        (0..threads)
            .map(|_| {
                db.reader()
                    .inspect_err(|error| warn!("chains checked one at a time: {error}"))
                    .ok()
                    .flatten()
            })
            .collect()
    } else {
        None
    };
    let Some(readers) = readers else {
        for id in rest {
            checked.insert((*id).to_owned(), db.with_conn(|conn| check(conn, id))?);
        }
        return Ok(checked);
    };
    // A test plays its PC on its own thread, which the readers play too.
    #[cfg(test)]
    let acting = integrity::ledger::acting();
    let parts = std::thread::scope(|scope| {
        let workers: Vec<_> = readers
            .into_iter()
            .enumerate()
            .map(|(part, conn)| {
                #[cfg(test)]
                let acting = acting.clone();
                scope.spawn(move || -> Result<Vec<(String, CheckedSession)>> {
                    #[cfg(test)]
                    integrity::ledger::act_as(acting.as_ref());
                    rest.iter()
                        .skip(part)
                        .step_by(threads)
                        .map(|id| {
                            let read = conn.unchecked_transaction()?;
                            let session = check(&read, id)?;
                            drop(read);
                            Ok(((*id).to_owned(), session))
                        })
                        .collect()
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|worker| {
                worker
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect::<Result<Vec<_>>>()
    })?;
    checked.extend(parts.into_iter().flatten());
    Ok(checked)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::connection::Database;
    use crate::db::models::CreateGame;
    use crate::db::repo::{devices, games};
    use crate::tracking::usage::USAGE_SOURCE;

    const DEV_ID: &str = "test-device";

    fn get_session(db: &Database, id: &str) -> Result<Session> {
        db.with_conn(|conn| {
            let session = stored_session(conn, id)?;
            attach_validated_status(conn, session)
        })
    }

    fn test_db() -> Database {
        let db = Database::open_in_memory().expect("in-memory db");
        devices::ensure_device(&db, DEV_ID, "linux", "0.1.0").unwrap();
        db
    }

    fn test_flag() -> Flag<'static> {
        Flag {
            reason: "test_reason",
            at: Utc::now(),
            wall_elapsed_ms: 0,
            drift_ms: 0,
            offset_ms: None,
        }
    }

    fn seed_game(db: &Database) -> String {
        let game = games::create_game(
            db,
            &CreateGame {
                title: "Test Game".into(),
                executable_path: Some("/usr/bin/test-game".into()),
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();
        game.id
    }

    #[test]
    fn launcher_runtime_skips_bad_payloads() {
        let db = test_db();
        let game_id = seed_game(&db);
        let tracked = create_session(&db, &game_id, DEV_ID).unwrap();
        end_session(&db, &tracked.id, 60_000, 60_000, 0, integrity::STATUS_LOCAL).unwrap();
        let added = create_session(&db, &game_id, DEV_ID).unwrap();
        end_session(&db, &added.id, 30_000, 30_000, 0, integrity::STATUS_LOCAL).unwrap();
        // A correction and a start by hand whose payloads are not JSON, as a
        // backup of a PC never seen may bring them.
        db.with_conn(|conn| {
            for (id, session, kind) in [
                ("fixed", &tracked.id, "corrected"),
                ("by-hand", &added.id, "added_manually"),
            ] {
                conn.execute(
                    "INSERT INTO session_events
                         (id, session_id, sequence, event_type, event_time_wall, payload_json)
                         VALUES (?1, ?2, 99, ?3, '2026-11-30T20:00:00.000Z', 'not json')",
                    params![id, session, kind],
                )?;
            }
            Ok(())
        })
        .unwrap();
        let runtime = launcher_runtime_by_game(&db, "steam", "9999-12-31T00:00:00.000Z").unwrap();
        // The tracked one at its row's length, the one by hand for no launcher.
        let expected = LauncherRuntime {
            tracked_ms: 60_000,
            manual_ms: 0,
        };
        assert_eq!(runtime.get(&game_id), Some(&expected));
    }

    #[test]
    fn running_here_listed_as_shown() {
        // Sessions of a linked install list as the game it counts as.
        let db = test_db();
        devices::ensure_device(&db, "other", "linux", "0.1.0").unwrap();
        let game_id = seed_game(&db);
        let copy = games::create_game(
            &db,
            &CreateGame {
                title: "Second Install".into(),
                executable_path: Some("/opt/test-game".into()),
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap()
        .id;
        games::link_game(&db, &copy, Some(&game_id)).unwrap();
        let start = chrono::Utc::now() - chrono::TimeDelta::minutes(5);
        let first = create_session_at(&db, &copy, DEV_ID, start).unwrap();
        let second = create_session(&db, &game_id, DEV_ID).unwrap();
        let ended = create_session(&db, &game_id, DEV_ID).unwrap();
        end_session(&db, &ended.id, 60_000, 60_000, 0, integrity::STATUS_LOCAL).unwrap();
        create_session(&db, &game_id, "other").unwrap();

        let running = running_on(&db, DEV_ID).unwrap();
        assert!(
            running
                .iter()
                .all(|session| session.game_id == game_id && !session.hidden)
        );
        let listed: Vec<(&str, &str)> = running
            .iter()
            .map(|session| (session.session_id.as_str(), session.game_title.as_str()))
            .collect();
        assert_eq!(
            listed,
            [
                (first.id.as_str(), "Test Game"),
                (second.id.as_str(), "Test Game")
            ]
        );
    }

    #[test]
    fn create_and_get() {
        let db = test_db();
        let game_id = seed_game(&db);
        let session = create_session(&db, &game_id, DEV_ID).unwrap();

        assert_eq!(session.game_id, game_id);
        assert_eq!(session.device_id, DEV_ID);
        assert!(session.ended_at_wall.is_none());
        assert!(!session.closed_cleanly);

        let fetched = get_session(&db, &session.id).unwrap();
        assert_eq!(fetched.id, session.id);
    }

    #[test]
    fn end_session_closes_cleanly() {
        let db = test_db();
        let game_id = seed_game(&db);
        let session = create_session(&db, &game_id, DEV_ID).unwrap();

        let ended = end_session(
            &db,
            &session.id,
            60_000,
            45_000,
            15_000,
            integrity::STATUS_LOCAL,
        )
        .unwrap();
        assert!(ended.ended_at_wall.is_some());
        assert!(ended.closed_cleanly);
        assert_eq!(ended.runtime_ms, 60_000);
        assert_eq!(ended.active_ms, 45_000);
        assert_eq!(ended.idle_ms, 15_000);
    }

    #[test]
    fn end_already_closed_fails() {
        let db = test_db();
        let game_id = seed_game(&db);
        let session = create_session(&db, &game_id, DEV_ID).unwrap();
        end_session(&db, &session.id, 1000, 1000, 0, integrity::STATUS_LOCAL).unwrap();

        let result = end_session(&db, &session.id, 2000, 1500, 500, integrity::STATUS_LOCAL);
        assert!(result.is_err());
    }

    #[test]
    fn active_sessions_excludes_closed() {
        let db = test_db();
        let game_id = seed_game(&db);

        let s1 = create_session(&db, &game_id, DEV_ID).unwrap();
        let _s2 = create_session(&db, &game_id, DEV_ID).unwrap();
        end_session(&db, &s1.id, 5000, 4000, 1000, integrity::STATUS_LOCAL).unwrap();

        // Another PC's session still running in a restored backup is not
        // running here.
        devices::ensure_device(&db, "laptop", "linux", "0.1.0").unwrap();
        create_session(&db, &game_id, "laptop").unwrap();

        let active = get_active_sessions(&db, DEV_ID).unwrap();
        assert_eq!(active.len(), 1);
    }

    /// An open session as a phone's read of its usage history writes one.
    fn held_by_a_read(db: &Database, game_id: &str) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let start = "2026-11-30T20:00:00.000Z";
        db.with_transaction(|conn| {
            conn.execute(
                "INSERT INTO sessions (id, game_id, device_id, started_at_wall)
                     VALUES (?1, ?2, ?3, ?4)",
                params![id, game_id, DEV_ID, start],
            )?;
            let payload =
                json!({ "game_id": game_id, "device_id": DEV_ID, "source": USAGE_SOURCE });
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
        id
    }

    #[test]
    fn held_read_never_runs() {
        // A session a read holds is neither running here nor recovered.
        let db = test_db();
        let game_id = seed_game(&db);
        let held = held_by_a_read(&db, &game_id);
        let tracked = create_session(&db, &game_id, DEV_ID).unwrap();
        db.with_conn(|conn| {
            assert!(read_from_usage(conn, &held)?);
            assert!(!read_from_usage(conn, &tracked.id)?);
            Ok(())
        })
        .unwrap();

        let active: Vec<String> = get_active_sessions(&db, DEV_ID)
            .unwrap()
            .into_iter()
            .map(|session| session.id)
            .collect();
        assert_eq!(active, std::slice::from_ref(&tracked.id));
        let running: Vec<String> = running_on(&db, DEV_ID)
            .unwrap()
            .into_iter()
            .map(|session| session.session_id)
            .collect();
        assert_eq!(running, [tracked.id]);
        assert!(recover_session(&db, &held, "startup_orphan_cleanup").is_err());
        assert_eq!(get_session(&db, &held).unwrap().ended_at_wall, None);
    }

    #[test]
    fn untracked_open_ends_at_last() {
        // Open sessions no tracker here runs show up to their last event.
        let db = test_db();
        let game_id = seed_game(&db);
        let held = held_by_a_read(&db, &game_id);
        let tracked = create_session(&db, &game_id, DEV_ID).unwrap();
        devices::ensure_device(&db, "laptop", "linux", "0.1.0").unwrap();
        let theirs = create_session(&db, &game_id, "laptop").unwrap();

        let mut shown = vec![
            get_session(&db, &held).unwrap(),
            tracked.clone(),
            theirs.clone(),
        ];
        show_running_elsewhere(&db, DEV_ID, &mut shown).unwrap();
        let [held, tracked_shown, theirs_shown] = &shown[..] else {
            panic!("three sessions");
        };
        assert_eq!(held.held_on.as_deref(), Some(DEV_ID));
        assert_eq!(held.still_running_on, None);
        assert_eq!(
            held.ended_at_wall.as_deref(),
            Some("2026-11-30T20:00:00.000Z")
        );
        assert_eq!(
            tracked_shown.ended_at_wall, None,
            "the tracker here runs it"
        );
        assert_eq!(tracked_shown.held_on, None);
        assert_eq!(theirs_shown.still_running_on.as_deref(), Some("laptop"));
        assert_eq!(theirs_shown.held_on, None);
        assert_eq!(
            theirs_shown.ended_at_wall.as_ref(),
            Some(&theirs.started_at_wall)
        );
    }

    #[test]
    fn record_checkpoint_persists_progress() {
        let db = test_db();
        let game_id = seed_game(&db);
        let session = create_session(&db, &game_id, DEV_ID).unwrap();

        let checkpoint = Checkpoint {
            runtime_ms: 90_000,
            active_ms: 60_000,
            idle_ms: 30_000,
            wall_elapsed_ms: 91_000,
            drift_ms: 1_000,
        };
        let at = chrono::Utc::now();
        record_checkpoint(&db, &session.id, &checkpoint, integrity::STATUS_LOCAL, at).unwrap();

        let updated = get_session(&db, &session.id).unwrap();
        assert_eq!(updated.runtime_ms, 90_000);
        assert_eq!(updated.active_ms, 60_000);
        assert_eq!(updated.idle_ms, 30_000);
        assert!(updated.ended_at_wall.is_none());
    }

    #[test]
    fn suspicious_flag_updates_status() {
        let db = test_db();
        let game_id = seed_game(&db);
        let session = create_session(&db, &game_id, DEV_ID).unwrap();

        flag_session_suspicious(&db, &session.id, 0, &test_flag()).unwrap();

        let updated = get_session(&db, &session.id).unwrap();
        assert_eq!(updated.integrity_status, integrity::STATUS_SUSPICIOUS);
    }

    #[test]
    fn closed_refuses_flag_and_pause() {
        let db = test_db();
        let game_id = seed_game(&db);
        let session = create_session(&db, &game_id, DEV_ID).unwrap();
        end_session(&db, &session.id, 0, 0, 0, integrity::STATUS_LOCAL).unwrap();

        let flagged = flag_session_suspicious(&db, &session.id, 0, &test_flag());
        assert!(flagged.is_err());
        let pause = Pause {
            wall_ms: 60_000,
            monotonic_ms: 60_000,
            since_boot_ms: None,
            place: None,
            clock_step_ms: None,
        };
        let paused = record_tracking_gap(&db, &session.id, 0, &pause, Utc::now(), None);
        assert!(paused.is_err());
        // Nothing followed its end, so it still passes its check.
        let closed = get_session(&db, &session.id).unwrap();
        assert_eq!(closed.integrity_status, integrity::STATUS_LOCAL);
        assert!(flag_session_suspicious(&db, "gone", 0, &test_flag()).is_err());
    }

    #[test]
    fn recover_session_marks_recovered() {
        let db = test_db();
        let game_id = seed_game(&db);
        let session = create_session(&db, &game_id, DEV_ID).unwrap();

        let recovered = recover_session(&db, &session.id, "startup_orphan_cleanup").unwrap();
        assert_eq!(recovered.integrity_status, integrity::STATUS_RECOVERED);
        assert!(!recovered.closed_cleanly);
        assert!(recovered.ended_at_wall.is_some());
    }

    #[test]
    fn tampered_payload_marks_suspicious() {
        let db = test_db();
        let game_id = seed_game(&db);
        let session = create_session(&db, &game_id, DEV_ID).unwrap();
        end_session(
            &db,
            &session.id,
            60_000,
            45_000,
            15_000,
            integrity::STATUS_LOCAL,
        )
        .unwrap();

        db.with_conn(|conn| {
            conn.execute(
                "UPDATE session_events
                 SET payload_json = ?1
                 WHERE session_id = ?2 AND event_type = 'ended'",
                params![
                    r#"{"runtime_ms":61000,"active_ms":45000,"idle_ms":15000,"integrity_status":"local","closed_cleanly":true}"#,
                    session.id
                ],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();

        let tampered = get_session(&db, &session.id).unwrap();
        assert_eq!(tampered.integrity_status, integrity::STATUS_SUSPICIOUS);
    }

    #[test]
    fn tampered_chain_marks_suspicious() {
        let db = test_db();
        let game_id = seed_game(&db);
        let session = create_session(&db, &game_id, DEV_ID).unwrap();
        end_session(
            &db,
            &session.id,
            60_000,
            45_000,
            15_000,
            integrity::STATUS_LOCAL,
        )
        .unwrap();

        db.with_conn(|conn| {
            conn.execute(
                "UPDATE session_events
                 SET hash_self = 'tampered'
                 WHERE session_id = ?1 AND sequence = 1",
                [&session.id],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();

        let tampered = get_session(&db, &session.id).unwrap();
        assert_eq!(tampered.integrity_status, integrity::STATUS_SUSPICIOUS);
    }

    #[test]
    fn tampered_row_marks_suspicious() {
        let db = test_db();
        let game_id = seed_game(&db);
        let session = create_session(&db, &game_id, DEV_ID).unwrap();
        end_session(
            &db,
            &session.id,
            60_000,
            45_000,
            15_000,
            integrity::STATUS_LOCAL,
        )
        .unwrap();

        db.with_conn(|conn| {
            conn.execute(
                "UPDATE sessions
                 SET runtime_ms = 61_000
                 WHERE id = ?1",
                [&session.id],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();

        let tampered = get_session(&db, &session.id).unwrap();
        assert_eq!(tampered.integrity_status, integrity::STATUS_SUSPICIOUS);
    }

    #[test]
    fn list_for_game() {
        let db = test_db();
        let g1 = seed_game(&db);
        let g2 = games::create_game(
            &db,
            &CreateGame {
                title: "Other Game".into(),
                executable_path: None,
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap()
        .id;

        create_session(&db, &g1, DEV_ID).unwrap();
        create_session(&db, &g1, DEV_ID).unwrap();
        create_session(&db, &g2, DEV_ID).unwrap();

        let g1_sessions = list_sessions_for_game(&db, &g1).unwrap();
        assert_eq!(g1_sessions.len(), 2);

        let all = list_all_sessions(&db).unwrap();
        assert_eq!(all.len(), 3);
    }

    #[test]
    fn changed_row_stays_unchecked() {
        let db = test_db();
        devices::ensure_device(&db, DEV_ID, "linux", "0.1.0").unwrap();
        let game_id = seed_game(&db);
        let session = create_session(&db, &game_id, DEV_ID).unwrap();
        end_session(&db, &session.id, 60_000, 60_000, 0, integrity::STATUS_LOCAL).unwrap();
        let mut listing = db.with_conn(listed_in).unwrap();
        assert_eq!(listing.unchecked, std::slice::from_ref(&session.id));
        // A write lands between the page's read and the check.
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE sessions SET runtime_ms = 1 WHERE id = ?1",
                [&session.id],
            )
            .map_err(map_db)
        })
        .unwrap();
        check_listed(&db, &mut listing).unwrap();
        assert_eq!(listing.unchecked, std::slice::from_ref(&session.id));
        let shown = &listing.sessions[0];
        assert_eq!(shown.runtime_ms, 60_000);
        assert_eq!(shown.integrity_status, integrity::STATUS_LOCAL);
    }

    #[test]
    fn full_listing_checks_on_readers() {
        // A quick listing leaves chains nothing checked yet for later.
        let scratch = crate::test_support::scratch("checks");
        std::fs::create_dir_all(&scratch).unwrap();
        let path = scratch.join("vaultime.db");
        let db = Database::open(&path).unwrap();
        devices::ensure_device(&db, DEV_ID, "linux", "0.1.0").unwrap();
        let (game_id, other) = (seed_game(&db), seed_game(&db));
        // Enough for readers of their own wherever two threads run.
        let closed: Vec<String> = (0..=2 * CHAIN_CHECKS_PER_THREAD_MIN)
            .map(|_| {
                let session = create_session(&db, &game_id, DEV_ID).unwrap();
                end_session(&db, &session.id, 60_000, 60_000, 0, integrity::STATUS_LOCAL).unwrap();
                session.id
            })
            .collect();
        let running = create_session(&db, &game_id, DEV_ID).unwrap();
        let moved = &closed[CHAIN_CHECKS_PER_THREAD_MIN];
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE sessions SET game_id = ?1 WHERE id = ?2",
                params![other, moved],
            )
            .map_err(map_db)
        })
        .unwrap();

        // Nothing checked these closed sessions yet, the running one is
        // checked every time.
        let (quick, unchecked) = list_sessions_checked(&db, Checks::Remembered).unwrap();
        assert_eq!(quick.len(), closed.len() + 1);
        assert_eq!(unchecked.len(), closed.len());
        assert!(!unchecked.contains(&running.id));

        let (full, unchecked) = list_sessions_checked(&db, Checks::All).unwrap();
        assert!(unchecked.is_empty());
        assert_eq!(full.len(), closed.len() + 1);
        let status = |listed: &[Session], id: &str| {
            listed
                .iter()
                .find(|session| session.id == id)
                .unwrap()
                .integrity_status
                .clone()
        };
        assert_eq!(status(&full, moved), integrity::STATUS_SUSPICIOUS);
        assert_eq!(status(&full, &closed[0]), integrity::STATUS_LOCAL);
        // Other tests forget remembered checks at any time, so a check comes
        // back remembered or not at all, never with another result.
        let (again, unchecked) = list_sessions_checked(&db, Checks::Remembered).unwrap();
        for session in again
            .iter()
            .filter(|session| !unchecked.contains(&session.id))
        {
            assert_eq!(session.integrity_status, status(&full, &session.id));
        }

        drop(db);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[test]
    fn check_before_forget_not_remembered() {
        let db = test_db();
        let game_id = seed_game(&db);
        let session = create_session(&db, &game_id, DEV_ID).unwrap();
        let closed =
            end_session(&db, &session.id, 60_000, 60_000, 0, integrity::STATUS_LOCAL).unwrap();
        let before = integrity::check_generation();
        integrity::forget_checks();
        db.with_conn(|conn| {
            integrity::check_and_remember(conn, &closed, before)?;
            assert_eq!(
                integrity::remembered_checks(conn, std::slice::from_ref(&closed))?,
                vec![None]
            );
            Ok(())
        })
        .unwrap();
    }

    fn closed_session(db: &Database, game_id: &str) -> Session {
        let session = create_session(db, game_id, DEV_ID).unwrap();
        end_session(db, &session.id, 60_000, 60_000, 0, integrity::STATUS_LOCAL).unwrap()
    }

    /// The sessions a quick listing has no remembered check for.
    fn unchecked(db: &Database) -> Vec<String> {
        list_sessions_checked(db, Checks::Remembered).unwrap().1
    }

    /// A heartbeat after the end, which the check of a closed session fails.
    fn beat_after_the_end(db: &Database, session_id: &str) {
        db.with_conn(|conn| {
            integrity::append_session_event(
                conn,
                session_id,
                "heartbeat",
                &integrity::now_timestamp(),
                Some(60_000),
                &json!({ "runtime_ms": 60_000, "active_ms": 60_000, "idle_ms": 0 }).to_string(),
            )
        })
        .unwrap();
    }

    #[test]
    fn remembered_check_holds_until_change() {
        // The change is a new event of the session or a ledger entry naming it.
        let db = test_db();
        let game_id = seed_game(&db);
        let session = closed_session(&db, &game_id).id;
        let other = closed_session(&db, &game_id).id;
        // Other tests forget remembered checks at any time.
        let generation = integrity::check_generation();
        list_all_sessions(&db).unwrap();
        let left = unchecked(&db);
        if integrity::check_generation() == generation {
            assert!(left.is_empty());
        }

        // A ledger entry naming the session, as vouching for it adds.
        db.with_conn(|conn| {
            let (sequence, hash): (i64, String) = conn.query_row(
                "SELECT sequence, hash_self FROM session_events
                     WHERE session_id = ?1 ORDER BY sequence DESC LIMIT 1",
                [&session],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            integrity::ledger::adopt(conn, &session, sequence, &hash, DEV_ID, "merge", "backup")
        })
        .unwrap();
        let left = unchecked(&db);
        assert!(left.contains(&session));
        if integrity::check_generation() == generation {
            assert!(!left.contains(&other));
        }

        list_all_sessions(&db).unwrap();
        beat_after_the_end(&db, &session);
        assert!(unchecked(&db).contains(&session));
        let listed = list_all_sessions(&db).unwrap();
        let status = |id: &str| {
            listed
                .iter()
                .find(|listed| listed.id == id)
                .unwrap()
                .integrity_status
                .clone()
        };
        assert_eq!(status(&session), integrity::STATUS_SUSPICIOUS);
        assert_eq!(status(&other), integrity::STATUS_LOCAL);
    }

    #[test]
    fn any_row_field_drops_check() {
        // A change to any field of the row the remembered check read.
        let db = test_db();
        let game_id = seed_game(&db);
        let session = closed_session(&db, &game_id).id;
        let generation = integrity::check_generation();
        list_all_sessions(&db).unwrap();
        let remembered = !unchecked(&db).contains(&session);
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE sessions SET elapsed_monotonic_ms = elapsed_monotonic_ms + 1 WHERE id = ?1",
                [&session],
            )
            .map_err(map_db)
        })
        .unwrap();
        let left = unchecked(&db).contains(&session);
        // Other tests forget remembered checks at any time.
        if integrity::check_generation() == generation {
            assert!(remembered, "the check was remembered before the change");
        }
        assert!(left);
    }

    #[test]
    fn game_delete_forgets_checks() {
        let db = test_db();
        let kept = seed_game(&db);
        let gone = seed_game(&db);
        let session = closed_session(&db, &kept).id;
        closed_session(&db, &gone);
        let generation = integrity::check_generation();
        list_all_sessions(&db).unwrap();
        let remembered = !unchecked(&db).contains(&session);
        // Other tests forget remembered checks at any time.
        if integrity::check_generation() == generation {
            assert!(remembered);
        }
        games::delete_game(&db, &gone).unwrap();
        assert!(integrity::check_generation() > generation);
        assert!(unchecked(&db).contains(&session));
    }

    #[test]
    fn stale_snapshot_check_not_remembered() {
        // A reader's snapshot began before a new event of the session.
        let scratch = crate::test_support::scratch("snapshot");
        std::fs::create_dir_all(&scratch).unwrap();
        let path = scratch.join("vaultime.db");
        let db = Database::open(&path).unwrap();
        devices::ensure_device(&db, DEV_ID, "linux", "0.1.0").unwrap();
        let game_id = seed_game(&db);
        let session = closed_session(&db, &game_id);
        let reader = db.reader().unwrap().expect("a reader of the database file");
        let read = reader.unchecked_transaction().unwrap();
        let before = stored_session(&read, &session.id).unwrap();
        // Stored after the reader's snapshot began, so its check passes.
        beat_after_the_end(&db, &session.id);
        let generation = integrity::check_generation();
        assert_eq!(
            integrity::check_and_remember(&read, &before, generation).unwrap(),
            None
        );
        drop(read);
        assert!(unchecked(&db).contains(&session.id));

        drop(reader);
        drop(db);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[test]
    fn moved_session_is_caught() {
        // A session moved to another game in its row.
        let db = test_db();
        let game_id = seed_game(&db);
        let other = seed_game(&db);
        let session = create_session(&db, &game_id, DEV_ID).unwrap();
        end_session(&db, &session.id, 60_000, 60_000, 0, integrity::STATUS_LOCAL).unwrap();
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE sessions SET game_id = ?1 WHERE id = ?2",
                params![other, session.id],
            )?;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            get_session(&db, &session.id).unwrap().integrity_status,
            integrity::STATUS_SUSPICIOUS
        );
    }

    #[test]
    fn status_event_without_status_caught() {
        let db = test_db();
        let game_id = seed_game(&db);
        let session = create_session(&db, &game_id, DEV_ID).unwrap();
        db.with_conn(|conn| {
            integrity::append_session_event(
                conn,
                &session.id,
                "heartbeat",
                &integrity::now_timestamp(),
                Some(0),
                &json!({ "runtime_ms": 0, "active_ms": 0, "idle_ms": 0 }).to_string(),
            )
        })
        .unwrap();
        assert_eq!(
            get_session(&db, &session.id).unwrap().integrity_status,
            integrity::STATUS_SUSPICIOUS
        );
    }

    #[test]
    fn recovery_ends_at_record_end() {
        let db = test_db();
        let game_id = seed_game(&db);
        let session = create_session(&db, &game_id, DEV_ID).unwrap();
        let checkpoint = Checkpoint {
            runtime_ms: 5_000,
            active_ms: 5_000,
            idle_ms: 0,
            wall_elapsed_ms: 5_000,
            drift_ms: 0,
        };
        record_checkpoint(
            &db,
            &session.id,
            &checkpoint,
            integrity::STATUS_LOCAL,
            chrono::Utc::now(),
        )
        .unwrap();
        let last_heartbeat: String = db
            .with_conn(|conn| {
                conn.query_row(
                    "SELECT event_time_wall FROM session_events
                     WHERE session_id = ?1 ORDER BY sequence DESC LIMIT 1",
                    [&session.id],
                    |row| row.get(0),
                )
                .map_err(map_db)
            })
            .unwrap();

        let recovered = recover_session(&db, &session.id, "startup_orphan_cleanup").unwrap();
        assert_eq!(
            recovered.ended_at_wall.as_deref(),
            Some(last_heartbeat.as_str())
        );
        let checked = get_session(&db, &session.id).unwrap();
        assert_eq!(checked.integrity_status, integrity::STATUS_RECOVERED);
    }

    #[test]
    fn dropped_flag_false_manual_caught() {
        let db = test_db();
        let game_id = seed_game(&db);

        let flagged = create_session(&db, &game_id, DEV_ID).unwrap();
        flag_session_suspicious(&db, &flagged.id, 0, &test_flag()).unwrap();
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE sessions SET integrity_status = 'local' WHERE id = ?1",
                [&flagged.id],
            )?;
            Ok(())
        })
        .unwrap();
        // A heartbeat that claims the flag away, written through the chain.
        record_checkpoint(
            &db,
            &flagged.id,
            &Checkpoint::default(),
            integrity::STATUS_LOCAL,
            chrono::Utc::now(),
        )
        .unwrap();
        assert_eq!(
            get_session(&db, &flagged.id).unwrap().integrity_status,
            integrity::STATUS_SUSPICIOUS
        );

        let tracked = create_session(&db, &game_id, DEV_ID).unwrap();
        end_session(&db, &tracked.id, 0, 0, 0, integrity::STATUS_MANUAL).unwrap();
        assert_eq!(
            get_session(&db, &tracked.id).unwrap().integrity_status,
            integrity::STATUS_SUSPICIOUS
        );
    }

    #[test]
    fn listing_notices_changed_row() {
        // The row changes between two listings.
        let db = test_db();
        let game_id = seed_game(&db);
        let session = create_session(&db, &game_id, DEV_ID).unwrap();
        end_session(&db, &session.id, 60_000, 60_000, 0, integrity::STATUS_LOCAL).unwrap();
        assert_eq!(
            list_all_sessions(&db).unwrap()[0].integrity_status,
            integrity::STATUS_LOCAL
        );

        db.with_conn(|conn| {
            conn.execute(
                "UPDATE sessions SET runtime_ms = 999999 WHERE id = ?1",
                [&session.id],
            )?;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            list_all_sessions(&db).unwrap()[0].integrity_status,
            integrity::STATUS_SUSPICIOUS
        );
    }
}
