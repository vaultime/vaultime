// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::identity::own_keys;
use super::waiting::{self, Owed};
use super::{
    CHECKPOINT_PIN_FIELD, COUNTER_EVENTS, ENTRY_ADOPTED, ENTRY_BEGAN, ENTRY_PINNED,
    ENTRY_PINNED_LATE, ENTRY_REMOVED, RESTATING_EVENTS,
};
use super::{append, ledger_error};
use crate::db::models::SessionEvent;
use crate::error::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// Pins a session's chain at an event just appended, or owes the pin while
/// the key waits, see `waiting::owe`. See `pins_checkpoint` for the
/// checkpoints it pins.
pub(crate) fn pin(
    conn: &Connection,
    session_id: &str,
    sequence: i64,
    hash: &str,
    event_type: &str,
) -> Result<()> {
    if waiting::owe(session_id, sequence, hash, event_type)? {
        return Ok(());
    }
    let pinned = append(
        conn,
        ENTRY_PINNED,
        Some(session_id),
        &json!({ "sequence": sequence, "hash": hash, "event_type": event_type }),
    );
    match pinned {
        // A ledger that could not go on under a new key let the key wait,
        // see `waiting::wait_after_break`, so this pin is owed too.
        Err(_) if !waiting::holds_key()? => {
            waiting::owe(session_id, sequence, hash, event_type).map(drop)
        }
        pinned => pinned,
    }
}

