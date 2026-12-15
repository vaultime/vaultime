// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::checks::{ENTRY_COLUMNS, entry_holds, ledger_row, ledger_state};
use super::identity::{
    NewKey, add_own_keys, app_dir, kept_keys, key_before, key_id, note_began, own_keys,
    pending_handover, restore_identity, switch_identity, this_device,
};
use super::trust::{any_broken, claimed_keys, handover_signed};
use super::{ENTRY_BEGAN, ENTRY_CARRIED, ENTRY_RESTORED, ENTRY_TOOK_OVER};
use super::{append, ledger_error, tail};
use crate::constants::DEVICE_KEYS_FILE;
use crate::error::{Result, VaultimeError};
use chrono::{DateTime, Utc};
use log::warn;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::fs;
use std::path::Path;

/// Begins the ledger when it holds no entries at all, which is on the first
/// start of a version with ledgers and after restoring a backup from before
/// them. Every session gets a carried entry for its chain as it is now.
/// Returns how many sessions it carried, or `None` when the ledger had begun.
pub fn begin_if_empty(conn: &Connection, reason: &str) -> Result<Option<usize>> {
    let any: Option<i64> = conn
        .query_row("SELECT 1 FROM ledger_entries LIMIT 1", [], |row| row.get(0))
        .optional()
        .map_err(ledger_error)?;
    if any.is_some() {
        return Ok(None);
    }
    let tails: Vec<(String, i64, String)> = {
        let mut stmt = conn
            .prepare(
                "SELECT e.session_id, e.sequence, e.hash_self
                 FROM session_events e
                 JOIN (SELECT session_id, MAX(sequence) AS newest
                       FROM session_events GROUP BY session_id) n
                   ON n.session_id = e.session_id AND n.newest = e.sequence
                 WHERE e.hash_self IS NOT NULL
                 ORDER BY e.session_id",
            )
            .map_err(ledger_error)?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .map_err(ledger_error)?;
        rows.collect::<rusqlite::Result<_>>()
            .map_err(ledger_error)?
    };
    let mut began =
        json!({ "device_id": this_device()?, "reason": reason, "sessions": tails.len() });
    // A PC made from a copied data folder names the PC it was copied from
    // and where that PC's ledger stood, its handover in place of one.
    if let Some(from) = super::identity::copied_from()? {
        began["copied_from"] = json!({ "device_id": from.device_id, "head": from.head });
    }
    append(conn, ENTRY_BEGAN, None, &began)?;
    for (session_id, sequence, hash) in &tails {
        append(
            conn,
            ENTRY_CARRIED,
            Some(session_id),
            &json!({ "sequence": sequence, "hash": hash }),
        )?;
    }
    Ok(Some(tails.len()))
}

/// Readies this PC's ledger at a start: counts the keys its ledgers name as
/// its own, see `count_own_keys`, and begins the chain of the key it signs
/// with where that is missing, see `begin_this_key`, or once that key reads
/// when it waits for the credential store, also where a ledger that fails
/// its check let it wait.
pub fn open(conn: &Connection) -> Result<Begun> {
    count_own_keys(conn)?;
    if super::waiting::holds_key()? {
        match begin_this_key(conn) {
            // The start goes on as with a locked store.
            Err(_) if !super::waiting::holds_key()? => {}
            begun => return begun,
        }
    }
    Ok(Begun {
        carried: None,
        new_key: None,
        waits: true,
    })
}

/// What beginning this PC's ledger did, with the new key it may have
/// started. Kept once the transaction that wrote its first entry committed,
/// and dropped before, it puts the key and its files back.
#[must_use]
pub struct Begun {
    /// How many sessions it carried, when the ledger began with them.
    pub carried: Option<usize>,
    new_key: Option<NewKey>,
    /// Whether nothing began, as the key waits for the credential store.
    waits: bool,
}

impl Begun {
    /// Keeps what began.
    pub fn keep(self) -> Result<()> {
        if let Some(key) = self.new_key {
            key.keep();
        }
        if self.waits {
            return Ok(());
        }
        note_began()
    }
}

