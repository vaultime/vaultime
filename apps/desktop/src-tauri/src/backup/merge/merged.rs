// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! What this device keeps of the backups of other devices it merged: the
//! backup each way brought last, the newest entry of each key's ledger a
//! merged backup held, and apart from that the newest ones the cloud gave.
//! By key, as a device that was set up again signs with a new key, which
//! goes on from an older entry of its old key's ledger. Also the sessions
//! an automatic merge left out for their own device's backup, those a
//! restore brought back open on their device, and when the newest backup
//! merged of it was made, which Home shows and nothing decides by.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use chrono::{DateTime, Utc};

use log::warn;
use rusqlite::{Connection, OptionalExtension};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{Plan, Via, instant};
use crate::backup::LocalBackupManifest;
use crate::constants::{MERGED_BACKUPS_SETTING, MERGED_HEADS_SETTING};
use crate::db::connection::Database;
use crate::db::repo::settings;
use crate::error::VaultimeError;
use crate::integrity::ledger::Head;
use crate::tracking::usage::copies::left_by_a_restore;

/// The backups of another device this device merged.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Merged {
    /// The cloud backup merged last, by the server's id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cloud: Option<String>,
    /// The sync folder backup merged last.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) folder: Option<String>,
    /// The backup merged last that it handed over as a paired device.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) paired: Option<String>,
    /// The newest entry of each of its keys' ledgers a merged backup held,
    /// by any way, the one of the key it signs with now last.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) heads: Vec<Head>,
    /// The sessions of other devices its backups brought that an automatic
    /// merge left out for their own device's backup, with until when each
    /// waits on this device's clock.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) waiting: BTreeMap<String, String>,
    /// The open sessions of a phone's usage read that a restore brought back
    /// on their device, its own and those of the devices whose ledgers its
    /// backups relay, as those ledgers show. Their device never ends them,
    /// so the set only grows, see `usage::copies::left_by_a_restore`.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) left_open: BTreeSet<String>,
    /// When the newest backup merged of it was made, by its own clock, so
    /// Home says up to when its play is here. Only shown, as a clock may
    /// run ahead or behind, while what is newer goes by the ids and the
    /// ledgers above, see `made_after`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) made_at: Option<String>,
    /// What a newer Vaultime notes beside these, kept as it is.
    #[serde(flatten)]
    pub(crate) newer: serde_json::Map<String, serde_json::Value>,
}

impl Merged {
    /// Whether backup `id` of the way that brought backup `merged` last,
    /// whose ledger ends at `head`, may bring what no merge here brought yet:
    /// another backup than that one, whose ledger does not end before the
    /// entry of its key merged here, whichever way that came. One that ends
    /// at that entry may still bring notes or statuses changed since, which
    /// add no ledger entry.
    fn newer(merged: Option<&str>, heads: &[Head], id: &str, head: Option<&Head>) -> bool {
        if merged == Some(id) {
            return false;
        }
        let merged = head.and_then(|listed| of_key(heads, &listed.key));
        match (head, merged) {
            (Some(listed), Some(merged)) => listed.sequence >= merged.sequence,
            _ => true,
        }
    }

    /// `newer` for a cloud backup, whose ledger the listing names.
    pub(crate) fn newer_in_cloud(&self, id: &str, head: Option<&Head>) -> bool {
        Self::newer(self.cloud.as_deref(), &self.heads, id, head)
    }

    /// `newer` for a backup in the sync folder, whose ledger its manifest
    /// names.
    pub(crate) fn newer_in_folder(&self, id: &str, head: Option<&Head>) -> bool {
        Self::newer(self.folder.as_deref(), &self.heads, id, head)
    }
}

/// The entry of `key` among `heads`.
fn of_key<'a>(heads: &'a [Head], key: &str) -> Option<&'a Head> {
    heads.iter().find(|head| head.key == key)
}

/// `heads` with each entry of `held` that goes past the one of its key
/// there, and the entry of `signs_with` last, as the key the device signs
/// with now.
fn note(heads: &mut Vec<Head>, held: &[Head], signs_with: &str) {
    for entry in held {
        match heads.iter_mut().find(|known| known.key == entry.key) {
            Some(known) if known.sequence >= entry.sequence => {}
            Some(known) => *known = entry.clone(),
            None => heads.push(entry.clone()),
        }
    }
    if let Some(index) = heads.iter().position(|known| known.key == signs_with) {
        let now = heads.remove(index);
        heads.push(now);
    }
}

