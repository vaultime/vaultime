// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The ledger of each PC: a hash chain of the moments that shape its
//! sessions, signed with a key that never leaves the PC. Each entry pins a
//! session's event chain at one event, so a session rewritten or removed
//! outside Vaultime shows even when its own chain was rebuilt to match. A
//! backup carries the ledger but not the key, so a backup changed elsewhere
//! cannot sign again. Like the session chains, it scores integrity and
//! cannot prevent changes on the PC that holds the key. Dropping the newest
//! entries together with their sessions leaves a shorter ledger that still
//! holds, which only a copy kept elsewhere, like a later backup, can show.
//!
//! On this PC only its own keys count, listed in a file next to its key.
//! Every session it holds carries a pin of one of them: written here, carried
//! in when the ledger began, or taken in from a backup of another PC after it
//! passed its check as that PC sees it. That PC's keys are the ones its
//! ledgers name in their first entry, trusted on the first merge and then
//! recorded in this PC's own ledger, so a key that later claims to be that
//! PC does not count.

use ed25519_dalek::{Signer, SigningKey};
use log::warn;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::error::{Result, VaultimeError};
use crate::hex;
use crate::integrity::now_timestamp;

mod binding;
mod checks;
mod claims;
mod identity;
mod lifecycle;
mod loading;
mod pins;
mod report;
mod trust;
mod waiting;

pub(crate) use binding::CopiedFrom;
#[cfg(test)]
pub(crate) use binding::act_on_machine;
pub(crate) use binding::bound_keys;
pub(crate) use binding::machine_id;
#[cfg(test)]
use checks::ENTRY_COLUMNS;
#[cfg(test)]
use checks::Earlier;
#[cfg(test)]
use checks::LedgerState;
#[cfg(test)]
use checks::chains_now;
#[cfg(test)]
use checks::check_ledgers;
pub(crate) use checks::forget;
#[cfg(test)]
use checks::ledger_row;
#[cfg(test)]
use checks::ledger_state;
#[cfg(test)]
use checks::newest_entry;
use checks::signed_by;
#[cfg(test)]
use checks::state_of;
pub(crate) use checks::trusted_by;
pub use claims::{Proof, Side, Standing, named_keys, prove, standing};
pub(crate) use identity::NewKey;
#[cfg(test)]
pub(crate) use identity::act_as;
#[cfg(test)]
pub(crate) use identity::acting;
#[cfg(test)]
pub(crate) use identity::acting_as;
pub(crate) use identity::copied_from;
pub(crate) use identity::drop_key_made_now;
pub use identity::key_id;
pub(crate) use identity::key_line;
pub(crate) use identity::note_copy_restored;
pub(crate) use identity::own_keys;
pub(crate) use identity::remove_durably;
#[cfg(test)]
use identity::restore_identity;
pub(crate) use identity::sign;
pub(crate) use identity::sign_as;
use identity::signing_key;
pub(crate) use identity::staged_path;
#[cfg(test)]
use identity::switch_identity;
#[cfg(test)]
pub(crate) use identity::test_pc;
pub use identity::this_device;
pub(crate) use identity::without_new_keys;
pub use lifecycle::Begun;
pub(crate) use lifecycle::Head;
pub use lifecycle::Takeover;
pub(crate) use lifecycle::TakingOver;
pub(crate) use lifecycle::backup_head;
pub use lifecycle::begin_if_empty;
pub(crate) use lifecycle::begin_new_key;
pub(crate) use lifecycle::begin_this_key;
pub(crate) use lifecycle::continues_copy;
pub(crate) use lifecycle::count_own_keys;
#[cfg(test)]
pub(crate) use lifecycle::fresh_install;
pub(crate) use lifecycle::held_entries;
pub(crate) use lifecycle::holds;
pub(crate) use lifecycle::is_phone;
pub(crate) use lifecycle::left_by_takeover;
pub(crate) use lifecycle::may_take_over;
pub(crate) use lifecycle::newest_entries;
pub(crate) use lifecycle::notes_restore_of;
pub use lifecycle::open;
pub(crate) use lifecycle::plan_takeover;
pub use lifecycle::record_restored;
pub(crate) use lifecycle::replace_file;
pub(crate) use lifecycle::restored_at;
pub(crate) use lifecycle::taken_over_from;
pub(crate) use lifecycle::taken_over_keys;
pub use lifecycle::this_tail;
pub(crate) use lifecycle::write_takeover_files;
pub(crate) use lifecycle::{last_named_device, named_device};
pub(crate) use loading::begin_as_copy;
pub(crate) use loading::note_copying;
#[cfg(any(target_os = "android", test))]
pub(crate) use loading::settled;
pub use loading::{Folder, load_key};
pub(crate) use pins::StoredPin;
pub(crate) use pins::adopt;
pub(crate) use pins::devices_of;
pub(crate) use pins::held_session_pins;
pub(crate) use pins::own_tail_limit;
pub(crate) use pins::pin;
pub(crate) use pins::pin_matches;
pub(crate) use pins::pin_point;
pub(crate) use pins::pinned_before_a_handover;
pub(crate) use pins::pinned_before_a_handover_by;
pub(crate) use pins::pins_checkpoint;
pub(crate) use pins::pins_vouch_for_time;
pub(crate) use pins::record_removed;
pub(crate) use pins::removed_here;
pub use report::LedgerReport;
#[cfg(test)]
pub(crate) use report::raise_last_checkpoint;
pub use report::report;
pub(crate) use trust::Trust;
pub use trust::Viewpoint;
pub(crate) use trust::any_broken;
pub(crate) use trust::claimed_keys;
pub(crate) use trust::comes_after;
pub(crate) use trust::head_sound;
pub(crate) use trust::keep_seen;
pub(crate) use trust::keys_that_pin;
pub(crate) use trust::known_keys;
pub(crate) use trust::own_pins;
pub(crate) use trust::pinned_by;
pub(crate) use trust::relayed_keys;
pub(crate) use trust::seen_pcs;
pub(crate) use trust::session_problem;
pub(crate) use trust::trust_keys;
pub(crate) use trust::trusted_count;
pub(crate) use trust::trusted_devices;
pub(crate) use waiting::confirm_owed;
pub(crate) use waiting::drop_vouching_notes;
pub(crate) use waiting::ensure_shareable;
pub(crate) use waiting::fill_owed;
pub(crate) use waiting::hold_key_as_player;
pub(crate) use waiting::holds_key;
#[cfg(test)]
pub(crate) use waiting::keep_key_outside_store;
pub(crate) use waiting::keeps_play;
#[cfg(test)]
pub(crate) use waiting::key_waits;
#[cfg(test)]
pub(crate) use waiting::let_key_wait;
pub(crate) use waiting::may_share;
pub(crate) use waiting::note_checkpoint;
pub(crate) use waiting::note_later;
pub(crate) use waiting::note_start;
pub(crate) use waiting::read_key_for_player;
pub(crate) use waiting::share_as_player;
pub(crate) use waiting::{KEY_UNKEPT, KEY_WAITS, REPAIR_OWED};
pub use waiting::{KeyState, begin_anew, key_state, read_key, recording, settle_at_start};

