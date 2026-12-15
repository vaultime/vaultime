// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::checks::{ledger_state, trust_entries, trusted_by};
use super::identity::{own_keys, this_device};
use super::lifecycle::{Head, backup_head, holds};
use super::pins::{StoredPin, pin_matches, pin_point, pins_vouch_for_time, session_pins};
use super::{ENTRY_PINNED, ENTRY_TRUSTED, NOT_IN_LEDGER};
use super::{append, ledger_error, signed_by};
use crate::constants::STAND_IN_PLATFORM;
use crate::db::models::{Session, SessionEvent};
use crate::error::Result;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// Whose keys a session's pins count from: this PC's own, or a given set,
/// like the keys of the PC a backup came from, to see a session the way that
/// PC sees it.
#[derive(Debug, Clone, Copy)]
pub enum Viewpoint<'a> {
    ThisPc,
    Keys(&'a HashSet<String>),
}

/// `trusted`, the keys this PC trusts for `device`, with the keys they handed
/// over to in the ledgers of `conn`: a sound ledger that begins naming
/// `device`, handed over by a trusted key with a good signature, as after a
/// restore of that PC, and so on along a line of restores.
fn handed_over(
    conn: &Connection,
    device: &str,
    trusted: &HashSet<String>,
) -> Result<HashSet<String>> {
    let state = ledger_state(conn)?;
    let mut keys = trusted.clone();
    loop {
        let more: Vec<String> = state
            .handovers
            .iter()
            .filter(|(new, (old, signature))| {
                !keys.contains(*new)
                    && keys.contains(old)
                    && state.devices.get(*new).is_some_and(|named| named == device)
                    && handover_signed(old, device, new, signature)
            })
            .map(|(new, _)| new.clone())
            .collect();
        if more.is_empty() {
            return Ok(keys);
        }
        keys.extend(more);
    }
}

pub(super) fn handover_signed(old: &str, device: &str, new: &str, signature: &str) -> bool {
    signed_by(
        old,
        &super::identity::handover_message(device, new),
        signature,
    )
}

/// Whether a backup whose ledgers are in `staged` comes after `seen`, the
/// newest entry merged here before of each key of its PC, noted last the one
/// of the key it signs with now. The chain of the key that wrote the backup
/// has to hold the entry of that key, and go past it for a key the PC signed
/// with before, as an install that went on with it after another one took
/// its place does, so an old copy from before a new key stays older. A key
/// with no entry merged yet comes after, like the one a PC gets when it is
/// set up again, which goes on from an older entry of its old key, and
/// whether its sessions count is up to the trust a merge checks.
pub(crate) fn comes_after(staged: &Connection, device: &str, seen: &[Head]) -> Result<bool> {
    let Some(head) = backup_head(staged, device)? else {
        return Ok(false);
    };
    let Some(index) = seen.iter().position(|seen| seen.key == head.key) else {
        return Ok(true);
    };
    let entry = &seen[index];
    let signs_now = index + 1 == seen.len();
    Ok((signs_now || head.sequence > entry.sequence)
        && holds(staged, &entry.key, entry.sequence, &entry.hash)?)
}

/// The keys whose ledgers name `device_id` in their first entry. Anyone can
/// start a ledger that names any PC, so these are claims, not proof.
pub(crate) fn claimed_keys(conn: &Connection, device_id: &str) -> Result<HashSet<String>> {
    Ok(ledger_state(conn)?
        .devices
        .into_iter()
        .filter(|(_, device)| device == device_id)
        .map(|(key, _)| key)
        .collect())
}

/// Whether any of `keys` has a ledger that fails its check.
pub(crate) fn any_broken(conn: &Connection, keys: &HashSet<String>) -> Result<bool> {
    Ok(!ledger_state(conn)?.broken.is_disjoint(keys))
}