/// Counts as this PC's own the keys its own ledgers in `conn` name besides
/// `device-keys`: the key that handed over to a key of its own in a sound
/// ledger, with a good signature, and the keys a ledger of its own notes it
/// took over, see `checks::taken_over_by`, and so on from those. Only this PC writes the
/// ledgers of its keys, so a lost or older `device-keys` loses none of them.
/// So do the keys it keeps in `device-key-previous`.
pub(crate) fn count_own_keys(conn: &Connection) -> Result<()> {
    let state = super::checks::ledger_state(conn)?;
    let mut own = own_keys()?;
    // The keys kept for a handover are this PC's too, also before a ledger
    // here names them, as after a restore that went down before the swap.
    let mut found: HashSet<String> = kept_keys()?.difference(&own).cloned().collect();
    own.extend(found.iter().cloned());
    loop {
        let mut more: HashSet<String> = own
            .iter()
            .filter_map(|key| {
                state
                    .handovers
                    .get(key)
                    .filter(|(old, signature)| {
                        state
                            .devices
                            .get(key)
                            .is_some_and(|device| handover_signed(old, device, key, signature))
                    })
                    .map(|(old, _)| old.clone())
            })
            .collect();
        more.extend(super::checks::taken_over_by(conn, &own)?);
        more.retain(|key| !own.contains(key));
        if more.is_empty() {
            break;
        }
        own.extend(more.iter().cloned());
        found.extend(more);
    }
    if found.is_empty() {
        return Ok(());
    }
    add_own_keys(&found)
}

/// Begins the ledger of a new key of this PC with the old key's handover,
/// so other PCs that trust the old key take the new one without asking.
/// One that begins for a copied data folder names it, see `begin_if_empty`.
pub(crate) fn begin_new_key(
    conn: &Connection,
    (old_key, handover): &(String, String),
    reason: &str,
) -> Result<()> {
    let mut began = json!({
        "device_id": this_device()?,
        "reason": reason,
        "sessions": 0,
        "handed_over_by": old_key,
        "handover": handover,
    });
    if reason == super::REASON_COPIED
        && let Some(from) = super::identity::copied_from()?
    {
        began["copied_from"] = json!({ "device_id": from.device_id, "head": from.head });
    }
    append(conn, ENTRY_BEGAN, None, &began)
}

/// Notes that a backup replaced the history, with where this PC's ledger
/// stood before, which the restored copy no longer holds.
pub fn record_restored(
    conn: &Connection,
    backup_id: &str,
    previous: Option<(i64, String)>,
) -> Result<()> {
    let previous = previous.map(|(sequence, hash)| json!({ "sequence": sequence, "hash": hash }));
    append(
        conn,
        ENTRY_RESTORED,
        None,
        &json!({ "backup_id": backup_id, "previous": previous }),
    )
}