/// Shown when the record of what this device merged of another one does not
/// read, which only a change outside Vaultime leaves.
const UNREADABLE: &str = concat!(
    "Vaultime's record of the backups it merged from this ",
    any_device!(),
    " does not read, as its database was changed outside Vaultime. So it cannot tell whether this backup is older than one merged before, which could bring back play removed on that ",
    any_device!(),
    ". Restore a backup of this ",
    device!(),
    " made before the change, and its record comes back with it."
);

/// The map stored under `key` in `conn`, each device's entry as it is. A
/// failed read is an error, and so is a map that does not read, as an empty
/// one would let in an older backup of every device.
fn stored_map(conn: &Connection, key: &str) -> crate::error::Result<Map<String, Value>> {
    let stored: Option<String> = conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
            row.get(0)
        })
        .optional()?;
    match stored.as_deref() {
        None | Some("") => Ok(Map::new()),
        Some(stored) => serde_json::from_str(stored).map_err(|error| {
            warn!("could not read {key}: {error}");
            VaultimeError::Refused(UNREADABLE.into())
        }),
    }
}

/// The entry of `device` in `map`, the default when it has none. One that
/// does not read is an error, so it costs only merges of its own device.
fn entry_of<T: DeserializeOwned + Default>(
    map: &Map<String, Value>,
    key: &str,
    device: &str,
) -> crate::error::Result<T> {
    map.get(device).map_or_else(
        || Ok(T::default()),
        |entry| {
            serde_json::from_value(entry.clone()).map_err(|error| {
                warn!("could not read the entry of {device} in {key}: {error}");
                VaultimeError::Refused(UNREADABLE.into())
            })
        },
    )
}

/// Each entry of `map` that reads, by device. One that does not read is
/// logged and left out, for lists that only point the way: a merge of its
/// device reads it again with `entry_of` and stops.
fn each_entry<T: DeserializeOwned>(map: Map<String, Value>, key: &str) -> HashMap<String, T> {
    map.into_iter()
        .filter_map(|(device, entry)| match serde_json::from_value(entry) {
            Ok(read) => Some((device, read)),
            Err(error) => {
                warn!("could not read the entry of {device} in {key}: {error}");
                None
            }
        })
        .collect()
}

/// Stores `value` as the entry of `device` in the map under `key`, the
/// entries of other devices left exactly as they were.
fn store_entry<T: Serialize>(
    conn: &Connection,
    key: &str,
    device: &str,
    value: &T,
) -> crate::error::Result<()> {
    let mut map = stored_map(conn, key)?;
    let entry = serde_json::to_value(value)
        .map_err(|error| VaultimeError::Backup(format!("could not note {key}: {error}")))?;
    map.insert(device.to_owned(), entry);
    let stored = serde_json::to_string(&map)
        .map_err(|error| VaultimeError::Backup(format!("could not note {key}: {error}")))?;
    settings::put_setting(conn, key, &stored)
}

/// The cloud's entries of a device as stored, or the one entry a build
/// before 0.8 noted.
#[derive(Deserialize)]
#[serde(untagged)]
enum StoredHeads {
    Keys(Vec<Head>),
    One(Head),
}

/// A record as stored, or when the backup merged last was made, as Vaultime
/// 0.7 kept it, which leaves the next backup of each way to a look inside
/// and is shown as the time of that backup.
#[derive(Deserialize)]
#[serde(untagged)]
enum Stored {
    Record(Merged),
    Made(String),
}

impl Default for Stored {
    fn default() -> Self {
        Self::Record(Merged::default())
    }
}

impl From<Stored> for Merged {
    fn from(stored: Stored) -> Self {
        match stored {
            Stored::Record(record) => record,
            Stored::Made(made_at) => Self {
                made_at: Some(made_at),
                ..Self::default()
            },
        }
    }
}

impl Default for StoredHeads {
    fn default() -> Self {
        Self::Keys(Vec::new())
    }
}

impl From<StoredHeads> for Vec<Head> {
    fn from(stored: StoredHeads) -> Self {
        match stored {
            StoredHeads::Keys(heads) => heads,
            StoredHeads::One(head) => vec![head],
        }
    }
}

