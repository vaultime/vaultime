// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Honest changes to the play history: correcting the time of a tracked
//! session and adding one by hand. Every change is an event in the session's
//! hash chain with the old values and the reason, and the session carries a
//! label that says it was changed. A suspicious session stays suspicious,
//! and a session added by hand stays Manual, since it was never tracked. A
//! phone's read session that the phone never adds to again stays as it is,
//! and a copy of its play takes the correction, see `write_copy`.

use std::collections::HashSet;
use std::time::Duration;

use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use crate::constants::{
    MANUAL_SESSION_MAX, SESSION_NOTE_MAX_CHARS, STEAM_SOURCE, USAGE_JOIN_GAP_MS,
};
use crate::db::connection::Database;
use crate::db::models::{Session, SessionEvent};
use crate::db::repo::games;
use crate::db::repo::sessions::{attach_validated_status, read_from_usage, stored_session};
use crate::error::{Result, VaultimeError};
use crate::integrity::{self, STATUS_EDITED, STATUS_MANUAL, STATUS_SUSPICIOUS};
use crate::playtime::{extent, slices};
use crate::tracking::usage::{CORRECTS_FIELD, READ_START, copies};

struct Timing {
    ended_at_wall: String,
    runtime_ms: i64,
    active_ms: i64,
    idle_ms: i64,
    /// The clock offset the new end lies at, which names one of the times a
    /// moment the clock showed twice, see `slices::counters_at`. None for
    /// the last time.
    offset_ms: Option<i64>,
}

fn parse_time(value: &str) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .map(|time| time.with_timezone(&Utc))
        .map_err(|_| VaultimeError::Invalid(format!("{value} is not a valid time")))
}

fn check_text(text: &str, required: bool) -> Result<&str> {
    let text = text.trim();
    if required && text.is_empty() {
        return Err(VaultimeError::Invalid("say why the time changes".into()));
    }
    if text.chars().count() > SESSION_NOTE_MAX_CHARS {
        return Err(VaultimeError::Invalid(format!(
            "a reason has at most {SESSION_NOTE_MAX_CHARS} characters"
        )));
    }
    Ok(text)
}

/// The session with the label its history supports, so a correction never
/// starts from a status someone changed by hand in the database.
fn load(conn: &rusqlite::Connection, session_id: &str) -> Result<Session> {
    let session = stored_session(conn, session_id)?;
    attach_validated_status(conn, session)
}

/// Wall time between `from` and `to` that the tracking gaps among `events`,
/// such as sleep, left out of the runtime. A gap event is written when
/// tracking resumes and covers the time before it.
fn gap_ms_between(events: &[SessionEvent], from: DateTime<Utc>, to: DateTime<Utc>) -> i64 {
    let gaps = events
        .iter()
        .filter(|event| event.event_type == "tracking_gap");
    let mut total = 0;
    for gap in gaps {
        let Ok(resumed_at) = parse_time(&gap.event_time_wall) else {
            continue;
        };
        // A gap too long for the clock is left out like one that does not read.
        let Some(gap_start) = serde_json::from_str::<Value>(&gap.payload_json)
            .ok()
            .and_then(|payload| payload["wall_gap_ms"].as_i64())
            .and_then(chrono::TimeDelta::try_milliseconds)
            .and_then(|gap| resumed_at.checked_sub_signed(gap))
        else {
            continue;
        };
        let overlap = resumed_at.min(to) - gap_start.max(from);
        total += overlap.num_milliseconds().max(0);
    }
    total
}

/// What a session keeps when it counts only up to `new_end`. Its checkpoints
/// tell how much active and idle time it recorded between the time its
/// clock showed `new_end`, at the clock offset `offset_ms` where it showed
/// it twice or else the last time, and its current end, so a new end may be
/// any moment the clock showed while it ran, also past a step of the clock,
/// and exactly that comes out, so sleep, which never counted, stays out, and
/// a session an earlier correction lowered loses only the cut part. A
/// session without checkpoints inside, like one added by hand, loses idle
/// time first, then active time, and sleep in the cut part is not taken out
/// again. `events` are the session's own, in order.
fn trim_timing(
    session: &Session,
    events: &[SessionEvent],
    new_end: DateTime<Utc>,
    offset_ms: Option<i64>,
) -> Result<Timing> {
    let Some(old_end) = session.ended_at_wall.as_deref() else {
        return Err(running());
    };
    let (start, old_end) = (parse_time(&session.started_at_wall)?, parse_time(old_end)?);
    let ended_at_wall = integrity::format_timestamp(new_end);
    if events.iter().any(|event| event.event_type == "heartbeat") {
        let (Some([_, active_then, idle_then]), Some([_, active_now, idle_now])) = (
            slices::counters_at(events, new_end.timestamp_millis(), offset_ms),
            slices::counters_at(events, old_end.timestamp_millis(), None),
        ) else {
            return Err(VaultimeError::Invalid(
                "the new end has to be a time the session's clock showed while it ran".into(),
            ));
        };
        let active_ms = (session.active_ms - (active_now - active_then).max(0)).max(0);
        let idle_ms = (session.idle_ms - (idle_now - idle_then).max(0)).max(0);
        return Ok(Timing {
            ended_at_wall,
            runtime_ms: active_ms + idle_ms,
            active_ms,
            idle_ms,
            offset_ms,
        });
    }
    if new_end < start || new_end > old_end {
        return Err(VaultimeError::Invalid(
            "the new end has to lie within the session".into(),
        ));
    }
    let removed = ((old_end - new_end).num_milliseconds()
        - gap_ms_between(events, new_end, old_end))
    .clamp(0, session.runtime_ms);
    let idle_cut = removed.min(session.idle_ms);
    let active_cut = (removed - idle_cut).min(session.active_ms);
    Ok(Timing {
        ended_at_wall,
        runtime_ms: session.runtime_ms - removed,
        active_ms: session.active_ms - active_cut,
        idle_ms: session.idle_ms - idle_cut,
        offset_ms: None,
    })
}

/// Counts a session only up to `ended_at`, for a game left running after play,
/// at the last time its clock showed it.
pub fn trim_session(
    db: &Database,
    session_id: &str,
    ended_at: &str,
    reason: &str,
) -> Result<Session> {
    trim_session_at(db, session_id, ended_at, None, reason)
}

/// `trim_session` at the time the clock showed `ended_at` at the clock
/// offset `offset_ms`, one of the stretches `preview_trim` names, which
/// tells the times a moment the clock showed twice apart. None for the
/// last time.
pub fn trim_session_at(
    db: &Database,
    session_id: &str,
    ended_at: &str,
    offset_ms: Option<i64>,
    reason: &str,
) -> Result<Session> {
    let reason = check_text(reason, true)?;
    let new_end = parse_time(ended_at)?;
    // The correction is pinned with this PC's key, which a restore swaps.
    let _ledger = crate::backup::ledger_moves(db);
    db.with_transaction(|conn| {
        let session = target(conn, session_id)?.written(conn)?;
        let events = integrity::load_session_events(conn, &session.id)?;
        let timing = trim_timing(&session, &events, new_end, offset_ms)?;
        apply_correction(conn, &session, &timing, reason)
    })
}

/// The runtime, active and idle time a session would keep when it counted
/// only up to `ended_at`, at the clock offset `offset_ms` as
/// `trim_session_at` reads it, without changing anything, and where a new
/// end may lie. For a session a copy would take the correction for, see
/// `target`, what that copy would keep.
pub fn preview_trim(
    db: &Database,
    session_id: &str,
    ended_at: &str,
    offset_ms: Option<i64>,
) -> Result<TrimPreview> {
    let new_end = parse_time(ended_at)?;
    db.with_conn(|conn| {
        let (session, events) = match target(conn, session_id)? {
            Target::Session(session) => {
                let events = integrity::load_session_events(conn, &session.id)?;
                (session, events)
            }
            Target::NewCopy(left) => copy_of(conn, &left)?,
        };
        let timing = trim_timing(&session, &events, new_end, offset_ms)?;
        Ok(TrimPreview {
            runtime_ms: timing.runtime_ms,
            active_ms: timing.active_ms,
            idle_ms: timing.idle_ms,
            shown: shown_stretches(&session, &events),
        })
    })
}

/// The stretches a new end of `session` may lie in, as `trim_timing` reads
/// them: those its clock showed while it ran, each with the clock offset it
/// lies at, else from its start to its end, none when that runs backwards.
fn shown_stretches(session: &Session, events: &[SessionEvent]) -> Vec<ShownStretch> {
    let stretches = slices::record_stretches(events).unwrap_or_else(|| {
        let start = parse_time(&session.started_at_wall).ok();
        let end = session
            .ended_at_wall
            .as_deref()
            .map(parse_time)
            .and_then(Result::ok);
        start
            .zip(end)
            .filter(|(start, end)| start <= end)
            .map(|(start, end)| (start.timestamp_millis(), end.timestamp_millis(), 0))
            .into_iter()
            .collect()
    });
    let format =
        |ms: i64| chrono::DateTime::from_timestamp_millis(ms).map(integrity::format_timestamp);
    stretches
        .into_iter()
        .filter_map(|(from, to, offset_ms)| {
            Some(ShownStretch {
                from: format(from)?,
                to: format(to)?,
                offset_ms,
            })
        })
        .collect()
}

/// What a trim would leave of a session.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct TrimPreview {
    pub runtime_ms: i64,
    pub active_ms: i64,
    pub idle_ms: i64,
    /// Where a new end may lie, in order: the stretches its clock showed
    /// while it ran, which reach past its start and end after a step back
    /// of the clock and leave out a stretch it skipped.
    pub shown: Vec<ShownStretch>,
}