/// When the newest restore on this PC went through, as its ledgers note
/// it. What a restore brought, like the backup history, comes from before.
pub(crate) fn restored_at(conn: &Connection) -> Result<Option<DateTime<Utc>>> {
    let mine = own_keys()?;
    let mut stmt = conn
        .prepare_cached("SELECT key_id, recorded_at FROM ledger_entries WHERE entry_type = ?1")
        .map_err(ledger_error)?;
    let restores = stmt
        .query_map([ENTRY_RESTORED], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(ledger_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(ledger_error)?;
    Ok(restores
        .into_iter()
        .filter(|(signer, _)| mine.contains(signer))
        .filter_map(|(_, at)| DateTime::parse_from_rfc3339(&at).ok())
        .map(|at| at.with_timezone(&Utc))
        .max())
}

/// Whether this PC's own ledgers note a restore of the backup `backup_id`.
pub(crate) fn notes_restore_of(conn: &Connection, backup_id: &str) -> Result<bool> {
    let mine = own_keys()?;
    let mut stmt = conn
        .prepare_cached(
            "SELECT key_id FROM ledger_entries
             WHERE entry_type = ?1 AND json_extract(payload_json, '$.backup_id') = ?2",
        )
        .map_err(ledger_error)?;
    let signers = stmt
        .query_map(rusqlite::params![ENTRY_RESTORED, backup_id], |row| {
            row.get::<_, String>(0)
        })
        .map_err(ledger_error)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(ledger_error)?;
    Ok(signers.iter().any(|key| mine.contains(key)))
}

/// Where this PC's ledger stands, for a restore to note.
pub fn this_tail(conn: &Connection) -> Result<Option<(i64, String)>> {
    tail(conn, &key_id()?)
}

/// Begins the ledger of the key this PC signs with when it holds no entry of
/// it yet, as after a damaged key file gave the PC a new key, so there is a
/// newest entry to bind a backup to and to take the PC's place back at. A
/// ledger with no entries at all begins with the sessions it finds on a
/// first start. One that had a key before was emptied, so it carries none
/// of them, and it goes on under a new key that the old one hands over to,
/// as other PCs and the cloud may hold the old key's entries. A ledger that
/// fails its check goes on under a new key too, see `go_on_after_break`,
/// and while that fails a key the store keeps waits, see
/// `waiting::wait_after_break`, and this fails as for a waiting key.
pub(crate) fn begin_this_key(conn: &Connection) -> Result<Begun> {
    // The ledgers of other devices taken in with their play may stay.
    if newest_of(conn, &own_keys()?)?.is_none() && key_before()? {
        warn!("this PC's ledger was emptied, so it goes on under a new key and carries no session");
        let mut key = NewKey::begin()?;
        if let Some(app_dir) = app_dir()? {
            key.write_files(&app_dir)?;
        }
        begin_key(conn)?;
        return Ok(Begun {
            carried: None,
            new_key: Some(key),
            waits: false,
        });
    }
    let reason = if super::identity::copied_from()?.is_some() {
        super::REASON_COPIED
    } else {
        "first_start"
    };
    let carried = begin_if_empty(conn, reason)?;
    if carried.is_none() {
        if this_tail(conn)?.is_none() {
            begin_key(conn)?;
        } else if let Err(error) = go_on_after_break(conn) {
            // As in `append`, a key the store keeps waits for a new key that
            // begins, which fails every step that signs until then.
            warn!("this PC's ledger did not go on under a new key: {error}");
            if super::waiting::wait_after_break()? {
                return Err(super::waiting::key_waits());
            }
            return Err(error);
        }
    }
    Ok(Begun {
        carried,
        new_key: None,
        waits: false,
    })
}

/// Writes the first entry of the key this PC signs with, see `first_entry`.
pub(super) fn begin_key(conn: &Connection) -> Result<()> {
    let first = first_entry(conn, &this_device()?)?;
    append(conn, ENTRY_BEGAN, None, &first)
}

/// Goes on under a new key when the ledger of the key this PC signs with
/// fails its check, as after it was changed outside Vaultime, so merges go
/// on and new play is pinned in a sound ledger. The old key hands over to
/// the new one in its first entry, whose reason names the break. Sessions
/// pinned under the broken ledger keep showing it, as nothing signs over an
/// entry Vaultime did not sign. Returns whether it went on under a new key.
pub(crate) fn go_on_after_break(conn: &Connection) -> Result<bool> {
    let current = key_id()?;
    if !ledger_state(conn)?.broken.contains(&current) || tail(conn, &current)?.is_none() {
        return Ok(false);
    }
    warn!("this PC's ledger fails its check, so it goes on under a new key");
    let mut key = NewKey::begin()?;
    if let Some(app_dir) = app_dir()? {
        key.write_files(&app_dir)?;
    }
    // A first entry that fails leaves none of its entries behind, and the
    // key and its files go back with `key`.
    conn.execute_batch("SAVEPOINT go_on_after_break")
        .map_err(ledger_error)?;
    if let Err(error) = begin_key(conn) {
        if let Err(undone) =
            conn.execute_batch("ROLLBACK TO go_on_after_break; RELEASE go_on_after_break")
        {
            warn!("the new key's first entries stay: {undone}");
        }
        return Err(error);
    }
    conn.execute_batch("RELEASE go_on_after_break")
        .map_err(ledger_error)?;
    // The files name the new key, and a first entry rolled back with its
    // transaction comes again with the next entry, with the handover.
    key.keep();
    Ok(true)
}

/// What the first entry of the key this PC signs with says, for a ledger
/// that holds others: it names `device`, and the handover of the key kept
/// last in `device-key-previous` when no ledger holds that key's handover
/// yet. A restore writes the key files before it swaps the database, so a
/// PC that went down in between starts with the new key and a database
/// without its first entry, which then still carries the handover. Its
/// reason says when the old key's ledger is gone or fails its check.
pub(super) fn first_entry(conn: &Connection, device: &str) -> Result<Value> {
    let state = ledger_state(conn)?;
    let handed_over: HashSet<String> = state
        .handovers
        .values()
        .map(|(old, _)| old.clone())
        .collect();
    let mut gone = true;
    for key in own_keys()? {
        gone &= tail(conn, &key)?.is_none();
    }
    let has_ledger = |key: &str| Ok(tail(conn, key)?.is_some());
    Ok(
        match pending_handover(device, &handed_over, has_ledger, gone)? {
            Some((old_key, handover)) => json!({
                "device_id": device,
                "reason": if tail(conn, &old_key)?.is_none() {
                    super::REASON_LEDGER_GONE
                } else if state.broken.contains(&old_key) {
                    super::REASON_LEDGER_BROKEN
                } else {
                    "new_key"
                },
                "sessions": 0,
                "handed_over_by": old_key,
                "handover": handover,
            }),
            None => json!({ "device_id": device, "reason": "first_entry" }),
        },
    )
}

/// One entry of one key's ledger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Head {
    pub(crate) key: String,
    pub(crate) sequence: i64,
    pub(crate) hash: String,
}

/// The entry `device`, the PC of a backup, wrote last, the newest of the
/// ledgers that name it, as a PC only ever adds to the ledger of the key it
/// signs with. The ledgers of other devices it took in with their play are
/// not its own.
pub(crate) fn backup_head(conn: &Connection, device: &str) -> Result<Option<Head>> {
    newest_of(conn, &claimed_keys(conn, device)?)
}

/// The entry written last of the ledgers of `keys`.
pub(super) fn newest_of(conn: &Connection, keys: &HashSet<String>) -> Result<Option<Head>> {
    let keys = serde_json::to_string(keys)
        .map_err(|error| VaultimeError::Integrity(format!("ledger keys: {error}")))?;
    conn.prepare_cached(
        "SELECT key_id, sequence, hash_self FROM ledger_entries
         WHERE key_id IN (SELECT value FROM json_each(?1)) ORDER BY rowid DESC LIMIT 1",
    )
    .and_then(|mut stmt| {
        stmt.query_row([keys], |row| {
            Ok(Head {
                key: row.get(0)?,
                sequence: row.get(1)?,
                hash: row.get(2)?,
            })
        })
        .optional()
    })
    .map_err(ledger_error)
}

/// The newest entry of each ledger in `conn` that names `device`, the one
/// written last at the end.
pub(crate) fn newest_entries(conn: &Connection, device: &str) -> Result<Vec<Head>> {
    let keys = serde_json::to_string(&claimed_keys(conn, device)?)
        .map_err(|error| VaultimeError::Integrity(format!("ledger keys: {error}")))?;
    // With one MAX, SQLite takes the other columns from the row it picked.
    let mut stmt = conn
        .prepare(
            "SELECT key_id, MAX(sequence), hash_self, rowid FROM ledger_entries
                 WHERE key_id IN (SELECT value FROM json_each(?1))
                 GROUP BY key_id ORDER BY rowid",
        )
        .map_err(ledger_error)?;
    let rows = stmt
        .query_map([keys], |row| {
            Ok(Head {
                key: row.get(0)?,
                sequence: row.get(1)?,
                hash: row.get(2)?,
            })
        })
        .map_err(ledger_error)?;
    rows.collect::<rusqlite::Result<_>>().map_err(ledger_error)
}

/// The newest entry `conn` holds of each of `keys`. A key among them that
/// handed over to another one gets an entry no entry of it can pass, as a
/// key signs nothing after its handover, also where the restore that handed
/// over went back to an older entry of it.
pub(crate) fn held_entries(conn: &Connection, keys: &HashSet<String>) -> Result<Vec<Head>> {
    let handed_over: HashSet<String> = super::checks::ledger_state(conn)?
        .handovers
        .into_values()
        .map(|(old, _)| old)
        .collect();
    let mut held = Vec::new();
    for key in keys {
        let entry = if handed_over.contains(key) {
            Some((i64::MAX, String::new()))
        } else {
            tail(conn, key)?
        };
        if let Some((sequence, hash)) = entry {
            held.push(Head {
                key: key.clone(),
                sequence,
                hash,
            });
        }
    }
    held.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(held)
}

/// Whether the chain of `key` in this ledger holds entry `sequence` with
/// `hash`, as the newest entry the server holds for this PC should.
pub(crate) fn holds(conn: &Connection, key: &str, sequence: i64, hash: &str) -> Result<bool> {
    let stored: Option<String> = conn
        .query_row(
            "SELECT hash_self FROM ledger_entries WHERE key_id = ?1 AND sequence = ?2",
            rusqlite::params![key, sequence],
            |row| row.get(0),
        )
        .optional()
        .map_err(ledger_error)?;
    Ok(stored.is_some_and(|stored| stored.eq_ignore_ascii_case(hash)))
}

/// Whether restoring a backup of another PC makes this one continue as that
/// PC: only on a fresh install, and never on a phone, which joins backups as
/// a device of its own.
pub(crate) fn may_take_over(conn: &Connection) -> Result<bool> {
    Ok(!cfg!(mobile) && fresh_install(conn)?)
}

/// Whether this PC, made from a copied data folder of the PC `source`, may
/// still continue as that PC by restoring its backup: while it holds
/// nothing of the player's own, see `backup::holds_own`, as a fresh install
/// that restores that backup first would.
pub(crate) fn continues_copy(conn: &Connection, source: &str) -> Result<bool> {
    let Some(from) = super::identity::copied_from()? else {
        return Ok(false);
    };
    Ok(!cfg!(mobile)
        && from.restored
        && from.device_id == source
        && !crate::backup::holds_own_in(conn)?)
}

/// Whether this PC is a fresh install with no history of its own: it holds
/// no session at all and has merged no PC, and its ledger is sound and holds
/// nothing but the entries that began it, signed with its own keys. Every
/// restore and merge leaves an entry, so it was never restored or merged.
pub(crate) fn fresh_install(conn: &Connection) -> Result<bool> {
    let count = |sql: &str| -> Result<i64> {
        conn.query_row(sql, [], |row| row.get(0))
            .map_err(ledger_error)
    };
    if count("SELECT COUNT(*) FROM sessions")? > 0
        || count("SELECT COUNT(*) FROM devices WHERE merged_at IS NOT NULL")? > 0
    {
        return Ok(false);
    }
    let mine = own_keys()?;
    let entries: Vec<(String, String)> = {
        let mut stmt = conn
            .prepare("SELECT key_id, entry_type FROM ledger_entries")
            .map_err(ledger_error)?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(ledger_error)?;
        rows.collect::<rusqlite::Result<_>>()
            .map_err(ledger_error)?
    };
    if entries
        .iter()
        .any(|(key, entry_type)| entry_type != ENTRY_BEGAN || !mine.contains(key))
    {
        return Ok(false);
    }
    Ok(!any_broken(conn, &mine)?)
}

/// A fresh install that restores a backup of a PC it is not continues as
/// that PC: the backup's sessions of that PC are its own from then on, and
/// the keys the backup's ledgers name for that PC count as its own beside
/// its new key. This is the trust a fresh install gives any PC it has never
/// seen, so a backup made up for it gains nothing more. A PC with history of
/// its own never takes over, see `fresh_install`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, rename = "PcTakeover"))]
pub struct Takeover {
    pub device_id: String,
    pub name: Option<String>,
    #[serde(skip)]
    pub(super) keys: HashSet<String>,
}

/// The takeover a restore of a backup of `source`, whose database is
/// `staged`, would bring this PC in `local`. None unless this PC may take
/// over, `source` is another PC and the backup holds a sound ledger that
/// names it. Never for a phone's backup, as the phone goes on reading its
/// usage history under its id, nor for one that lacks the row of its
/// device or holds only a stand-in of it, see `db::dangling`, which hides
/// whether it is a phone.
pub(crate) fn plan_takeover(
    local: &Connection,
    staged: &Connection,
    source: &str,
) -> Result<Option<Takeover>> {
    if source == this_device()?
        || !(may_take_over(local)? || continues_copy(local, source)?)
        || is_phone(staged, source)?
        || !crate::db::repo::devices::says_what_device(staged, source)?
    {
        return Ok(None);
    }
    if !super::trust::head_sound(staged, source)? {
        return Ok(None);
    }
    let keys = claimed_keys(staged, source)?;
    Ok(Some(Takeover {
        device_id: source.to_owned(),
        name: crate::db::repo::devices::clean_name_of(staged, source)?,
        keys,
    }))
}

/// Whether `conn` names `device` a phone, as an Android build registers
/// itself by `std::env::consts::OS`.
pub(crate) fn is_phone(conn: &Connection, device: &str) -> Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM devices WHERE id = ?1 AND platform = 'android')",
        [device],
        |row| row.get(0),
    )
    .map_err(ledger_error)
}

