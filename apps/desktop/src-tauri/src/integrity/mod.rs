// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Session event hashing, chain validation and trust scoring.

mod clock_steps;
pub mod ledger;

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, OnceLock, PoisonError};

use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{Connection, MAIN_DB, OptionalExtension, params};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::constants::SESSION_TIME_MAX_MS;
use crate::db::models::{Session, SessionEvent};
use crate::db::repo::session_events::{SESSION_EVENT_COLUMNS, row_to_session_event};
use crate::error::{Result, VaultimeError};

pub const STATUS_LOCAL: &str = "local";
pub const STATUS_SUSPICIOUS: &str = "suspicious";
pub const STATUS_RECOVERED: &str = "recovered";
/// Tracked, then corrected by the player with a reason.
pub const STATUS_EDITED: &str = "edited";
/// Added by the player, never tracked.
pub const STATUS_MANUAL: &str = "manual";

/// The field of a session's start that names how far the steps of the wall
/// clock it notes may move its clock in all before it turns Suspicious, in
/// seconds. Sessions from before Vaultime noted clock steps lack it.
pub(crate) const CLOCK_OFFSET_MAX_FIELD: &str = "clock_offset_max_secs";

/// Events that close a session. A correction or a session added by hand
/// carries its end in the payload, the others at their own time.
const TERMINAL_EVENTS: [&str; 4] = ["ended", "recovered", "corrected", "added_manually"];
const TIMING_EVENTS: [&str; 6] = [
    "started",
    "heartbeat",
    "ended",
    "recovered",
    "corrected",
    "added_manually",
];
const STATUS_EVENTS: [&str; 7] = [
    "started",
    "integrity_flagged",
    "heartbeat",
    "ended",
    "recovered",
    "corrected",
    "added_manually",
];

/// A wall time in the format of session and event rows.
pub fn format_timestamp(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// The current wall time in the format of session and event rows.
pub fn now_timestamp() -> String {
    format_timestamp(Utc::now())
}

/// Appends a session event while maintaining the per-session hash chain,
/// and pins it in this PC's ledger: every event but checkpoints, and a
/// checkpoint every `CHECKPOINT_PIN_INTERVAL_SECS` of runtime.
pub fn append_session_event(
    conn: &Connection,
    session_id: &str,
    event_type: &str,
    event_time_wall: &str,
    event_time_monotonic: Option<i64>,
    payload_json: &str,
) -> Result<()> {
    // Decided before the checkpoint is in, from the one before it.
    let pinned = event_type != "heartbeat"
        || ledger::pins_checkpoint(conn, session_id, event_time_monotonic, payload_json)?;
    let (next_sequence, previous_hash) = next_sequence_and_previous_hash(conn, session_id)?;
    let hash_self = compute_event_hash(
        session_id,
        next_sequence,
        event_type,
        event_time_wall,
        event_time_monotonic,
        payload_json,
        previous_hash.as_deref(),
    );

    conn.execute(
        "INSERT INTO session_events
            (id, session_id, sequence, event_type, event_time_wall,
             event_time_monotonic, payload_json, hash_prev, hash_self, signature)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL)",
        params![
            uuid::Uuid::new_v4().to_string(),
            session_id,
            next_sequence,
            event_type,
            event_time_wall,
            event_time_monotonic,
            payload_json,
            previous_hash,
            hash_self,
        ],
    )
    .map_err(|error| {
        VaultimeError::Integrity(format!("failed to append session event: {error}"))
    })?;

    if !pinned {
        return Ok(());
    }
    ledger::pin(conn, session_id, next_sequence, &hash_self, event_type)
}

/// Validates the stored event chain and terminal payloads for a session.
///
/// Returns `Ok(None)` when the local audit trail looks internally consistent,
/// or `Ok(Some(reason))` when the session should be treated as suspicious.
pub fn validate_session_history(conn: &Connection, session: &Session) -> Result<Option<String>> {
    validate_session_history_from(conn, session, ledger::Viewpoint::ThisPc)
}

/// Whether `session`, which fails its check here, holds up but for a pin of
/// a key that counts here: its events agree with its row and each other,
/// and no pin of this PC's keys or of the keys it trusts for the device
/// that recorded it disagrees with them, leaves time unpinned or lies in a
/// ledger that fails, as for play of a key the player did not confirm yet.
pub(crate) fn only_unvouched(conn: &Connection, session: &Session) -> Result<bool> {
    let events = load_session_events(conn, &session.id)?;
    if chain_problem(session, &events).is_some() {
        return Ok(false);
    }
    let keys = ledger::keys_that_pin(conn, &session.device_id)?;
    let viewpoint = ledger::Viewpoint::Keys(&keys);
    Ok(
        match ledger::session_problem(conn, session, &events, &TIMING_EVENTS, viewpoint)? {
            None => true,
            Some(ledger::NOT_IN_LEDGER) => !ledger::pinned_by(conn, &session.id, &keys)?,
            Some(_) => false,
        },
    )
}