/// A stretch of the clock, from and to a moment.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct ShownStretch {
    pub from: String,
    pub to: String,
    /// The clock offset it lies at, which `trim_session_at` takes to cut in
    /// it where the clock showed a moment in two stretches.
    pub offset_ms: i64,
}

/// Takes all time out of a session that was no play at all. The session
/// stays in the history with its reason.
pub fn discard_session(db: &Database, session_id: &str, reason: &str) -> Result<Session> {
    let reason = check_text(reason, true)?;
    let _ledger = crate::backup::ledger_moves(db);
    db.with_transaction(|conn| {
        let session = target(conn, session_id)?.written(conn)?;
        let Some(ended_at_wall) = session.ended_at_wall.clone() else {
            return Err(running());
        };
        let timing = Timing {
            ended_at_wall,
            runtime_ms: 0,
            active_ms: 0,
            idle_ms: 0,
            offset_ms: None,
        };
        apply_correction(conn, &session, &timing, reason)
    })
}

/// What a correction refuses for a session still running.
fn running() -> VaultimeError {
    VaultimeError::Invalid("a running session cannot be corrected".into())
}

/// Refuses a change of a session of the PC `device_id` when its sessions
/// came here by merge, as only that PC may extend their history.
fn refuse_merged(conn: &rusqlite::Connection, device_id: &str) -> Result<()> {
    match crate::db::repo::devices::merged_pc_name(conn, device_id)? {
        Some(pc) => Err(VaultimeError::Invalid(format!(
            "This session was recorded on {pc}. Correct it there, then merge again."
        ))),
        None => Ok(()),
    }
}

/// Where a correction goes.
enum Target {
    /// A session that ended.
    Session(Session),
    /// A session of a phone's usage read here that this phone never adds to
    /// again, for which a new copy of its play takes the correction, see
    /// `write_copy`.
    NewCopy(Session),
}

impl Target {
    /// The session the correction goes on, the copy written now for a new
    /// one.
    fn written(self, conn: &rusqlite::Connection) -> Result<Session> {
        match self {
            Self::Session(session) => Ok(session),
            Self::NewCopy(left) => write_copy(conn, &left),
        }
    }
}

/// Where a correction of the session `session_id` goes: to the session once
/// it ended, and for one a phone's usage read wrote here that this phone
/// never adds to again, see `copies::left_open_on`, as after a restore
/// brought it back open, to the copy of its play that corrects it, the one
/// written before, see `copy_correcting`, or a new one while there is none.
/// Another open session is refused: one this phone's reads still hold ends
/// once its game stays away, and only the device that recorded one can
/// correct it.
fn target(conn: &rusqlite::Connection, session_id: &str) -> Result<Target> {
    let session = load(conn, session_id)?;
    if session.ended_at_wall.is_some() {
        return Ok(Target::Session(session));
    }
    refuse_merged(conn, &session.device_id)?;
    let this = integrity::ledger::this_device()?;
    if session.device_id != this || !read_from_usage(conn, &session.id)? {
        return Err(running());
    }
    if !copies::left_open_on(conn, &this)?.contains(&session.id) {
        let minutes = chrono::TimeDelta::milliseconds(USAGE_JOIN_GAP_MS).num_minutes();
        return Err(VaultimeError::Invalid(format!(
            concat!(
                "this ",
                device!(),
                " adds the end of this session once the game stays away for {} minutes, \
                 then it can be corrected"
            ),
            minutes
        )));
    }
    Ok(match copy_correcting(conn, &session)? {
        Some(copy) => Target::Session(copy),
        None => Target::NewCopy(session),
    })
}

