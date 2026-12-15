// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! While this PC's key waits for the credential store. The tracker records
//! as always, and the pins it owes wait in memory with the hashes it wrote,
//! until the key reads by a quiet retry or as the player asks. The key is
//! read again quietly every `LEDGER_KEY_RETRY_INTERVAL` and the first time
//! the window comes in front in a run (`credentials::on_front`), and by
//! Unlock. The owed pins go in then as `pinned_late` entries, so an event
//! changed meanwhile no longer matches. Nothing is shared or merged until
//! then, so no other device sees a session without its pins.

use std::cell::{Cell, RefCell};

use ed25519_dalek::SigningKey;
use log::{info, warn};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::{Value, json};

use super::binding::{self, Kept};
use super::identity::{
    key_from, list_own_keys, public_of, random_seed, read_optional, remove_durably,
    replace_private, store_seed, this_device, with_identity,
};
use super::pins::{self, StoredPin};
use super::{CHECKPOINT_PIN_FIELD, ENTRY_PINNED_LATE};
use crate::constants::{CHECKPOINT_PIN_INTERVAL_SECS, DEVICE_KEY_FILE};
use crate::db::connection::Database;
use crate::db::models::{Session, SessionEvent};
use crate::error::{Result, VaultimeError};
use crate::secure_storage::{self, quietly};

/// The field of a session's event that says its pin comes later, as this
/// PC's key waited when it was written.
pub(crate) const SIGNED_LATER_FIELD: &str = "signed_later";

/// What a call says that needs the key while it waits.
pub(crate) const KEY_WAITS: &str = concat!(
    "This ",
    device!(),
    "'s ledger waits for its key in the credential store, so nothing is shared or merged until it reads. Unlock it under Settings, This ",
    device!(),
    "."
);

/// A pin the ledger owes: the event a session's chain reached, by its
/// sequence and the hash this run wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Owed {
    pub(super) session_id: String,
    pub(super) sequence: i64,
    pub(super) hash: String,
    pub(super) event_type: String,
}

thread_local! {
    /// Whether this thread records play, which may owe its pins.
    static RECORDING: Cell<bool> = const { Cell::new(false) };
    /// The pins this thread owed in its call on the database under way.
    static PENDING: RefCell<Vec<Owed>> = const { RefCell::new(Vec::new()) };
}

/// Runs `work` as the tracker, whose pins wait while the key does. Every
/// other write that needs the key fails meanwhile.
pub fn recording<T>(work: impl FnOnce() -> T) -> T {
    struct Back(bool);
    impl Drop for Back {
        fn drop(&mut self) {
            RECORDING.set(self.0);
        }
    }
    let _back = Back(RECORDING.replace(true));
    work()
}

/// The error of a call that needs this PC's key while it waits.
pub(crate) fn key_waits() -> VaultimeError {
    VaultimeError::Locked(KEY_WAITS.into())
}

/// Why nothing goes to other devices or comes in by itself while the
/// credential store has not taken a key held in memory alone.
pub(crate) const KEY_UNKEPT: &str = concat!(
    "The credential store has not taken this ",
    device!(),
    "'s new ledger key yet, so nothing goes to other devices or the cloud and nothing of theirs is merged by itself until it does. Unlock it under Settings, This ",
    device!(),
    "."
);

/// Why nothing goes to other devices, is merged or backed up while rows that
/// point at nothing wait for their stand-ins, as the fill failed, see
/// `fill_owed` and `db::dangling::ensure_none`, and what the player can do.
pub(crate) const REPAIR_OWED: &str = concat!(
    "Vaultime could not add stand-ins for the games and devices that rows of this ",
    device!(),
    "'s library name but it lacks, so backups, merges and sharing with other devices or the cloud wait until it can. Vaultime tries again by itself and at every start. If it keeps failing, restore an earlier backup under Settings, Local backups. The log under Settings, About says what failed."
);