/// Takes in the sessions of a restored backup that this PC's own keys do
/// not cover yet: those that pass with the keys `trust` counts for the PC
/// that recorded them, and those this PC vouched for before, at a state its
/// pins in `vouched_before` confirm. A session that fails stays as it is
/// and shows Suspicious. Returns how many it took in.
pub(crate) fn adopt_sound_sessions(
    conn: &Connection,
    trust: &ledger::Trust,
    vouched_before: &HashMap<String, Vec<ledger::StoredPin>>,
    via: &str,
    backup_id: &str,
) -> Result<usize> {
    let sessions: Vec<Session> = {
        let failed = |error| VaultimeError::Integrity(format!("failed to read sessions: {error}"));
        let mut stmt = conn
            .prepare("SELECT * FROM sessions ORDER BY started_at_wall")
            .map_err(failed)?;
        let rows = stmt
            .query_map([], crate::db::repo::sessions::row_to_session)
            .map_err(failed)?;
        rows.collect::<rusqlite::Result<_>>().map_err(failed)?
    };
    // Checked first and taken in after, so the ledger check is done once.
    let mut sound = Vec::new();
    for session in &sessions {
        let events = load_session_events(conn, &session.id)?;
        let chain_sound = chain_problem(session, &events).is_none();
        let ledger_problem =
            |viewpoint| ledger::session_problem(conn, session, &events, &TIMING_EVENTS, viewpoint);
        if chain_sound && ledger_problem(ledger::Viewpoint::ThisPc)?.is_none() {
            continue;
        }
        let keys = trust.keys_for(&session.device_id);
        let passes = chain_sound && ledger_problem(ledger::Viewpoint::Keys(&keys))?.is_none();
        // Sound apart from the ledger, and at a state this PC pinned before.
        let known_here = !passes
            && chain_sound
            && vouched_before
                .get(&session.id)
                .is_some_and(|pins| pins_confirm(pins, session, &events));
        if (passes || known_here)
            && let Some(newest) = events.last()
            && let Some(hash) = newest.hash_self.clone()
        {
            sound.push((
                session.id.clone(),
                session.device_id.clone(),
                newest.sequence,
                hash,
            ));
        }
    }
    for (session_id, device, sequence, hash) in &sound {
        ledger::adopt(conn, session_id, *sequence, hash, device, via, backup_id)?;
    }
    Ok(sound.len())
}

/// Whether pins confirm a session: one of them lies within its chain, each
/// that does matches it, a closed session's time lies in a pinned part of
/// it, and its time runs at most one pin interval past its newest pinned
/// checkpoint, as `ledger::session_problem` asks. Pins past its end belong
/// to a later state.
fn pins_confirm(pins: &[ledger::StoredPin], session: &Session, events: &[SessionEvent]) -> bool {
    let mut within = Vec::new();
    let mut points = Vec::new();
    for pin in pins {
        let payload = parse_payload(&pin.2).unwrap_or(Value::Null);
        let Some((sequence, hash)) = ledger::pin_point(&payload) else {
            continue;
        };
        if usize::try_from(sequence).is_ok_and(|n| n >= 1 && n <= events.len()) {
            within.push(pin.clone());
            points.push((sequence, hash.to_owned()));
        }
    }
    let Some(newest_pinned) = points.iter().map(|(sequence, _)| *sequence).max() else {
        return false;
    };
    let matches = points
        .iter()
        .all(|(sequence, hash)| ledger::pin_matches(events, *sequence, hash));
    let newest_timing = events
        .iter()
        .rev()
        .find(|event| TIMING_EVENTS.contains(&event.event_type.as_str()));
    let closed = session.ended_at_wall.is_some();
    let counters = [session.runtime_ms, session.active_ms, session.idle_ms];
    matches
        && !(closed && newest_timing.is_some_and(|event| event.sequence > newest_pinned))
        && ledger::pins_vouch_for_time(&within, events, counters)
}

/// `validate_session_history` with the pins of `viewpoint`'s keys counting,
/// as another PC would check the session. Used on a backup of that PC.
pub fn validate_session_history_from(
    conn: &Connection,
    session: &Session,
    viewpoint: ledger::Viewpoint,
) -> Result<Option<String>> {
    let events = load_session_events(conn, &session.id)?;
    if let Some(reason) = chain_problem(session, &events) {
        return Ok(Some(reason.into()));
    }
    Ok(
        ledger::session_problem(conn, session, &events, &TIMING_EVENTS, viewpoint)?
            .map(str::to_owned),
    )
}

/// Why a session disagrees with its own events, `events` in order, leaving
/// the ledgers aside.
fn chain_problem(session: &Session, events: &[SessionEvent]) -> Option<&'static str> {
    let (Some(first_event), Some(last_event)) = (events.first(), events.last()) else {
        return Some("missing_event_chain");
    };
    if let Some(problem) = validate_event_chain(events) {
        return Some(problem);
    }
    let fields: Vec<EventFields> = events
        .iter()
        .map(|event| EventFields::read(&event.payload_json))
        .collect();
    let added_by_hand = first_event.event_type == "added_manually";
    let problem = check_time_range(session, events, &fields)
        .or_else(|| check_after_close(events))
        .or_else(|| check_status_history(events, &fields, added_by_hand))
        .or_else(|| check_corrections(events))
        .or_else(|| clock_steps::check_clock_steps(events));
    if problem.is_some() {
        return problem;
    }
    let start = match first_event.event_type.as_str() {
        "started" => Some(first_event.event_time_wall.clone()),
        "added_manually" => wall_in_payload(first_event, "started_at_wall"),
        _ => return Some("event_chain_missing_start"),
    };
    if start.as_deref() != Some(session.started_at_wall.as_str()) {
        return Some("session_start_mismatch");
    }
    // The first event names the game and the PC the time belongs to.
    for (key, value) in [
        ("game_id", &session.game_id),
        ("device_id", &session.device_id),
    ] {
        if wall_in_payload(first_event, key).is_some_and(|recorded| &recorded != value) {
            return Some("session_owner_mismatch");
        }
    }

    let last_is_terminal = TERMINAL_EVENTS.contains(&last_event.event_type.as_str());
    if let Some(ended_at_wall) = session.ended_at_wall.as_deref() {
        if !last_is_terminal {
            return Some("closed_session_missing_terminal_event");
        }

        if end_given_by(last_event).as_deref() != Some(ended_at_wall) {
            return Some("session_end_mismatch");
        }
    } else if last_is_terminal {
        return Some("open_session_terminal_event_invalid");
    }

    // A chain that begins with a start holds a timing and a status event.
    let newest_of = |kinds: &[&str]| {
        events
            .iter()
            .rev()
            .find(|event| kinds.contains(&event.event_type.as_str()))
    };
    if !newest_of(&TIMING_EVENTS).is_some_and(|event| timing_event_matches_session(event, session))
    {
        return Some("session_timing_mismatch");
    }
    if !newest_of(&STATUS_EVENTS).is_some_and(|event| status_event_matches_session(event, session))
    {
        return Some("session_status_mismatch");
    }
    None
}