/// Whether the newest entry of the backup of `device` in `staged`, the one
/// that PC wrote last, has a ledger that passes its check. Older keys of
/// that PC whose ledgers fail theirs fail only the sessions they vouch for,
/// as after that PC went on under a new key.
pub(crate) fn head_sound(staged: &Connection, device: &str) -> Result<bool> {
    let Some(head) = backup_head(staged, device)? else {
        return Ok(false);
    };
    Ok(!ledger_state(staged)?.broken.contains(&head.key))
}

/// The keys of the ledgers in `staged` that pass their check, name a
/// device other than `this` and count here by `trust`, none of this PC's
/// own: the ledgers a merge takes in byte for byte, so the backups of this
/// PC relay the play of those devices with their own pins. Ledgers of keys
/// nobody here trusts stay out, so a backup cannot fill every device's
/// backups with ledgers that vouch for nothing.
pub(crate) fn relayed_keys(
    staged: &Connection,
    this: &str,
    trust: &Trust,
) -> Result<HashSet<String>> {
    let state = ledger_state(staged)?;
    let own = own_keys()?;
    Ok(state
        .devices
        .into_iter()
        .filter(|(key, device)| {
            device != this
                && !own.contains(key)
                && !state.broken.contains(key)
                && (trust.source_keys.contains(key)
                    || trust
                        .known
                        .get(device)
                        .is_some_and(|keys| keys.contains(key)))
        })
        .map(|(key, _)| key)
        .collect())
}

/// This PC's own keys whose ledgers pass their check, the only ones whose
/// entries it relies on.
fn sound_own_keys(conn: &Connection) -> Result<HashSet<String>> {
    let broken = ledger_state(conn)?.broken;
    Ok(own_keys()?
        .into_iter()
        .filter(|key| !broken.contains(key))
        .collect())
}

/// The keys of another PC that this PC's own ledgers trust.
pub(super) fn trusted_keys(conn: &Connection, device_id: &str) -> Result<HashSet<String>> {
    trusted_by(conn, &own_keys()?, device_id)
}

/// The keys this PC trusts for `device_id`, `None` for a device it has
/// seen without trusting any of its keys, so no newcomer takes its place.
pub(crate) fn known_keys(conn: &Connection, device_id: &str) -> Result<Option<HashSet<String>>> {
    let keys = trusted_keys(conn, device_id)?;
    let unvouched = keys.is_empty() && seen_devices(conn)?.contains(device_id);
    Ok((!unvouched).then_some(keys))
}

/// Every PC this PC's own ledgers trust keys of, with those keys.
pub(super) fn all_trusted(conn: &Connection) -> Result<HashMap<String, HashSet<String>>> {
    let mut trusted: HashMap<String, HashSet<String>> = HashMap::new();
    for (device, key) in trust_entries(conn, &own_keys()?)? {
        trusted.entry(device).or_default().insert(key);
    }
    Ok(trusted)
}

/// The PCs this PC's own ledgers trust keys of, from a merge, a pairing or
/// the code a phone joined by, whose newer backups come in by themselves.
pub(crate) fn trusted_devices(conn: &Connection) -> Result<HashSet<String>> {
    Ok(all_trusted(conn)?.into_keys().collect())
}

/// How many keys of other devices this device trusts, which moves whenever
/// it comes to trust another one.
pub(crate) fn trusted_count(conn: &Connection) -> Result<usize> {
    Ok(all_trusted(conn)?.values().map(HashSet::len).sum())
}

/// The PCs this PC has seen: those with sessions here and those merged.
fn seen_devices(conn: &Connection) -> Result<HashSet<String>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT device_id FROM sessions
             UNION SELECT id FROM devices WHERE merged_at IS NOT NULL",
        )
        .map_err(ledger_error)?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(ledger_error)?;
    rows.collect::<rusqlite::Result<_>>().map_err(ledger_error)
}

/// A PC this PC has seen, as its row: id, platform, app version, name and
/// when it was merged.
pub(super) type SeenPc = (String, String, String, Option<String>, Option<String>);