/// Fails unless this PC may hand its play to another device or the cloud,
/// or merge theirs by itself, now, see `may_share`, as those would
/// otherwise know a key, or vouch with one, that its next start may no
/// longer have, or come with play whose pins it still owes, or with rows
/// that point at nothing.
pub(crate) fn ensure_shareable() -> Result<()> {
    if may_share()? {
        return Ok(());
    }
    match key_state()? {
        KeyState::Unkept => Err(VaultimeError::Locked(KEY_UNKEPT.into())),
        KeyState::Waiting => Err(key_waits()),
        // Held where the next start finds it, with every pin in, so what it
        // still owes is the fill.
        KeyState::Ready | KeyState::InFile => Err(VaultimeError::Integrity(REPAIR_OWED.into())),
    }
}

/// Whether `error` is one of `ensure_shareable`'s, which keeps this PC's
/// play here until it may share, so a sync with a paired device goes on
/// and takes the other side's.
pub(crate) fn keeps_play(error: &VaultimeError) -> bool {
    match error {
        VaultimeError::Locked(_) => true,
        VaultimeError::Integrity(message) => message == REPAIR_OWED,
        _ => false,
    }
}

/// Reads the key as the player asked, see `read_key_for_player`, which
/// lets a store that has not taken a key held in memory alone take it, for
/// a step they started that hands play to another device or the cloud.
/// Fails while the key is not kept where the next start finds it.
pub(crate) fn share_as_player(db: &Database) -> Result<()> {
    read_key_for_player(db)?;
    ensure_shareable()
}

/// Owes the pin of the event at `sequence` with `hash`, just appended to a
/// session, while the key waits and this thread records. Returns whether it
/// owes it, and fails for every other thread while the key waits.
pub(super) fn owe(session_id: &str, sequence: i64, hash: &str, event_type: &str) -> Result<bool> {
    if holds_key()? {
        return Ok(false);
    }
    if !RECORDING.get() {
        return Err(key_waits());
    }
    PENDING.with_borrow_mut(|pending| {
        pending.push(Owed {
            session_id: session_id.to_owned(),
            sequence,
            hash: hash.to_owned(),
            event_type: event_type.to_owned(),
        });
    });
    Ok(true)
}

/// Keeps the pins this thread owed in its call on `conn` that just ended,
/// those whose events are there, as a transaction that rolled back took its
/// events along. `Database::with_conn` calls it before it lets go of the
/// connection, so the key that reads never misses one.
pub(crate) fn confirm_owed(conn: &Connection) {
    let pending = PENDING.with_borrow_mut(std::mem::take);
    if pending.is_empty() {
        return;
    }
    let written: Vec<Owed> = pending
        .into_iter()
        .filter(|owed| {
            conn.prepare_cached(
                "SELECT hash_self FROM session_events WHERE session_id = ?1 AND sequence = ?2",
            )
            .and_then(|mut stmt| {
                stmt.query_row(params![owed.session_id, owed.sequence], |row| {
                    row.get::<_, Option<String>>(0)
                })
                .optional()
            })
            // Kept when it does not read, so a pin is never lost for it.
            .map_or(true, |hash| {
                hash.flatten().as_deref() == Some(owed.hash.as_str())
            })
        })
        .collect();
    if let Err(error) = with_identity(|identity| identity.owed.extend(written)) {
        warn!("owed pins are lost: {error}");
    }
}

/// The pins the ledger owes a session, as `pinned_late` entries of the key
/// that will sign them, so the session counts while they wait.
pub(super) fn owed_pins(session_id: &str) -> Result<Vec<StoredPin>> {
    with_identity(|identity| {
        identity
            .owed
            .iter()
            .filter(|owed| owed.session_id == session_id)
            .map(|owed| {
                (
                    identity.current.clone(),
                    ENTRY_PINNED_LATE.to_owned(),
                    late_payload(owed, true).to_string(),
                )
            })
            .collect()
    })
}

/// What a `pinned_late` entry says: the event it pins, and whether this
/// run held the hash since it wrote the event.
pub(super) fn late_payload(owed: &Owed, held: bool) -> Value {
    json!({
        "sequence": owed.sequence,
        "hash": owed.hash,
        "event_type": owed.event_type,
        "held": held,
    })
}