/// What the checks read from the payload of every event.
struct EventFields<'a> {
    /// Runtime, active and idle time, or `None` when they cannot be read.
    amounts: Option<[Option<i64>; 3]>,
    integrity_status: Option<Cow<'a, str>>,
}

impl<'a> EventFields<'a> {
    /// Reads both in one pass, since a chain check reads every payload. One
    /// that pass fails on is read again for each part alone, as a part may
    /// still be readable.
    fn read(payload_json: &'a str) -> Self {
        #[derive(serde::Deserialize)]
        #[expect(clippy::struct_field_names)]
        struct Amounts {
            runtime_ms: Option<i64>,
            active_ms: Option<i64>,
            idle_ms: Option<i64>,
        }
        #[derive(serde::Deserialize)]
        struct Both<'a> {
            runtime_ms: Option<i64>,
            active_ms: Option<i64>,
            idle_ms: Option<i64>,
            #[serde(borrow)]
            integrity_status: Option<Cow<'a, str>>,
        }
        match serde_json::from_str::<Both>(payload_json) {
            Ok(both) => Self {
                amounts: Some([both.runtime_ms, both.active_ms, both.idle_ms]),
                integrity_status: both.integrity_status,
            },
            Err(_) => Self {
                amounts: serde_json::from_str::<Amounts>(payload_json)
                    .ok()
                    .map(|amounts| [amounts.runtime_ms, amounts.active_ms, amounts.idle_ms]),
                integrity_status: status_in_payload(payload_json),
            },
        }
    }
}

/// Every amount of time a session and its events name lies between zero and
/// `SESSION_TIME_MAX_MS`. Others only come from a damaged or made up record.
fn check_time_range(
    session: &Session,
    events: &[SessionEvent],
    fields: &[EventFields],
) -> Option<&'static str> {
    let in_range = |value: i64| (0..=SESSION_TIME_MAX_MS).contains(&value);
    let row = [
        session.runtime_ms,
        session.active_ms,
        session.idle_ms,
        session.elapsed_monotonic_ms,
    ];
    let events_in_range = events.iter().zip(fields).all(|(event, fields)| {
        event.event_time_monotonic.is_none_or(in_range)
            && fields
                .amounts
                .is_none_or(|amounts| amounts.into_iter().flatten().all(in_range))
    });
    (!row.into_iter().all(in_range) || !events_in_range).then_some("time_out_of_range")
}

/// Once a session closed, only corrections follow, so nothing can add time
/// to it after its end.
fn check_after_close(events: &[SessionEvent]) -> Option<&'static str> {
    let closed = events
        .iter()
        .position(|event| TERMINAL_EVENTS.contains(&event.event_type.as_str()))?;
    events[closed + 1..]
        .iter()
        .any(|event| event.event_type != "corrected")
        .then_some("event_after_close")
}

/// The end a closing event or a correction gives its session.
fn end_given_by(event: &SessionEvent) -> Option<String> {
    match event.event_type.as_str() {
        "corrected" | "added_manually" => wall_in_payload(event, "ended_at_wall"),
        // Recoveries from before the end moved into the payload ended at their own time.
        "recovered" => {
            wall_in_payload(event, "ended_at_wall").or_else(|| Some(event.event_time_wall.clone()))
        }
        _ => Some(event.event_time_wall.clone()),
    }
}