/// A takeover under way. Dropped before `keep`, it puts this PC's identity
/// back as it was. It writes no file before the restored database with its
/// `took_over` entry is in place, see `keep`.
pub(crate) struct TakingOver {
    pub(super) takeover: Takeover,
    pub(super) before: Option<(String, HashSet<String>)>,
}

impl TakingOver {
    /// Makes this PC continue as the PC `takeover` names from now on.
    pub(crate) fn begin(takeover: &Takeover) -> Result<Self> {
        let before = switch_identity(&takeover.device_id, &takeover.keys)?;
        Ok(Self {
            takeover: takeover.clone(),
            before: Some(before),
        })
    }

    /// Notes the takeover in this PC's ledger in `conn`, signed with its new
    /// key, so it shows and can be checked.
    pub(crate) fn record(&self, conn: &Connection, backup_id: &str) -> Result<()> {
        let mut keys: Vec<&String> = self.takeover.keys.iter().collect();
        keys.sort();
        append(
            conn,
            ENTRY_TOOK_OVER,
            None,
            &json!({
                "device_id": self.takeover.device_id,
                "from_device": self.before.as_ref().map(|(device, _)| device),
                "key_ids": keys,
                "backup_id": backup_id,
            }),
        )
    }

    /// Keeps the takeover once the restored database with its `took_over`
    /// entry is in place in `app_dir`, and writes the device id and the keys
    /// taken over next to it. The signed entry is the record, so a start
    /// that finds these files behind it completes them, see
    /// `taken_over_from`. A PC made from a copied data folder that took over
    /// the PC it came from is no longer a copy.
    pub(crate) fn keep(mut self, app_dir: &Path) {
        self.before = None;
        if let Err(error) =
            write_takeover_files(app_dir, &self.takeover.device_id, &self.takeover.keys)
        {
            warn!("the start completes the files of the takeover: {error}");
        }
        if let Err(error) = super::identity::forget_copy() {
            warn!("the note of the copy goes at the next start: {error}");
        }
    }
}

