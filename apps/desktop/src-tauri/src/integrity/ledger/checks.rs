// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::{ENTRY_BEGAN, ENTRY_TOOK_OVER, ENTRY_TRUSTED};
use super::{entry_hash, ledger_error};
use crate::constants::LEDGER_CHECKS_REMEMBERED;
use crate::error::Result;
use crate::hex;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use rusqlite::{Connection, MAIN_DB, OptionalExtension};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock, PoisonError};

/// The payloads of the entries of `entry_type` that `signers` signed: every
/// one of a ledger that passes its check, and of one that fails it those
/// that hold on their own, see `entry_holds`. Only its key writes such an
/// entry, and one taken out only takes back what it said, so a ledger
/// changed outside Vaultime loses none of the trust and takeovers it noted.
pub(super) fn signed_payloads(
    conn: &Connection,
    entry_type: &str,
    signers: &HashSet<String>,
) -> Result<Vec<Value>> {
    let broken = ledger_state(conn)?.broken;
    let mut stmt = conn
        .prepare_cached(&format!(
            "SELECT {ENTRY_COLUMNS} FROM ledger_entries WHERE entry_type = ?1"
        ))
        .map_err(ledger_error)?;
    let rows = stmt
        .query_map([entry_type], ledger_row)
        .map_err(ledger_error)?;
    let mut payloads = Vec::new();
    for row in rows {
        let row = row.map_err(ledger_error)?;
        if signers.contains(&row.key_id) && (!broken.contains(&row.key_id) || entry_holds(&row)) {
            payloads.push(serde_json::from_str(&row.payload_json).unwrap_or(Value::Null));
        }
    }
    Ok(payloads)
}

/// The keys the `took_over` entries of `signers` name, see
/// `signed_payloads`.
pub(super) fn taken_over_by(
    conn: &Connection,
    signers: &HashSet<String>,
) -> Result<HashSet<String>> {
    Ok(signed_payloads(conn, ENTRY_TOOK_OVER, signers)?
        .iter()
        .filter_map(|payload| payload.get("key_ids")?.as_array())
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect())
}

/// Every key the ledgers of `signers` trust, with the PC they trust it for.
pub(super) fn trust_entries(
    conn: &Connection,
    signers: &HashSet<String>,
) -> Result<Vec<(String, String)>> {
    Ok(signed_payloads(conn, ENTRY_TRUSTED, signers)?
        .iter()
        .filter_map(|payload| {
            Some((
                payload.get("device_id")?.as_str()?.to_owned(),
                payload.get("key_id")?.as_str()?.to_owned(),
            ))
        })
        .collect())
}

/// The keys the ledgers of `signers` in `conn` trust for `device_id`.
pub(crate) fn trusted_by(
    conn: &Connection,
    signers: &HashSet<String>,
    device_id: &str,
) -> Result<HashSet<String>> {
    Ok(trust_entries(conn, signers)?
        .into_iter()
        .filter(|(device, _)| device == device_id)
        .map(|(_, key)| key)
        .collect())
}

/// One ledger entry as stored.
pub(super) struct LedgerRow {
    pub(super) key_id: String,
    pub(super) sequence: i64,
    pub(super) entry_type: String,
    pub(super) session_id: Option<String>,
    pub(super) recorded_at: String,
    pub(super) payload_json: String,
    pub(super) hash_prev: Option<String>,
    pub(super) hash_self: String,
    pub(super) signature: String,
}

/// What all ledgers together say: which fail their check, and which PC each
/// key belongs to, as its first entry names it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct LedgerState {
    pub(super) broken: HashSet<String>,
    pub(super) devices: HashMap<String, String>,
    /// The earlier key and its signature that handed over to each key whose
    /// sound ledger begins with a handover.
    pub(super) handovers: HashMap<String, (String, String)>,
}

/// One key's ledger as checked up to its newest entry.
#[derive(Debug, Clone)]
pub(super) struct KeyChain {
    pub(super) sequence: i64,
    pub(super) hash: String,
    /// Whether every entry follows the one before it.
    pub(super) linked: bool,
    /// Whether the newest entry carries a good signature, which vouches for a
    /// linked chain as a whole, since each hash covers the one before it.
    pub(super) signed: bool,
    /// The PC its first entry names.
    pub(super) device: Option<String>,
    /// The earlier key and signature its first entry carries, if any.
    pub(super) handover: Option<(String, String)>,
}