/// Whether a checkpoint about to be appended with `runtime_ms` and
/// `payload_json` gets pinned: when its session names a pin interval, see
/// `interval_of`, and the checkpoint's runtime lies in another stretch of it
/// than the start or checkpoint before it, or when it is the first to name
/// one. The newest pinned checkpoint then always lies less than one
/// interval behind the newest one.
pub(crate) fn pins_checkpoint(
    conn: &Connection,
    session_id: &str,
    runtime_ms: Option<i64>,
    payload_json: &str,
) -> Result<bool> {
    let Some(interval_ms) = interval_of(conn, session_id)? else {
        return Ok(interval_named(payload_json).is_some());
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

/// The pin interval of a session, in milliseconds: the one its start
/// names, or for a session that began while this PC's key waited, the one
/// the first checkpoint after the key read names.
pub(crate) fn interval_of(conn: &Connection, session_id: &str) -> Result<Option<i64>> {
    let named: Option<String> = conn
        .prepare_cached(
            "SELECT payload_json FROM session_events
             WHERE session_id = ?1 AND event_type IN ('started', 'heartbeat')
               AND json_extract(payload_json, '$.checkpoint_pin_secs') IS NOT NULL
             ORDER BY sequence LIMIT 1",
        )
        .and_then(|mut stmt| stmt.query_row([session_id], |row| row.get(0)).optional())
        .map_err(ledger_error)?;
    Ok(named.as_deref().and_then(interval_named))
}

/// The pin interval an event's payload names, in milliseconds.
fn interval_named(payload_json: &str) -> Option<i64> {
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
/// when that was, and the interval the session names, see `interval_of`.
/// None for a session from before checkpoint pins, or one that began while
/// the key waited and has no checkpoint since it read, whose time counts as
/// recorded.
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
        let interval_ms = events
            .iter()
            .filter(|event| matches!(event.event_type.as_str(), "started" | "heartbeat"))
            .find_map(|event| interval_named(&event.payload_json))?;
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
/// before it, as each event's hash covers the one before. The late pin of a
/// recovery written while the key waited vouches as any, as that recovery
/// kept the time of checkpoints whose pins the run before lost, see
/// `own_tail_limit`, and a late pin of the newest of them would vouch too.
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
        let late_after_wait = entry_type == ENTRY_PINNED_LATE
            && sequence
                .checked_sub(1)
                .and_then(|index| usize::try_from(index).ok())
                .and_then(|index| events.get(index))
                .is_some_and(waiting::signed_later);
        let restating = (entry_type == ENTRY_PINNED || entry_type == ENTRY_PINNED_LATE)
            && !late_after_wait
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

/// The pins of the session `session_id` in ledger entries that hold on
/// their own, see `checks::entry_holds`, whatever key wrote them. None
/// where such an entry notes the session removed, as it stays gone, and
/// none in a database from before ledgers.
pub(crate) fn held_session_pins(conn: &Connection, session_id: &str) -> Result<Vec<StoredPin>> {
    let ledgers: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'ledger_entries')",
            [],
            |row| row.get(0),
        )
        .map_err(ledger_error)?;
    if !ledgers {
        return Ok(Vec::new());
    }
    let mut stmt = conn
        .prepare_cached(&format!(
            "SELECT {} FROM ledger_entries
             WHERE session_id = ?1
               AND entry_type IN ('pinned', 'pinned_late', 'carried', 'adopted', 'removed')",
            super::checks::ENTRY_COLUMNS
        ))
        .map_err(ledger_error)?;
    let rows = stmt
        .query_map([session_id], super::checks::ledger_row)
        .map_err(ledger_error)?;
    let mut pins = Vec::new();
    for row in rows {
        let row = row.map_err(ledger_error)?;
        if !super::checks::entry_holds(&row) {
            continue;
        }
        if row.entry_type == ENTRY_REMOVED {
            return Ok(Vec::new());
        }
        pins.push((row.key_id, row.entry_type, row.payload_json));
    }
    Ok(pins)
}

/// The pins of a session as stored.
pub(super) fn session_pins(conn: &Connection, session_id: &str) -> Result<Vec<StoredPin>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT key_id, entry_type, payload_json FROM ledger_entries
             WHERE session_id = ?1
               AND entry_type IN ('pinned', 'pinned_late', 'carried', 'adopted')",
        )
        .map_err(ledger_error)?;
    let rows = stmt
        .query_map([session_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .map_err(ledger_error)?;
    rows.collect::<rusqlite::Result<_>>().map_err(ledger_error)
}

/// The limit this PC's own pins set for a recovery of a session of
/// `events`, see `TailLimit`. None while the key waits and an event past
/// the vouched ones says its pin comes later, as the run that wrote it lost
/// the pins it owed, also in a session that began before the key waited,
/// as after a break of its ledger, so its time counts as recorded, as it
/// would had the key read before the recovery.
pub(crate) fn own_tail_limit(
    conn: &Connection,
    session_id: &str,
    events: &[SessionEvent],
) -> Result<Option<TailLimit>> {
    let mine = own_keys()?;
    let pins = session_pins(conn, session_id)?;
    let through = vouched_through(pins.iter().filter(|(key, _, _)| mine.contains(key)), events);
    if !waiting::holds_key()?
        && events
            .iter()
            .any(|event| event.sequence > through && waiting::signed_later(event))
    {
        return Ok(None);
    }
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
            "SELECT DISTINCT key_id FROM ledger_entries
             WHERE session_id = ?1 AND entry_type IN (?2, ?3)",
        )
        .map_err(ledger_error)?;
    let keys = pins
        .query_map(
            params![session_id, ENTRY_PINNED, ENTRY_PINNED_LATE],
            |row| row.get::<_, String>(0),
        )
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

/// Pins the event a session's chain reached while this PC's key waited, at
/// the hash this run `held` since it wrote it, or at the state found now
/// after a run that closed before the key read. Either covers the session
/// from its start, as `carried` and `adopted` do.
pub(super) fn pin_late(conn: &Connection, owed: &Owed, held: bool) -> Result<()> {
    append(
        conn,
        ENTRY_PINNED_LATE,
        Some(&owed.session_id),
        &waiting::late_payload(owed, held),
    )
}

/// Pins late the sessions an earlier run that waited for the key recorded
/// and closed before it read: those of this PC with an event that says its
/// pin comes later and no pin of its own keys from the newest such event
/// on, at their newest event as it is now, also where the key waited twice
/// in one session. Returns how many it pinned.
pub(super) fn pin_left_late(conn: &Connection) -> Result<usize> {
    let mine = own_keys()?;
    let marked: Vec<(String, i64)> = {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT e.session_id, MAX(e.sequence) FROM session_events e
                 JOIN sessions s ON s.id = e.session_id
                 WHERE s.device_id = ?1 AND e.payload_json LIKE '%{field}%'
                   AND json_extract(e.payload_json, '$.{field}') = 1
                 GROUP BY e.session_id",
                field = waiting::SIGNED_LATER_FIELD
            ))
            .map_err(ledger_error)?;
        let rows = stmt
            .query_map([super::identity::this_device()?], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .map_err(ledger_error)?;
        rows.collect::<rusqlite::Result<_>>()
            .map_err(ledger_error)?
    };
    let mut pinned = 0;
    for (session_id, from) in marked {
        let covered = session_pins(conn, &session_id)?
            .iter()
            .filter(|(key, _, _)| mine.contains(key))
            .filter_map(|(_, _, payload)| serde_json::from_str::<Value>(payload).ok())
            .any(|payload| pin_point(&payload).is_some_and(|(sequence, _)| sequence >= from));
        if covered {
            continue;
        }
        let newest: Option<(i64, String, String)> = conn
            .prepare_cached(
                "SELECT sequence, hash_self, event_type FROM session_events
                 WHERE session_id = ?1 AND hash_self IS NOT NULL
                 ORDER BY sequence DESC LIMIT 1",
            )
            .and_then(|mut stmt| {
                stmt.query_row([&session_id], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })
                .optional()
            })
            .map_err(ledger_error)?;
        if let Some((sequence, hash, event_type)) = newest {
            let owed = Owed {
                session_id,
                sequence,
                hash,
                event_type,
            };
            pin_late(conn, &owed, false)?;
            pinned += 1;
        }
    }
    Ok(pinned)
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