impl Drop for TakingOver {
    fn drop(&mut self) {
        if let Some(before) = self.before.take() {
            restore_identity(before);
        }
    }
}

/// Writes the files of a takeover next to the database in `app_dir`:
/// `device-keys` with the keys taken over, `keys`, and `device-id` naming
/// the PC this one continues as, `device_id`. The keys first, so a start
/// that finds them without the new id only counts more keys as its own.
/// The key this PC signs with stays as it is.
pub(crate) fn write_takeover_files(
    app_dir: &Path,
    device_id: &str,
    keys: &HashSet<String>,
) -> Result<()> {
    let keys_path = app_dir.join(DEVICE_KEYS_FILE);
    let mut listed = read_optional(&keys_path)?.unwrap_or_default();
    let mut new: Vec<&String> = keys
        .iter()
        .filter(|key| !listed.lines().any(|line| line.trim() == key.as_str()))
        .collect();
    new.sort();
    for key in new {
        if !listed.is_empty() && !listed.ends_with('\n') {
            listed.push('\n');
        }
        listed.push_str(key);
        listed.push('\n');
    }
    let id_path = app_dir.join(crate::constants::DEVICE_ID_FILE);
    for (path, contents) in [(keys_path, listed), (id_path, device_id.to_owned())] {
        replace_file(&path, &contents).map_err(|error| {
            VaultimeError::Integrity(format!("failed to write {}: {error}", path.display()))
        })?;
    }
    Ok(())
}