/// `chain` with one more entry, whose signature is checked once it is known
/// to be the newest.
fn step(chain: Option<KeyChain>, entry: &LedgerRow) -> KeyChain {
    let (expected_sequence, previous) = chain.as_ref().map_or((1, None), |chain| {
        (chain.sequence + 1, Some(chain.hash.as_str()))
    });
    let expected_hash = entry_hash(
        &entry.key_id,
        entry.sequence,
        &entry.entry_type,
        entry.session_id.as_deref(),
        &entry.recorded_at,
        &entry.payload_json,
        previous,
    );
    let follows = entry.sequence == expected_sequence
        && entry.hash_prev.as_deref() == previous
        && entry.hash_self == expected_hash;
    let first = (entry.sequence == 1 && entry.entry_type == ENTRY_BEGAN)
        .then(|| serde_json::from_str::<Value>(&entry.payload_json).ok())
        .flatten();
    let named = first
        .as_ref()
        .and_then(|payload| Some(payload.get("device_id")?.as_str()?.to_owned()));
    let handover = first.as_ref().and_then(|payload| {
        Some((
            payload.get("handed_over_by")?.as_str()?.to_owned(),
            payload.get("handover")?.as_str()?.to_owned(),
        ))
    });
    let linked = follows && chain.as_ref().is_none_or(|chain| chain.linked);
    KeyChain {
        sequence: entry.sequence,
        hash: entry.hash_self.clone(),
        linked,
        signed: false,
        handover: handover.or_else(|| chain.as_ref().and_then(|chain| chain.handover.clone())),
        device: named.or_else(|| chain.and_then(|chain| chain.device)),
    }
}

/// Carries the chains on with `rows`, ordered by key and sequence, and
/// begins one for each key that has none.
fn fold_entries(
    rows: impl IntoIterator<Item = Result<LedgerRow>>,
    mut chains: HashMap<String, KeyChain>,
) -> Result<HashMap<String, KeyChain>> {
    // The chain being carried on, with its key and newest signature.
    let mut current: Option<(KeyChain, String, String)> = None;
    for entry in rows {
        let entry = entry?;
        let before = match current.take() {
            Some((chain, key_id, _)) if key_id == entry.key_id => Some(chain),
            done => {
                if let Some(done) = done {
                    seal(done, &mut chains);
                }
                chains.remove(&entry.key_id)
            }
        };
        current = Some((step(before, &entry), entry.key_id, entry.signature));
    }
    if let Some(done) = current {
        seal(done, &mut chains);
    }
    Ok(chains)
}

/// Keeps a chain carried on up to its newest entry, with the signature of
/// that entry checked.
fn seal(
    (mut chain, key_id, signature): (KeyChain, String, String),
    chains: &mut HashMap<String, KeyChain>,
) {
    chain.signed = signed_by(&key_id, &chain.hash, &signature);
    chains.insert(key_id, chain);
}

/// The columns `ledger_row` reads.
pub(super) const ENTRY_COLUMNS: &str =
    "key_id, sequence, entry_type, session_id, recorded_at, payload_json,
     hash_prev, hash_self, signature";

pub(super) fn ledger_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<LedgerRow> {
    Ok(LedgerRow {
        key_id: row.get(0)?,
        sequence: row.get(1)?,
        entry_type: row.get(2)?,
        session_id: row.get(3)?,
        recorded_at: row.get(4)?,
        payload_json: row.get(5)?,
        hash_prev: row.get(6)?,
        hash_self: row.get(7)?,
        signature: row.get(8)?,
    })
}

/// Checks every ledger from its first entry.
pub(super) fn check_ledgers(conn: &Connection) -> Result<HashMap<String, KeyChain>> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {ENTRY_COLUMNS} FROM ledger_entries ORDER BY key_id, sequence"
        ))
        .map_err(ledger_error)?;
    let rows = stmt.query_map([], ledger_row).map_err(ledger_error)?;
    fold_entries(rows.map(|row| row.map_err(ledger_error)), HashMap::new())
}