/// Whether this PC holds its key, so it signs at once.
pub(crate) fn holds_key() -> Result<bool> {
    with_identity(|identity| identity.key.is_some())
}

/// Lets this PC's key wait for the credential store, as at a start that
/// found it locked, once its ledger fails its check and could not go on
/// under a new key, as when the store took no new one. Pins there would
/// vouch for nothing, so the tracker owes them until a read of the key
/// begins the new key's ledger, see `settle`. Only a key the store keeps
/// can wait, as only the store gives it back. Returns whether it waits.
pub(super) fn wait_after_break() -> Result<bool> {
    let waits = with_identity(|identity| {
        let waits = identity.key.is_some() && identity.kept == Kept::Store;
        if waits {
            identity.key = None;
            identity.owes = true;
        }
        waits
    })?;
    if waits {
        write_binding();
    }
    Ok(waits)
}

/// Names in a session's start how its time is vouched for: how often its
/// checkpoints are pinned, or while the key waits that its pins come later,
/// so a crash before the key reads keeps its recorded time instead of
/// capping it past a start no pin covers.
pub(crate) fn note_start(payload: &mut Value) -> Result<()> {
    if holds_key()? {
        payload[CHECKPOINT_PIN_FIELD] = json!(CHECKPOINT_PIN_INTERVAL_SECS);
    } else {
        payload[SIGNED_LATER_FIELD] = json!(true);
    }
    Ok(())
}

/// Notes in the payload of a checkpoint how its time is vouched for: while
/// the key waits that its pin comes later, also in a session that began
/// before, so a crash keeps its time, see `pins::own_tail_limit`. In a
/// session that began while the key waited, the first once it reads names
/// the pin interval, so its checkpoints are pinned and a recovery caps its
/// time from then on.
pub(crate) fn note_checkpoint(
    conn: &Connection,
    session_id: &str,
    payload: &mut Value,
) -> Result<()> {
    if !holds_key()? {
        payload[SIGNED_LATER_FIELD] = json!(true);
        return Ok(());
    }
    if pins::interval_of(conn, session_id)?.is_some() {
        return Ok(());
    }
    let start: Option<String> = conn
        .query_row(
            "SELECT payload_json FROM session_events WHERE session_id = ?1 AND sequence = 1",
            [session_id],
            |row| row.get(0),
        )
        .optional()?;
    let waited = start
        .and_then(|start| serde_json::from_str::<Value>(&start).ok())
        .and_then(|start| start.get(SIGNED_LATER_FIELD)?.as_bool())
        .unwrap_or(false);
    if waited {
        payload[CHECKPOINT_PIN_FIELD] = json!(CHECKPOINT_PIN_INTERVAL_SECS);
    }
    Ok(())
}

/// Notes in an event's payload that its pin comes later, while the key
/// waits.
pub(crate) fn note_later(payload: &mut Value) -> Result<()> {
    if !holds_key()? {
        payload[SIGNED_LATER_FIELD] = json!(true);
    }
    Ok(())
}

/// Leaves out of `payload`, of an event copied from one session's chain
/// into a new one, how the first one's time was vouched for, see
/// `note_start` and `note_checkpoint`, as the new chain's own pins vouch for
/// it. Whether it left anything out.
pub(crate) fn drop_vouching_notes(payload: &mut Value) -> bool {
    let Some(fields) = payload.as_object_mut() else {
        return false;
    };
    let pin_interval = fields.remove(CHECKPOINT_PIN_FIELD).is_some();
    fields.remove(SIGNED_LATER_FIELD).is_some() || pin_interval
}

/// Whether `event` says its pin comes later.
pub(super) fn signed_later(event: &SessionEvent) -> bool {
    serde_json::from_str::<Value>(&event.payload_json)
        .ok()
        .and_then(|payload| payload.get(SIGNED_LATER_FIELD)?.as_bool())
        .unwrap_or(false)
}