/// The keys a takeover of the PC `named` took over, when this PC's ledger
/// in `conn`, by one of its own `keys`, holds a `took_over` entry that
/// passes its check and says it continues as `named` instead of `saved`,
/// the id its id file still names. So a takeover that went down once its
/// restored database was in place, before its files were written, goes on
/// at the next start. None for every other id that differs.
pub(crate) fn taken_over_from(
    conn: &Connection,
    keys: &HashSet<String>,
    saved: &str,
    named: &str,
) -> Result<Option<HashSet<String>>> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {ENTRY_COLUMNS} FROM ledger_entries WHERE entry_type = ?1 ORDER BY rowid DESC"
        ))
        .map_err(ledger_error)?;
    let rows = stmt
        .query_map([ENTRY_TOOK_OVER], ledger_row)
        .map_err(ledger_error)?;
    for row in rows {
        let row = row.map_err(ledger_error)?;
        if !keys.contains(&row.key_id) || !entry_holds(&row) {
            continue;
        }
        let Ok(payload) = serde_json::from_str::<Value>(&row.payload_json) else {
            continue;
        };
        let text = |field: &str| payload.get(field).and_then(Value::as_str);
        if text("device_id") != Some(named) || text("from_device") != Some(saved) {
            continue;
        }
        let taken = payload
            .get("key_ids")
            .and_then(Value::as_array)
            .map_or_else(HashSet::new, |ids| {
                ids.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            });
        return Ok(Some(taken));
    }
    Ok(None)
}