/// A correction only ever takes time out. It starts from the counters and
/// the end the session had just before it, lowers none of the counters
/// below zero, raises none of them and never moves the end later, unless to
/// a moment the session's clock showed while it ran, which past a step back
/// of the clock lies after its end, see `slices::counters_at`. One whose
/// ends do not read cannot show that, so it fails, and so does one that
/// names a clock offset its clock never showed its new end at.
fn check_corrections(events: &[SessionEvent]) -> Option<&'static str> {
    if !events.iter().any(|event| event.event_type == "corrected") {
        return None;
    }
    let counters = |payload: &Value| -> Option<[i64; 3]> {
        Some([
            payload_i64(payload, "runtime_ms")?,
            payload_i64(payload, "active_ms")?,
            payload_i64(payload, "idle_ms")?,
        ])
    };
    let mut before: Option<[i64; 3]> = None;
    let mut end_before: Option<String> = None;
    for (index, event) in events.iter().enumerate() {
        let payload = parse_payload(&event.payload_json);
        match event.event_type.as_str() {
            "started" => before = Some([0; 3]),
            "heartbeat" => before = payload.as_ref().and_then(counters),
            "ended" | "recovered" | "added_manually" => {
                before = payload.as_ref().and_then(counters);
                end_before = end_given_by(event);
            }
            "corrected" => {
                let Some(payload) = payload else {
                    return Some("correction_unreadable");
                };
                let after = counters(&payload);
                let previous = payload.get("previous");
                let from = previous.and_then(counters);
                let (Some(after), Some(from)) = (after, from) else {
                    return Some("correction_unreadable");
                };
                let new_end = payload_str(&payload, "ended_at_wall").and_then(parse_wall);
                let old_end = previous
                    .and_then(|previous| payload_str(previous, "ended_at_wall"))
                    .and_then(parse_wall);
                let (Some(new_end), Some(old_end)) = (new_end, old_end) else {
                    return Some("correction_unreadable");
                };
                if before.is_some_and(|before| before != from)
                    || end_before
                        .as_deref()
                        .is_some_and(|end| parse_wall(end) != Some(old_end))
                {
                    return Some("correction_previous_mismatch");
                }
                let offset = payload_i64(&payload, "ended_at_offset_ms");
                let showed = |events: &[SessionEvent]| {
                    crate::playtime::slices::counters_at(events, new_end.timestamp_millis(), offset)
                        .is_some()
                };
                if offset.is_some() && !showed(&events[..index]) {
                    return Some("correction_unreadable");
                }
                if (new_end > old_end && !showed(&events[..index]))
                    || after
                        .iter()
                        .zip(from)
                        .any(|(after, from)| *after > from || *after < 0)
                {
                    return Some("correction_added_time");
                }
                before = Some(after);
                end_before = Some(new_end.to_rfc3339());
            }
            _ => {}
        }
    }
    None
}

fn parse_wall(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|time| time.with_timezone(&Utc))
}

/// A Suspicious flag stays once it is set, and only a session added by hand
/// may carry the Manual label, always unless it was flagged.
fn check_status_history(
    events: &[SessionEvent],
    fields: &[EventFields],
    added_by_hand: bool,
) -> Option<&'static str> {
    let mut flagged = false;
    for (event, fields) in events
        .iter()
        .zip(fields)
        .filter(|(event, _)| STATUS_EVENTS.contains(&event.event_type.as_str()))
    {
        let status = match event.event_type.as_str() {
            "started" => STATUS_LOCAL,
            "integrity_flagged" => STATUS_SUSPICIOUS,
            _ => match fields.integrity_status.as_deref() {
                Some(status) => status,
                None => return Some("session_status_missing"),
            },
        };
        if flagged && status != STATUS_SUSPICIOUS {
            return Some("suspicious_flag_dropped");
        }
        if status == STATUS_MANUAL && !added_by_hand {
            return Some("manual_label_on_tracked_session");
        }
        if added_by_hand && status != STATUS_MANUAL && status != STATUS_SUSPICIOUS {
            return Some("tracked_label_on_manual_session");
        }
        flagged |= status == STATUS_SUSPICIOUS;
    }
    None
}

/// A closed session's check as remembered: the row it checked, the newest
/// session event and ledger entry stored then, and its result.
struct Remembered {
    session: Session,
    events_seen: i64,
    ledger_seen: i64,
    reason: Option<String>,
}

/// The results of checks of closed sessions, by session. Only the app's own
/// database is listed with them, so the session alone names one. Forgetting
/// them starts a new generation, so a check that read the history before
/// cannot bring its result back.
#[derive(Default)]
struct CheckCache {
    generation: u64,
    checks: HashMap<String, Remembered>,
}

fn check_cache() -> &'static Mutex<CheckCache> {
    static CACHE: OnceLock<Mutex<CheckCache>> = OnceLock::new();
    CACHE.get_or_init(Mutex::default)
}

/// The generation of remembered checks, to read before a check that
/// `check_and_remember` then remembers.
pub fn check_generation() -> u64 {
    check_cache()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .generation
}

/// The fields of a session row its check reads.
type CheckedFields<'a> = (
    &'a str,
    &'a str,
    &'a str,
    Option<&'a str>,
    i64,
    i64,
    i64,
    i64,
    &'a str,
    bool,
);

fn checked_fields(session: &Session) -> CheckedFields<'_> {
    (
        &session.game_id,
        &session.device_id,
        &session.started_at_wall,
        session.ended_at_wall.as_deref(),
        session.elapsed_monotonic_ms,
        session.runtime_ms,
        session.active_ms,
        session.idle_ms,
        &session.integrity_status,
        session.closed_cleanly,
    )
}

/// Whether two reads of a session's row read alike for its check.
pub(crate) fn reads_alike(one: &Session, other: &Session) -> bool {
    checked_fields(one) == checked_fields(other)
}

/// The newest session event and ledger entry by row number. Both tables only
/// grow, and deleting a game, which takes events with it, forgets the checks,
/// so a row past these is one stored since.
fn newest_rows(conn: &Connection) -> Result<(i64, i64)> {
    let newest = |table: &str| -> Result<i64> {
        conn.prepare_cached(&format!("SELECT COALESCE(MAX(rowid), 0) FROM {table}"))
            .and_then(|mut stmt| stmt.query_row([], |row| row.get(0)))
            .map_err(|error| {
                VaultimeError::Integrity(format!("failed to read the newest rows: {error}"))
            })
    };
    Ok((newest("session_events")?, newest("ledger_entries")?))
}