/// What this device merged of each other device whose record reads, by
/// device, to show and to pick what to look at, none when the whole record
/// does not read, so the lists still show and lead to a restore. A merge
/// reads its device's record again with `merged_of`, which stops then.
pub(crate) fn merged(db: &Database) -> crate::error::Result<HashMap<String, Merged>> {
    db.with_conn(merged_in)
}

/// `merged` on `conn`, as in a transaction of the caller.
fn merged_in(conn: &Connection) -> crate::error::Result<HashMap<String, Merged>> {
    let map = match stored_map(conn, MERGED_BACKUPS_SETTING) {
        Err(VaultimeError::Refused(_)) => Map::new(),
        read => read?,
    };
    Ok(records(each_entry(map, MERGED_BACKUPS_SETTING)))
}

fn records(stored: HashMap<String, Stored>) -> HashMap<String, Merged> {
    stored
        .into_iter()
        .map(|(device, stored)| (device, stored.into()))
        .collect()
}

/// What this device merged of `device`. A record that does not read is an
/// error, as merging on without it could let an older backup in.
pub(crate) fn merged_of(conn: &Connection, device: &str) -> crate::error::Result<Merged> {
    let map = stored_map(conn, MERGED_BACKUPS_SETTING)?;
    Ok(entry_of::<Stored>(&map, MERGED_BACKUPS_SETTING, device)?.into())
}

/// The newest entry of each key's ledger the cloud backups of `device`
/// merged here held, with the same care as `merged_of`.
pub(crate) fn merged_heads_of(conn: &Connection, device: &str) -> crate::error::Result<Vec<Head>> {
    let map = stored_map(conn, MERGED_HEADS_SETTING)?;
    Ok(entry_of::<StoredHeads>(&map, MERGED_HEADS_SETTING, device)?.into())
}

/// When the newest backup merged here of another device was made, by its
/// own clock, which Home shows as up to when its play is here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct SharedPlay {
    pub device_id: String,
    pub made_at: String,
}

/// `SharedPlay` of each device but `this` whose record notes when a backup
/// merged of it was made, by device. None when the whole record does not
/// read, as `merged` reads it.
pub(crate) fn shared_play(db: &Database, this: &str) -> crate::error::Result<Vec<SharedPlay>> {
    let mut shared: Vec<SharedPlay> = merged(db)?
        .into_iter()
        .filter(|(device, _)| device != this)
        .filter_map(|(device_id, record)| {
            Some(SharedPlay {
                device_id,
                made_at: record.made_at?,
            })
        })
        .collect();
    shared.sort_by(|a, b| a.device_id.cmp(&b.device_id));
    Ok(shared)
}

/// The sessions of a phone's usage read that a restore brought back open
/// on their device, as the merged backups told, see `Merged::left_open`.
/// A record that does not read tells none, as `merged` reads them.
pub(crate) fn left_open_elsewhere(conn: &Connection) -> crate::error::Result<HashSet<String>> {
    Ok(merged_in(conn)?
        .into_values()
        .flat_map(|record| record.left_open)
        .collect())
}

/// Every device's entries the cloud backups merged here held, for tests.
#[cfg(test)]
pub(super) fn merged_heads(db: &Database) -> HashMap<String, Vec<Head>> {
    let map = db
        .with_conn(|conn| stored_map(conn, MERGED_HEADS_SETTING))
        .unwrap();
    heads_of(each_entry(map, MERGED_HEADS_SETTING))
}

fn heads_of(stored: HashMap<String, StoredHeads>) -> HashMap<String, Vec<Head>> {
    stored
        .into_iter()
        .map(|(device, stored)| (device, stored.into()))
        .collect()
}

/// What this device merged before a restore, see `after_restore`.
pub(crate) struct BeforeRestore {
    records: HashMap<String, Merged>,
    from_cloud: HashMap<String, Vec<Head>>,
}

impl BeforeRestore {
    /// A failed read stops the restore, as it would leave the restored
    /// records alone. A record that does not read, changed outside
    /// Vaultime, leaves the restored library's record of its device, which
    /// is how such a record comes back, see `UNREADABLE`.
    pub(crate) fn of(db: &Database) -> crate::error::Result<Self> {
        let read = |key: &str| {
            db.with_conn(|conn| match stored_map(conn, key) {
                Err(VaultimeError::Refused(_)) => Ok(Map::new()),
                read => read,
            })
        };
        Ok(Self {
            records: records(each_entry(
                read(MERGED_BACKUPS_SETTING)?,
                MERGED_BACKUPS_SETTING,
            )),
            from_cloud: heads_of(each_entry(
                read(MERGED_HEADS_SETTING)?,
                MERGED_HEADS_SETTING,
            )),
        })
    }
}