/// The first entry of every ledger. It names the PC the key belongs to.
const ENTRY_BEGAN: &str = "began";
/// A session's chain up to one event, as this PC wrote it.
const ENTRY_PINNED: &str = "pinned";
/// A session's chain up to one event this PC wrote while its key waited for
/// the credential store, signed once it read. Names whether this PC held
/// the event's hash since it wrote it. Covers the session from its start.
const ENTRY_PINNED_LATE: &str = "pinned_late";
/// A session's chain as it was when the ledger began, so older sessions are
/// covered too. It vouches for nothing before that moment.
const ENTRY_CARRIED: &str = "carried";
/// A session this PC took in from a backup, at the state it had then, after
/// it passed its check as the PC the backup came from sees it.
const ENTRY_ADOPTED: &str = "adopted";
/// A session the player removed, with the reason.
const ENTRY_REMOVED: &str = "removed";
/// The history was replaced by a backup. Names where this PC's ledger stood.
const ENTRY_RESTORED: &str = "restored";
/// A key of another PC that this PC trusts, from its first merge on.
const ENTRY_TRUSTED: &str = "trusted";

/// The field of a session's start that names how often its checkpoints are
/// pinned, in seconds. Sessions from before checkpoint pins lack it.
pub(crate) const CHECKPOINT_PIN_FIELD: &str = "checkpoint_pin_secs";
/// Events whose counters a pin vouches for: the start at zero, checkpoints,
/// the end and a session added by hand.
const COUNTER_EVENTS: [&str; 4] = ["started", "heartbeat", "ended", "added_manually"];
/// Events that state counters an earlier event or the player gave, so their
/// pins vouch for no time: a recovery takes the last checkpoint's counters
/// and a correction the player's.
const RESTATING_EVENTS: [&str; 2] = ["recovered", "corrected"];

/// Why a session fails its check where no pin of a key that counts covers
/// it, see `trust::session_problem`.
pub(crate) const NOT_IN_LEDGER: &str = "not_in_ledger";

/// The reason of a first entry after a handover from a ledger of this PC
/// that fails its check.
const REASON_LEDGER_BROKEN: &str = "ledger_broken";
/// The reason of a first entry after a handover from a ledger of this PC
/// that is gone, as when it was emptied.
const REASON_LEDGER_GONE: &str = "ledger_gone";

/// The reason of the first entry of a PC made from a data folder copied from
/// another machine, which names that PC, see `backup::copied`.
pub const REASON_COPIED: &str = "copied";

/// A fresh install took over the PC whose backup it restored, see
/// `Takeover`. Names that PC, the PC this one was before and the keys it
/// counts as its own from then on.
const ENTRY_TOOK_OVER: &str = "took_over";