/// The newest row past `after` of each session among the rows `query` reads.
fn newest_by_session(conn: &Connection, query: &str, after: i64) -> Result<HashMap<String, i64>> {
    let failed = |error: rusqlite::Error| {
        VaultimeError::Integrity(format!("failed to read the newer rows: {error}"))
    };
    let mut stmt = conn.prepare_cached(query).map_err(failed)?;
    let rows = stmt
        .query_map([after], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(failed)?;
    rows.collect::<rusqlite::Result<_>>().map_err(failed)
}

/// The remembered results of the checks of `sessions`, read on the app's own
/// connection: for each closed session whose row reads the same and that
/// gained no event and no ledger entry since its check, the reason it failed
/// or `None` when it passed. Open sessions, whose chains grow with every
/// checkpoint, and sessions without one get `None`. The results live in
/// memory, so every start of the app checks each chain in full again.
pub fn remembered_checks(
    conn: &Connection,
    sessions: &[Session],
) -> Result<Vec<Option<Option<String>>>> {
    forget_checks_after_outside_writes(conn)?;
    let mut cache = check_cache().lock().unwrap_or_else(PoisonError::into_inner);
    let mut seen = Vec::with_capacity(sessions.len());
    for session in sessions {
        let found = cache.checks.get(&session.id).map(|remembered| {
            (checked_fields(&remembered.session) == checked_fields(session))
                .then_some((remembered.events_seen, remembered.ledger_seen))
        });
        // Checked with a row that reads differently now.
        if found == Some(None) {
            cache.checks.remove(&session.id);
        }
        seen.push(found.flatten());
    }
    let (Some(events_from), Some(ledger_from)) = (
        seen.iter().flatten().map(|seen| seen.0).min(),
        seen.iter().flatten().map(|seen| seen.1).min(),
    ) else {
        return Ok(vec![None; sessions.len()]);
    };
    // Read first, so a row stored meanwhile counts as newer.
    let (events_now, ledger_now) = newest_rows(conn)?;
    // By row number, as the planner would rather walk an index by session
    // through every row.
    let newer_events = newest_by_session(
        conn,
        "SELECT session_id, MAX(rowid) FROM session_events NOT INDEXED
         WHERE rowid > ?1 GROUP BY session_id",
        events_from,
    )?;
    let newer_entries = newest_by_session(
        conn,
        "SELECT session_id, MAX(rowid) FROM ledger_entries NOT INDEXED
         WHERE rowid > ?1 AND session_id IS NOT NULL GROUP BY session_id",
        ledger_from,
    )?;
    Ok(sessions
        .iter()
        .zip(seen)
        .map(|(session, seen)| {
            let (events_seen, ledger_seen) = seen?;
            let current = newer_events
                .get(&session.id)
                .is_none_or(|&newest| newest <= events_seen)
                && newer_entries
                    .get(&session.id)
                    .is_none_or(|&newest| newest <= ledger_seen);
            if !current {
                cache.checks.remove(&session.id);
                return None;
            }
            // Current up to now, so the next look starts from here.
            let remembered = cache.checks.get_mut(&session.id)?;
            remembered.events_seen = events_now;
            remembered.ledger_seen = ledger_now;
            Some(remembered.reason.clone())
        })
        .collect())
}

/// Validates a session like `validate_session_history` and remembers the
/// result of a closed one, unless the remembered checks were forgotten since
/// `generation`. `conn` has to show the same history throughout, as one
/// read transaction or the app's own connection does.
pub fn check_and_remember(
    conn: &Connection,
    session: &Session,
    generation: u64,
) -> Result<Option<String>> {
    // Read first, so the check saw every row up to these.
    let (events_seen, ledger_seen) = newest_rows(conn)?;
    let reason = validate_session_history(conn, session)?;
    if session.ended_at_wall.is_some() {
        let mut cache = check_cache().lock().unwrap_or_else(PoisonError::into_inner);
        if cache.generation == generation {
            cache.checks.insert(
                session.id.clone(),
                Remembered {
                    session: session.clone(),
                    events_seen,
                    ledger_seen,
                    reason: reason.clone(),
                },
            );
        }
    }
    Ok(reason)
}

/// Forgets every remembered check, for when the app itself replaced the
/// history, as a restore does, or numbered its rows anew, as a vacuum may,
/// so each chain is checked again. A merge needs none of it: the sessions it
/// extends or vouches for gain events or ledger entries, and the keys it
/// trusts count only when sessions are taken in.
pub fn forget_checks() {
    {
        let mut cache = check_cache().lock().unwrap_or_else(PoisonError::into_inner);
        cache.checks.clear();
        cache.generation += 1;
    }
    ledger::forget();
}

/// Clears the caches when another program wrote to the database, such as a
/// database tool, so its changes are checked again right away. Only a
/// connection that writes can tell its own writes from those of others, so
/// a read-only one tells nothing.
pub(crate) fn forget_checks_after_outside_writes(conn: &Connection) -> Result<()> {
    static SEEN_VERSIONS: LazyLock<Mutex<HashMap<String, i64>>> = LazyLock::new(Mutex::default);
    let failed = |error: rusqlite::Error| {
        VaultimeError::Integrity(format!("failed to read the data version: {error}"))
    };
    if conn.is_readonly(MAIN_DB).map_err(failed)? {
        return Ok(());
    }
    let version: i64 = conn
        .prepare_cached("PRAGMA data_version")
        .and_then(|mut stmt| stmt.query_row([], |row| row.get(0)))
        .map_err(failed)?;
    let database = conn.path().unwrap_or_default().to_owned();
    let mut seen = SEEN_VERSIONS.lock().unwrap_or_else(PoisonError::into_inner);
    if seen
        .insert(database, version)
        .is_some_and(|seen| seen != version)
    {
        forget_checks();
    }
    Ok(())
}

fn next_sequence_and_previous_hash(
    conn: &Connection,
    session_id: &str,
) -> Result<(i64, Option<String>)> {
    let row = conn
        .prepare_cached(
            "SELECT sequence, hash_self
             FROM session_events
             WHERE session_id = ?1
             ORDER BY sequence DESC
             LIMIT 1",
        )
        .and_then(|mut stmt| {
            stmt.query_row([session_id], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?))
            })
            .optional()
        })
        .map_err(|error| {
            VaultimeError::Integrity(format!("failed to query event chain: {error}"))
        })?;

    Ok(match row {
        Some((last_sequence, last_hash)) => (last_sequence + 1, last_hash),
        None => (1, None),
    })
}