/// The backup a restore takes the library from: its device, its id and the
/// newest entry of each of that device's keys it holds that counted for the
/// restore, the one the backup was written with last.
pub(crate) struct Restored<'a> {
    pub(crate) device: &'a str,
    pub(crate) backup_id: &'a str,
    /// When the backup was made, by its device's clock.
    pub(crate) made_at: &'a str,
    /// The server's id of the backup, when it came from the cloud.
    pub(crate) cloud: Option<&'a str>,
    pub(crate) entries: &'a [Head],
    pub(crate) head: Option<&'a Head>,
}

/// Makes the records of a restored library, in `staged` before it takes the
/// place of this one, say what that library merged: the backups each way
/// brought last as the backup has them, and the backup's own device merged
/// as far as the backup goes, so its newer backups bring what it lacks and
/// nothing comes twice. The newest entries of each device's keys stay as far
/// as either side saw them, as an older copy of a device stays older after a
/// restore too. Sessions left out to wait start their wait again at the next
/// merge, on this device's clock.
pub(crate) fn after_restore(
    staged: &Connection,
    before: BeforeRestore,
    restored: &Restored<'_>,
    this: &str,
) -> crate::error::Result<()> {
    // A restored record that does not read leaves this device's own.
    let stored = |key: &str| match stored_map(staged, key) {
        Err(VaultimeError::Refused(_)) => Ok(Map::new()),
        read => read,
    };
    let mut records = records(each_entry(
        stored(MERGED_BACKUPS_SETTING)?,
        MERGED_BACKUPS_SETTING,
    ));
    for (device, mine) in before.records {
        let record = records.entry(device).or_default();
        record.heads = joined(mine.heads, &record.heads);
        // A restore brought those sessions back for good on their device.
        record.left_open.extend(mine.left_open);
    }
    if restored.device != this
        && let Some(head) = restored.head
    {
        let record = records.entry(restored.device.to_owned()).or_default();
        record.heads = with_restored(
            std::mem::take(&mut record.heads),
            restored.entries,
            &head.key,
        );
        let keys = restored
            .entries
            .iter()
            .map(|entry| entry.key.clone())
            .collect();
        record
            .left_open
            .extend(left_by_a_restore(staged, restored.device, &keys)?);
        record.folder = Some(restored.backup_id.to_owned());
        record.paired = Some(restored.backup_id.to_owned());
        // The library is that backup's now, whatever came here before.
        record.made_at = Some(restored.made_at.to_owned());
        if let Some(cloud) = restored.cloud {
            record.cloud = Some(cloud.to_owned());
        }
    }
    for record in records.values_mut() {
        record.waiting.clear();
    }
    let mut from_cloud = heads_of(each_entry(
        stored(MERGED_HEADS_SETTING)?,
        MERGED_HEADS_SETTING,
    ));
    for (device, mine) in before.from_cloud {
        let heads = from_cloud.entry(device).or_default();
        *heads = joined(mine, heads);
    }
    for (key, value) in [
        (MERGED_BACKUPS_SETTING, serde_json::to_string(&records)),
        (MERGED_HEADS_SETTING, serde_json::to_string(&from_cloud)),
    ] {
        let value = value.map_err(|error| {
            crate::error::VaultimeError::Backup(format!("could not note {key}: {error}"))
        })?;
        settings::put_setting(staged, key, &value)?;
    }
    Ok(())
}

/// `heads` with the entries a restored backup holds of its device's keys,
/// written with `head_key` last. A key this device saw the device go on from
/// stays behind the one it went on with.
fn with_restored(heads: Vec<Head>, entries: &[Head], head_key: &str) -> Vec<Head> {
    let mut restored = Vec::new();
    note(&mut restored, entries, head_key);
    joined(heads, &restored)
}

