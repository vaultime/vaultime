// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! What this device keeps of the backups of other devices it merged: the
//! backup each way brought last, the newest entry of each key's ledger a
//! merged backup held, and apart from that the newest ones the cloud gave.
//! By key, as a device that was set up again signs with a new key, which
//! goes on from an older entry of its old key's ledger. Also the sessions
//! an automatic merge left out for their own device's backup.

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};

use log::warn;
use serde::{Deserialize, Serialize};

use super::{Plan, Via, instant};
use crate::backup::LocalBackupManifest;
use crate::constants::{MERGED_BACKUPS_SETTING, MERGED_HEADS_SETTING};
use crate::db::connection::Database;
use crate::db::repo::settings;
use crate::integrity::ledger::Head;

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

/// Each entry of a stored map that reads, by device. One that does not read
/// is logged and left out, so it costs only its own device's record.
fn read_each<T: serde::de::DeserializeOwned>(db: &Database, key: &str) -> HashMap<String, T> {
    let stored = settings::get_setting(db, key)
        .ok()
        .flatten()
        .unwrap_or_default();
    let entries: HashMap<String, serde_json::Value> = match serde_json::from_str(&stored) {
        Ok(entries) => entries,
        Err(error) => {
            if !stored.is_empty() {
                warn!("could not read {key}: {error}");
            }
            return HashMap::new();
        }
    };
    entries
        .into_iter()
        .filter_map(|(device, entry)| match serde_json::from_value(entry) {
            Ok(read) => Some((device, read)),
            Err(error) => {
                warn!("could not read the entry of {device} in {key}: {error}");
                None
            }
        })
        .collect()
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
/// 0.7 kept it, which leaves the next backup of each way to a look inside.
#[derive(Deserialize)]
#[serde(untagged)]
enum Stored {
    Record(Merged),
    Made(#[expect(dead_code, reason = "read only to tell the two apart")] String),
}

/// What this device merged of each other device, by device.
pub(crate) fn merged(db: &Database) -> HashMap<String, Merged> {
    read_each::<Stored>(db, MERGED_BACKUPS_SETTING)
        .into_iter()
        .map(|(device, stored)| {
            let record = match stored {
                Stored::Record(record) => record,
                Stored::Made(_) => Merged::default(),
            };
            (device, record)
        })
        .collect()
}

/// The newest entry of each key's ledger the cloud backups merged here held,
/// by device.
pub(crate) fn merged_heads(db: &Database) -> HashMap<String, Vec<Head>> {
    read_each::<StoredHeads>(db, MERGED_HEADS_SETTING)
        .into_iter()
        .map(|(device, stored)| {
            let heads = match stored {
                StoredHeads::Keys(heads) => heads,
                StoredHeads::One(head) => vec![head],
            };
            (device, heads)
        })
        .collect()
}

/// Notes that the backup of `manifest` that `plan` merged came `via` that
/// way, and the newest entry it holds of each key that counted for it, the
/// key that wrote it last: for every way, so no older copy comes in later,
/// and from the cloud apart, so the server cannot hand out an older one,
/// also of an earlier key. Only keys that counted for the merge become the
/// reference, so a key nobody vouched for never makes the device's own
/// later backups look older. The merge itself is done, so a failure here
/// only costs a merge that brings nothing.
pub(super) fn remember(db: &Database, plan: &Plan, via: &Via, manifest: &LocalBackupManifest) {
    let device = &plan.preview.device_id;
    let backup_id = &manifest.backup_id;
    let head = plan
        .head
        .as_ref()
        .filter(|head| plan.trust.source_keys().contains(&head.key));
    let mut records = merged(db);
    let record = records.entry(device.clone()).or_default();
    match via {
        Via::File => {}
        // A backup that left sessions out is looked at again.
        _ if !plan.left_out.is_empty() => {}
        Via::Folder => record.folder = Some(backup_id.to_owned()),
        Via::Paired => record.paired = Some(backup_id.to_owned()),
        Via::Cloud(cloud) => record.cloud = Some(cloud.backup_id.to_owned()),
    }
    record.waiting.clone_from(&plan.left_out);
    if let Some(head) = head {
        note(&mut record.heads, &plan.key_entries, &head.key);
    }
    store(db, MERGED_BACKUPS_SETTING, &records, device);
    if let (Via::Cloud(_), Some(head)) = (via, head) {
        let mut heads = merged_heads(db);
        note(
            heads.entry(device.clone()).or_default(),
            &plan.key_entries,
            &head.key,
        );
        store(db, MERGED_HEADS_SETTING, &heads, device);
    }
}

/// Notes the sessions the automatic merge `plan` is for leaves out for their
/// own device's backup, so their wait goes on from when it began.
pub(super) fn note_left_out(db: &Database, plan: &Plan) {
    let device = &plan.preview.device_id;
    let mut records = merged(db);
    let noted = records.get(device).map(|record| &record.waiting);
    if noted.unwrap_or(&BTreeMap::new()) == &plan.left_out {
        return;
    }
    records.entry(device.clone()).or_default().waiting = plan.left_out.clone();
    store(db, MERGED_BACKUPS_SETTING, &records, device);
}

/// The time the first session an automatic merge left out of a backup of
/// `device` stops waiting.
pub(crate) fn waits_until(db: &Database, device: &str) -> Option<DateTime<Utc>> {
    merged(db)
        .remove(device)?
        .waiting
        .values()
        .filter_map(|until| instant(until))
        .min()
}

fn store<T: Serialize>(db: &Database, key: &str, value: &T, device: &str) {
    let stored = serde_json::to_string(value).unwrap_or_default();
    if let Err(error) = settings::set_setting(db, key, &stored) {
        warn!("could not note the merged backup of {device}: {error}");
    }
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
    fn a_record_of_vaultime_0_7_reads_as_the_time_alone() {
        let stored = r#"{"laptop":"2026-11-20T10:00:00Z","phone":{"cloud":"b1"}}"#;
        let read: HashMap<String, Stored> = serde_json::from_str(stored).unwrap();
        assert!(matches!(&read["laptop"], Stored::Made(_)));
        assert!(
            matches!(&read["phone"], Stored::Record(record) if record.cloud.as_deref() == Some("b1"))
        );
    }

    #[test]
    fn a_cloud_backup_is_newer_by_its_id_and_ledger_not_by_its_clock() {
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
    fn the_cloud_keeps_an_entry_of_each_key_and_reads_the_single_one_noted_before() {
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
    fn an_entry_that_does_not_read_costs_only_its_own_device() {
        let db = crate::playtime::testing::database();
        let stored =
            r#"{"laptop":{"cloud":"b1"},"phone":{"cloud":7},"deck":"2026-11-20T10:00:00Z"}"#;
        settings::set_setting(&db, MERGED_BACKUPS_SETTING, stored).unwrap();
        let read = merged(&db);
        assert_eq!(read["laptop"].cloud.as_deref(), Some("b1"));
        assert!(!read.contains_key("phone"));
        assert!(read.contains_key("deck"));
        let heads = r#"{"laptop":[{"key":"k1","sequence":4,"hash":"h"}],"phone":"broken"}"#;
        settings::set_setting(&db, MERGED_HEADS_SETTING, heads).unwrap();
        let read = merged_heads(&db);
        assert_eq!(read["laptop"].len(), 1);
        assert!(!read.contains_key("phone"));
    }
}