/// The device id that the newest `began` or `took_over` entry signed by one
/// of `keys` names, which is the id the PC of those keys goes by, as both
/// are written with its id once it has it. Only ledgers that pass their
/// check count. None when no such entry is there, and an error when none is
/// because a ledger of those keys fails its check.
pub(crate) fn named_device(conn: &Connection, keys: &HashSet<String>) -> Result<Option<String>> {
    let broken = ledger_state(conn)?.broken;
    let mut stmt = conn
        .prepare(
            "SELECT key_id, payload_json FROM ledger_entries
             WHERE entry_type IN (?1, ?2) ORDER BY rowid DESC",
        )
        .map_err(ledger_error)?;
    let rows = stmt
        .query_map([ENTRY_BEGAN, ENTRY_TOOK_OVER], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(ledger_error)?;
    for row in rows {
        let (key, payload) = row.map_err(ledger_error)?;
        if !keys.contains(&key) || broken.contains(&key) {
            continue;
        }
        let named = named_in(&payload);
        if named.is_some() {
            return Ok(named);
        }
    }
    if keys.iter().any(|key| broken.contains(key)) {
        return Err(VaultimeError::Integrity(
            concat!("the ledger of this ", device!(), " does not pass its check").into(),
        ));
    }
    Ok(None)
}

/// The PC the newest `began` or `took_over` entry of `keys` names, that
/// entry checked alone, so a start reads it cheaply to see that the id file
/// names the same PC. None when that entry does not hold or none is there.
pub(crate) fn last_named_device(
    conn: &Connection,
    keys: &HashSet<String>,
) -> Result<Option<String>> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {ENTRY_COLUMNS} FROM ledger_entries
             WHERE entry_type IN (?1, ?2) ORDER BY rowid DESC"
        ))
        .map_err(ledger_error)?;
    let rows = stmt
        .query_map([ENTRY_BEGAN, ENTRY_TOOK_OVER], ledger_row)
        .map_err(ledger_error)?;
    for row in rows {
        let row = row.map_err(ledger_error)?;
        if !keys.contains(&row.key_id) {
            continue;
        }
        if !entry_holds(&row) {
            return Ok(None);
        }
        return Ok(named_in(&row.payload_json));
    }
    Ok(None)
}