pub(crate) fn compute_event_hash(
    session_id: &str,
    sequence: i64,
    event_type: &str,
    event_time_wall: &str,
    event_time_monotonic: Option<i64>,
    payload_json: &str,
    previous_hash: Option<&str>,
) -> String {
    crate::hex::encode(&event_digest(
        session_id,
        sequence,
        event_type,
        event_time_wall,
        event_time_monotonic,
        payload_json,
        previous_hash,
    ))
}

/// `compute_event_hash` before it is written as hex.
fn event_digest(
    session_id: &str,
    sequence: i64,
    event_type: &str,
    event_time_wall: &str,
    event_time_monotonic: Option<i64>,
    payload_json: &str,
    previous_hash: Option<&str>,
) -> [u8; 32] {
    // Numbers are written in decimal without a buffer on the heap, as a
    // chain check hashes every event.
    fn update_number(hasher: &mut Sha256, value: i64) {
        // `i64::MIN` takes 20 characters.
        let mut buffer = [0_u8; 20];
        let mut cursor = std::io::Cursor::new(&mut buffer[..]);
        match std::io::Write::write_fmt(&mut cursor, format_args!("{value}")) {
            Ok(()) => {
                let written = usize::try_from(cursor.position()).unwrap_or_default();
                hasher.update(&buffer[..written]);
            }
            Err(_) => hasher.update(value.to_string().as_bytes()),
        }
    }
    let mut hasher = Sha256::new();
    hasher.update(session_id.as_bytes());
    hasher.update(b"\n");
    update_number(&mut hasher, sequence);
    hasher.update(b"\n");
    hasher.update(event_type.as_bytes());
    hasher.update(b"\n");
    hasher.update(event_time_wall.as_bytes());
    hasher.update(b"\n");
    if let Some(monotonic) = event_time_monotonic {
        update_number(&mut hasher, monotonic);
    }
    hasher.update(b"\n");
    hasher.update(payload_json.as_bytes());
    hasher.update(b"\n");
    hasher.update(previous_hash.unwrap_or_default().as_bytes());
    hasher.finalize().into()
}

/// Whether `text` is `digest` in lowercase hex, as `crate::hex` writes it.
fn is_hex_of(text: &str, digest: &[u8]) -> bool {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    text.len() == digest.len() * 2
        && text
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .zip(digest)
            .all(|([high, low], byte)| {
                *high == DIGITS[usize::from(byte >> 4)] && *low == DIGITS[usize::from(byte & 0x0f)]
            })
}

fn validate_event_chain(events: &[SessionEvent]) -> Option<&'static str> {
    let mut previous_hash: Option<&str> = None;

    for (index, event) in events.iter().enumerate() {
        let expected_sequence = (index as i64) + 1;
        if event.sequence != expected_sequence {
            return Some("event_sequence_gap");
        }

        if event.hash_prev.as_deref() != previous_hash {
            return Some("event_previous_hash_mismatch");
        }

        let expected = event_digest(
            &event.session_id,
            event.sequence,
            &event.event_type,
            &event.event_time_wall,
            event.event_time_monotonic,
            &event.payload_json,
            previous_hash,
        );
        let Some(hash) = event
            .hash_self
            .as_deref()
            .filter(|hash| is_hex_of(hash, &expected))
        else {
            return Some("event_hash_invalid");
        };

        previous_hash = Some(hash);
    }

    None
}

fn timing_event_matches_session(event: &SessionEvent, session: &Session) -> bool {
    match event.event_type.as_str() {
        "started" => {
            session.runtime_ms == 0
                && session.active_ms == 0
                && session.idle_ms == 0
                && event.event_time_monotonic == Some(0)
        }
        "heartbeat" | "ended" | "recovered" | "corrected" | "added_manually" => {
            let Some(payload) = parse_payload(&event.payload_json) else {
                return false;
            };

            payload_i64(&payload, "runtime_ms") == Some(session.runtime_ms)
                && payload_i64(&payload, "active_ms") == Some(session.active_ms)
                && payload_i64(&payload, "idle_ms") == Some(session.idle_ms)
                && event.event_time_monotonic == Some(session.runtime_ms)
        }
        _ => true,
    }
}

