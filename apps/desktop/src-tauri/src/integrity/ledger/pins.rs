// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::identity::own_keys;
use super::{
    CHECKPOINT_PIN_FIELD, COUNTER_EVENTS, ENTRY_ADOPTED, ENTRY_BEGAN, ENTRY_PINNED, ENTRY_REMOVED,
    RESTATING_EVENTS,
};
use super::{append, ledger_error};
use crate::db::models::SessionEvent;
use crate::error::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// Pins a session's chain at an event just appended. See
/// `pins_checkpoint` for the checkpoints it pins.
pub(crate) fn pin(
    conn: &Connection,
    session_id: &str,
    sequence: i64,
    hash: &str,
    event_type: &str,
) -> Result<()> {
    append(
        conn,
        ENTRY_PINNED,
        Some(session_id),
        &json!({ "sequence": sequence, "hash": hash, "event_type": event_type }),
    )
}

/// Whether a checkpoint about to be appended with `runtime_ms` gets pinned:
/// when its session's start names a pin interval and the checkpoint's
/// runtime lies in another stretch of it than the start or checkpoint before
/// it. The newest pinned checkpoint then always lies less than one interval
/// behind the newest one.
pub(crate) fn pins_checkpoint(
    conn: &Connection,
    session_id: &str,
    runtime_ms: Option<i64>,
) -> Result<bool> {
    let start: Option<String> = conn
        .prepare_cached(
            "SELECT payload_json FROM session_events
             WHERE session_id = ?1 AND sequence = 1 AND event_type = 'started'",
        )
        .and_then(|mut stmt| stmt.query_row([session_id], |row| row.get(0)).optional())
        .map_err(ledger_error)?;
    let Some(interval_ms) = start.as_deref().and_then(interval_in_start) else {
        return Ok(false);
    };
    let previous: Option<Option<i64>> = conn
        .prepare_cached(
            "SELECT event_time_monotonic FROM session_events
             WHERE session_id = ?1 AND event_type IN ('started', 'heartbeat')
             ORDER BY sequence DESC LIMIT 1",
        )
        .and_then(|mut stmt| stmt.query_row([session_id], |row| row.get(0)).optional())
        .map_err(ledger_error)?;
    let stretch = |ms: i64| ms.div_euclid(interval_ms);
    Ok(match (previous.flatten(), runtime_ms) {
        (Some(previous), Some(runtime)) => stretch(runtime) != stretch(previous),
        _ => true,
    })
}

/// The pin interval a session's start names, in milliseconds.
fn interval_in_start(payload_json: &str) -> Option<i64> {
    let payload: Value = serde_json::from_str(payload_json).ok()?;
    payload
        .get(CHECKPOINT_PIN_FIELD)?
        .as_i64()?
        .checked_mul(1_000)
        .filter(|interval| *interval > 0)
}

/// The counters an event states, the start at zero.
fn counters_of(event: &SessionEvent) -> Option<[i64; 3]> {
    if !COUNTER_EVENTS.contains(&event.event_type.as_str()) {
        return None;
    }
    if event.event_type == "started" {
        return Some([0; 3]);
    }
    let payload: Value = serde_json::from_str(&event.payload_json).ok()?;
    let read = |key: &str| payload.get(key).and_then(Value::as_i64);
    Some([read("runtime_ms")?, read("active_ms")?, read("idle_ms")?])
}

/// How far a session's time may run past what its pins vouch for: the
/// counters of its newest event with counters up to the newest pinned one,
/// when that was, and the interval its start names. None for a session from
/// before checkpoint pins, whose time counts as recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TailLimit {
    pub counters: [i64; 3],
    pub wall: String,
    pub interval_ms: i64,
}

impl TailLimit {
    /// Works out the limit from `events`, in order, of which the pins vouch
    /// for those up to `vouched_through`.
    pub(crate) fn of(events: &[SessionEvent], vouched_through: i64) -> Option<Self> {
        let first = events
            .first()
            .filter(|event| event.event_type == "started")?;
        let interval_ms = interval_in_start(&first.payload_json)?;
        let (wall, counters) = events
            .iter()
            .rev()
            .filter(|event| event.sequence <= vouched_through)
            .find_map(|event| counters_of(event).map(|counters| (&event.event_time_wall, counters)))
            .unwrap_or((&first.event_time_wall, [0; 3]));
        Some(Self {
            counters,
            wall: wall.clone(),
            interval_ms,
        })
    }