/// The copy of `left` this device wrote with a correction, see
/// `write_copy`, which a later correction of `left` goes on, so a
/// correction only ever takes time out of its play and never cuts a second
/// copy from `left`: of several the one corrected last, as that one ranks
/// first, see `copies::Rank`. None while there is none. A copy that fails
/// its check here refuses the correction, as it may pass on other devices
/// and rank first there, where a copy corrected now would rank above it
/// and could bring back time it took out.
fn copy_correcting(conn: &rusqlite::Connection, left: &Session) -> Result<Option<Session>> {
    let ids: Vec<String> = conn
        .prepare_cached(&format!(
            "SELECT sessions.id FROM sessions
               JOIN session_events AS started
                 ON started.session_id = sessions.id AND started.sequence = 1
              WHERE {READ_START}
                AND json_extract(started.payload_json, '$.{CORRECTS_FIELD}') = ?1
                AND sessions.device_id = ?2
              ORDER BY (SELECT MAX(corrected.event_time_wall) FROM session_events AS corrected
                         WHERE corrected.session_id = sessions.id
                           AND corrected.event_type = 'corrected') DESC,
                       sessions.id"
        ))?
        .query_map(params![left.id, left.device_id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for id in &ids {
        if !copies::sound(conn, id)? {
            return Err(VaultimeError::Invalid(
                "a copy that corrected this session before fails its check here, and a new \
                 correction could bring back time that copy took out, so it cannot be corrected \
                 again"
                    .into(),
            ));
        }
    }
    ids.first().map(|id| load(conn, id)).transpose()
}

/// The copy of `left`, a sound session of a phone's usage read here that
/// this phone never adds to again, as `write_copy` writes it before its
/// correction, with its events in order: closed under a new id at the
/// newest event of `left` with the totals there, its start naming `left`,
/// see `CORRECTS_FIELD`, then the events of `left` after its start, and an
/// end at that newest event, as a read writes once the game stays away.
/// Only how the events of `left` were pinned stays behind, see
/// `ledger::drop_vouching_notes`, as the copy's own pins vouch for it. Its
/// start, its place on the phone's timeline and its read span are those of
/// `left`, so it is a copy of its play, see `copies::PlayCopy`. One that
/// fails its check is refused, as a copy would vouch for it anew.
fn copy_of(conn: &rusqlite::Connection, left: &Session) -> Result<(Session, Vec<SessionEvent>)> {
    if !copies::sound(conn, &left.id)? {
        return Err(VaultimeError::Invalid(
            "a session that fails its check cannot be corrected while it stays open".into(),
        ));
    }
    let events = integrity::load_session_events(conn, &left.id)?;
    let Some(newest) = events.last() else {
        return Err(VaultimeError::Integrity(format!(
            "the session {} holds no events",
            left.id
        )));
    };
    let id = uuid::Uuid::new_v4().to_string();
    let event =
        |sequence: usize, event_type: &str, wall: &str, monotonic, payload_json| SessionEvent {
            id: String::new(),
            session_id: id.clone(),
            sequence: i64::try_from(sequence).unwrap_or(i64::MAX),
            event_type: event_type.to_owned(),
            event_time_wall: wall.to_owned(),
            event_time_monotonic: monotonic,
            payload_json,
            hash_prev: None,
            hash_self: None,
            signature: None,
        };
    let mut copied = Vec::with_capacity(events.len() + 1);
    for (index, from) in events.iter().enumerate() {
        let mut payload = serde_json::from_str::<Value>(&from.payload_json).ok();
        let left_out = payload
            .as_mut()
            .is_some_and(integrity::ledger::drop_vouching_notes);
        let payload_json = match payload {
            Some(mut start) if index == 0 => {
                start[CORRECTS_FIELD] = json!(left.id);
                start.to_string()
            }
            Some(payload) if left_out => payload.to_string(),
            _ => from.payload_json.clone(),
        };
        copied.push(event(
            index + 1,
            &from.event_type,
            &from.event_time_wall,
            from.event_time_monotonic,
            payload_json,
        ));
    }
    let end = json!({
        "runtime_ms": left.runtime_ms,
        "active_ms": left.active_ms,
        "idle_ms": left.idle_ms,
        "integrity_status": left.integrity_status,
        "closed_cleanly": true,
    });
    copied.push(event(
        events.len() + 1,
        "ended",
        &newest.event_time_wall,
        Some(left.runtime_ms),
        end.to_string(),
    ));
    let copy = Session {
        id,
        ended_at_wall: Some(newest.event_time_wall.clone()),
        closed_cleanly: true,
        ..left.clone()
    };
    Ok((copy, copied))
}

/// Writes the copy of `left` that `copy_of` names, pinned with this
/// device's key, for the correction that follows in the same transaction.
/// That ranks it above `left` and the longer versions of it other devices
/// may keep, see `copies::Rank`, so they yield to it within its read span,
/// while `left` stays as it is, so their chains never part, and the
/// journal folds `left` into its line. Its slices follow with the
/// correction.
fn write_copy(conn: &rusqlite::Connection, left: &Session) -> Result<Session> {
    let (copy, events) = copy_of(conn, left)?;
    conn.execute(
        "INSERT INTO sessions
            (id, game_id, device_id, started_at_wall, integrity_status, closed_cleanly)
         VALUES (?1, ?2, ?3, ?4, ?5, 0)",
        params![
            copy.id,
            copy.game_id,
            copy.device_id,
            copy.started_at_wall,
            copy.integrity_status
        ],
    )?;
    for (index, event) in events.iter().enumerate() {
        let payload_json = if index == 0 {
            let mut start: Value = serde_json::from_str(&event.payload_json)
                .map_err(|error| VaultimeError::Integrity(error.to_string()))?;
            integrity::ledger::note_start(&mut start)?;
            start.to_string()
        } else {
            event.payload_json.clone()
        };
        integrity::append_session_event(
            conn,
            &copy.id,
            &event.event_type,
            &event.event_time_wall,
            event.event_time_monotonic,
            &payload_json,
        )?;
    }
    conn.execute(
        "UPDATE sessions
         SET ended_at_wall = ?1, elapsed_monotonic_ms = ?2, runtime_ms = ?3, active_ms = ?4,
             idle_ms = ?5, closed_cleanly = 1
         WHERE id = ?6",
        params![
            copy.ended_at_wall,
            copy.elapsed_monotonic_ms,
            copy.runtime_ms,
            copy.active_ms,
            copy.idle_ms,
            copy.id
        ],
    )?;
    let written = stored_session(conn, &copy.id)?;
    if let Some(problem) = integrity::validate_session_history(conn, &written)? {
        return Err(VaultimeError::Integrity(format!(
            "the copy of the session {} fails its check: {problem}",
            left.id
        )));
    }
    Ok(written)
}

fn apply_correction(
    conn: &rusqlite::Connection,
    session: &Session,
    timing: &Timing,
    reason: &str,
) -> Result<Session> {
    // Only the PC that recorded a merged session may extend its history.
    refuse_merged(conn, &session.device_id)?;
    // A correction only ever takes time out, whatever asked for it: a
    // tracked session ends where its clock stood while it ran, which past a
    // step of the clock may lie after its end, any other one no later.
    let new_end = parse_time(&timing.ended_at_wall)?;
    let events = integrity::load_session_events(conn, &session.id)?;
    let ends_later = match session.ended_at_wall.as_deref() {
        Some(_) if events.iter().any(|event| event.event_type == "heartbeat") => {
            slices::counters_at(&events, new_end.timestamp_millis(), timing.offset_ms).is_none()
        }
        Some(old_end) => new_end > parse_time(old_end)?,
        None => true,
    };
    if ends_later
        || timing.runtime_ms > session.runtime_ms
        || timing.active_ms > session.active_ms
        || timing.idle_ms > session.idle_ms
    {
        return Err(VaultimeError::Invalid(
            "a correction can only take time out".into(),
        ));
    }
    if timing.runtime_ms == session.runtime_ms {
        return Err(VaultimeError::Invalid(
            "this correction takes no time out".into(),
        ));
    }
    let status = match session.integrity_status.as_str() {
        STATUS_SUSPICIOUS => STATUS_SUSPICIOUS,
        STATUS_MANUAL => STATUS_MANUAL,
        _ => STATUS_EDITED,
    };
    // Where its play lay before the cut, which games that step aside may
    // share, read before the cut changes it.
    let now_ms = chrono::Utc::now().timestamp_millis();
    let before = slices::spans_beside_sessions(conn, &[session.id.as_str()], now_ms)?;
    conn.execute(
        "UPDATE sessions
         SET ended_at_wall = ?1, elapsed_monotonic_ms = ?2, runtime_ms = ?2,
             active_ms = ?3, idle_ms = ?4, integrity_status = ?5
         WHERE id = ?6",
        params![
            timing.ended_at_wall,
            timing.runtime_ms,
            timing.active_ms,
            timing.idle_ms,
            status,
            session.id
        ],
    )?;
    let mut payload = json!({
        "reason": reason,
        "ended_at_wall": timing.ended_at_wall,
        "runtime_ms": timing.runtime_ms,
        "active_ms": timing.active_ms,
        "idle_ms": timing.idle_ms,
        "integrity_status": status,
        "closed_cleanly": session.closed_cleanly,
        "previous": {
            "ended_at_wall": session.ended_at_wall,
            "runtime_ms": session.runtime_ms,
            "active_ms": session.active_ms,
            "idle_ms": session.idle_ms,
            "integrity_status": session.integrity_status,
        },
    });
    // Which time the clock showed the new end, where the player named one.
    if let Some(offset_ms) = timing.offset_ms {
        payload["ended_at_offset_ms"] = offset_ms.into();
    }
    integrity::append_session_event(
        conn,
        &session.id,
        "corrected",
        &integrity::now_timestamp(),
        Some(timing.runtime_ms),
        &payload.to_string(),
    )?;
    slices::rebuild_session(conn, &session.id)?;
    slices::rebuild_aside_around_spans_in(conn, &before)?;
    load(conn, &session.id)
}

/// Refuses play added by hand to a game of another PC, and play that
/// overlaps a session of the same game, between its start and end or where
/// its play spans lie, past them after a step back of its clock. Play of one
/// game cannot happen twice at once, also not through two linked installs or
/// on two PCs whose games are linked. Sessions whose time was all taken out
/// do not count, their slot is free again, and neither does the time a copy
/// of a phone's play yields to a copy ranked above it, see
/// `keeps_time_between`.
fn check_free_for_play(
    conn: &rusqlite::Connection,
    game_id: &str,
    device_id: &str,
    started_at_wall: &str,
    ended_at_wall: &str,
) -> Result<()> {
    let origin: Option<String> = conn
        .query_row(
            "SELECT origin_device_id FROM games WHERE id = ?1",
            [game_id],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    if origin.is_some_and(|origin| origin != device_id) {
        return Err(VaultimeError::Invalid(
            concat!(
                "play of another ",
                any_device!(),
                "'s game is added on that ",
                any_device!(),
                " or to the game here it is linked to"
            )
            .into(),
        ));
    }
    let same_game = serde_json::to_string(&games::linked_set(conn, game_id)?)
        .map_err(|error| VaultimeError::Invalid(error.to_string()))?;
    // An open session of this PC runs up to now. One of another PC, left
    // open in a backup, ends at its last event, as every page shows it, and
    // so do one the PC this one took over left running and one a phone's
    // usage read holds open that the phone never adds to again.
    let mut ended = integrity::ledger::left_by_takeover(conn, device_id)?;
    ended.extend(crate::tracking::usage::copies::left_open_on(
        conn, device_id,
    )?);
    let left =
        serde_json::to_string(&ended).map_err(|error| VaultimeError::Invalid(error.to_string()))?;
    let met = met_by_bounds(
        conn,
        &same_game,
        device_id,
        &left,
        (started_at_wall, ended_at_wall),
    )?;
    let (Some(from_ms), Some(to_ms)) = (
        slices::wall_ms(started_at_wall),
        slices::wall_ms(ended_at_wall),
    ) else {
        return Err(VaultimeError::Invalid(
            "the session's times do not read".into(),
        ));
    };
    let overlaps = keeps_time_between(conn, &met, from_ms, to_ms)?;
    // The sessions the tracker here runs keep no stretches, so their play
    // is read where their record puts it, which is before their start too
    // once their clock was set back, see `extent::extent_until`. A read
    // counts them up to the latest tick, so one before its first
    // checkpoint covers its time too, whatever its stored runtime says.
    let now_ms = chrono::Utc::now().timestamp_millis();
    let linked: HashSet<String> = games::linked_set(conn, game_id)?.into_iter().collect();
    let mut open_overlaps = false;
    for open in crate::db::repo::sessions::running_here(conn)? {
        if !linked.contains(&open.game_id) {
            continue;
        }
        let end_ms = if open.device_id == device_id && !ended.contains(&open.id) {
            now_ms
        } else {
            extent::newest_event_ms(conn, &open.id)?
                .or_else(|| slices::wall_ms(&open.started_at_wall))
                .unwrap_or(now_ms)
        };
        if extent::extent_until(conn, &open, end_ms)?
            .is_some_and(|(from, to)| from < to_ms && to > from_ms)
        {
            open_overlaps = true;
            break;
        }
    }
    // Where the stored play of these games lies, past a session's end after
    // a step back of its clock too, each with the index of its spans.
    let placed: bool = conn.query_row(
        "SELECT EXISTS(
                 SELECT 1 FROM sessions s CROSS JOIN play_spans p ON p.session_id = s.id
                 WHERE s.game_id IN (SELECT value FROM json_each(?1)) AND s.runtime_ms > 0
                   AND p.span_end > p.span_start AND p.runtime_ms > 0
                   AND p.span_start < ?3 AND p.span_end > ?2)",
        params![same_game, from_ms, to_ms],
        |row| row.get(0),
    )?;
    if overlaps || open_overlaps || placed {
        return Err(VaultimeError::Invalid(
            "another session of this game already covers part of that time".into(),
        ));
    }
    Ok(())
}

/// The sessions of the games `same_game`, a JSON list, that meet the time
/// from `started_at_wall` to `ended_at_wall` by their start and where they
/// end for play added by hand on `device_id`, each with those two: an open
/// one of that device at now, but those of `left`, a JSON list, and every
/// other open one at its newest event. Those whose time was all taken out
/// are left out.
fn met_by_bounds(
    conn: &rusqlite::Connection,
    same_game: &str,
    device_id: &str,
    left: &str,
    (started_at_wall, ended_at_wall): (&str, &str),
) -> Result<Vec<(String, String, String)>> {
    Ok(conn
        .prepare(
            "SELECT id, started_at_wall, until FROM (
                 SELECT s.id, s.started_at_wall, COALESCE(
                     s.ended_at_wall,
                     CASE WHEN s.device_id = ?5
                               AND s.id NOT IN (SELECT value FROM json_each(?6)) THEN ?4 ELSE (
                         SELECT e.event_time_wall FROM session_events e
                         WHERE e.session_id = s.id ORDER BY e.sequence DESC LIMIT 1)
                     END,
                     s.started_at_wall) AS until
                 FROM sessions s
                 WHERE s.game_id IN (SELECT value FROM json_each(?1)) AND s.runtime_ms > 0
                   AND s.started_at_wall < ?3)
             WHERE until > ?2",
        )?
        .query_map(
            params![
                same_game,
                started_at_wall,
                ended_at_wall,
                integrity::now_timestamp(),
                device_id,
                left
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?
        .collect::<rusqlite::Result<_>>()?)
}

/// Whether one of `met`, sessions each with its start and where it ends for
/// play added by hand, which meet the time from `from_ms` to `to_ms` by
/// their start and end, keeps part of that time. A copy of a phone's play
/// leaves out what it yields to the copies of its play ranked above it,
/// which count it, see `copies::cut`, so time that a correction of such a
/// copy took out is free again, also where the copy corrects a session its
/// phone never adds to again, see `write_copy`. Every other one keeps it.
fn keeps_time_between(
    conn: &rusqlite::Connection,
    met: &[(String, String, String)],
    from_ms: i64,
    to_ms: i64,
) -> Result<bool> {
    if met.is_empty() {
        return Ok(false);
    }
    let ids: Vec<String> = met.iter().map(|(id, _, _)| id.clone()).collect();
    let cuts = copies::cuts_for(conn, Some(&ids))?;
    for (id, start, end) in met {
        let yielded = cuts.of(id);
        let (Some(start), Some(end)) = (slices::wall_ms(start), slices::wall_ms(end)) else {
            return Ok(true);
        };
        if yielded.is_empty() {
            return Ok(true);
        }
        // What is left of the time it meets once the stretches it yields,
        // joined and in order, are out.
        let mut reached = start.max(from_ms);
        let until = end.min(to_ms);
        for &(yield_from, yield_to) in yielded {
            if yield_from > reached {
                break;
            }
            reached = reached.max(yield_to);
        }
        if reached < until {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Adds play Vaultime did not see, like a session on another PC. It counts
/// as active time and carries the Manual label. `launcher` names the
/// launcher that counted the play too, so an import of that launcher's
/// playtime leaves it out.
pub fn add_manual_session(
    db: &Database,
    game_id: &str,
    device_id: &str,
    started_at: &str,
    runtime_ms: i64,
    reason: &str,
    launcher: Option<&str>,
) -> Result<Session> {
    let _ledger = crate::backup::ledger_moves(db);
    insert_manual_session(
        db, game_id, device_id, started_at, runtime_ms, reason, launcher,
    )
}

/// Adds play as `add_manual_session` does, on the PC this one is once no
/// restore runs, as a restore that takes another PC over changes it.
pub fn add_manual_session_here(
    db: &Database,
    game_id: &str,
    started_at: &str,
    runtime_ms: i64,
    reason: &str,
    launcher: Option<&str>,
) -> Result<Session> {
    let _ledger = crate::backup::ledger_moves(db);
    let device_id = integrity::ledger::this_device()?;
    insert_manual_session(
        db, game_id, &device_id, started_at, runtime_ms, reason, launcher,
    )
}

/// Adds a Manual session while the caller holds the ledger lock.
fn insert_manual_session(
    db: &Database,
    game_id: &str,
    device_id: &str,
    started_at: &str,
    runtime_ms: i64,
    reason: &str,
    launcher: Option<&str>,
) -> Result<Session> {
    db.with_transaction(|conn| {
        insert_manual_in(
            conn, game_id, device_id, started_at, runtime_ms, reason, launcher,
        )
    })
}

/// Adds a Manual session in the caller's transaction, while it holds the
/// ledger lock, as saving timed play stops its timer in the same one.
pub(crate) fn insert_manual_in(
    conn: &rusqlite::Connection,
    game_id: &str,
    device_id: &str,
    started_at: &str,
    runtime_ms: i64,
    reason: &str,
    launcher: Option<&str>,
) -> Result<Session> {
    let reason = check_text(reason, false)?;
    if launcher.is_some_and(|name| name != STEAM_SOURCE) {
        return Err(VaultimeError::Invalid(
            "only Steam can count a session added by hand".into(),
        ));
    }
    let start = parse_time(started_at)?;
    let max_ms = i64::try_from(MANUAL_SESSION_MAX.as_millis()).unwrap_or(i64::MAX);
    if runtime_ms <= 0 || runtime_ms > max_ms {
        return Err(VaultimeError::Invalid(format!(
            "a session added by hand lasts up to {} hours",
            MANUAL_SESSION_MAX.as_secs() / Duration::from_hours(1).as_secs()
        )));
    }
    let end = start + chrono::Duration::milliseconds(runtime_ms);
    if end > Utc::now() {
        return Err(VaultimeError::Invalid(
            "a session cannot end in the future".into(),
        ));
    }
    let (started_at_wall, ended_at_wall) = (
        integrity::format_timestamp(start),
        integrity::format_timestamp(end),
    );
    let id = uuid::Uuid::new_v4().to_string();

    check_free_for_play(conn, game_id, device_id, &started_at_wall, &ended_at_wall)?;
    conn.execute(
        "INSERT INTO sessions
            (id, game_id, device_id, started_at_wall, ended_at_wall,
             elapsed_monotonic_ms, active_ms, idle_ms, runtime_ms,
             integrity_status, closed_cleanly)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, 0, ?6, ?7, 1)",
        params![
            id,
            game_id,
            device_id,
            started_at_wall,
            ended_at_wall,
            runtime_ms,
            STATUS_MANUAL
        ],
    )?;
    integrity::append_session_event(
        conn,
        &id,
        "added_manually",
        &integrity::now_timestamp(),
        Some(runtime_ms),
        &json!({
            "reason": reason,
            "started_at_wall": started_at_wall,
            "ended_at_wall": ended_at_wall,
            "runtime_ms": runtime_ms,
            "active_ms": runtime_ms,
            "idle_ms": 0,
            "integrity_status": STATUS_MANUAL,
            "closed_cleanly": true,
            "launcher": launcher,
            "game_id": game_id,
            "device_id": device_id,
        })
        .to_string(),
    )?;
    slices::rebuild_session_and_around(conn, &id)?;
    load(conn, &id)
}

#[cfg(test)]
mod stray_tests {
    use crate::db::repo::corrections;
    use crate::integrity::ledger;
    use crate::playtime::testing::Mark::{Check, Step};
    use crate::playtime::testing::{MINUTE, database, game, running};

    #[test]
    fn refuses_play_over_running_stray() {
        ledger::act_as(Some(&ledger::test_pc("device")));
        let db = database();
        let match_game = game(&db, "Match");
        // Running from 18:40, set back half an hour at 18:50.
        running(
            &db,
            &match_game,
            "device",
            "2026-10-02T18:40:00Z",
            &[Check(5, 5, 5), Step(10, -30), Check(11, 11, 11)],
        );
        let added = corrections::add_manual_session(
            &db,
            &match_game,
            "device",
            "2026-10-02T18:25:00.000Z",
            10 * MINUTE,
            "Played",
            None,
        );
        assert!(added.is_err());
        ledger::act_as(None);
    }

    #[test]
    fn refuses_play_over_just_started() {
        ledger::act_as(Some(&ledger::test_pc("device")));
        let db = database();
        let match_game = game(&db, "Match");
        let now = chrono::Utc::now();
        // Before its first checkpoint, so its stored runtime is still 0.
        let started = crate::integrity::format_timestamp(now - chrono::Duration::seconds(20));
        running(&db, &match_game, "device", &started, &[]);
        let before = crate::integrity::format_timestamp(now - chrono::Duration::minutes(10));
        let added = corrections::add_manual_session(
            &db,
            &match_game,
            "device",
            &before,
            10 * MINUTE,
            "Played",
            None,
        );
        assert!(added.is_err());
        ledger::act_as(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::models::CreateGame;
    use crate::db::repo::{devices, games, sessions};

    const DEVICE: &str = "test-device";
    use crate::test_support::MINUTE;

    fn setup() -> (Database, String) {
        let db = Database::open_in_memory().unwrap();
        devices::ensure_device(&db, DEVICE, "windows", "0.1.0").unwrap();
        let game = games::create_game(
            &db,
            &CreateGame {
                title: "Elden Ring".into(),
                executable_path: Some("C:/Games/eldenring.exe".into()),
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();
        (db, game.id)
    }

    /// A closed session that started `runtime` minutes ago and ended now,
    /// with a start event at that time like the tracker writes.
    fn played(db: &Database, game_id: &str, runtime: i64, active: i64) -> Session {
        let id = uuid::Uuid::new_v4().to_string();
        let start = integrity::format_timestamp(Utc::now() - chrono::Duration::minutes(runtime));
        db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO sessions
                    (id, game_id, device_id, started_at_wall, elapsed_monotonic_ms,
                     active_ms, idle_ms, runtime_ms, integrity_status, closed_cleanly)
                 VALUES (?1, ?2, ?3, ?4, 0, 0, 0, 0, 'local', 0)",
                params![id, game_id, DEVICE, start],
            )?;
            integrity::append_session_event(
                conn,
                &id,
                "started",
                &start,
                Some(0),
                &json!({ "game_id": game_id, "device_id": DEVICE, "integrity_status": "local" })
                    .to_string(),
            )
        })
        .unwrap();
        sessions::end_session(
            db,
            &id,
            runtime * MINUTE,
            active * MINUTE,
            (runtime - active) * MINUTE,
            "local",
        )
        .unwrap()
    }

    fn validated(db: &Database, id: &str) -> Session {
        db.with_conn(|conn| load(conn, id)).unwrap()
    }

    #[test]
    fn trim_takes_idle_time_first() {
        // The chain still checks out after the trim.
        let (db, game) = setup();
        let session = played(&db, &game, 300, 120);
        let end = parse_time(session.ended_at_wall.as_deref().unwrap()).unwrap();
        let new_end = integrity::format_timestamp(end - chrono::Duration::minutes(200));

        let trimmed = trim_session(&db, &session.id, &new_end, "Left the game running").unwrap();
        assert_eq!(trimmed.runtime_ms, 100 * MINUTE);
        assert_eq!(trimmed.idle_ms, 0, "the 180 idle minutes go first");
        assert_eq!(trimmed.active_ms, 100 * MINUTE);
        assert_eq!(trimmed.integrity_status, STATUS_EDITED);
        assert_eq!(trimmed.ended_at_wall.as_deref(), Some(new_end.as_str()));
        assert_eq!(validated(&db, &session.id).integrity_status, STATUS_EDITED);
    }

    #[test]
    fn corrections_wait_for_moving_ledger() {
        let (db, game) = setup();
        let trimmed = played(&db, &game, 300, 120);
        let discarded = played(&db, &game, 30, 30);
        let end = parse_time(trimmed.ended_at_wall.as_deref().unwrap()).unwrap();
        let new_end = integrity::format_timestamp(end - chrono::Duration::minutes(200));
        let earlier = integrity::format_timestamp(Utc::now() - chrono::Duration::days(2));
        let earlier_still = integrity::format_timestamp(Utc::now() - chrono::Duration::days(3));
        // The PC each test thread is unless it acts as another.
        devices::ensure_device(&db, "test-pc", "windows", "0.1.0").unwrap();
        // As a restore holds it while it swaps this PC's key.
        let moving = crate::backup::ledger_moves(&db);
        std::thread::scope(|scope| {
            let writes = [
                scope.spawn(|| trim_session(&db, &trimmed.id, &new_end, "Left it on").map(drop)),
                scope.spawn(|| discard_session(&db, &discarded.id, "Not me").map(drop)),
                scope.spawn(|| {
                    add_manual_session(&db, &game, DEVICE, &earlier, MINUTE, "", None).map(drop)
                }),
                scope.spawn(|| {
                    add_manual_session_here(&db, &game, &earlier_still, MINUTE, "", None)
                        .map(|session| assert_eq!(session.device_id, "test-pc"))
                }),
            ];
            std::thread::sleep(std::time::Duration::from_millis(200));
            assert!(writes.iter().all(|write| !write.is_finished()));
            assert_eq!(validated(&db, &trimmed.id).runtime_ms, 300 * MINUTE);
            drop(moving);
            for write in writes {
                write.join().unwrap().unwrap();
            }
        });
        assert_eq!(validated(&db, &trimmed.id).runtime_ms, 100 * MINUTE);
    }

    #[test]
    fn discard_keeps_session_without_time() {
        let (db, game) = setup();
        let session = played(&db, &game, 30, 30);
        let discarded = discard_session(&db, &session.id, "Only the launcher ran").unwrap();
        assert_eq!(
            (discarded.runtime_ms, discarded.active_ms, discarded.idle_ms),
            (0, 0, 0)
        );
        assert_eq!(discarded.ended_at_wall, session.ended_at_wall);
        assert_eq!(validated(&db, &session.id).integrity_status, STATUS_EDITED);
    }

    #[test]
    fn trim_cuts_exactly_after_end() {
        let (db, game) = setup();
        let session = sessions::create_session(&db, &game, DEVICE).unwrap();
        let start = parse_time(&session.started_at_wall).unwrap();
        // Active for half an hour, then idle for an hour.
        let checkpoint = sessions::Checkpoint {
            runtime_ms: 30 * MINUTE,
            active_ms: 30 * MINUTE,
            idle_ms: 0,
            wall_elapsed_ms: 30 * MINUTE,
            drift_ms: 0,
        };
        sessions::record_checkpoint(
            &db,
            &session.id,
            &checkpoint,
            "local",
            start + chrono::Duration::minutes(30),
        )
        .unwrap();
        let ended = db
            .with_transaction(|conn| {
                let end = integrity::format_timestamp(start + chrono::Duration::minutes(90));
                conn.execute(
                    "UPDATE sessions SET ended_at_wall = ?1, runtime_ms = ?2, elapsed_monotonic_ms = ?2,
                         active_ms = ?3, idle_ms = ?4, closed_cleanly = 1
                     WHERE id = ?5",
                    params![end, 90 * MINUTE, 30 * MINUTE, 60 * MINUTE, session.id],
                )?;
                integrity::append_session_event(
                    conn,
                    &session.id,
                    "ended",
                    &end,
                    Some(90 * MINUTE),
                    &json!({
                        "runtime_ms": 90 * MINUTE,
                        "active_ms": 30 * MINUTE,
                        "idle_ms": 60 * MINUTE,
                        "integrity_status": "local",
                        "closed_cleanly": true,
                    })
                    .to_string(),
                )?;
                load(conn, &session.id)
            })
            .unwrap();
        assert_eq!(ended.integrity_status, "local");

        // Cut at 20 minutes: ten active minutes go, and the whole idle hour.
        let new_end = integrity::format_timestamp(start + chrono::Duration::minutes(20));
        let preview = preview_trim(&db, &session.id, &new_end, None).unwrap();
        assert_eq!(
            (preview.runtime_ms, preview.active_ms, preview.idle_ms),
            (20 * MINUTE, 20 * MINUTE, 0)
        );
        let trimmed = trim_session(&db, &session.id, &new_end, "Fell asleep").unwrap();
        assert_eq!(
            (trimmed.runtime_ms, trimmed.active_ms, trimmed.idle_ms),
            (20 * MINUTE, 20 * MINUTE, 0)
        );
        assert_eq!(validated(&db, &session.id).integrity_status, STATUS_EDITED);

        // A second cut takes out only its own ten minutes.
        let earlier = integrity::format_timestamp(start + chrono::Duration::minutes(10));
        let again = trim_session(&db, &session.id, &earlier, "Earlier still").unwrap();
        assert_eq!(
            (again.runtime_ms, again.active_ms, again.idle_ms),
            (10 * MINUTE, 10 * MINUTE, 0)
        );
    }

    #[test]
    fn later_cut_takes_own_part() {
        // A cut after an older correction of the same session.
        let (db, game) = setup();
        let session = sessions::create_session(&db, &game, DEVICE).unwrap();
        let start = parse_time(&session.started_at_wall).unwrap();
        // Idle for an hour, then active for half an hour.
        let checkpoint = sessions::Checkpoint {
            runtime_ms: 60 * MINUTE,
            active_ms: 0,
            idle_ms: 60 * MINUTE,
            wall_elapsed_ms: 60 * MINUTE,
            drift_ms: 0,
        };
        sessions::record_checkpoint(
            &db,
            &session.id,
            &checkpoint,
            "local",
            start + chrono::Duration::minutes(60),
        )
        .unwrap();
        db.with_transaction(|conn| {
            let end = integrity::format_timestamp(start + chrono::Duration::minutes(90));
            conn.execute(
                "UPDATE sessions SET ended_at_wall = ?1, runtime_ms = ?2, elapsed_monotonic_ms = ?2,
                     active_ms = ?3, idle_ms = ?4, closed_cleanly = 1
                 WHERE id = ?5",
                params![end, 90 * MINUTE, 30 * MINUTE, 60 * MINUTE, session.id],
            )?;
            integrity::append_session_event(
                conn,
                &session.id,
                "ended",
                &end,
                Some(90 * MINUTE),
                &json!({
                    "runtime_ms": 90 * MINUTE,
                    "active_ms": 30 * MINUTE,
                    "idle_ms": 60 * MINUTE,
                    "integrity_status": "local",
                    "closed_cleanly": true,
                })
                .to_string(),
            )?;
            // Cut to an hour the way 0.3.0 did, idle time first.
            let ended = load(conn, &session.id)?;
            let older = Timing {
                ended_at_wall: integrity::format_timestamp(start + chrono::Duration::minutes(60)),
                runtime_ms: 60 * MINUTE,
                active_ms: 30 * MINUTE,
                idle_ms: 30 * MINUTE,
                offset_ms: None,
            };
            apply_correction(conn, &ended, &older, "Older cut")
        })
        .unwrap();

        // Ten more minutes off, which were idle when they were recorded.
        let new_end = integrity::format_timestamp(start + chrono::Duration::minutes(50));
        let trimmed = trim_session(&db, &session.id, &new_end, "Fell asleep").unwrap();
        assert_eq!(
            (trimmed.runtime_ms, trimmed.active_ms, trimmed.idle_ms),
            (50 * MINUTE, 30 * MINUTE, 20 * MINUTE)
        );
        assert_eq!(validated(&db, &session.id).integrity_status, STATUS_EDITED);
    }

    #[test]
    fn corrections_only_take_time_out() {
        let (db, game) = setup();
        let session = played(&db, &game, 60, 40);
        let end = session.ended_at_wall.clone().unwrap();
        assert!(
            trim_session(&db, &session.id, &end, "Same end").is_err(),
            "a trim that takes nothing out"
        );
        discard_session(&db, &session.id, "No play").unwrap();
        assert!(
            discard_session(&db, &session.id, "Again").is_err(),
            "nothing left to take out"
        );

        // Whatever calls it, the shared step refuses to add time or move the end later.
        let fresh = played(&db, &game, 60, 40);
        let fresh_end = parse_time(fresh.ended_at_wall.as_deref().unwrap()).unwrap();
        for timing in [
            Timing {
                ended_at_wall: fresh.ended_at_wall.clone().unwrap(),
                runtime_ms: fresh.runtime_ms + MINUTE,
                active_ms: fresh.active_ms,
                idle_ms: fresh.idle_ms,
                offset_ms: None,
            },
            Timing {
                ended_at_wall: integrity::format_timestamp(
                    fresh_end + chrono::Duration::minutes(5),
                ),
                runtime_ms: fresh.runtime_ms - MINUTE,
                active_ms: fresh.active_ms - MINUTE,
                idle_ms: fresh.idle_ms,
                offset_ms: None,
            },
        ] {
            let refused =
                db.with_transaction(|conn| apply_correction(conn, &fresh, &timing, "More"));
            assert!(refused.is_err());
        }
        assert_eq!(validated(&db, &fresh.id).runtime_ms, 60 * MINUTE);
    }

    #[test]
    fn correction_adding_time_is_suspicious() {
        // A correction recorded past the checks that adds time.
        let (db, game) = setup();
        let session = played(&db, &game, 60, 60);
        // Written past the checks, through the chain, as an edited database could.
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE sessions SET runtime_ms = ?1, elapsed_monotonic_ms = ?1, active_ms = ?1,
                     integrity_status = 'edited'
                 WHERE id = ?2",
                params![120 * MINUTE, session.id],
            )?;
            integrity::append_session_event(
                conn,
                &session.id,
                "corrected",
                &integrity::now_timestamp(),
                Some(120 * MINUTE),
                &json!({
                    "reason": "More",
                    "ended_at_wall": session.ended_at_wall,
                    "runtime_ms": 120 * MINUTE,
                    "active_ms": 120 * MINUTE,
                    "idle_ms": 0,
                    "integrity_status": "edited",
                    "closed_cleanly": true,
                    "previous": {
                        "ended_at_wall": session.ended_at_wall,
                        "runtime_ms": 60 * MINUTE,
                        "active_ms": 60 * MINUTE,
                        "idle_ms": 0,
                        "integrity_status": "local",
                    },
                })
                .to_string(),
            )
        })
        .unwrap();
        assert_eq!(
            validated(&db, &session.id).integrity_status,
            STATUS_SUSPICIOUS
        );
    }

    #[test]
    fn unreadable_correction_end_fails() {
        for (new_end, old_end) in [(None, Some("soon")), (Some("later"), None)] {
            let (db, game) = setup();
            let session = played(&db, &game, 60, 60);
            let end = session.ended_at_wall.clone();
            db.with_conn(|conn| {
                conn.execute(
                    "UPDATE sessions SET runtime_ms = ?1, elapsed_monotonic_ms = ?1, active_ms = ?1,
                         integrity_status = 'edited'
                     WHERE id = ?2",
                    params![30 * MINUTE, session.id],
                )?;
                integrity::append_session_event(
                    conn,
                    &session.id,
                    "corrected",
                    &integrity::now_timestamp(),
                    Some(30 * MINUTE),
                    &json!({
                        "reason": "Less",
                        "ended_at_wall": new_end.map_or_else(|| end.clone(), |text: &str| Some(text.to_owned())),
                        "runtime_ms": 30 * MINUTE,
                        "active_ms": 30 * MINUTE,
                        "idle_ms": 0,
                        "integrity_status": "edited",
                        "closed_cleanly": true,
                        "previous": {
                            "ended_at_wall": old_end.map_or_else(|| end.clone(), |text: &str| Some(text.to_owned())),
                            "runtime_ms": 60 * MINUTE,
                            "active_ms": 60 * MINUTE,
                            "idle_ms": 0,
                            "integrity_status": "local",
                        },
                    })
                    .to_string(),
                )
            })
            .unwrap();
            assert_eq!(
                validated(&db, &session.id).integrity_status,
                STATUS_SUSPICIOUS
            );
        }
    }

    #[test]
    fn correction_at_unshown_offset_fails() {
        let (db, game) = setup();
        let session = played(&db, &game, 60, 60);
        let end = parse_time(session.ended_at_wall.as_deref().unwrap()).unwrap();
        let cut = integrity::format_timestamp(end - chrono::Duration::minutes(30));
        // A time its clock showed, at an offset it never had.
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE sessions SET ended_at_wall = ?1, runtime_ms = ?2, elapsed_monotonic_ms = ?2,
                     active_ms = ?2, integrity_status = 'edited'
                 WHERE id = ?3",
                params![cut, 30 * MINUTE, session.id],
            )?;
            integrity::append_session_event(
                conn,
                &session.id,
                "corrected",
                &integrity::now_timestamp(),
                Some(30 * MINUTE),
                &json!({
                    "reason": "Less",
                    "ended_at_wall": cut,
                    "ended_at_offset_ms": 5 * MINUTE,
                    "runtime_ms": 30 * MINUTE,
                    "active_ms": 30 * MINUTE,
                    "idle_ms": 0,
                    "integrity_status": "edited",
                    "closed_cleanly": true,
                    "previous": {
                        "ended_at_wall": session.ended_at_wall,
                        "runtime_ms": 60 * MINUTE,
                        "active_ms": 60 * MINUTE,
                        "idle_ms": 0,
                        "integrity_status": "local",
                    },
                })
                .to_string(),
            )
        })
        .unwrap();
        assert_eq!(
            validated(&db, &session.id).integrity_status,
            STATUS_SUSPICIOUS
        );
    }

    #[test]
    fn correction_with_later_end_fails() {
        let (db, game) = setup();
        let session = played(&db, &game, 60, 60);
        let end = parse_time(session.ended_at_wall.as_deref().unwrap()).unwrap();
        let claimed = integrity::format_timestamp(end + chrono::Duration::minutes(30));
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE sessions SET ended_at_wall = ?1, runtime_ms = ?2, elapsed_monotonic_ms = ?2,
                     active_ms = ?2, integrity_status = 'edited'
                 WHERE id = ?3",
                params![claimed, 30 * MINUTE, session.id],
            )?;
            integrity::append_session_event(
                conn,
                &session.id,
                "corrected",
                &integrity::now_timestamp(),
                Some(30 * MINUTE),
                &json!({
                    "reason": "Later",
                    "ended_at_wall": claimed,
                    "runtime_ms": 30 * MINUTE,
                    "active_ms": 30 * MINUTE,
                    "idle_ms": 0,
                    "integrity_status": "edited",
                    "closed_cleanly": true,
                    "previous": {
                        "ended_at_wall": claimed,
                        "runtime_ms": 60 * MINUTE,
                        "active_ms": 60 * MINUTE,
                        "idle_ms": 0,
                        "integrity_status": "local",
                    },
                })
                .to_string(),
            )
        })
        .unwrap();
        assert_eq!(
            validated(&db, &session.id).integrity_status,
            STATUS_SUSPICIOUS
        );
    }

    #[test]
    fn suspicious_sessions_stay_suspicious() {
        let (db, game) = setup();
        let session = sessions::create_session(&db, &game, DEVICE).unwrap();
        let session = sessions::end_session(
            &db,
            &session.id,
            60 * MINUTE,
            60 * MINUTE,
            0,
            STATUS_SUSPICIOUS,
        )
        .unwrap();
        let corrected = discard_session(&db, &session.id, "Clock was wrong").unwrap();
        assert_eq!(corrected.integrity_status, STATUS_SUSPICIOUS);
    }

    #[test]
    fn refuses_bad_corrections() {
        let (db, game) = setup();
        let running = sessions::create_session(&db, &game, DEVICE).unwrap();
        assert!(
            discard_session(&db, &running.id, "No").is_err(),
            "a running session"
        );
        let session = played(&db, &game, 60, 60);
        assert!(
            discard_session(&db, &session.id, "  ").is_err(),
            "no reason"
        );
        let after_end = integrity::format_timestamp(
            parse_time(session.ended_at_wall.as_deref().unwrap()).unwrap()
                + chrono::Duration::minutes(1),
        );
        assert!(
            trim_session(&db, &session.id, &after_end, "Later").is_err(),
            "past the end"
        );
    }

    #[test]
    fn eventless_timing_change_caught() {
        // Timing changed in the row without an event.
        let (db, game) = setup();
        let session = played(&db, &game, 60, 60);
        discard_session(&db, &session.id, "Never played").unwrap();
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE sessions SET runtime_ms = 999 WHERE id = ?1",
                [&session.id],
            )
            .map_err(crate::db::repo::map_db)
        })
        .unwrap();
        assert_eq!(
            validated(&db, &session.id).integrity_status,
            STATUS_SUSPICIOUS
        );
    }

    #[test]
    fn manual_sessions_count_as_active() {
        // They also carry the manual label.
        let (db, game) = setup();
        let start = integrity::format_timestamp(Utc::now() - chrono::Duration::hours(5));
        let session = add_manual_session(
            &db,
            &game,
            DEVICE,
            &start,
            90 * MINUTE,
            "On the Steam Deck",
            None,
        )
        .unwrap();
        assert_eq!(session.integrity_status, STATUS_MANUAL);
        assert_eq!(
            (session.runtime_ms, session.active_ms, session.idle_ms),
            (90 * MINUTE, 90 * MINUTE, 0)
        );
        assert!(session.closed_cleanly);
        assert_eq!(validated(&db, &session.id).integrity_status, STATUS_MANUAL);

        let future = integrity::format_timestamp(Utc::now() - chrono::Duration::minutes(10));
        assert!(
            add_manual_session(&db, &game, DEVICE, &future, 60 * MINUTE, "", None).is_err(),
            "ends in the future"
        );
        assert!(
            add_manual_session(&db, &game, DEVICE, &start, 0, "", None).is_err(),
            "no time"
        );
        assert!(
            add_manual_session(&db, &game, DEVICE, "yesterday", 60, "", None).is_err(),
            "no time format"
        );
    }

    #[test]
    fn corrected_manual_session_stays_manual() {
        let (db, game) = setup();
        let start = integrity::format_timestamp(Utc::now() - chrono::Duration::hours(5));
        let session =
            add_manual_session(&db, &game, DEVICE, &start, 90 * MINUTE, "", None).unwrap();
        let fixed = discard_session(&db, &session.id, "Wrong game").unwrap();
        assert_eq!(fixed.integrity_status, STATUS_MANUAL);
        assert_eq!(validated(&db, &session.id).integrity_status, STATUS_MANUAL);
    }

    #[test]
    fn only_steam_counts_manual_session() {
        let (db, game) = setup();
        let start = integrity::format_timestamp(Utc::now() - chrono::Duration::hours(5));
        assert!(add_manual_session(&db, &game, DEVICE, &start, MINUTE, "", Some("epic")).is_err());
        let session =
            add_manual_session(&db, &game, DEVICE, &start, MINUTE, "", Some(STEAM_SOURCE)).unwrap();
        assert_eq!(session.integrity_status, STATUS_MANUAL);
    }

    #[test]
    fn trim_leaves_sleep_out() {
        let (db, game) = setup();
        let now = Utc::now();
        let minutes_ago =
            |minutes| integrity::format_timestamp(now - chrono::Duration::minutes(minutes));
        let id = uuid::Uuid::new_v4().to_string();
        // Two hours on the clock, an hour of it asleep until ten minutes ago.
        db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO sessions
                    (id, game_id, device_id, started_at_wall, elapsed_monotonic_ms,
                     active_ms, idle_ms, runtime_ms, integrity_status, closed_cleanly)
                 VALUES (?1, ?2, ?3, ?4, 0, 0, 0, 0, 'local', 0)",
                params![id, game, DEVICE, minutes_ago(120)],
            )?;
            integrity::append_session_event(
                conn,
                &id,
                "started",
                &minutes_ago(120),
                Some(0),
                &json!({ "game_id": game, "device_id": DEVICE, "integrity_status": "local" })
                    .to_string(),
            )?;
            integrity::append_session_event(
                conn,
                &id,
                "tracking_gap",
                &minutes_ago(10),
                Some(50 * MINUTE),
                &json!({ "wall_gap_ms": 60 * MINUTE, "monotonic_gap_ms": 0 }).to_string(),
            )
        })
        .unwrap();
        sessions::end_session(&db, &id, 60 * MINUTE, 60 * MINUTE, 0, "local").unwrap();

        // Half an hour off the end holds only ten minutes of play.
        let trimmed = trim_session(&db, &id, &minutes_ago(30), "Stopped earlier").unwrap();
        // The real end lies a few milliseconds after the times of this test.
        assert!((trimmed.runtime_ms - 50 * MINUTE).abs() < 1_000);
        assert_eq!(validated(&db, &id).integrity_status, STATUS_EDITED);
    }

    #[test]
    fn trim_skips_overlong_gaps() {
        // Gaps too long for the clock, as a damaged record could hold.
        let (db, game) = setup();
        let session = played(&db, &game, 60, 60);
        let end = session.ended_at_wall.clone().unwrap();
        // As a damaged or made up record could hold them.
        db.with_conn(|conn| {
            for gap in [i64::MIN, 9_000_000_000_000_000, i64::MAX] {
                integrity::append_session_event(
                    conn,
                    &session.id,
                    "tracking_gap",
                    &end,
                    Some(60 * MINUTE),
                    &json!({ "wall_gap_ms": gap }).to_string(),
                )?;
            }
            Ok(())
        })
        .unwrap();

        let start = parse_time(&session.started_at_wall).unwrap();
        let cut = integrity::format_timestamp(start + chrono::Duration::minutes(30));
        let preview = preview_trim(&db, &session.id, &cut, None).unwrap();
        assert!((preview.runtime_ms - 30 * MINUTE).abs() < 1_000);
    }

    #[test]
    fn flag_survives_recovery_and_correction() {
        let (db, game) = setup();
        let session = sessions::create_session(&db, &game, DEVICE).unwrap();
        // A minute on record, so the discard below has time to take out.
        let checkpoint = sessions::Checkpoint {
            runtime_ms: MINUTE,
            active_ms: MINUTE,
            idle_ms: 0,
            wall_elapsed_ms: MINUTE,
            drift_ms: 0,
        };
        sessions::record_checkpoint(&db, &session.id, &checkpoint, "local", Utc::now()).unwrap();
        let flag = sessions::Flag {
            reason: "clock_set_ahead",
            at: Utc::now(),
            wall_elapsed_ms: MINUTE,
            drift_ms: 30_000,
            offset_ms: None,
        };
        sessions::flag_session_suspicious(&db, &session.id, MINUTE, &flag).unwrap();
        let recovered =
            sessions::recover_session(&db, &session.id, "startup_orphan_cleanup").unwrap();
        assert_eq!(recovered.integrity_status, STATUS_SUSPICIOUS);
        let corrected = discard_session(&db, &session.id, "Not play").unwrap();
        assert_eq!(corrected.integrity_status, STATUS_SUSPICIOUS);
        assert_eq!(
            validated(&db, &session.id).integrity_status,
            STATUS_SUSPICIOUS
        );
    }

    #[test]
    fn manual_never_overlaps_same_game() {
        let (db, game) = setup();
        let tracked = played(&db, &game, 90, 90);
        let inside = integrity::format_timestamp(Utc::now() - chrono::Duration::minutes(60));
        assert!(add_manual_session(&db, &game, DEVICE, &inside, 10 * MINUTE, "", None).is_err());

        discard_session(&db, &tracked.id, "The launcher only").unwrap();
        assert!(add_manual_session(&db, &game, DEVICE, &inside, 10 * MINUTE, "", None).is_ok());
    }

    #[test]
    fn blocks_only_to_last_event() {
        // An open session of another PC blocks play added by hand.
        let (db, game) = setup();
        devices::ensure_device(&db, "laptop", "windows", "0.1.0").unwrap();
        let start = integrity::format_timestamp(Utc::now() - chrono::Duration::hours(3));
        let last = integrity::format_timestamp(Utc::now() - chrono::Duration::minutes(150));
        db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO sessions
                    (id, game_id, device_id, started_at_wall, elapsed_monotonic_ms,
                     active_ms, idle_ms, runtime_ms, integrity_status, closed_cleanly)
                 VALUES ('elsewhere', ?1, 'laptop', ?2, 0, 0, 0, 0, 'local', 0)",
                params![game, start],
            )?;
            integrity::append_session_event(conn, "elsewhere", "started", &start, Some(0), "{}")?;
            integrity::append_session_event(
                conn,
                "elsewhere",
                "heartbeat",
                &last,
                Some(30 * MINUTE),
                "{}",
            )?;
            conn.execute(
                "UPDATE sessions SET runtime_ms = ?1 WHERE id = 'elsewhere'",
                [30 * MINUTE],
            )?;
            Ok(())
        })
        .unwrap();

        let during = integrity::format_timestamp(Utc::now() - chrono::Duration::minutes(170));
        assert!(add_manual_session(&db, &game, DEVICE, &during, 10 * MINUTE, "", None).is_err());
        let after = integrity::format_timestamp(Utc::now() - chrono::Duration::minutes(60));
        assert!(add_manual_session(&db, &game, DEVICE, &after, 10 * MINUTE, "", None).is_ok());
    }

    #[test]
    fn manual_never_overlaps_linked_install() {
        let (db, game) = setup();
        let other_install = games::create_game(
            &db,
            &CreateGame {
                title: "Elden Ring".into(),
                executable_path: Some("D:/Steam/eldenring.exe".into()),
                install_folder: None,
                launcher_source: Some("steam".into()),
            },
        )
        .unwrap()
        .id;
        played(&db, &other_install, 90, 90);
        let inside = integrity::format_timestamp(Utc::now() - chrono::Duration::minutes(60));
        // Apart, they are two games.
        assert!(add_manual_session(&db, &game, DEVICE, &inside, 10 * MINUTE, "", None).is_ok());

        let later = integrity::format_timestamp(Utc::now() - chrono::Duration::minutes(30));
        games::link_game(&db, &game, Some(&other_install)).unwrap();
        // Linked, play added to the linked install meets the shown one's.
        assert!(add_manual_session(&db, &game, DEVICE, &later, 10 * MINUTE, "", None).is_err());
    }

    /// Each quarter hour `session_id` counts in, with its minutes.
    fn quarters(db: &Database, session_id: &str) -> Vec<(String, i64)> {
        db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT slice_start, runtime_ms FROM play_slices
                     WHERE session_id = ?1 ORDER BY slice_start",
            )?;
            let rows = stmt.query_map([session_id], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
            })?;
            let mut quarters = Vec::new();
            for row in rows {
                let (start, runtime) = row?;
                let at = chrono::DateTime::from_timestamp_millis(start).unwrap();
                quarters.push((at.format("%H:%M").to_string(), runtime / MINUTE));
            }
            Ok(quarters)
        })
        .unwrap()
    }

    #[test]
    fn trims_inverted_in_either_stretch() {
        use crate::playtime::testing::Mark::{Check, Step};
        use crate::playtime::testing::{database, game, recorded};

        for (end, kept, placed) in [
            // Past its end, where the clock was before the step.
            ("18:40", 5, vec![("18:30".to_owned(), 5)]),
            // On the clock after the step, with all of before it.
            (
                "18:16",
                11,
                vec![("18:15".to_owned(), 1), ("18:30".to_owned(), 10)],
            ),
        ] {
            let db = database();
            let one = game(&db, "One");
            // From 18:35, set back half an hour at 18:45, ended at 18:17.
            let session = recorded(
                &db,
                &one,
                "device",
                "2026-10-02T18:35:00Z",
                &[Check(10, 10, 10), Step(10, -30), Check(12, 12, 12)],
            );
            let at = format!("2026-10-02T{end}:00.000Z");
            let preview = preview_trim(&db, &session, &at, None).unwrap();
            assert_eq!(preview.runtime_ms, kept * MINUTE, "{end}");
            let shown = |from: &str, to: &str, offset_ms: i64| ShownStretch {
                from: format!("2026-10-02T{from}:00.000Z"),
                to: format!("2026-10-02T{to}:00.000Z"),
                offset_ms,
            };
            assert_eq!(
                preview.shown,
                [
                    shown("18:15", "18:17", -30 * MINUTE),
                    shown("18:35", "18:45", 0)
                ]
            );
            let trimmed = trim_session(&db, &session, &at, "Left it on").unwrap();
            assert_eq!(trimmed.runtime_ms, kept * MINUTE, "{end}");
            assert_eq!(quarters(&db, &session), placed, "{end}");
        }
    }

    #[test]
    fn trims_at_earlier_showing() {
        use crate::playtime::testing::Mark::{Check, Step};
        use crate::playtime::testing::{database, game, recorded};

        let db = database();
        let one = game(&db, "One");
        // From 18:00, set back two minutes at 18:20, ended at 18:28, so the
        // clock showed 18:19 twice.
        let session = recorded(
            &db,
            &one,
            "device",
            "2026-10-02T18:00:00Z",
            &[
                Check(10, 10, 10),
                Check(20, 20, 20),
                Step(20, -2),
                Check(30, 30, 30),
            ],
        );
        let at = "2026-10-02T18:19:00.000Z";
        let later = preview_trim(&db, &session, at, None).unwrap();
        assert_eq!(later.runtime_ms, 21 * MINUTE);
        let earlier = preview_trim(&db, &session, at, Some(0)).unwrap();
        assert_eq!(earlier.runtime_ms, 19 * MINUTE);
        // An offset its clock never showed the time at cuts nowhere.
        assert!(preview_trim(&db, &session, at, Some(MINUTE)).is_err());
        let trimmed = trim_session_at(&db, &session, at, Some(0), "Left it on").unwrap();
        assert_eq!(trimmed.runtime_ms, 19 * MINUTE);
        assert_eq!(
            quarters(&db, &session),
            [("18:00".to_owned(), 15), ("18:15".to_owned(), 4)]
        );
        let problem = db
            .with_conn(|conn| {
                let stored = crate::db::repo::sessions::stored_session(conn, &session)
                    .map_err(crate::db::repo::map_db)?;
                integrity::validate_session_history(conn, &stored)
            })
            .unwrap();
        assert_eq!(problem, None);
    }

    #[test]
    fn refuses_end_clock_never_showed() {
        use crate::playtime::testing::Mark::{Check, Step};
        use crate::playtime::testing::{database, game, recorded};

        let db = database();
        let one = game(&db, "One");
        let session = recorded(
            &db,
            &one,
            "device",
            "2026-10-02T18:35:00Z",
            &[Check(10, 10, 10), Step(10, -30), Check(12, 12, 12)],
        );
        // Between 18:17 and 18:35 the clock never stood while it ran.
        let between = "2026-10-02T18:30:00.000Z";
        assert!(preview_trim(&db, &session, between, None).is_err());
        assert!(trim_session(&db, &session, between, "Left it on").is_err());
    }

    #[test]
    fn refuses_end_clock_skipped() {
        use crate::playtime::testing::Mark::{Check, Step};
        use crate::playtime::testing::{database, game, recorded};

        let db = database();
        let one = game(&db, "One");
        // From 18:00, set half an hour ahead at 18:10, ended at 18:50.
        let session = recorded(
            &db,
            &one,
            "device",
            "2026-10-02T18:00:00Z",
            &[Check(10, 10, 10), Step(10, 30), Check(20, 20, 20)],
        );
        let skipped = "2026-10-02T18:20:00.000Z";
        assert!(preview_trim(&db, &session, skipped, None).is_err());
        assert!(trim_session(&db, &session, skipped, "Left it on").is_err());
        let preview = preview_trim(&db, &session, "2026-10-02T18:45:00.000Z", None).unwrap();
        assert_eq!(preview.runtime_ms, 15 * MINUTE);
        let shown = |from: &str, to: &str, offset_ms: i64| ShownStretch {
            from: format!("2026-10-02T{from}:00.000Z"),
            to: format!("2026-10-02T{to}:00.000Z"),
            offset_ms,
        };
        assert_eq!(
            preview.shown,
            [
                shown("18:00", "18:10", 0),
                shown("18:40", "18:50", 30 * MINUTE)
            ]
        );
    }

    #[test]
    fn second_trim_cuts_the_rest() {
        use crate::playtime::testing::Mark::{Check, Step};
        use crate::playtime::testing::{database, game, recorded};

        let db = database();
        let one = game(&db, "One");
        // From 18:00, set back twenty minutes at 18:30, ended at 18:30 again.
        let session = recorded(
            &db,
            &one,
            "device",
            "2026-10-02T18:00:00Z",
            &[Check(30, 30, 30), Step(30, -20), Check(50, 50, 50)],
        );
        // 18:15 came twice, the later counts.
        let first = trim_session(&db, &session, "2026-10-02T18:15:00.000Z", "Left it on").unwrap();
        assert_eq!(first.runtime_ms, 35 * MINUTE);
        // 18:25 is left only before the step, the cut there takes the rest.
        let second = trim_session(&db, &session, "2026-10-02T18:25:00.000Z", "Earlier").unwrap();
        assert_eq!(second.runtime_ms, 25 * MINUTE);
        assert_eq!(
            quarters(&db, &session),
            [("18:00".to_owned(), 15), ("18:15".to_owned(), 10)]
        );
    }

    #[test]
    fn later_cut_passes_check() {
        use crate::integrity::ledger;
        use crate::playtime::testing::Mark::{Check, Step};
        use crate::playtime::testing::{database, game, recorded};

        ledger::act_as(Some(&ledger::test_pc("device")));
        let db = database();
        let one = game(&db, "One");
        // From 18:00, set back two minutes at 18:01, ended at 18:00.
        let session = recorded(
            &db,
            &one,
            "device",
            "2026-10-02T18:00:00Z",
            &[Check(1, 1, 1), Step(1, -2), Check(2, 2, 2)],
        );
        assert_eq!(
            validated(&db, &session).integrity_status,
            integrity::STATUS_LOCAL
        );
        // Half a minute past its end, where the clock stood before the step.
        let trimmed =
            trim_session(&db, &session, "2026-10-02T18:00:30.000Z", "Left it on").unwrap();
        assert_eq!(trimmed.runtime_ms, MINUTE / 2);
        assert_eq!(validated(&db, &session).integrity_status, STATUS_EDITED);
        ledger::act_as(None);
    }

    #[test]
    fn shown_bounds_are_its_own() {
        // Clock steps without checkpoints between them.
        use crate::playtime::testing::Mark::{Check, Step};
        use crate::playtime::testing::{database, game, recorded};

        let db = database();
        let one = game(&db, "One");
        // From 18:00, set back half an hour and ahead again, ended at 18:10
        // without a checkpoint before.
        let session = recorded(
            &db,
            &one,
            "device",
            "2026-10-02T18:00:00Z",
            &[Step(2, -30), Step(3, 30), Check(10, 10, 10)],
        );
        let preview = preview_trim(&db, &session, "2026-10-02T18:05:00.000Z", None).unwrap();
        let own = ShownStretch {
            from: "2026-10-02T18:00:00.000Z".into(),
            to: "2026-10-02T18:10:00.000Z".into(),
            offset_ms: 0,
        };
        assert_eq!(preview.shown, [own]);
    }

    #[test]
    fn refuses_play_over_set_back() {
        use crate::playtime::testing::Mark::{Check, Step};
        use crate::playtime::testing::{database, game, recorded};

        let db = database();
        let one = game(&db, "One");
        // From 18:35, set back half an hour at 18:45, ended at 18:17, so
        // its play lies from 18:35 to 18:45 and from 18:15 to 18:17.
        recorded(
            &db,
            &one,
            "device",
            "2026-10-02T18:35:00Z",
            &[Check(10, 10, 10), Step(10, -30), Check(12, 12, 12)],
        );
        for start in ["2026-10-02T18:15:30.000Z", "2026-10-02T18:40:00.000Z"] {
            assert!(
                add_manual_session(&db, &one, "device", start, MINUTE, "", None).is_err(),
                "{start}"
            );
        }
        // Between the two the clock never stood while it ran.
        let between = "2026-10-02T18:20:00.000Z";
        assert!(add_manual_session(&db, &one, "device", between, 5 * MINUTE, "", None).is_ok());
    }
}
