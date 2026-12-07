// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! What this device keeps of the backups of other devices it merged: the
//! backup each way brought last, the newest entry of each device's ledger a
//! merged backup held, and apart from that the newest one the cloud gave.

use std::collections::HashMap;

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
    /// When the newest backup merged by any way was made, by the clock of
    /// the device that made it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) created_at: Option<String>,
    /// The cloud backup merged last, by the server's id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cloud: Option<String>,
    /// The sync folder backup merged last.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) folder: Option<String>,
    /// The backup merged last that it handed over as a paired device.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) paired: Option<String>,
    /// The newest entry of its ledger a merged backup held, by any way.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) head: Option<Head>,
}

impl Merged {
    /// Whether the cloud backup `id`, whose ledger ends at `head` where the
    /// listing names it, may bring what no merge here brought yet. A backup
    /// whose ledger ends at or before the entry merged here brings nothing,
    /// whichever way that came.
    pub(crate) fn newer_in_cloud(&self, id: &str, head: Option<&Head>) -> bool {
        if self.cloud.as_deref() == Some(id) {
            return false;
        }
        match (head, &self.head) {
            (Some(listed), Some(merged)) if listed.key == merged.key => {
                listed.sequence > merged.sequence
            }
            _ => true,
        }
    }
}

/// A record as stored, or the time alone, as Vaultime 0.7 kept it.
#[derive(Deserialize)]
#[serde(untagged)]
enum Stored {
    Record(Merged),
    Made(String),
}

/// What this device merged of each other device, by device.
pub(crate) fn merged(db: &Database) -> HashMap<String, Merged> {
    settings::get_setting(db, MERGED_BACKUPS_SETTING)
        .ok()
        .flatten()
        .and_then(|stored| serde_json::from_str::<HashMap<String, Stored>>(&stored).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|(device, stored)| {
            let record = match stored {
                Stored::Record(record) => record,
                Stored::Made(created_at) => Merged {
                    created_at: Some(created_at),
                    ..Merged::default()
                },
            };
            (device, record)
        })
        .collect()
}

/// When the newest backup of each device merged here was made, by device.
pub(crate) fn last_merged(db: &Database) -> HashMap<String, String> {
    merged(db)
        .into_iter()
        .filter_map(|(device, record)| Some((device, record.created_at?)))
        .collect()
}

/// The newest ledger entry of each device whose cloud backup was merged
/// here, by device.
pub(crate) fn merged_heads(db: &Database) -> HashMap<String, Head> {
    settings::get_setting(db, MERGED_HEADS_SETTING)
        .ok()
        .flatten()
        .and_then(|stored| serde_json::from_str(&stored).ok())
        .unwrap_or_default()
}

/// Notes that the backup of `manifest` that `plan` merged came `via` that
/// way, and the newest entry of its ledger: for every way once it goes past
/// the one merged before, and from the cloud apart, so the server cannot
/// hand out an older one later. Only a key that counted for the merge
/// becomes the reference, so a key nobody vouched for never makes the
/// device's own later backups look older. The merge itself is done, so a
/// failure here only costs a merge that brings nothing.
pub(super) fn remember(db: &Database, plan: &Plan, via: &Via, manifest: &LocalBackupManifest) {
    let device = &plan.preview.device_id;
    let (backup_id, created_at) = (&manifest.backup_id, &manifest.created_at);
    let head = plan
        .head
        .as_ref()
        .filter(|head| plan.trust.source_keys().contains(&head.key));
    let mut records = merged(db);
    let record = records.entry(device.clone()).or_default();
    match via {
        Via::File => {}
        Via::Folder => record.folder = Some(backup_id.to_owned()),
        Via::Paired => record.paired = Some(backup_id.to_owned()),
        Via::Cloud(cloud) => record.cloud = Some(cloud.backup_id.to_owned()),
    }
    if record
        .created_at
        .as_ref()
        .is_none_or(|known| instant(known) < instant(created_at))
    {
        record.created_at = Some(created_at.to_owned());
    }
    if let Some(head) = head.filter(|_| plan.goes_past) {
        record.head = Some(head.clone());
    }
    store(db, MERGED_BACKUPS_SETTING, &records, device);
    if let (Via::Cloud(_), Some(head)) = (via, head) {
        let mut heads = merged_heads(db);
        heads.insert(device.clone(), head.clone());
        store(db, MERGED_HEADS_SETTING, &heads, device);
    }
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
        let laptop = match &read["laptop"] {
            Stored::Made(created_at) => created_at.clone(),
            Stored::Record(_) => panic!("read as a record"),
        };
        assert_eq!(laptop, "2026-11-20T10:00:00Z");
        assert!(
            matches!(&read["phone"], Stored::Record(record) if record.cloud.as_deref() == Some("b1"))
        );
    }

    #[test]
    fn a_cloud_backup_is_newer_by_its_id_and_ledger_not_by_its_clock() {
        let record = Merged {
            cloud: Some("b1".into()),
            head: Some(head("k1", 9)),
            ..Merged::default()
        };
        assert!(!record.newer_in_cloud("b1", Some(&head("k1", 12))));
        // Another way merged as far already.
        assert!(!record.newer_in_cloud("b2", Some(&head("k1", 9))));
        assert!(!record.newer_in_cloud("b2", Some(&head("k1", 5))));
        assert!(record.newer_in_cloud("b2", Some(&head("k1", 10))));
        // A new key, or a listing without the ledger, needs a look inside.
        assert!(record.newer_in_cloud("b2", Some(&head("k2", 1))));
        assert!(record.newer_in_cloud("b2", None));
        assert!(Merged::default().newer_in_cloud("b1", Some(&head("k1", 1))));
    }
}