fn entry_hash(
    key_id: &str,
    sequence: i64,
    entry_type: &str,
    session_id: Option<&str>,
    recorded_at: &str,
    payload_json: &str,
    previous_hash: Option<&str>,
) -> String {
    let mut hasher = Sha256::new();
    for field in [
        key_id,
        &sequence.to_string(),
        entry_type,
        session_id.unwrap_or_default(),
        recorded_at,
        payload_json,
        previous_hash.unwrap_or_default(),
    ] {
        hasher.update(field.as_bytes());
        hasher.update(b"\n");
    }
    hex::encode(&hasher.finalize())
}

/// The newest entry of a ledger: its sequence and hash.
fn tail(conn: &Connection, key_id: &str) -> Result<Option<(i64, String)>> {
    conn.prepare_cached(
        "SELECT sequence, hash_self FROM ledger_entries
         WHERE key_id = ?1 ORDER BY sequence DESC LIMIT 1",
    )
    .and_then(|mut stmt| {
        stmt.query_row([key_id], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()
    })
    .map_err(ledger_error)
}

fn ledger_error(error: rusqlite::Error) -> VaultimeError {
    VaultimeError::Integrity(format!("ledger: {error}"))
}

/// Appends an entry to this PC's ledger and signs it. A ledger that has no
/// entries yet first gets the one that names this PC, see `first_entry`.
fn append(
    conn: &Connection,
    entry_type: &str,
    session_id: Option<&str>,
    payload: &Value,
) -> Result<()> {
    let mut key = signing_key()?;
    let mut key_id = hex::encode(key.verifying_key().as_bytes());
    let mut last = tail(conn, &key_id)?;
    // A ledger that fails its check goes on under a new key, which begins
    // its own. Should that not work, as while the store takes no new key,
    // the key waits for it, as its pins would vouch for nothing here. Only
    // one kept outside the store, which only a drive that refuses writes
    // stops, puts the entry on the broken one.
    if last.is_some() && checks::ledger_state(conn)?.broken.contains(&key_id) {
        match lifecycle::go_on_after_break(conn) {
            Ok(_) => {
                key = signing_key()?;
                key_id = hex::encode(key.verifying_key().as_bytes());
                last = tail(conn, &key_id)?;
            }
            Err(error) => {
                warn!("this PC's ledger did not go on under a new key: {error}");
                if waiting::wait_after_break()? {
                    return Err(waiting::key_waits());
                }
            }
        }
    }
    if last.is_none() && entry_type != ENTRY_BEGAN {
        lifecycle::begin_key(conn)?;
        last = tail(conn, &key_id)?;
    }
    // The check reads only the newest signature of a chain, so signing over
    // an entry written outside Vaultime would vouch for it. A link that
    // matches no entry keeps that ledger broken instead.
    if let Some((sequence, hash)) = &last
        && !tail_signed(conn, &key_id, *sequence, hash)?
    {
        warn!("the newest entry of this PC's ledger carries no signature of its key");
        last = Some((*sequence, String::new()));
    }
    write_entry(conn, &key, &key_id, last, entry_type, session_id, payload)
}

/// Whether the entry at `sequence` of a key's ledger carries that key's
/// signature of `hash`.
fn tail_signed(conn: &Connection, key_id: &str, sequence: i64, hash: &str) -> Result<bool> {
    let signature: String = conn
        .prepare_cached("SELECT signature FROM ledger_entries WHERE key_id = ?1 AND sequence = ?2")
        .and_then(|mut stmt| stmt.query_row(params![key_id, sequence], |row| row.get(0)))
        .map_err(ledger_error)?;
    Ok(signed_by(key_id, hash, &signature))
}

fn write_entry(
    conn: &Connection,
    key: &SigningKey,
    key_id: &str,
    last: Option<(i64, String)>,
    entry_type: &str,
    session_id: Option<&str>,
    payload: &Value,
) -> Result<()> {
    let (sequence, previous) = match last {
        Some((sequence, hash)) => (sequence + 1, Some(hash)),
        None => (1, None),
    };
    let recorded_at = now_timestamp();
    let payload_json = payload.to_string();
    let hash = entry_hash(
        key_id,
        sequence,
        entry_type,
        session_id,
        &recorded_at,
        &payload_json,
        previous.as_deref(),
    );
    let signature = hex::encode(&key.sign(hash.as_bytes()).to_bytes());
    conn.execute(
        "INSERT INTO ledger_entries
            (key_id, sequence, entry_type, session_id, recorded_at, payload_json,
             hash_prev, hash_self, signature)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            key_id,
            sequence,
            entry_type,
            session_id,
            recorded_at,
            payload_json,
            previous,
            hash,
            signature
        ],
    )
    .map_err(ledger_error)?;
    Ok(())
}

#[cfg(test)]
mod tests;