/// Two notes of the newest entry of each key of one device as one: the
/// newer entry of each key, and last the key it signs with in the note
/// that knows the other's too, else in `mine`.
fn joined(mine: Vec<Head>, theirs: &[Head]) -> Vec<Head> {
    let knows = |heads: &[Head], key: &str| {
        heads
            .split_last()
            .is_some_and(|(_, before)| before.iter().any(|head| head.key == key))
    };
    let signs_with = match (mine.last(), theirs.last()) {
        (Some(ours), Some(other)) if knows(theirs, &ours.key) => other.key.clone(),
        (Some(ours), _) => ours.key.clone(),
        (None, Some(other)) => other.key.clone(),
        (None, None) => return mine,
    };
    let mut heads = mine;
    note(&mut heads, theirs, &signs_with);
    heads
}

/// Notes that the backup of `manifest` that `plan` merged came `via` that
/// way, and the newest entry it holds of each key that counted for it, the
/// key that wrote it last: for every way, so no older copy comes in later,
/// and from the cloud apart, so the server cannot hand out an older one,
/// also of an earlier key. Only keys that counted for the merge become the
/// reference, so a key nobody vouched for never makes the device's own
/// later backups look older. In the transaction that copies what the merge
/// brings, so the two are stored together or not at all.
pub(super) fn remember(
    conn: &Connection,
    plan: &Plan,
    via: &Via,
    manifest: &LocalBackupManifest,
) -> crate::error::Result<()> {
    let device = &plan.preview.device_id;
    let backup_id = &manifest.backup_id;
    let head = plan
        .head
        .as_ref()
        .filter(|head| plan.trust.source_keys().contains(&head.key));
    let mut record = merged_of(conn, device)?;
    match via {
        Via::File => {}
        // A backup that left sessions out is looked at again.
        _ if !plan.left_out.is_empty() => {}
        Via::Folder => record.folder = Some(backup_id.to_owned()),
        Via::Paired => record.paired = Some(backup_id.to_owned()),
        Via::Cloud(cloud) => record.cloud = Some(cloud.backup_id.to_owned()),
    }
    record.waiting.clone_from(&plan.left_out);
    record.left_open.extend(plan.left_open.iter().cloned());
    let further = head.is_some_and(|head| {
        of_key(&record.heads, &head.key).is_none_or(|known| head.sequence > known.sequence)
    });
    record.made_at = made_after(record.made_at.take(), &manifest.created_at, further);
    if let Some(head) = head {
        note(&mut record.heads, &plan.key_entries, &head.key);
    }
    store_entry(conn, MERGED_BACKUPS_SETTING, device, &record)?;
    if let (Via::Cloud(_), Some(head)) = (via, head) {
        let mut heads = merged_heads_of(conn, device)?;
        note(&mut heads, &plan.key_entries, &head.key);
        store_entry(conn, MERGED_HEADS_SETTING, device, &heads)?;
    }
    Ok(())
}

/// When the newest backup merged of a device was made, noted as `known`,
/// once one made at `made` came in: that one's time when its ledger went
/// further than any merged here before, as it then holds all their play,
/// even where the clock that named the one before ran ahead. Else the later
/// of the two, as a backup that ends where the ledger stood may still hold
/// checkpoints written after it, and one that merged nothing new leaves
/// what is here as it was. A time that does not read gives way.
fn made_after(known: Option<String>, made: &str, further: bool) -> Option<String> {
    let keeps = |known: &str| {
        !further
            && instant(known).is_some_and(|known| instant(made).is_none_or(|made| known > made))
    };
    match known {
        Some(known) if keeps(&known) => Some(known),
        _ => Some(made.to_owned()),
    }
}

/// Notes the sessions the automatic merge `plan` is for leaves out for their
/// own device's backup, so their wait goes on from when it began.
pub(super) fn note_left_out(db: &Database, plan: &Plan) -> crate::error::Result<()> {
    let device = &plan.preview.device_id;
    // The library shows nothing of it.
    Database::live_writes(|| {
        db.with_transaction(|conn| {
            let mut record = merged_of(conn, device)?;
            if record.waiting == plan.left_out {
                return Ok(());
            }
            record.waiting.clone_from(&plan.left_out);
            store_entry(conn, MERGED_BACKUPS_SETTING, device, &record)
        })
    })
}