/// Carries `chains` on with the entries stored after row `after`. A key that
/// gained an entry below its newest one, as when a gap is filled later, is
/// checked again from its first.
fn check_ledgers_after(
    conn: &Connection,
    mut chains: HashMap<String, KeyChain>,
    after: i64,
) -> Result<HashMap<String, KeyChain>> {
    let mut stmt = conn
        .prepare_cached(&format!(
            "SELECT {ENTRY_COLUMNS} FROM ledger_entries WHERE rowid > ?1"
        ))
        .map_err(ledger_error)?;
    let mut added: Vec<LedgerRow> = stmt
        .query_map([after], ledger_row)
        .map_err(ledger_error)?
        .collect::<rusqlite::Result<_>>()
        .map_err(ledger_error)?;
    added.sort_by(|a, b| (&a.key_id, a.sequence).cmp(&(&b.key_id, b.sequence)));
    let again: HashSet<String> = added
        .iter()
        .filter(|entry| {
            chains
                .get(&entry.key_id)
                .is_some_and(|chain| entry.sequence <= chain.sequence)
        })
        .map(|entry| entry.key_id.clone())
        .collect();
    chains.retain(|key_id, _| !again.contains(key_id));
    let carried = added
        .into_iter()
        .filter(|entry| !again.contains(&entry.key_id));
    let mut chains = fold_entries(carried.map(Ok), chains)?;
    let mut stmt = conn
        .prepare_cached(&format!(
            "SELECT {ENTRY_COLUMNS} FROM ledger_entries WHERE key_id = ?1 ORDER BY sequence"
        ))
        .map_err(ledger_error)?;
    for key_id in &again {
        let rows = stmt.query_map([key_id], ledger_row).map_err(ledger_error)?;
        chains = fold_entries(rows.map(|row| row.map_err(ledger_error)), chains)?;
    }
    Ok(chains)
}

/// What the chains say together. Ledgers begun before their first entry
/// named the PC are known by the key the PC's row records. Both are claims of
/// the same kind.
pub(super) fn state_of(
    conn: &Connection,
    chains: &HashMap<String, KeyChain>,
) -> Result<LedgerState> {
    let mut state = LedgerState::default();
    for (key_id, chain) in chains {
        if !(chain.linked && chain.signed) {
            state.broken.insert(key_id.clone());
        } else if let Some(handover) = &chain.handover {
            state.handovers.insert(key_id.clone(), handover.clone());
        }
        if let Some(device) = &chain.device {
            state.devices.insert(key_id.clone(), device.clone());
        }
    }
    let mut stmt = conn
        .prepare("SELECT id, key_id FROM devices WHERE key_id IS NOT NULL")
        .map_err(ledger_error)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(ledger_error)?;
    for row in rows {
        let (device, key) = row.map_err(ledger_error)?;
        if chains.contains_key(&key) {
            state.devices.entry(key).or_insert(device);
        }
    }
    Ok(state)
}

/// Whether one entry holds on its own: its hash matches what it says and
/// its key signed that hash. Whether its ledger links up is not asked.
pub(super) fn entry_holds(row: &LedgerRow) -> bool {
    let hash = entry_hash(
        &row.key_id,
        row.sequence,
        &row.entry_type,
        row.session_id.as_deref(),
        &row.recorded_at,
        &row.payload_json,
        row.hash_prev.as_deref(),
    );
    hash == row.hash_self && signed_by(&row.key_id, &hash, &row.signature)
}

pub(super) fn signed_by(key_id: &str, hash: &str, signature: &str) -> bool {
    let key = hex::decode(key_id)
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        .and_then(|bytes| VerifyingKey::from_bytes(&bytes).ok());
    let signature = hex::decode(signature)
        .and_then(|bytes| <[u8; 64]>::try_from(bytes).ok())
        .map(|bytes| Signature::from_bytes(&bytes));
    matches!((key, signature), (Some(key), Some(signature)) if key.verify(hash.as_bytes(), &signature).is_ok())
}

/// The ledger check as last done for a database: its newest row then, the
/// chain of each key and what they say together.
struct Checked {
    pub(super) newest: Option<(i64, String)>,
    pub(super) chains: HashMap<String, KeyChain>,
    pub(super) state: LedgerState,
}

/// The ledger checks of each database, by its path.
type StateCache = Mutex<HashMap<String, Checked>>;