/// The PCs other than this one that this PC has seen, see `seen_devices`.
pub(crate) fn seen_pcs(conn: &Connection) -> Result<Vec<SeenPc>> {
    let mut stmt = conn
        .prepare(
            "SELECT id, platform, app_version, name, merged_at FROM devices
             WHERE id != ?1
               AND (merged_at IS NOT NULL OR id IN (SELECT device_id FROM sessions))",
        )
        .map_err(ledger_error)?;
    let rows = stmt
        .query_map([this_device()?], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })
        .map_err(ledger_error)?;
    rows.collect::<rusqlite::Result<_>>().map_err(ledger_error)
}

/// Keeps `seen` PCs seen in `conn`, a database that may not know them, as
/// after a restore of an older backup. Rows it has stay as they are, but a
/// PC merged here stays merged, also when the backup is that PC's own, so
/// its sessions are still corrected only there, and a stand-in for a PC
/// known here, see `db::dangling`, takes what is known of it.
pub(crate) fn keep_seen(conn: &Connection, seen: &[SeenPc]) -> Result<()> {
    let now = crate::integrity::now_timestamp();
    for (id, platform, app_version, name, merged_at) in seen {
        conn.execute(
            "INSERT OR IGNORE INTO devices (id, platform, app_version, name, merged_at)
             VALUES (?1, ?2, ?3, ?4, COALESCE(?5, ?6))",
            rusqlite::params![id, platform, app_version, name, merged_at, now],
        )
        .map_err(ledger_error)?;
        conn.execute(
            "UPDATE devices SET platform = ?2, app_version = ?3, name = ?4
             WHERE id = ?1 AND platform = ?5 AND ?2 != ?5",
            rusqlite::params![id, platform, app_version, name, STAND_IN_PLATFORM],
        )
        .map_err(ledger_error)?;
        conn.execute(
            "UPDATE devices SET merged_at = ?2
             WHERE id = ?1 AND merged_at IS NULL AND ?2 IS NOT NULL",
            rusqlite::params![id, merged_at],
        )
        .map_err(ledger_error)?;
    }
    Ok(())
}

/// Whether a backup's PC is taken at its word, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AtItsWord {
    No,
    /// This PC has never seen it.
    NeverSeen,
    /// This PC knew it only from sessions that came through others, and
    /// takes the keys it registered with the cloud.
    KnownThroughOthers,
}

/// Whose pins count for each session of a backup taken in here. A session
/// recorded on this PC counts only with this PC's own keys. One of a PC this
/// PC trusts keys of counts with those keys alone. One of a PC seen without
/// keys of its own, whose sessions came through another PC, counts with the
/// keys of the backup's PC if this PC trusted that one before, as it took
/// the session in after its own check. One of a PC never seen counts with
/// the keys of the backup's PC. The backup's PC counts with the keys its ledgers
/// name only when this PC has never seen it, the way any new PC is taken at
/// its word, or when the player vouches for them. From the cloud, a PC this
/// one knows only through others counts with the keys it registered there,
/// as a PC never seen does. So a backup cannot bring a ledger of its own to
/// vouch for sessions of PCs this PC knows, and one that claims to be this
/// PC counts with this PC's keys alone.
#[derive(Debug, Clone)]
pub(crate) struct Trust {
    pub(super) this: String,
    pub(super) own: HashSet<String>,
    pub(super) source: String,
    pub(super) source_keys: HashSet<String>,
    /// Whether this PC trusted keys of the backup's PC before.
    pub(super) source_trusted: bool,
    /// Whether the backup's PC is taken at its word, as one never seen or,
    /// from the cloud, one known only through others.
    pub(super) at_its_word: AtItsWord,
    /// Whether the player vouched for keys of the backup's PC this PC did
    /// not trust before.
    pub(super) vouches_new_keys: bool,
    pub(super) known: HashMap<String, HashSet<String>>,
    pub(super) seen: HashSet<String>,
}