    /// Whether any of `counters` runs more than the interval past the
    /// vouched ones.
    pub(crate) fn exceeded_by(&self, counters: [i64; 3]) -> bool {
        counters
            .iter()
            .zip(self.counters)
            .any(|(value, vouched)| *value > vouched.saturating_add(self.interval_ms))
    }

    /// `counters` with the time past the vouched ones shrunk alike until
    /// none runs more than the interval past them.
    pub(crate) fn cap(&self, counters: [i64; 3]) -> [i64; 3] {
        let tail: [i64; 3] = std::array::from_fn(|index| {
            counters[index].saturating_sub(self.counters[index]).max(0)
        });
        let longest = tail.iter().copied().max().unwrap_or(0);
        if longest <= self.interval_ms {
            return counters;
        }
        std::array::from_fn(|index| {
            let shrunk =
                i128::from(tail[index]) * i128::from(self.interval_ms) / i128::from(longest);
            self.counters[index]
                .saturating_add(i64::try_from(shrunk).unwrap_or(self.interval_ms))
                .min(counters[index])
        })
    }
}

/// A pin as stored: the key that signed it, its entry type and payload.
pub(crate) type StoredPin = (String, String, String);

/// The event a pin's payload names, by its sequence and hash.
pub(crate) fn pin_point(payload: &Value) -> Option<(i64, &str)> {
    Some((
        payload.get("sequence")?.as_i64()?,
        payload.get("hash")?.as_str()?,
    ))
}

/// Whether `events`, in order, hold the event at `sequence` with `hash`.
pub(crate) fn pin_matches(events: &[SessionEvent], sequence: i64, hash: &str) -> bool {
    sequence
        .checked_sub(1)
        .and_then(|index| usize::try_from(index).ok())
        .and_then(|index| events.get(index))
        .is_some_and(|event| event.hash_self.as_deref() == Some(hash))
}

/// The newest event of `events` that `pins` vouch for, other than by a
/// recovery or a correction. A pin at an event vouches for every event
/// before it, as each event's hash covers the one before.
fn vouched_through<'a>(
    pins: impl IntoIterator<Item = &'a StoredPin>,
    events: &[SessionEvent],
) -> i64 {
    let mut newest = 0;
    for (_, entry_type, payload_json) in pins {
        let payload: Value = serde_json::from_str(payload_json).unwrap_or(Value::Null);
        let Some((sequence, hash)) = pin_point(&payload) else {
            continue;
        };
        let restating = entry_type == ENTRY_PINNED
            && payload
                .get("event_type")
                .and_then(Value::as_str)
                .is_some_and(|event_type| RESTATING_EVENTS.contains(&event_type));
        if pin_matches(events, sequence, hash) && !restating {
            newest = newest.max(sequence);
        }
    }
    newest
}

/// Whether `pins` vouch for a session's time: none of `counters` runs more
/// than its start's pin interval past what they pin, see `TailLimit`.
pub(crate) fn pins_vouch_for_time(
    pins: &[StoredPin],
    events: &[SessionEvent],
    counters: [i64; 3],
) -> bool {
    TailLimit::of(events, vouched_through(pins, events))
        .is_none_or(|limit| !limit.exceeded_by(counters))
}