/// Whether `session`, of `events`, waits for this PC's key to sign it: this
/// PC recorded it while the key waited, and the key still does.
pub(super) fn waits_for_key(session: &Session, events: &[SessionEvent]) -> Result<bool> {
    Ok(!holds_key()? && session.device_id == this_device()? && events.iter().any(signed_later))
}

/// Where this PC's key stands, for Settings, This PC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, rename = "LedgerKeyState"))]
pub enum KeyState {
    /// Kept in the credential store and read.
    Ready,
    /// Kept in a file next to the database, as no credential store took it.
    InFile,
    /// Held in memory alone until the credential store takes it, so
    /// nothing is shared meanwhile.
    Unkept,
    /// The credential store keeps it but did not answer without asking, so
    /// play waits to be signed.
    Waiting,
}

pub fn key_state() -> Result<KeyState> {
    with_identity(|identity| match (identity.key.is_some(), identity.kept) {
        (false, _) => KeyState::Waiting,
        (true, Kept::Memory) => KeyState::Unkept,
        (true, Kept::File) => KeyState::InFile,
        (true, Kept::Store) => KeyState::Ready,
    })
}

/// Whether this PC hands its play to others by itself now: it holds its
/// key, kept where the next start finds it, owes no pin and holds no row
/// that points at nothing, see `fill_owed`.
pub(crate) fn may_share() -> Result<bool> {
    with_identity(|identity| {
        identity.key.is_some()
            && identity.kept != Kept::Memory
            && identity.owed.is_empty()
            && !identity.owes
    })
}

/// Reads this PC's key while it waits for the credential store, quietly or,
/// with `as_player`, letting the store ask, and signs what this PC owes
/// once it reads. A store that answers without the key lost it, and the PC
/// goes on under a new one. A key held in memory alone goes into the store
/// once it takes it. Returns where the key stands then.
pub fn read_key(db: &Database, as_player: bool) -> Result<KeyState> {
    let call = |work: &dyn Fn() -> Result<Option<secure_storage::Secret>>| {
        if as_player { work() } else { quietly(work) }
    };
    let (current, key, kept, owes) = with_identity(|identity| {
        (
            identity.current.clone(),
            identity.key.clone(),
            identity.kept,
            identity.owes,
        )
    })?;
    match key {
        Some(key) if kept == Kept::Memory => {
            let stored = call(&|| store_seed(&key).map(|()| None));
            match stored {
                Ok(_) => {
                    // The binding first, so no start makes a new key in place
                    // of one others may see once it counts as kept.
                    let found = with_identity(|identity| {
                        let mut binding = identity.binding();
                        binding.kept = Kept::Store;
                        identity.app_dir.clone().map(|dir| (dir, binding))
                    })?;
                    if let Some((dir, binding)) = found {
                        binding::write(&dir, &binding)?;
                    }
                    with_identity(|identity| identity.kept = Kept::Store)?;
                    info!("the credential store keeps this PC's ledger key now");
                }
                Err(error) if as_player && error.kind() != "locked" => return Err(error),
                Err(_) => {}
            }
        }
        Some(key) if owes => settle(db, key)?,
        Some(_) => {}
        None => match call(&|| secure_storage::load_ledger_key(&current)) {
            Ok(saved) => match saved.and_then(|saved| key_from(&saved, Some(&current))) {
                Some(key) => settle(db, key)?,
                None => drop(begin_anew(db, as_player)?),
            },
            Err(error) if as_player && error.kind() != "locked" => return Err(error),
            Err(_) => {}
        },
    }
    key_state()
}

/// Reads the key as the player asked, for a step they started that signs,
/// like a merge, a restore or a correction. Fails while it still waits.
pub(crate) fn read_key_for_player(db: &Database) -> Result<()> {
    if read_key(db, true)? == KeyState::Waiting {
        return Err(key_waits());
    }
    Ok(())
}