impl Trust {
    /// The trust for a backup of `source`, from what this PC's ledger in
    /// `local` trusts and the keys the backup's ledgers in `staged` claim.
    /// With `trust_new_keys`, the player vouches that new keys claiming that
    /// PC are its own. Also returns whether the backup holds such new keys.
    /// With `registered`, the keys that PC registered with the cloud server,
    /// a first merge takes only those at their word and treats the others as
    /// new keys, and so does the first direct merge of a PC known only
    /// through others.
    pub(crate) fn new(
        local: &Connection,
        staged: &Connection,
        source: &str,
        trust_new_keys: bool,
        registered: Option<&HashSet<String>>,
    ) -> Result<(Self, bool)> {
        let this = this_device()?;
        let own = own_keys()?;
        let mut known = all_trusted(local)?;
        let seen = seen_devices(local)?;
        // Play of another device a backup relays counts with that device's
        // own pins, under the keys this PC trusts for it and those they
        // handed over to in the backup's copy of its ledgers.
        for (device, keys) in &mut known {
            if *device != source {
                *keys = handed_over(staged, device, keys)?;
            }
        }
        // Only the backup's own PC brings its ledgers along.
        let trusted = match known.get(source) {
            Some(trusted) => handed_over(staged, source, trusted)?,
            None => HashSet::new(),
        };
        let first_merge = source != this && trusted.is_empty() && !seen.contains(source);
        // Seen only in sessions that came through other PCs, never trusted.
        let known_through_others = source != this && trusted.is_empty() && !first_merge;
        let claimed = claimed_keys(staged, source)?;
        // The keys that count, whether new keys wait for the player, and
        // whether the player vouched for new ones.
        let (source_keys, unknown, vouched) = if source == this {
            (own.clone(), false, false)
        } else if first_merge || (known_through_others && registered.is_some()) {
            match registered {
                Some(registered) if !trust_new_keys => {
                    let unknown = !claimed.is_subset(registered);
                    (
                        claimed.intersection(registered).cloned().collect(),
                        unknown,
                        false,
                    )
                }
                Some(registered) => {
                    let vouched = !claimed.is_subset(registered);
                    (claimed, false, vouched)
                }
                None => (claimed, false, false),
            }
        } else {
            // Once the player vouches for them, new keys are not unknown.
            let new = !claimed.is_subset(&trusted);
            let mut keys = trusted.clone();
            if trust_new_keys {
                keys.extend(claimed);
            }
            (keys, new && !trust_new_keys, new && trust_new_keys)
        };
        Ok((
            Self {
                source_trusted: !trusted.is_empty(),
                this,
                own,
                source: source.to_owned(),
                source_keys,
                at_its_word: if first_merge {
                    AtItsWord::NeverSeen
                } else if known_through_others && registered.is_some() {
                    AtItsWord::KnownThroughOthers
                } else {
                    AtItsWord::No
                },
                vouches_new_keys: vouched,
                known,
                seen,
            },
            unknown,
        ))
    }

    /// The keys whose pins count for a session recorded on `device`.
    pub(crate) fn keys_for(&self, device: &str) -> HashSet<String> {
        if device == self.this {
            return self.own.clone();
        }
        if device == self.source {
            return self.source_keys.clone();
        }
        let trusted = self.known.get(device).cloned().unwrap_or_default();
        if !trusted.is_empty() {
            return trusted;
        }
        if !self.seen.contains(device) || self.source_trusted {
            return self.source_keys.clone();
        }
        HashSet::new()
    }

    /// Whether a session of `device` came through the backup's PC from a PC
    /// this one trusts keys of, so only that PC's own pins count for it.
    pub(crate) fn relayed_from_trusted(&self, device: &str) -> bool {
        device != self.this
            && device != self.source
            && self.known.get(device).is_some_and(|keys| !keys.is_empty())
    }

    /// The keys of the backup's PC whose pins count.
    pub(crate) fn source_keys(&self) -> &HashSet<String> {
        &self.source_keys
    }

    /// Whether this PC has never seen the backup's PC, so its ledgers are
    /// taken at their word.
    pub(crate) fn first_merge(&self) -> bool {
        self.at_its_word == AtItsWord::NeverSeen
    }