fn status_event_matches_session(event: &SessionEvent, session: &Session) -> bool {
    match event.event_type.as_str() {
        "started" => session.integrity_status == STATUS_LOCAL && !session.closed_cleanly,
        "integrity_flagged" => session.integrity_status == STATUS_SUSPICIOUS,
        "heartbeat" | "ended" | "recovered" | "corrected" | "added_manually" => {
            let Some(payload) = parse_payload(&event.payload_json) else {
                return false;
            };

            let status_matches = payload_str(&payload, "integrity_status")
                == Some(session.integrity_status.as_str());

            if TERMINAL_EVENTS.contains(&event.event_type.as_str()) {
                return status_matches
                    && payload_bool(&payload, "closed_cleanly") == Some(session.closed_cleanly);
            }

            status_matches
        }
        _ => true,
    }
}

fn wall_in_payload(event: &SessionEvent, key: &str) -> Option<String> {
    parse_payload(&event.payload_json)
        .and_then(|payload| payload_str(&payload, key).map(str::to_owned))
}

/// The row of the session `session_id`, which is gone, as its events give
/// it: its start, game and device from its first event, its end from its
/// closing event, its time from its newest timing event and its status from
/// its newest status event, so it passes `chain_problem`. Only events that
/// check against a pin of the session in a ledger entry that holds give
/// one, as `pins_confirm` asks of a restored session, so no events without
/// a pin make up play, and none of a session such an entry notes removed,
/// see `ledger::held_session_pins`. The chain has to reach every pin, as
/// one that lost its tail could lack its end or a correction that took
/// time away. Its trust label is what the checks give it.
pub(crate) fn session_from_events(conn: &Connection, session_id: &str) -> Result<Option<Session>> {
    let events = load_session_events(conn, session_id)?;
    let Some(session) = row_of(session_id, &events) else {
        return Ok(None);
    };
    if chain_problem(&session, &events).is_some() {
        return Ok(None);
    }
    let pins = ledger::held_session_pins(conn, session_id)?;
    let reached = pins.iter().all(|pin| {
        parse_payload(&pin.2)
            .and_then(|payload| ledger::pin_point(&payload).map(|(sequence, _)| sequence))
            .is_none_or(|sequence| usize::try_from(sequence).is_ok_and(|n| n <= events.len()))
    });
    Ok((reached && pins_confirm(&pins, &session, &events)).then_some(session))
}

/// The row `events`, in order, give the session `id`, see
/// `session_from_events`, if they name all of it.
fn row_of(id: &str, events: &[SessionEvent]) -> Option<Session> {
    let first = events.first()?;
    let started_at_wall = match first.event_type.as_str() {
        "started" => first.event_time_wall.clone(),
        "added_manually" => wall_in_payload(first, "started_at_wall")?,
        _ => return None,
    };
    let newest = |kinds: &[&str]| {
        events
            .iter()
            .rev()
            .find(|event| kinds.contains(&event.event_type.as_str()))
    };
    let last = events.last()?;
    let ended_at_wall = if TERMINAL_EVENTS.contains(&last.event_type.as_str()) {
        Some(end_given_by(last)?)
    } else {
        None
    };
    let timing = newest(&TIMING_EVENTS)?;
    let [runtime_ms, active_ms, idle_ms] = if timing.event_type == "started" {
        [0; 3]
    } else {
        let payload = parse_payload(&timing.payload_json)?;
        [
            payload_i64(&payload, "runtime_ms")?,
            payload_i64(&payload, "active_ms")?,
            payload_i64(&payload, "idle_ms")?,
        ]
    };
    let status = newest(&STATUS_EVENTS)?;
    let (integrity_status, closed_cleanly) = match status.event_type.as_str() {
        "started" => (STATUS_LOCAL.to_owned(), false),
        "integrity_flagged" => (STATUS_SUSPICIOUS.to_owned(), false),
        kind => {
            let payload = parse_payload(&status.payload_json)?;
            let closed_cleanly = if TERMINAL_EVENTS.contains(&kind) {
                payload_bool(&payload, "closed_cleanly")?
            } else {
                false
            };
            (
                payload_str(&payload, "integrity_status")?.to_owned(),
                closed_cleanly,
            )
        }
    };
    Some(Session {
        id: id.to_owned(),
        game_id: wall_in_payload(first, "game_id")?,
        device_id: wall_in_payload(first, "device_id")?,
        started_at_wall,
        ended_at_wall,
        elapsed_monotonic_ms: runtime_ms,
        active_ms,
        idle_ms,
        runtime_ms,
        integrity_status,
        closed_cleanly,
        ..Session::default()
    })
}

/// The events of a session, oldest first.
pub(crate) fn load_session_events(
    conn: &Connection,
    session_id: &str,
) -> Result<Vec<SessionEvent>> {
    static QUERY: LazyLock<String> = LazyLock::new(|| {
        format!(
            "SELECT {SESSION_EVENT_COLUMNS} FROM session_events se
             WHERE se.session_id = ?1
             ORDER BY se.sequence ASC"
        )
    });
    let mut stmt = conn.prepare_cached(&QUERY).map_err(|error| {
        VaultimeError::Integrity(format!("failed to prepare session event query: {error}"))
    })?;

    let rows = stmt
        .query_map([session_id], row_to_session_event)
        .map_err(|error| {
            VaultimeError::Integrity(format!("failed to query session events: {error}"))
        })?;

    rows.collect::<rusqlite::Result<Vec<_>>>().map_err(|error| {
        VaultimeError::Integrity(format!("failed to collect session events: {error}"))
    })
}