/// The pins of a session as stored.
pub(super) fn session_pins(conn: &Connection, session_id: &str) -> Result<Vec<StoredPin>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT key_id, entry_type, payload_json FROM ledger_entries
             WHERE session_id = ?1 AND entry_type IN ('pinned', 'carried', 'adopted')",
        )
        .map_err(ledger_error)?;
    let rows = stmt
        .query_map([session_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .map_err(ledger_error)?;
    rows.collect::<rusqlite::Result<_>>().map_err(ledger_error)
}

/// The limit this PC's own pins set for a session of `events`, see
/// `TailLimit`.
pub(crate) fn own_tail_limit(
    conn: &Connection,
    session_id: &str,
    events: &[SessionEvent],
) -> Result<Option<TailLimit>> {
    let mine = own_keys()?;
    let pins = session_pins(conn, session_id)?;
    let through = vouched_through(pins.iter().filter(|(key, _, _)| mine.contains(key)), events);
    Ok(TailLimit::of(events, through))
}

/// Vouches for a session taken in from a backup, at the event `sequence`
/// with `hash`, the newest one its check saw. Call it only for a session
/// that passed that check.
pub(crate) fn adopt(
    conn: &Connection,
    session_id: &str,
    sequence: i64,
    hash: &str,
    from_device: &str,
    via: &str,
    backup_id: &str,
) -> Result<()> {
    append(
        conn,
        ENTRY_ADOPTED,
        Some(session_id),
        &json!({
            "sequence": sequence,
            "hash": hash,
            "from_device": from_device,
            "via": via,
            "backup_id": backup_id,
        }),
    )
}

/// Whether every key of this PC that pinned one of its sessions has handed
/// over to a newer key of it since, as the old key does at a restore. The
/// restore brought the session back as the backup held it, and the old key
/// may have pinned more of it that another device keeps, so this PC adds
/// nothing to it any more, which could only part the two copies. A session
/// no key of this PC pinned counts as handed over too. Only for sessions
/// this PC recorded.
pub(crate) fn pinned_before_a_handover(conn: &Connection, session_id: &str) -> Result<bool> {
    pinned_before_a_handover_by(conn, &own_keys()?, session_id)
}

/// `pinned_before_a_handover` for a session of the device whose keys are
/// `mine`, as its own ledger in `conn` shows, like the one in its backup.
pub(crate) fn pinned_before_a_handover_by(
    conn: &Connection,
    mine: &HashSet<String>,
    session_id: &str,
) -> Result<bool> {
    let mut began = conn
        .prepare_cached(
            "SELECT json_extract(payload_json, '$.handed_over_by') FROM ledger_entries
             WHERE key_id = ?1 AND sequence = 1 AND entry_type = ?2",
        )
        .map_err(ledger_error)?;
    let mut handed_over = HashSet::new();
    for key in mine {
        let by: Option<Option<String>> = began
            .query_row(params![key, ENTRY_BEGAN], |row| row.get(0))
            .optional()
            .map_err(ledger_error)?;
        handed_over.extend(by.flatten());
    }
    let mut pins = conn
        .prepare_cached(
            "SELECT DISTINCT key_id FROM ledger_entries WHERE session_id = ?1 AND entry_type = ?2",
        )
        .map_err(ledger_error)?;
    let keys = pins
        .query_map(params![session_id, ENTRY_PINNED], |row| {
            row.get::<_, String>(0)
        })
        .map_err(ledger_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(ledger_error)?;
    Ok(!keys
        .iter()
        .any(|key| mine.contains(key) && !handed_over.contains(key)))
}

/// The devices whose ledgers in `conn` are of `keys`, as each ledger's
/// first entry names it, each with its keys among them.
pub(crate) fn devices_of(
    conn: &Connection,
    keys: &HashSet<String>,
) -> Result<HashMap<String, HashSet<String>>> {
    let mut devices: HashMap<String, HashSet<String>> = HashMap::new();
    for (key, device) in super::checks::ledger_state(conn)?.devices {
        if keys.contains(&key) {
            devices.entry(device).or_default().insert(key);
        }
    }
    Ok(devices)
}

/// Notes that the player removed a session, so its absence is explained.
pub(crate) fn record_removed(conn: &Connection, session_id: &str, reason: &str) -> Result<()> {
    append(
        conn,
        ENTRY_REMOVED,
        Some(session_id),
        &json!({ "reason": reason }),
    )
}

/// Whether this PC's ledger notes that the player removed the session here.
pub(crate) fn removed_here(conn: &Connection, session_id: &str) -> Result<bool> {
    let mine = own_keys()?;
    let mut stmt = conn
        .prepare_cached(
            "SELECT key_id FROM ledger_entries WHERE session_id = ?1 AND entry_type = 'removed'",
        )
        .map_err(ledger_error)?;
    let keys = stmt
        .query_map([session_id], |row| row.get::<_, String>(0))
        .map_err(ledger_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(ledger_error)?;
    Ok(keys.iter().any(|key| mine.contains(key)))
}