/// Reads the key as the player asked while it waits, before the database
/// opens, as a restore at start does. What this PC owes is signed once the
/// database opened, see `settle_at_start`. Fails while it still waits.
pub(crate) fn hold_key_as_player() -> Result<()> {
    if holds_key()? {
        return Ok(());
    }
    let current = with_identity(|identity| identity.current.clone())?;
    let key = secure_storage::load_ledger_key(&current)?
        .and_then(|saved| key_from(&saved, Some(&current)))
        .ok_or_else(key_waits)?;
    with_identity(|identity| {
        identity.key = Some(key);
        identity.owes = true;
    })
}

/// Begins with a new key while the old one waits, as the player chooses
/// when the credential store lost it or will not open any more, or as a
/// store that answers without it says. Nothing that could sign a handover
/// is left, so other devices confirm the new key once.
pub fn begin_anew(db: &Database, as_player: bool) -> Result<KeyState> {
    if holds_key()? {
        return key_state();
    }
    let key = SigningKey::from_bytes(&random_seed()?);
    let stored = if as_player {
        store_seed(&key)
    } else {
        quietly(|| store_seed(&key))
    };
    let app_dir = with_identity(|identity| identity.app_dir.clone())?;
    let kept = match stored {
        Ok(()) => Kept::Store,
        Err(error) if error.kind() == "locked" => {
            warn!(
                "the new ledger key waits in memory until the credential store takes it: {error}"
            );
            Kept::Memory
        }
        Err(error) => {
            warn!("no credential store took the new ledger key, so its file keeps it: {error}");
            Kept::File
        }
    };
    // What the key file held before, to put back should the new key fail.
    let key_file = app_dir
        .as_deref()
        .filter(|_| kept == Kept::File)
        .map(|dir| dir.join(DEVICE_KEY_FILE));
    let file_before = key_file.as_deref().map(read_optional).transpose()?;
    warn!("this PC's ledger goes on under a new key, as the old one does not read");
    let public = public_of(&key);
    // Its ledger begins as the old one's would have, with the pins it owes.
    let old = with_identity(|identity| {
        let old = std::mem::replace(&mut identity.current, public.clone());
        identity.own.insert(old.clone());
        identity.kept = kept;
        identity.owes = true;
        old
    })?;
    // Named next to the database before anything signs with it.
    let named = app_dir.as_deref().map_or(Ok(()), |dir| {
        if let Some(path) = &key_file {
            replace_private(path, &crate::hex::encode(&key.to_bytes()))?;
        }
        list_own_keys(dir, [old.clone(), public.clone()])?;
        try_write_binding()
    });
    if let Err(error) = named.and_then(|()| settle(db, key)) {
        // The old key stays, to read again later. A key file the binding
        // does not name would read as an older Vaultime's at the next start.
        with_identity(|identity| {
            identity.current = old;
            identity.kept = Kept::Store;
        })?;
        write_binding();
        if let (Some(path), Some(before)) = (key_file, file_before) {
            let put_back = match before {
                Some(contents) => replace_private(&path, &contents),
                None => remove_durably(&path),
            };
            if let Err(undone) = put_back {
                warn!("the new key's file stays: {undone}");
            }
        }
        return Err(error);
    }
    key_state()
}

/// Signs what this PC owes with `key` once it reads: the pins of this run
/// at the hashes it held, and, after a run that waited and closed first,
/// the sessions it left to sign late at the state they have now. The key
/// counts as read only once they are in. Every way from a key that waits
/// to one held passes here, also a start that read it as the player, see
/// `settle_at_start`, so a fill that failed is tried again here too, before
/// this PC shares, see `fill_owed`.
fn settle(db: &Database, key: SigningKey) -> Result<()> {
    let taken = RefCell::new(Vec::new());
    let settled = db.with_transaction(|conn| {
        let (owed, left) = with_identity(|identity| {
            // Another read may have put a new key in place meanwhile.
            if public_of(&key) != identity.current {
                return Err(key_waits());
            }
            identity.key = Some(key.clone());
            Ok((std::mem::take(&mut identity.owed), identity.owes))
        })??;
        taken.replace(owed.clone());
        let begun = super::lifecycle::begin_this_key(conn)?;
        for pin in &owed {
            pins::pin_late(conn, pin, true)?;
        }
        let late = if left { pins::pin_left_late(conn)? } else { 0 };
        let pinned = !owed.is_empty() || late > 0;
        if pinned {
            info!(
                "signed {} pins late, {late} of them of sessions left by an earlier run",
                owed.len() + late
            );
        }
        Ok((begun, pinned))
    });
    match settled {
        Ok((begun, pinned)) => {
            // Its entries are in, and a start notes a begun ledger itself.
            if let Err(error) = begun.keep() {
                warn!("the ledger of this PC's key began, which the next start notes: {error}");
            }
            // The pins that went in rank copies of phone play, on every
            // way the key reads: a retry, Unlock or a step of the player.
            if pinned {
                db.ask_look();
            }
            fill_owed(db)
        }
        Err(error) => {
            with_identity(|identity| {
                identity.key = None;
                let mut owed = taken.take();
                owed.append(&mut identity.owed);
                identity.owed = owed;
            })?;
            Err(error)
        }
    }
}

