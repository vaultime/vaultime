// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::checks::ledger_state;
use super::identity::{key_id, own_keys};
use super::{REASON_LEDGER_BROKEN, REASON_LEDGER_GONE, ledger_error};
use crate::error::{Result, VaultimeError};
use rusqlite::Connection;
use serde::Serialize;
#[cfg(test)]
use serde_json::json;

/// What the ledgers say about the history as a whole.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct LedgerReport {
    /// This PC's public key in hex, which names its ledger.
    pub key_id: String,
    /// When this PC's ledger began under the first of the keys it counts as
    /// its own, if it has.
    pub began_at: Option<String>,
    /// Entries in this PC's ledger, under every key it counts as its own.
    pub entries: i64,
    /// Sessions that this PC's ledger covers.
    pub covered_sessions: i64,
    /// Sessions this PC's ledger names that are gone without a note that the
    /// player removed them.
    pub missing_sessions: i64,
    /// Whether this PC's ledger fails its check, or failed it or was
    /// emptied before it went on under a new key.
    pub broken: bool,
    /// Whether the ledger of the key it signs with now passes its check, so
    /// after a break it went on under a new key and play since counts.
    pub goes_on: bool,
}

pub fn report(conn: &Connection) -> Result<LedgerReport> {
    let key_id = key_id()?;
    let state = ledger_state(conn)?;
    let mine = own_keys()?;
    let mine_json = serde_json::to_string(&mine)
        .map_err(|error| VaultimeError::Integrity(format!("ledger keys: {error}")))?;
    // Every restore starts a new key, so both read over all of them.
    let began_at = conn
        .query_row(
            "SELECT MIN(recorded_at) FROM ledger_entries
             WHERE sequence = 1 AND key_id IN (SELECT value FROM json_each(?1))",
            [&mine_json],
            |row| row.get(0),
        )
        .map_err(ledger_error)?;
    let entries = conn
        .query_row(
            "SELECT COUNT(*) FROM ledger_entries
             WHERE key_id IN (SELECT value FROM json_each(?1))",
            [&mine_json],
            |row| row.get(0),
        )
        .map_err(ledger_error)?;
    let covered: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sessions s WHERE EXISTS (
                 SELECT 1 FROM ledger_entries l
                 WHERE l.session_id = s.id
                   AND l.entry_type IN ('pinned', 'pinned_late', 'carried', 'adopted')
                   AND l.key_id IN (SELECT value FROM json_each(?1)))",
            [&mine_json],
            |row| row.get(0),
        )
        .map_err(ledger_error)?;
    let missing_sessions = conn
        .query_row(
            "SELECT COUNT(DISTINCT l.session_id) FROM ledger_entries l
             WHERE l.entry_type IN ('pinned', 'pinned_late', 'carried', 'adopted')
               AND l.key_id IN (SELECT value FROM json_each(?1))
               AND NOT EXISTS (SELECT 1 FROM sessions s WHERE s.id = l.session_id)
               AND NOT EXISTS (SELECT 1 FROM ledger_entries r
                               WHERE r.entry_type = 'removed' AND r.session_id = l.session_id
                                 AND r.key_id IN (SELECT value FROM json_each(?1)))",
            [&mine_json],
            |row| row.get(0),
        )
        .map_err(ledger_error)?;
    // A key that went on after a break names it in its first entry.
    let went_on_after_break: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM ledger_entries
                 WHERE sequence = 1 AND key_id IN (SELECT value FROM json_each(?1))
                   AND json_extract(payload_json, '$.reason') IN (?2, ?3))",
            [mine_json.as_str(), REASON_LEDGER_BROKEN, REASON_LEDGER_GONE],
            |row| row.get(0),
        )
        .map_err(ledger_error)?;
    Ok(LedgerReport {
        began_at,
        entries,
        covered_sessions: covered,
        missing_sessions,
        broken: went_on_after_break || mine.iter().any(|key| state.broken.contains(key)),
        goes_on: !state.broken.contains(&key_id),
        key_id,
    })
}

/// Raises the newest checkpoint of a session to `runtime_ms`, hashed the
/// way the tracker hashes, with the row to match, as a database tool can.
#[cfg(test)]
pub(crate) fn raise_last_checkpoint(conn: &Connection, session: &str, runtime_ms: i64) {
    let (sequence, wall, previous): (i64, String, Option<String>) = conn
        .query_row(
            "SELECT sequence, event_time_wall, hash_prev FROM session_events
             WHERE session_id = ?1 ORDER BY sequence DESC LIMIT 1",
            [session],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    let payload = json!({
        "runtime_ms": runtime_ms, "active_ms": runtime_ms, "idle_ms": 0,
        "wall_elapsed_ms": runtime_ms, "drift_ms": 0, "integrity_status": "local",
    })
    .to_string();
    let hash = crate::integrity::compute_event_hash(
        session,
        sequence,
        "heartbeat",
        &wall,
        Some(runtime_ms),
        &payload,
        previous.as_deref(),
    );
    conn.execute(
        "UPDATE session_events SET payload_json = ?1, event_time_monotonic = ?2, hash_self = ?3
         WHERE session_id = ?4 AND sequence = ?5",
        rusqlite::params![payload, runtime_ms, hash, session, sequence],
    )
    .unwrap();
    conn.execute(
        "UPDATE sessions SET runtime_ms = ?1, elapsed_monotonic_ms = ?1, active_ms = ?1
         WHERE id = ?2",
        rusqlite::params![runtime_ms, session],
    )
    .unwrap();
}