    /// Whether this PC knew the backup's PC only from sessions that came
    /// through others, so the keys it registered with the cloud are taken at
    /// their word as on a first merge.
    pub(crate) fn takes_registered(&self) -> bool {
        self.at_its_word == AtItsWord::KnownThroughOthers
    }

    /// Whether the player vouched for keys of the backup's PC this PC did
    /// not trust before, which a merge records even with no session to
    /// take in.
    pub(crate) fn vouches_new_keys(&self) -> bool {
        self.vouches_new_keys
    }

    /// Whether keys of the backup's PC count that this PC does not trust
    /// yet, as on a first merge or after a handover, which a merge the
    /// player starts records even with no session to take in.
    pub(crate) fn adds_keys(&self) -> bool {
        let trusted = self.known.get(&self.source);
        self.source != self.this
            && self
                .source_keys
                .iter()
                .any(|key| trusted.is_none_or(|trusted| !trusted.contains(key)))
    }

    /// Records the trust in `conn`'s ledger: the backup's PC's keys, and on a
    /// restore, everything this PC trusted before, which the restored ledger
    /// may not hold.
    pub(crate) fn record(&self, conn: &Connection, carry_known: bool) -> Result<()> {
        if !self.source_keys.is_empty() && self.source != self.this {
            trust_keys(conn, &self.source, &self.source_keys)?;
        }
        if carry_known {
            let mut devices: Vec<&String> = self.known.keys().collect();
            devices.sort();
            for device in devices {
                trust_keys(conn, device, &self.known[device])?;
            }
        }
        Ok(())
    }
}

/// The pins this PC's own keys hold in `conn` in ledgers that pass their
/// check, by session, so a restore can tell which sessions of a backup this
/// PC vouched for before.
pub(crate) fn own_pins(conn: &Connection) -> Result<HashMap<String, Vec<StoredPin>>> {
    let mine = sound_own_keys(conn)?;
    let mut stmt = conn
        .prepare(
            "SELECT key_id, session_id, entry_type, payload_json FROM ledger_entries
             WHERE session_id IS NOT NULL
               AND entry_type IN ('pinned', 'pinned_late', 'carried', 'adopted')",
        )
        .map_err(ledger_error)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .map_err(ledger_error)?;
    let mut pins: HashMap<String, Vec<StoredPin>> = HashMap::new();
    for row in rows {
        let (key, session, entry_type, payload) = row.map_err(ledger_error)?;
        if mine.contains(&key) {
            pins.entry(session)
                .or_default()
                .push((key, entry_type, payload));
        }
    }
    Ok(pins)
}

/// Records in this PC's ledger that it trusts `keys` as keys of `device_id`,
/// skipping the ones it trusts already.
pub(crate) fn trust_keys(conn: &Connection, device_id: &str, keys: &HashSet<String>) -> Result<()> {
    let known = trusted_keys(conn, device_id)?;
    let mut new: Vec<&String> = keys.difference(&known).collect();
    new.sort();
    for key in new {
        append(
            conn,
            ENTRY_TRUSTED,
            None,
            &json!({ "device_id": device_id, "key_id": key }),
        )?;
    }
    Ok(())
}

/// The keys whose pins tell whether a session `device_id` recorded changed
/// since it was pinned: this PC's own and those it trusts for that device,
/// with the keys they handed over to, see `handed_over`.
pub(crate) fn keys_that_pin(conn: &Connection, device_id: &str) -> Result<HashSet<String>> {
    let mut keys = handed_over(conn, device_id, &trusted_keys(conn, device_id)?)?;
    keys.extend(own_keys()?);
    Ok(keys)
}

/// Whether one of `keys` pinned the session `session_id`, whether that pin
/// matches or not.
pub(crate) fn pinned_by(
    conn: &Connection,
    session_id: &str,
    keys: &HashSet<String>,
) -> Result<bool> {
    Ok(session_pins(conn, session_id)?
        .iter()
        .any(|(key, _, _)| keys.contains(key)))
}