/// The device an entry's payload names, if any.
fn named_in(payload: &str) -> Option<String> {
    serde_json::from_str::<Value>(payload)
        .ok()
        .and_then(|payload| payload.get("device_id")?.as_str().map(str::to_owned))
        .filter(|device| !device.is_empty())
}

/// Writes a file next to `path` and moves it in place, so a crash or a
/// power cut leaves either the old contents or the new ones, both on the
/// disk.
pub(crate) fn replace_file(path: &Path, contents: &str) -> std::io::Result<()> {
    let mut staged = path.as_os_str().to_owned();
    staged.push(".new");
    let staged = std::path::PathBuf::from(staged);
    {
        let mut file = fs::File::create(&staged)?;
        std::io::Write::write_all(&mut file, contents.as_bytes())?;
        crate::backup::sync_written(&file)?;
    }
    crate::backup::move_durably(&staged, path)
}

fn read_optional(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(contents) => Ok(Some(contents)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(VaultimeError::Integrity(format!(
            "failed to read {}: {error}",
            path.display()
        ))),
    }
}

/// The keys this PC took over, as its own ledgers note them, see
/// `checks::taken_over_by`.
pub(crate) fn taken_over_keys(conn: &Connection) -> Result<HashSet<String>> {
    super::checks::taken_over_by(conn, &own_keys()?)
}

/// The open sessions of `device`, this PC, that the PC it took over left
/// running in the backup it restored: their pins all come from keys it took
/// over, so no tracker here ever ran them. They count up to their last event,
/// as sessions another PC left running do, until a merge brings the end they
/// had there.
pub(crate) fn left_by_takeover(conn: &Connection, device: &str) -> Result<HashSet<String>> {
    let open: Vec<String> = {
        let mut stmt = conn
            .prepare_cached(
                "SELECT id FROM sessions INDEXED BY idx_sessions_running
                 WHERE ended_at_wall IS NULL AND device_id = ?1",
            )
            .map_err(ledger_error)?;
        let rows = stmt
            .query_map([device], |row| row.get(0))
            .map_err(ledger_error)?;
        rows.collect::<rusqlite::Result<_>>()
            .map_err(ledger_error)?
    };
    if open.is_empty() {
        return Ok(HashSet::new());
    }
    let taken = taken_over_keys(conn)?;
    if taken.is_empty() {
        return Ok(HashSet::new());
    }
    // Only this PC's own pins say who ran it, as the ledgers of other
    // devices that merges take in pin it too.
    let own = own_keys()?;
    let mut left = HashSet::new();
    for id in open {
        let pins = super::pins::session_pins(conn, &id)?;
        let mut keys = pins
            .iter()
            .map(|(key, _, _)| key)
            .filter(|key| own.contains(*key))
            .peekable();
        if keys.peek().is_some() && keys.all(|key| taken.contains(key)) {
            left.insert(id);
        }
    }
    Ok(left)
}