/// The time the first session an automatic merge left out of a backup of
/// `device` stops waiting. None also when the record does not read, as the
/// next merge of that device stops on it anyway.
pub(crate) fn waits_until(db: &Database, device: &str) -> Option<DateTime<Utc>> {
    db.with_conn(|conn| merged_of(conn, device))
        .ok()?
        .waiting
        .values()
        .filter_map(|until| instant(until))
        .min()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(key: &str, sequence: i64) -> Head {
        Head {
            key: key.into(),
            sequence,
            hash: format!("{key}{sequence}"),
        }
    }

    #[test]
    fn old_record_reads_as_time() {
        // A record that Vaultime 0.7 stored, which held only the time.
        let stored = r#"{"laptop":"2026-11-20T10:00:00Z","phone":{"cloud":"b1"}}"#;
        let read: HashMap<String, Stored> = serde_json::from_str(stored).unwrap();
        assert!(matches!(&read["laptop"], Stored::Made(_)));
        assert!(
            matches!(&read["phone"], Stored::Record(record) if record.cloud.as_deref() == Some("b1"))
        );
        let records = records(read);
        assert_eq!(
            records["laptop"].made_at.as_deref(),
            Some("2026-11-20T10:00:00Z")
        );
        assert_eq!(records["laptop"].cloud, None);
    }

    #[test]
    fn made_at_follows_ledger_first() {
        let noted = Some("2026-12-11T16:00:00Z".to_owned());
        let earlier = "2026-12-11T09:00:00Z";
        let later = "2026-12-11T17:00:00Z";
        // A ledger that went further brings its time, also an earlier one,
        // as the clock behind the noted one ran ahead.
        assert_eq!(
            made_after(noted.clone(), earlier, true).as_deref(),
            Some(earlier)
        );
        // As far as before, the later stays.
        assert_eq!(made_after(noted.clone(), earlier, false), noted);
        assert_eq!(
            made_after(noted.clone(), later, false).as_deref(),
            Some(later)
        );
        assert_eq!(made_after(None, earlier, false).as_deref(), Some(earlier));
        let unread = Some("not a time".to_owned());
        assert_eq!(made_after(unread, earlier, false).as_deref(), Some(earlier));
    }

    #[test]
    fn newer_by_id_and_ledger() {
        // A cloud backup's clock never makes it newer.
        let record = Merged {
            cloud: Some("b1".into()),
            heads: vec![head("k0", 30), head("k1", 9)],
            ..Merged::default()
        };
        assert!(!record.newer_in_cloud("b1", Some(&head("k1", 12))));
        // Another way merged as far already, though the same entry may come
        // with changed notes.
        assert!(record.newer_in_cloud("b2", Some(&head("k1", 9))));
        assert!(!record.newer_in_cloud("b2", Some(&head("k1", 5))));
        assert!(record.newer_in_cloud("b2", Some(&head("k1", 10))));
        // A new key, or a listing without the ledger, needs a look inside.
        assert!(record.newer_in_cloud("b2", Some(&head("k2", 1))));
        assert!(!record.newer_in_cloud("b2", Some(&head("k0", 29))));
        assert!(record.newer_in_cloud("b2", None));
        assert!(Merged::default().newer_in_cloud("b1", Some(&head("k1", 1))));
    }

    #[test]
    fn cloud_keeps_entry_per_key() {
        // It also reads the single entry a record noted before.
        let stored = r#"{"laptop":{"key":"k1","sequence":4,"hash":"h"},"phone":[]}"#;
        let read: HashMap<String, StoredHeads> = serde_json::from_str(stored).unwrap();
        assert!(matches!(&read["laptop"], StoredHeads::One(head) if head.sequence == 4));
        let mut heads = vec![head("k1", 4), head("k2", 2), head("k3", 9)];
        note(
            &mut heads,
            &[head("k1", 6), head("k2", 1), head("k0", 3)],
            "k1",
        );
        assert_eq!(
            heads,
            [head("k2", 2), head("k3", 9), head("k0", 3), head("k1", 6)]
        );
    }

    #[test]
    fn joined_notes_keep_newer_entries() {
        // Two notes of a device join with the device's newest key last.
        // This side saw the device go on to a new key, the other did not.
        let mine = vec![head("k1", 9), head("k2", 3)];
        assert_eq!(
            joined(mine.clone(), &[head("k1", 5)]),
            [head("k1", 9), head("k2", 3)]
        );
        // The other side saw it, and further.
        assert_eq!(
            joined(vec![head("k1", 5)], &mine),
            [head("k1", 9), head("k2", 3)]
        );
        assert_eq!(joined(Vec::new(), &mine), mine);
        assert_eq!(joined(mine.clone(), &[]), mine);
    }

    #[test]
    fn restored_old_key_never_last() {
        // A restored backup of a key that the device used before.
        // This device saw the device go on to a new key without a handover,
        // then restores an older backup of the earlier one.
        let seen = vec![head("k1", 25), head("k2", 5)];
        assert_eq!(
            with_restored(seen.clone(), &[head("k1", 20)], "k1"),
            [head("k1", 25), head("k2", 5)]
        );
        // A backup that goes further with the new key moves its entry on.
        assert_eq!(
            with_restored(seen, &[head("k1", 25), head("k2", 9)], "k2"),
            [head("k1", 25), head("k2", 9)]
        );
        assert_eq!(
            with_restored(Vec::new(), &[head("k2", 3), head("k1", 7)], "k2"),
            [head("k1", 7), head("k2", 3)]
        );
    }

    #[test]
    fn newer_fields_stay_in_record() {
        // The fields come from a newer Vaultime.
        let stored = r#"{"cloud":"b1","later":{"kept":true}}"#;
        let record: Merged = serde_json::from_str(stored).unwrap();
        assert_eq!(record.cloud.as_deref(), Some("b1"));
        let again: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&record).unwrap()).unwrap();
        assert_eq!(
            again,
            serde_json::from_str::<serde_json::Value>(stored).unwrap()
        );
    }

    fn refused(read: crate::error::Result<impl std::fmt::Debug>) -> bool {
        matches!(read, Err(VaultimeError::Refused(message)) if message == UNREADABLE)
    }

    #[test]
    fn unreadable_entry_stops_own_device() {
        let db = crate::playtime::testing::database();
        let stored =
            r#"{"laptop":{"cloud":"b1"},"phone":{"cloud":7},"deck":"2026-11-20T10:00:00Z"}"#;
        settings::set_setting(&db, MERGED_BACKUPS_SETTING, stored).unwrap();
        let read = merged(&db).unwrap();
        assert_eq!(read["laptop"].cloud.as_deref(), Some("b1"));
        assert!(!read.contains_key("phone"));
        assert!(read.contains_key("deck"));
        let of = |device: &str| db.with_conn(|conn| merged_of(conn, device));
        assert_eq!(of("laptop").unwrap().cloud.as_deref(), Some("b1"));
        assert_eq!(of("tablet").unwrap(), Merged::default());
        assert!(refused(of("phone")));
        let heads = r#"{"laptop":[{"key":"k1","sequence":4,"hash":"h"}],"phone":"broken"}"#;
        settings::set_setting(&db, MERGED_HEADS_SETTING, heads).unwrap();
        let heads_of = |device: &str| db.with_conn(|conn| merged_heads_of(conn, device));
        assert_eq!(heads_of("laptop").unwrap().len(), 1);
        assert!(refused(heads_of("phone")));

        // A note of one device leaves the others exactly as they were.
        db.with_transaction(|conn| {
            let mut laptop = merged_of(conn, "laptop")?;
            laptop.folder = Some("f1".into());
            store_entry(conn, MERGED_BACKUPS_SETTING, "laptop", &laptop)
        })
        .unwrap();
        assert_eq!(of("laptop").unwrap().folder.as_deref(), Some("f1"));
        assert!(refused(of("phone")));
        assert!(of("deck").is_ok());
    }

    #[test]
    fn unreadable_note_never_reads_empty() {
        let db = crate::playtime::testing::database();
        settings::set_setting(&db, MERGED_BACKUPS_SETTING, "{not json").unwrap();
        // The lists show nothing merged, while a merge stops.
        assert!(merged(&db).unwrap().is_empty());
        assert!(refused(db.with_conn(|conn| merged_of(conn, "laptop"))));
        // A restore takes the record of the restored library then.
        let before = BeforeRestore::of(&db).unwrap();
        assert!(before.records.is_empty());

        // A read that fails is no record at all.
        db.with_conn(|conn| {
            conn.execute_batch("ALTER TABLE settings RENAME TO settings_gone")?;
            Ok(())
        })
        .unwrap();
        assert!(matches!(
            db.with_conn(|conn| merged_of(conn, "laptop")),
            Err(error) if !matches!(error, VaultimeError::Refused(_))
        ));
        assert!(merged(&db).is_err());
        assert!(BeforeRestore::of(&db).is_err());
    }
}