/// The status a payload names, read without building the whole payload.
fn status_in_payload(payload_json: &str) -> Option<Cow<'_, str>> {
    #[derive(serde::Deserialize)]
    struct Status<'a> {
        #[serde(borrow)]
        integrity_status: Option<Cow<'a, str>>,
    }
    serde_json::from_str::<Status>(payload_json)
        .ok()?
        .integrity_status
}

fn parse_payload(payload_json: &str) -> Option<Value> {
    serde_json::from_str(payload_json).ok()
}

fn payload_i64(payload: &Value, key: &str) -> Option<i64> {
    payload.get(key).and_then(Value::as_i64)
}

fn payload_str<'a>(payload: &'a Value, key: &str) -> Option<&'a str> {
    payload.get(key).and_then(Value::as_str)
}

fn payload_bool(payload: &Value, key: &str) -> Option<bool> {
    payload.get(key).and_then(Value::as_bool)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::models::Session;

    #[test]
    fn timestamp_contains_timezone() {
        assert!(now_timestamp().ends_with('Z'));
    }

    #[test]
    fn unreadable_part_keeps_other_part() {
        // One part of an event payload does not read.
        let status_kept = EventFields::read(
            r#"{"runtime_ms":"x","active_ms":1,"idle_ms":2,"integrity_status":"local"}"#,
        );
        assert_eq!(status_kept.amounts, None);
        assert_eq!(status_kept.integrity_status.as_deref(), Some("local"));

        let amounts_kept =
            EventFields::read(r#"{"runtime_ms":3,"active_ms":1,"idle_ms":2,"integrity_status":7}"#);
        assert_eq!(amounts_kept.amounts, Some([Some(3), Some(1), Some(2)]));
        assert_eq!(amounts_kept.integrity_status, None);
    }

    #[test]
    fn event_hash_changes_with_sequence() {
        let first = compute_event_hash(
            "session",
            1,
            "start",
            "2026-01-01T00:00:00Z",
            Some(0),
            "{}",
            None,
        );
        let second = compute_event_hash(
            "session",
            2,
            "start",
            "2026-01-01T00:00:00Z",
            Some(0),
            "{}",
            None,
        );
        assert_ne!(first, second);
    }

    #[test]
    fn event_hash_uses_decimal_numbers() {
        for (sequence, monotonic) in [(1, None), (42, Some(0)), (i64::MAX, Some(i64::MIN))] {
            let previous = (sequence > 1).then_some("previous");
            let mut hasher = Sha256::new();
            let monotonic_text = monotonic.map(|value: i64| value.to_string());
            for part in [
                "session",
                &sequence.to_string(),
                "heartbeat",
                "2026-01-01T00:00:00.000Z",
                monotonic_text.as_deref().unwrap_or_default(),
                "{}",
            ] {
                hasher.update(part.as_bytes());
                hasher.update(b"\n");
            }
            hasher.update(previous.unwrap_or_default().as_bytes());
            let expected = crate::hex::encode(&hasher.finalize());
            let hash = compute_event_hash(
                "session",
                sequence,
                "heartbeat",
                "2026-01-01T00:00:00.000Z",
                monotonic,
                "{}",
                previous,
            );
            assert_eq!(hash, expected);
            assert!(is_hex_of(&hash, &crate::hex::decode(&expected).unwrap()));
            assert!(!is_hex_of(
                &hash.to_uppercase(),
                &crate::hex::decode(&expected).unwrap()
            ));
        }
    }

    #[test]
    fn validation_detects_hash_mismatch() {
        let session = Session {
            id: "session-1".into(),
            game_id: "game-1".into(),
            device_id: "device-1".into(),
            started_at_wall: "2026-01-01T00:00:00.000Z".into(),
            ended_at_wall: Some("2026-01-01T00:05:00.000Z".into()),
            elapsed_monotonic_ms: 300_000,
            active_ms: 240_000,
            idle_ms: 60_000,
            runtime_ms: 300_000,
            integrity_status: STATUS_LOCAL.into(),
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
        let mut events = vec![SessionEvent {
            id: "event-1".into(),
            session_id: session.id.clone(),
            sequence: 1,
            event_type: "started".into(),
            event_time_wall: session.started_at_wall.clone(),
            event_time_monotonic: Some(0),
            payload_json: "{\"game_id\":\"game-1\"}".into(),
            hash_prev: None,
            hash_self: Some("bad-hash".into()),
            signature: None,
        }];

        let end_payload = r#"{"runtime_ms":300000,"active_ms":240000,"idle_ms":60000,"integrity_status":"local","closed_cleanly":true}"#.to_string();
        let end_hash = compute_event_hash(
            &session.id,
            2,
            "ended",
            session.ended_at_wall.as_deref().unwrap(),
            Some(300_000),
            &end_payload,
            Some("bad-hash"),
        );
        events.push(SessionEvent {
            id: "event-2".into(),
            session_id: session.id.clone(),
            sequence: 2,
            event_type: "ended".into(),
            event_time_wall: session.ended_at_wall.clone().unwrap(),
            event_time_monotonic: Some(300_000),
            payload_json: end_payload,
            hash_prev: Some("bad-hash".into()),
            hash_self: Some(end_hash),
            signature: None,
        });

        assert_eq!(validate_event_chain(&events), Some("event_hash_invalid"));
    }
}