/// Signs at a start what an earlier run that waited for the key left, once
/// this start read it, and gives the rows that point at nothing their
/// stand-ins, before anything is shared. A key that waits signs once it
/// reads, while the fill, which signs nothing, runs now.
pub fn settle_at_start(db: &Database) -> Result<()> {
    let (key, owes) = with_identity(|identity| (identity.key.clone(), identity.owes))?;
    match key {
        Some(key) if owes => settle(db, key),
        _ => fill_owed(db),
    }
}

/// Gives the rows of the library that point at nothing their stand-ins, see
/// `db::dangling`, and lets this PC share only once that went through, so
/// no other device gets such a row from here. A fill that fails leaves
/// `owes` set, also in the binding, which keeps this PC from sharing, see
/// `may_share`, until a later read of the key, as the quiet retries, a step
/// of the player and the next start make, or a backup or merge, see
/// `db::dangling::ensure_none`, gets it through. A key that waits still
/// owes its pins whatever the fill did.
pub(crate) fn fill_owed(db: &Database) -> Result<()> {
    let filled = match crate::db::dangling::fill(db) {
        Ok(_) => true,
        Err(error) => {
            warn!(
                "rows that point at nothing wait for their stand-ins, so this PC shares nothing until a later read of its key or the next start adds them: {error}"
            );
            false
        }
    };
    let changed = with_identity(|identity| {
        let owes = !filled || (identity.key.is_none() && identity.owes);
        std::mem::replace(&mut identity.owes, owes) != owes
    })?;
    if changed {
        write_binding();
    }
    Ok(())
}

/// Makes the PC this test thread acts as wait for its key, which the
/// store keeps, as after a start whose store stayed locked.
#[cfg(test)]
pub(crate) fn let_key_wait() {
    let key = super::identity::signing_key().unwrap();
    secure_storage::store_ledger_key(&public_of(&key), &crate::hex::encode(&key.to_bytes()))
        .unwrap();
    secure_storage::forget_held();
    with_identity(|identity| {
        identity.key = None;
        identity.owes = true;
    })
    .unwrap();
}

/// Makes the PC this test thread acts as keep its key outside the store:
/// in memory alone, as a store that has not taken it yet leaves it, or
/// `in_file`, as on a machine without a store.
#[cfg(test)]
pub(crate) fn keep_key_outside_store(in_file: bool) {
    with_identity(|identity| {
        identity.kept = if in_file { Kept::File } else { Kept::Memory };
    })
    .unwrap();
}

/// Writes the binding as this PC stands now, which a failure leaves to the
/// next change.
fn write_binding() {
    if let Err(error) = try_write_binding() {
        warn!("the key binding is written with the next change: {error}");
    }
}

/// Writes what the binding says of this PC now.
fn try_write_binding() -> Result<()> {
    let found = with_identity(|identity| {
        identity
            .app_dir
            .clone()
            .map(|dir| (dir, identity.binding()))
    })?;
    match found {
        Some((dir, binding)) => binding::write(&dir, &binding),
        None => Ok(()),
    }
}