/// Why a session's chain disagrees with the ledgers, if it does, seen from
/// `viewpoint`. Only the pins of its keys count: each must match the chain,
/// one must cover the session from its start or from when it was carried or
/// taken in, a closed session's time must lie in a pinned part of its chain,
/// and its time may run at most one pin interval past its newest pinned
/// checkpoint. `events` are in order and checked. Seen from this PC, the
/// pins it owes while its key waits count as written by the key that
/// reads, also after a break of its ledger, and a session it
/// recorded then, which it signs once the key reads, lacks none.
pub(crate) fn session_problem(
    conn: &Connection,
    session: &Session,
    events: &[SessionEvent],
    timing_events: &[&str],
    viewpoint: Viewpoint,
) -> Result<Option<&'static str>> {
    let problem = pins_problem(conn, session, events, timing_events, viewpoint)?;
    if matches!(problem, Some(NOT_IN_LEDGER | "unpinned_time_too_long"))
        && matches!(viewpoint, Viewpoint::ThisPc)
        && super::waiting::waits_for_key(session, events)?
    {
        return Ok(None);
    }
    Ok(problem)
}

fn pins_problem(
    conn: &Connection,
    session: &Session,
    events: &[SessionEvent],
    timing_events: &[&str],
    viewpoint: Viewpoint,
) -> Result<Option<&'static str>> {
    let pins = session_pins(conn, &session.id)?;
    // They go on the ledger of the key that reads, which begins anew where
    // a ledger that fails its check let the key wait.
    let owed = match viewpoint {
        Viewpoint::ThisPc => super::waiting::owed_pins(&session.id)?,
        Viewpoint::Keys(_) => Vec::new(),
    };
    if pins.is_empty() && owed.is_empty() {
        return Ok(Some(NOT_IN_LEDGER));
    }
    let state = ledger_state(conn)?;
    let own;
    let counted = match viewpoint {
        Viewpoint::ThisPc => {
            own = own_keys()?;
            &own
        }
        Viewpoint::Keys(keys) => keys,
    };
    let mut counted_pins: Vec<StoredPin> = pins
        .into_iter()
        .filter(|(key, _, _)| counted.contains(key))
        .collect();
    let owed_from = counted_pins.len();
    counted_pins.extend(owed.into_iter().filter(|(key, _, _)| counted.contains(key)));
    let mut covered_from_start = false;
    let mut newest_pinned = 0;
    for (index, (key_id, entry_type, payload_json)) in counted_pins.iter().enumerate() {
        if index < owed_from && state.broken.contains(key_id) {
            return Ok(Some("ledger_broken"));
        }
        let payload: Value = serde_json::from_str(payload_json).unwrap_or(Value::Null);
        let Some((sequence, hash)) = pin_point(&payload) else {
            return Ok(Some("ledger_mismatch"));
        };
        if !pin_matches(events, sequence, hash) {
            return Ok(Some("ledger_mismatch"));
        }
        covered_from_start |= sequence == 1 || entry_type != ENTRY_PINNED;
        newest_pinned = newest_pinned.max(sequence);
    }
    if !covered_from_start {
        return Ok(Some(NOT_IN_LEDGER));
    }
    if session.ended_at_wall.is_some() {
        let newest_timing = events
            .iter()
            .rev()
            .find(|event| timing_events.contains(&event.event_type.as_str()));
        if newest_timing.is_some_and(|event| event.sequence > newest_pinned) {
            return Ok(Some(NOT_IN_LEDGER));
        }
    }
    // Time past the newest pinned checkpoint counts up to one interval,
    // also when a recovery or a correction restates it later.
    let counters = [session.runtime_ms, session.active_ms, session.idle_ms];
    if !pins_vouch_for_time(&counted_pins, events, counters) {
        return Ok(Some("unpinned_time_too_long"));
    }
    Ok(None)
}