fn state_cache() -> &'static StateCache {
    static CACHE: OnceLock<StateCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// What the ledgers say, carried on from the last check of the database. The
/// app only ever appends, so the newest row tells whether anything changed,
/// in one step down the index, and while the row a check ended with is
/// stored as it was, the rows after it are all that came since. Writes of
/// other programs, which the app's own connection notices, a restore and a
/// vacuum, which may number the rows anew, clear it through `forget`.
pub(super) fn ledger_state(conn: &Connection) -> Result<LedgerState> {
    // A reader takes the app's own writes for others', and its snapshot may
    // come from before a `forget`, so only a connection that writes keeps
    // what it found.
    let writes = !conn.is_readonly(MAIN_DB).map_err(ledger_error)?;
    if writes {
        crate::integrity::forget_checks_after_outside_writes(conn)?;
    }
    let newest = newest_entry(conn)?;
    let database = conn.path().unwrap_or_default().to_owned();
    // A database without a file, as tests open many of at once, has no path
    // to tell it from another one, so it is checked whole each time.
    let named = !database.is_empty();
    let earlier = if named {
        let cache = state_cache().lock().unwrap_or_else(PoisonError::into_inner);
        match cache.get(&database) {
            Some(checked) if checked.newest == newest => return Ok(checked.state.clone()),
            Some(checked) => checked
                .newest
                .clone()
                .map(|newest| (newest, checked.chains.clone())),
            None => None,
        }
    } else {
        None
    };
    // Checked without holding the cache, so checks of other databases go on.
    let chains = chains_now(conn, earlier)?;
    let state = state_of(conn, &chains)?;
    if writes && named {
        let mut cache = state_cache().lock().unwrap_or_else(PoisonError::into_inner);
        // Staged backups come and go, so only a few databases are remembered.
        if cache.len() >= LEDGER_CHECKS_REMEMBERED {
            cache.clear();
        }
        cache.insert(
            database,
            Checked {
                newest,
                chains,
                state: state.clone(),
            },
        );
    }
    Ok(state)
}

/// The newest ledger row by number, with its hash.
pub(super) fn newest_entry(conn: &Connection) -> Result<Option<(i64, String)>> {
    conn.prepare_cached("SELECT rowid, hash_self FROM ledger_entries ORDER BY rowid DESC LIMIT 1")
        .and_then(|mut stmt| {
            stmt.query_row([], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()
        })
        .map_err(ledger_error)
}

/// A check to carry on from: the newest row it read, with its hash, and the
/// chain of each key then.
pub(super) type Earlier = ((i64, String), HashMap<String, KeyChain>);

/// The chains as they stand: those of `earlier`, carried on while the row it
/// ended with is stored as it was, or else every ledger checked from its
/// first entry.
pub(super) fn chains_now(
    conn: &Connection,
    earlier: Option<Earlier>,
) -> Result<HashMap<String, KeyChain>> {
    match earlier {
        Some(((rowid, hash), chains))
            if hash_at_row(conn, rowid)?.as_deref() == Some(hash.as_str()) =>
        {
            check_ledgers_after(conn, chains, rowid)
        }
        _ => check_ledgers(conn),
    }
}

/// The hash of the entry stored in row `rowid`, if one is.
fn hash_at_row(conn: &Connection, rowid: i64) -> Result<Option<String>> {
    conn.prepare_cached("SELECT hash_self FROM ledger_entries WHERE rowid = ?1")
        .and_then(|mut stmt| stmt.query_row([rowid], |row| row.get(0)).optional())
        .map_err(ledger_error)
}

/// Forgets the remembered ledger check.
pub(crate) fn forget() {
    state_cache()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::connection::Database;
    use crate::db::repo::devices;

    #[test]
    fn pathless_database_is_never_remembered() {
        let db = Database::open_in_memory().unwrap();
        devices::ensure_device(&db, "device", "linux", "0.0.0").unwrap();
        db.with_transaction(|conn| super::super::begin_if_empty(conn, "first_start"))
            .unwrap();
        db.with_conn(ledger_state).unwrap();
        let cache = state_cache().lock().unwrap_or_else(PoisonError::into_inner);
        assert!(!cache.contains_key(""));
    }
}
