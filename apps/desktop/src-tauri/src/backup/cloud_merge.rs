// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Merging the backups other PCs keep in the cloud. The first merge of a PC
//! goes through the player, with the game choices and the key check. After
//! that the newest backup of a PC merged before comes in by itself at the
//! next check of a signed in app, which a PC runs at its start, every hour,
//! when its window shows and once play ended, and a phone each time it comes
//! to the front and every 15 minutes while it stays there. One that brings
//! keys the player has to vouch for, or sessions that fail their check,
//! waits for the player instead. A new game then links only to a game of
//! the same launcher with the same launcher id.
//!
//! The keys a first merge takes at their word are the ones the backup's PC
//! registered with the server, see `merge::preview_from_cloud`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use log::{info, warn};
use serde::Serialize;
use zeroize::Zeroizing;

use super::merge::{self, FromCloud, GameChoice, MergePreview, MergeSummary, Retry, Standing};
use super::remote::{self, CLOUD_STAGING_DIR, Cloud, PC_NAME_FIELD, RemoteBackupRecord};
use super::{cleanup_staging_dir, crypto, load_and_validate_manifest};
use crate::AppContext;
use crate::assets::AssetManager;
use crate::cloud::tags::{Known, Tags};
use crate::constants::BACKUP_KEY_BYTES;
use crate::db::connection::Database;
use crate::db::models::Device;
use crate::db::repo::devices;
use crate::error::{Result, VaultimeError};
use crate::integrity::ledger;

/// The launcher match that links a new game of an automatic merge.
const SAME_LAUNCHER: &str = "launcher";

/// Held while a downloaded backup is staged, checked, merged or let go, so
/// no call reads a copy another one is removing.
static STAGING: Mutex<()> = Mutex::new(());

/// The copies the previews the player has open show, changed only under
/// `STAGING`.
static PREVIEWS: super::previews::Open = super::previews::Open::new();

/// The backups the last automatic merge left for the player or refused for
/// what they hold, by database and PC, with what each waits for, so the
/// next check downloads one again only once that may let it in.
static WAITING: Waiting = LazyLock::new(Mutex::default);

/// The backups automatic merges of one way did not take in, by database
/// and device, with what each waits for.
pub(super) type Waiting = LazyLock<Mutex<HashMap<(PathBuf, String), (AutoMerge, Retry)>>>;

fn staging() -> MutexGuard<'static, ()> {
    STAGING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The newest cloud backup of another PC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct CloudPc {
    /// Its id, or the tag the server names it by for a backup from before
    /// sealed summaries of a PC never seen here.
    pub device_id: String,
    /// Its name from the backup, sealed with the backup key, or as this PC
    /// knows it.
    pub name: Option<String>,
    pub backup_id: String,
    pub backup_created_at: String,
    pub sessions_count: i64,
    /// Whether this device trusts keys of it, from a merge, a pairing or the
    /// code a phone joined by, so its newer backups come in by themselves.
    /// Its sessions coming along in another device's backup do not count.
    pub merged_before: bool,
    /// Whether the backup may bring what no merge here brought yet: another
    /// backup than the one merged from the cloud last, whose ledger does not
    /// end before the newest entry merged here by any way.
    pub newer: bool,
}

/// What an automatic merge did with a PC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct AutoMerge {
    pub device_id: String,
    pub name: Option<String>,
    pub backup_id: String,
    /// `merged`, why it waits for the player, `new_key` or `failing`, or
    /// `error` when it did not come in, which a later check tries again once
    /// that may help, see `merge::Retry`.
    #[cfg_attr(test, ts(type = r#""merged" | "new_key" | "failing" | "error""#))]
    pub outcome: &'static str,
    pub sessions_added: usize,
    pub sessions_grown: usize,
}

/// The newest cloud backup of every other PC of the account.
pub fn list_cloud_pcs(db: &Database, cloud: &Cloud) -> Result<Vec<CloudPc>> {
    let known = Known::of(db, &cloud.0.key)?;
    let backups = remote::opened_backups(cloud, &known)?;
    cloud_pcs(db, &backups, &remote::names_keys(cloud), &known)
}

/// `list_cloud_pcs` from the backup records with their summaries opened,
/// whose PCs `names` reads where their summaries did not tell.
fn cloud_pcs(
    db: &Database,
    backups: &[RemoteBackupRecord],
    keys: &[Zeroizing<[u8; BACKUP_KEY_BYTES]>],
    names: &Known,
) -> Result<Vec<CloudPc>> {
    let this = ledger::this_device()?;
    let merged = merge::merged(db)?;
    let trusted = db.with_conn(ledger::trusted_devices)?;
    let known: HashMap<String, Device> = devices::list_devices(db)?
        .into_iter()
        .map(|device| (device.id.clone(), device))
        .collect();
    // The server lists the backup it took last first, whatever its clock
    // said, so the first of each PC is its newest.
    let mut newest: HashMap<&str, &RemoteBackupRecord> = HashMap::new();
    for backup in backups.iter().filter(|backup| backup.status == "complete") {
        // A PC never seen here whose backup tells nothing goes by its tag.
        let Some(device) = remote::source_of(backup).map(|pc| names.id_of(pc).unwrap_or(pc)) else {
            continue;
        };
        if device == this {
            continue;
        }
        newest.entry(device).or_insert(backup);
    }
    let mut pcs: Vec<CloudPc> = newest
        .into_iter()
        .map(|(device, backup)| {
            let here = known.get(device);
            let record = merged.get(device);
            CloudPc {
                device_id: device.to_owned(),
                name: metadata_text(backup, PC_NAME_FIELD)
                    .and_then(|sealed| {
                        keys.iter()
                            .find_map(|key| crypto::open_pc_name(sealed, key))
                    })
                    .or_else(|| here.and_then(|device| device.name.clone())),
                backup_id: backup.id.clone(),
                backup_created_at: backup.backup_created_at.clone(),
                sessions_count: backup
                    .metadata_json
                    .as_ref()
                    .and_then(|metadata| metadata.get("sessions_count")?.as_i64())
                    .unwrap_or_default(),
                merged_before: trusted.contains(device),
                newer: record.is_none_or(|record| {
                    record.newer_in_cloud(&backup.id, listed_head(backup).as_ref())
                }),
            }
        })
        .collect();
    pcs.sort_by(|a, b| {
        (a.name.as_deref().unwrap_or(&a.device_id)).cmp(b.name.as_deref().unwrap_or(&b.device_id))
    });
    Ok(pcs)
}

/// The newest entry of the backup's ledger, as the listing names it for
/// backups from 0.8 on.
fn listed_head(backup: &RemoteBackupRecord) -> Option<ledger::Head> {
    Some(ledger::Head {
        key: backup.writer_key.clone()?,
        sequence: backup.head_sequence?,
        hash: backup.head_hash.clone()?,
    })
}

/// What merging the cloud backup `backup_id` would bring in. The backup
/// stays downloaded until it is merged or discarded, and goes at once when
/// the preview fails, as the automatic merge leaves a downloaded copy alone.
pub fn preview_cloud_merge(
    db: &Database,
    app_context: &AppContext,
    cloud: &Cloud,
    backup_id: &str,
    trust_new_keys: bool,
) -> Result<MergePreview> {
    let _staging = staging();
    let known = Known::of(db, &cloud.0.key)?;
    let preview = staged(app_context, cloud, backup_id, &known).and_then(|(folder, source)| {
        let registered = registered_keys_of(cloud, &source)?;
        let preview =
            merge::preview_from_cloud(db, app_context, &folder, trust_new_keys, &registered)?;
        PREVIEWS.show(&folder);
        Ok(preview)
    });
    if preview.is_err() {
        let _ = discard(app_context, backup_id);
    }
    preview
}

/// Merges the cloud backup `backup_id` with the player's choices, as
/// `merge::apply` does, and lets the downloaded copy go.
pub fn merge_cloud_backup(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    cloud: &Cloud,
    backup_id: &str,
    choices: &[GameChoice],
    trust_new_keys: bool,
) -> Result<MergeSummary> {
    let _staging = staging();
    let (folder, source) = staged(app_context, cloud, backup_id, &Known::of(db, &cloud.0.key)?)?;
    let registered = registered_keys_of(cloud, &source)?;
    let fetch = |folder: &Path, paths: &[String]| remote::fetch_artwork(db, cloud, folder, paths);
    let summary = merge::apply_from_cloud(
        db,
        asset_manager,
        app_context,
        &folder,
        choices,
        trust_new_keys,
        FromCloud {
            backup_id,
            registered: &registered,
            fetch_artwork: &fetch,
        },
    );
    let _ = discard(app_context, backup_id);
    summary
}

/// Lets the downloaded copy of the cloud backup `backup_id` go, and says why
/// when it could not.
pub fn discard_cloud_merge(app_context: &AppContext, backup_id: &str) -> Result<()> {
    let _staging = staging();
    discard(app_context, backup_id)
}

/// Lets the downloaded copy of the cloud backup `backup_id` go, which no
/// preview shows from then on.
fn discard(app_context: &AppContext, backup_id: &str) -> Result<()> {
    let Ok(folder) = staging_folder(app_context, backup_id) else {
        return Ok(());
    };
    PREVIEWS.close(&folder.join("backup"));
    super::previews::let_go(&folder)
}

/// Merges the newest backup of every PC merged here before that has a newer
/// one, as far as it needs no choice of the player, each while `more` says
/// so, as a pass in the background has a budget. Returns what it did, with
/// the backups that still wait for the player.
pub fn merge_due_cloud_backups(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    cloud: &Cloud,
    more: &dyn Fn() -> bool,
) -> Result<Vec<AutoMerge>> {
    // Before anything downloads, as none of it could come in.
    ledger::ensure_shareable()?;
    let _staging = staging();
    let known = Known::of(db, &cloud.0.key)?;
    let backups = remote::opened_backups(cloud, &known)?;
    let here = merge::db_key(db);
    let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
    let mut done = Vec::new();
    let mut kept = Vec::new();
    let mut due = Vec::new();
    for pc in cloud_pcs(db, &backups, &remote::names_keys(cloud), &known)? {
        if !(pc.merged_before && pc.newer) {
            continue;
        }
        match waiting.get(&(here.clone(), pc.device_id.clone())) {
            Some((left, retry)) if left.backup_id == pc.backup_id && !retry.due(db) => {
                // One that merged without what it left out said what it
                // took in when it ran.
                if left.outcome != "merged" {
                    done.push(left.clone());
                }
                kept.push((left.clone(), *retry));
            }
            _ => due.push(pc),
        }
    }
    if !due.is_empty() {
        let registered = remote::registered_keys(cloud)?;
        // One left out stays due for the next check.
        for pc in due.into_iter().take_while(|_| more()) {
            if let Some((merge, retry)) = merge_one(
                db,
                asset_manager,
                app_context,
                cloud,
                (&registered, &known),
                pc,
            ) {
                kept.extend(retry.map(|retry| (merge.clone(), retry)));
                done.push(merge);
            }
        }
    }
    waiting.retain(|(of, _), _| *of != here);
    waiting.extend(
        kept.into_iter()
            .map(|(merge, retry)| ((here.clone(), merge.device_id.clone()), (merge, retry))),
    );
    Ok(done)
}

/// Merges the newest backup of `pc` without the player, as far as it can,
/// with what it waits for when it did not come in, see `Retry`: a download
/// cut short, a server that could not be reached, a busy database or
/// sessions that changed here while it merged are tried again at the next
/// check. Nothing while a preview the player has open keeps the copy it
/// shows, which the next check merges once the player merged it or let it
/// go.
fn merge_one(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    cloud: &Cloud,
    (registered, known): (&HashMap<String, HashSet<String>>, &Known),
    pc: CloudPc,
) -> Option<(AutoMerge, Option<Retry>)> {
    let tags = known.tags();
    if staging_folder(app_context, &pc.backup_id)
        .is_ok_and(|folder| PREVIEWS.shows(&folder.join("backup")))
    {
        return None;
    }
    let before = Standing::of(db);
    let merged = staged(app_context, cloud, &pc.backup_id, known).and_then(|(folder, source)| {
        // The listing names the PC its uploader gave. The keys go by the PC
        // the backup itself names, and the two have to agree.
        if !tags.names(&pc.device_id, &source) {
            return Err(VaultimeError::Refused(format!(
                "the backup is of {source}, not of {}",
                pc.device_id
            )));
        }
        let keys = remote::registered_of(registered, tags, &source);
        let fetch =
            |folder: &Path, paths: &[String]| remote::fetch_artwork(db, cloud, folder, paths);
        let cloud = FromCloud {
            backup_id: &pc.backup_id,
            registered: &keys,
            fetch_artwork: &fetch,
        };
        merge::apply_by_itself(db, asset_manager, app_context, &folder, Some(cloud))
    });
    // A copy that stays behind stops nothing, and the next start clears it.
    let _ = discard(app_context, &pc.backup_id);
    let retry = Retry::after(db, &pc.device_id, before, merged.as_ref());
    let mut outcome = AutoMerge {
        device_id: pc.device_id,
        name: pc.name,
        backup_id: pc.backup_id,
        outcome: "merged",
        sessions_added: 0,
        sessions_grown: 0,
    };
    match merged {
        Ok(Ok(summary)) => {
            info!(
                "merged the cloud backup of {} by itself: {} new, {} grown",
                outcome.device_id, summary.sessions_added, summary.sessions_grown
            );
            outcome.sessions_added = summary.sessions_added;
            outcome.sessions_grown = summary.sessions_grown;
        }
        Ok(Err(reason)) => {
            info!(
                "the cloud backup of {} waits for the player: {reason}",
                outcome.device_id
            );
            outcome.outcome = reason;
        }
        Err(error) => {
            warn!(
                "the cloud backup of {} did not merge: {error}",
                outcome.device_id
            );
            outcome.outcome = "error";
        }
    }
    Some((outcome, retry))
}

/// A new game links to the game the preview suggests only on the same
/// launcher id, and stays on its own otherwise.
pub(crate) fn automatic_choices(preview: &MergePreview) -> Vec<GameChoice> {
    preview
        .games
        .iter()
        .filter(|game| game.counts_as.is_none())
        .map(|game| GameChoice {
            game_id: game.game_id.clone(),
            linked_game_id: game
                .suggested_game_id
                .clone()
                .filter(|_| game.suggested_because.as_deref() == Some(SAME_LAUNCHER)),
        })
        .collect()
}

/// The folder of the downloaded cloud backup `backup_id` and the PC it is
/// of, downloaded first unless an open preview shows it, so a copy that a
/// failed let-go left behind, maybe in part, is never taken.
fn staged(
    app_context: &AppContext,
    cloud: &Cloud,
    backup_id: &str,
    known: &Known,
) -> Result<(PathBuf, String)> {
    let folder = staging_folder(app_context, backup_id)?;
    let backup = folder.join("backup");
    if !(PREVIEWS.shows(&backup) && backup.is_dir()) {
        let download = folder.join("download");
        cleanup_staging_dir(&folder);
        fs::create_dir_all(&download).map_err(|error| {
            VaultimeError::Backup(format!("failed to stage the backup: {error}"))
        })?;
        let fetched =
            remote::fetch_backup(cloud, backup_id, &download, known).and_then(|(_, extracted)| {
                fs::rename(&extracted, &backup).map_err(|error| {
                    VaultimeError::Backup(format!("failed to stage the backup: {error}"))
                })
            });
        if let Err(error) = fetched {
            cleanup_staging_dir(&folder);
            return Err(error);
        }
        cleanup_staging_dir(&download);
    }
    let (manifest, _) = load_and_validate_manifest(&backup)?;
    Ok((backup, manifest.source_device_id))
}

fn staging_folder(app_context: &AppContext, backup_id: &str) -> Result<PathBuf> {
    // The id names a folder, so it has to be a plain uuid.
    let id = uuid::Uuid::parse_str(backup_id)
        .map_err(|_| VaultimeError::Invalid("not a cloud backup id".into()))?;
    Ok(app_context
        .app_dir
        .join(CLOUD_STAGING_DIR)
        .join(format!("merge-{id}")))
}

/// The keys `device_id` registered with the server.
fn registered_keys_of(cloud: &Cloud, device_id: &str) -> Result<HashSet<String>> {
    let registered = remote::registered_keys(cloud)?;
    Ok(remote::registered_of(
        &registered,
        &Tags::of(&cloud.0.key),
        device_id,
    ))
}

/// Removes what cloud transfers left behind in a run that ended early. Runs
/// at start, before any transfer.
pub fn sweep(app_dir: &Path) {
    let folder = app_dir.join(CLOUD_STAGING_DIR);
    if folder.exists()
        && let Err(error) = fs::remove_dir_all(&folder)
    {
        warn!("could not clear {}: {error}", folder.display());
    }
}

fn metadata_text<'a>(backup: &'a RemoteBackupRecord, field: &str) -> Option<&'a str> {
    backup.metadata_json.as_ref()?.get(field)?.as_str()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::backup::remote::SOURCE_PC_FIELD;
    use crate::constants::MERGED_BACKUPS_SETTING;
    use crate::db::repo::settings;
    use crate::playtime::testing::database;

    const KEY: [u8; BACKUP_KEY_BYTES] = [5; BACKUP_KEY_BYTES];

    /// Reads the PCs of backups from before tags, which name them by id.
    fn names() -> Known {
        let key = crate::cloud::keys::AccountKey::new().unwrap();
        Known::new(Tags::of(&key), Vec::new())
    }

    fn record(
        id: &str,
        pc: Option<&str>,
        created: &str,
        uploaded: &str,
        name: Option<&str>,
    ) -> RemoteBackupRecord {
        let mut metadata = json!({ "sessions_count": 3 });
        if let Some(pc) = pc {
            metadata[SOURCE_PC_FIELD] = json!(pc);
        }
        if let Some(name) = name {
            metadata[PC_NAME_FIELD] = json!(crypto::seal_pc_name(name, &KEY).unwrap());
        }
        RemoteBackupRecord {
            id: id.into(),
            label: None,
            storage_key: String::new(),
            checksum: String::new(),
            size_bytes: 0,
            backup_created_at: created.into(),
            uploaded_at: uploaded.into(),
            status: "complete".into(),
            client_device_id: None,
            metadata_json: Some(metadata),
            age_secs: None,
            writer_key: None,
            head_sequence: None,
            head_hash: None,
        }
    }

    /// Backups as the server lists them, the one it took last first.
    fn backups() -> Vec<RemoteBackupRecord> {
        let mut listed = vec![
            record(
                "older",
                Some("laptop"),
                "2026-10-18T10:00:00Z",
                "2026-10-18T10:01:00.5Z",
                Some("Laptop"),
            ),
            record(
                "newest",
                Some("laptop"),
                "2026-10-19T10:00:00Z",
                "2026-10-19T10:01:00Z",
                Some("Laptop"),
            ),
            record(
                "ours",
                Some("device"),
                "2026-10-19T11:00:00Z",
                "2026-10-19T11:01:00Z",
                Some("Desktop"),
            ),
            record(
                "unnamed",
                None,
                "2026-10-19T12:00:00Z",
                "2026-10-19T12:01:00Z",
                None,
            ),
            record(
                "deck",
                Some("deck"),
                "2026-10-19T08:00:00Z",
                "2026-10-19T08:00:01Z",
                None,
            ),
        ];
        listed.sort_by(|a, b| b.uploaded_at.cmp(&a.uploaded_at));
        listed
    }

    #[test]
    fn newest_is_last_taken() {
        let db = database();
        ledger::act_as(Some(&ledger::test_pc("device")));
        // The server took the older one while its clock ran a day ahead.
        let listed = [
            record(
                "newest",
                Some("laptop"),
                "2026-10-19T10:00:00Z",
                "2026-10-19T10:01:00Z",
                None,
            ),
            record(
                "older",
                Some("laptop"),
                "2026-10-18T10:00:00Z",
                "2026-10-20T10:01:00Z",
                None,
            ),
        ];
        let pcs = cloud_pcs(&db, &listed, &[], &names()).unwrap();
        assert_eq!(pcs[0].backup_id, "newest");
        ledger::act_as(None);
    }

    #[test]
    fn lists_newest_backup_per_pc() {
        // Every other PC, each with whether that backup is newer than one merged.
        let db = database();
        ledger::act_as(Some(&ledger::test_pc("device")));
        let pcs = cloud_pcs(&db, &backups(), &[Zeroizing::new(KEY)], &names()).unwrap();
        let listed: Vec<(&str, Option<&str>, &str, bool, bool)> = pcs
            .iter()
            .map(|pc| {
                (
                    pc.device_id.as_str(),
                    pc.name.as_deref(),
                    pc.backup_id.as_str(),
                    pc.merged_before,
                    pc.newer,
                )
            })
            .collect();
        assert_eq!(
            listed,
            [
                ("laptop", Some("Laptop"), "newest", false, true),
                ("deck", None, "deck", false, true)
            ]
        );
        assert_eq!(pcs[0].sessions_count, 3);

        // Its sessions came along in another PC's backup, which is no merge of it.
        devices::ensure_device(&db, "deck", "linux", "0.6.0").unwrap();
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE devices SET merged_at = '2026-10-19T09:00:00Z' WHERE id = 'deck'",
                [],
            )
            .map_err(crate::db::repo::map_db)
        })
        .unwrap();
        let deck = cloud_pcs(&db, &backups(), &[Zeroizing::new(KEY)], &names())
            .unwrap()
            .remove(1);
        assert_eq!(deck.device_id, "deck");
        assert!(!deck.merged_before && deck.newer);
        // Its keys trusted, as after a pairing or the code it joined by, its
        // backups come in by themselves without a merge before.
        let keys = HashSet::from(["deck key".to_owned()]);
        db.with_conn(|conn| ledger::trust_keys(conn, "deck", &keys))
            .unwrap();
        let deck = cloud_pcs(&db, &backups(), &[Zeroizing::new(KEY)], &names())
            .unwrap()
            .remove(1);
        assert!(deck.merged_before && deck.newer);

        // Merged before: newer by the backup and its ledger, never by the
        // clock of the PC that made it.
        let laptop = |merged: &str, sequence: Option<i64>| {
            settings::set_setting(&db, MERGED_BACKUPS_SETTING, merged).unwrap();
            let mut backups = backups();
            let newest = backups
                .iter_mut()
                .find(|backup| backup.id == "newest")
                .unwrap();
            newest.writer_key = sequence.map(|_| "key".to_owned());
            newest.head_sequence = sequence;
            newest.head_hash = sequence.map(|_| "hash".to_owned());
            cloud_pcs(&db, &backups, &[Zeroizing::new(KEY)], &names())
                .unwrap()
                .remove(0)
                .newer
        };
        // As Vaultime 0.7 noted it, the time alone, which a look inside settles.
        assert!(laptop(r#"{"laptop":"2026-10-20T10:00:00.000Z"}"#, None));
        assert!(!laptop(r#"{"laptop":{"cloud":"newest"}}"#, None));
        assert!(laptop(r#"{"laptop":{"cloud":"older"}}"#, None));
        let merged_to_9 =
            r#"{"laptop":{"cloud":"older","heads":[{"key":"key","sequence":9,"hash":"h"}]}}"#;
        assert!(!laptop(merged_to_9, Some(8)));
        assert!(
            laptop(merged_to_9, Some(9)),
            "the same entry may bring changed notes"
        );
        assert!(laptop(merged_to_9, Some(10)));
        ledger::act_as(None);
    }

    #[test]
    fn unreadable_name_takes_known_one() {
        // A PC name sealed with another key falls back to the name known here.
        let db = database();
        ledger::act_as(Some(&ledger::test_pc("device")));
        devices::rename_device(&db, "laptop", "Old laptop").unwrap();
        let pcs = cloud_pcs(
            &db,
            &backups(),
            &[Zeroizing::new([6; BACKUP_KEY_BYTES])],
            &names(),
        )
        .unwrap();
        let laptop = pcs.iter().find(|pc| pc.device_id == "laptop").unwrap();
        assert_eq!(laptop.name.as_deref(), Some("Old laptop"));
        ledger::act_as(None);
    }

    #[test]
    fn name_opens_with_old_key() {
        // A PC name sealed with the key of 0.7, after the account moved.
        let db = database();
        ledger::act_as(Some(&ledger::test_pc("device")));
        let pcs = cloud_pcs(
            &db,
            &backups(),
            &[Zeroizing::new([6; BACKUP_KEY_BYTES]), Zeroizing::new(KEY)],
            &names(),
        )
        .unwrap();
        assert_eq!(pcs[0].name.as_deref(), Some("Laptop"));
        ledger::act_as(None);
    }

    /// A PC with its own data folder, database, artwork and ledger.
    struct Pc {
        context: AppContext,
        db: Database,
        assets: AssetManager,
        me: (ed25519_dalek::SigningKey, String),
        /// Last, so the database has closed when the folder goes.
        _folder: crate::test_support::Scratch,
    }

    impl Pc {
        fn new(device: &str, name: &str) -> Self {
            let folder = crate::test_support::scratch(&format!("e2e-{device}"));
            let app_dir = folder.to_path_buf();
            fs::create_dir_all(app_dir.join(crate::constants::ASSET_CACHE_DIR)).unwrap();
            let pc = Self {
                db: Database::open(&app_dir.join(crate::constants::DATABASE_FILE)).unwrap(),
                assets: AssetManager::new(app_dir.join(crate::constants::ASSET_CACHE_DIR)),
                context: AppContext {
                    app_dir,
                    device_id: device.into(),
                    app_version: "0.6.0".into(),
                },
                me: ledger::test_pc(device),
                _folder: folder,
            };
            pc.act();
            devices::ensure_device(&pc.db, device, "linux", "0.6.0").unwrap();
            devices::describe_this_device(&pc.db, device, &ledger::key_id().unwrap(), name)
                .unwrap();
            pc.db
                .with_transaction(|conn| ledger::begin_if_empty(conn, "first_start"))
                .unwrap();
            pc
        }

        fn act(&self) {
            ledger::act_as(Some(&self.me));
        }

        /// A copy of this PC with its key, in a folder of its own, as when
        /// its data folder was copied to another computer.
        fn copy(&self, folder: &str) -> Self {
            let folder = crate::test_support::scratch(&format!("e2e-{folder}"));
            let app_dir = folder.to_path_buf();
            fs::create_dir_all(app_dir.join(crate::constants::ASSET_CACHE_DIR)).unwrap();
            let db_path = app_dir.join(crate::constants::DATABASE_FILE);
            self.db
                .with_conn(|conn| {
                    conn.execute("VACUUM INTO ?1", [db_path.to_string_lossy()])?;
                    Ok(())
                })
                .unwrap();
            Self {
                db: Database::open(&db_path).unwrap(),
                assets: AssetManager::new(app_dir.join(crate::constants::ASSET_CACHE_DIR)),
                context: AppContext {
                    app_dir,
                    ..self.context.clone()
                },
                me: self.me.clone(),
                _folder: folder,
            }
        }

        fn play(&self, game: &str) -> String {
            self.act();
            let session =
                crate::db::repo::sessions::create_session(&self.db, game, &self.context.device_id)
                    .unwrap();
            crate::db::repo::sessions::end_session(
                &self.db,
                &session.id,
                600_000,
                600_000,
                0,
                crate::integrity::STATUS_LOCAL,
            )
            .unwrap();
            session.id
        }

        /// Goes back to a backup of itself made just now, which gives it a
        /// new key.
        fn restore_own(&self) {
            self.act();
            let folder = self.context.app_dir.join("exports");
            fs::create_dir_all(&folder).unwrap();
            let saved =
                crate::backup::export_local_backup(&self.db, &self.assets, &self.context, &folder)
                    .unwrap();
            crate::backup::import_local_backup(
                &self.db,
                &self.assets,
                &self.context,
                Path::new(&saved.backup_path),
                true,
            )
            .unwrap();
        }

        fn upload(&self, cloud: &Cloud) -> remote::RemoteBackupUploadResult {
            self.act();
            remote::upload_remote_backup(&self.db, &self.assets, &self.context, cloud).unwrap()
        }

        fn merge_due(&self, cloud: &Cloud) -> Vec<AutoMerge> {
            self.act();
            merge_due_cloud_backups(&self.db, &self.assets, &self.context, cloud, &|| true).unwrap()
        }
    }

    /// Runs against a real API with open sign-ups that allows back to back
    /// backups, through `scripts/cloud-e2e.sh`.
    #[test]
    #[ignore = "needs a running API with open sign-ups, set VAULTIME_E2E_API"]
    fn two_pcs_merge_through_cloud() {
        let api = std::env::var("VAULTIME_E2E_API").unwrap();
        let name = format!("two-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        let device = crate::cloud::account::ThisDevice {
            client_device_id: format!("{name}-install"),
            name: None,
        };
        crate::cloud::account::sign_up(&api, &name, "e2e password, long enough", None, &device)
            .unwrap();
        let online = crate::cloud::session::Online::open().unwrap();
        let cloud = Cloud(&online);
        let mut laptop = Pc::new("laptop-e2e", "Laptop");
        let desktop = Pc::new("desktop-e2e", "Desktop");
        laptop.act();
        let hades = crate::db::repo::games::create_game(
            &laptop.db,
            &crate::db::models::CreateGame {
                title: "Hades".into(),
                executable_path: Some("/games/Hades.exe".into()),
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap()
        .id;
        let cover = laptop.assets.cache_dir().join(&hades).join("cover.jpg");
        fs::create_dir_all(cover.parent().unwrap()).unwrap();
        fs::write(&cover, b"hades cover").unwrap();
        crate::db::repo::game_assets::create_asset(
            &laptop.db,
            &hades,
            "cover",
            "scanned_local",
            "/games/cover.jpg",
            Some(&cover.to_string_lossy()),
            None,
        )
        .unwrap();
        let first = laptop.play(&hades);
        let uploaded = laptop.upload(&cloud);

        // The server keeps the laptop's keys, and its name is sealed.
        laptop.act();
        let registered = remote::registered_keys(&cloud).unwrap();
        let tag = Tags::of(&online.key).tag("laptop-e2e");
        assert_eq!(registered[&tag], ledger::own_keys().unwrap());
        let listed = remote::list_backups(&cloud).unwrap();
        let record = listed
            .iter()
            .find(|backup| backup.id == uploaded.backup.id)
            .unwrap();
        let sealed = record.metadata_json.as_ref().unwrap()[PC_NAME_FIELD]
            .as_str()
            .unwrap();
        assert!(!sealed.contains("Laptop"));

        // The desktop merges the laptop by hand the first time.
        desktop.act();
        let pcs = list_cloud_pcs(&desktop.db, &cloud).unwrap();
        // Never seen here, its backup tells which it is.
        let pc = pcs.iter().find(|pc| pc.device_id == "laptop-e2e").unwrap();
        assert_eq!(pc.name.as_deref(), Some("Laptop"));
        assert!(!pc.merged_before && pc.newer);
        let preview =
            preview_cloud_merge(&desktop.db, &desktop.context, &cloud, &pc.backup_id, false)
                .unwrap();
        assert!(preview.first_merge && !preview.unknown_keys);
        assert_eq!((preview.new_sessions, preview.failing), (1, 0));
        let merged = merge_cloud_backup(
            &desktop.db,
            &desktop.assets,
            &desktop.context,
            &cloud,
            &pc.backup_id,
            &[],
            false,
        )
        .unwrap();
        assert_eq!(merged.sessions_added, 1);
        // The image of the game that came in on its own came down with it.
        assert_eq!(
            fs::read(desktop.assets.cache_dir().join(&hades).join("cover.jpg")).unwrap(),
            b"hades cover"
        );
        assert!(
            !staging_folder(&desktop.context, &pc.backup_id)
                .unwrap()
                .exists()
        );
        assert!(desktop.merge_due(&cloud).is_empty());

        // A newer backup of the laptop comes in by itself.
        let second = laptop.play(&hades);
        let newest = laptop.upload(&cloud);
        let done = desktop.merge_due(&cloud);
        assert_eq!(done.len(), 1, "{done:?}");
        assert_eq!((done[0].outcome, done[0].sessions_added), ("merged", 1));
        let here: Vec<String> = crate::db::repo::sessions::list_all_sessions(&desktop.db)
            .unwrap()
            .into_iter()
            .map(|session| session.id)
            .collect();
        assert!(here.contains(&first) && here.contains(&second));

        // The desktop's own backups never push out the laptop's newest.
        desktop.upload(&cloud);
        desktop.upload(&cloud);
        let kept = remote::list_backups(&cloud).unwrap();
        assert!(kept.iter().any(|backup| backup.id == newest.backup.id));

        a_new_key_waits_for_the_player(&mut laptop, &desktop, &cloud, &hades);
        ledger::act_as(None);
    }

    /// An account of 0.7 moves to the keys of 0.8 from the install still
    /// signed in to it, taking the key of its 0.7 passphrase along for its
    /// backups of 0.7, and its old sign-in stops working. A server of today
    /// makes no such account, so `scripts/cloud-e2e.sh` writes its rows.
    #[test]
    #[ignore = "needs a running API and a sign-in of 0.7, set VAULTIME_E2E_API, VAULTIME_E2E_OLD_SESSION and VAULTIME_E2E_OLD_PASSWORD"]
    fn old_account_keeps_backup_key() {
        use crate::cloud::account::{self, ThisDevice};
        use crate::cloud::session::Online;
        use crate::secure_storage;

        let api = std::env::var("VAULTIME_E2E_API").unwrap();
        let http = reqwest::blocking::Client::new();
        let old: serde_json::Value =
            serde_json::from_str(&std::env::var("VAULTIME_E2E_OLD_SESSION").unwrap()).unwrap();
        let account_id = old["user"]["id"].as_str().unwrap().to_owned();
        let mut kept = old.clone();
        kept["server"] = json!(api);
        secure_storage::store_cloud_session(&kept.to_string()).unwrap();
        secure_storage::store_cloud_backup_key(&account_id, "an old passphrase", None).unwrap();
        let legacy = secure_storage::find_cloud_backup_key(&account_id)
            .unwrap()
            .unwrap();

        let device = ThisDevice {
            client_device_id: "laptop-old-e2e".into(),
            name: Some("Laptop".into()),
        };
        let old_password = std::env::var("VAULTIME_E2E_OLD_PASSWORD").unwrap();
        let wrong = account::move_old_account(
            "not the old one",
            "a new password for the move",
            None,
            &device,
        );
        assert_eq!(wrong.unwrap_err().kind(), "invalid");
        let recovery =
            account::move_old_account(&old_password, "a new password for the move", None, &device)
                .unwrap()
                .key;
        assert!(crate::cloud::keys::RecoveryKey::parse(&recovery).is_some());
        assert_eq!(account::old_account().unwrap(), None);
        let refused = http
            .post(format!("{api}/v1/auth/refresh"))
            .json(&json!({ "refresh_token": old["refresh_token"] }))
            .send()
            .unwrap();
        assert_eq!(refused.status(), reqwest::StatusCode::UNAUTHORIZED);
        assert_eq!(Online::open().unwrap().key.legacy(), Some(&*legacy));
    }

    /// The same through device sign-ins of a new account on that API: bound
    /// backups, the server's ledger of each PC, and a copy of a PC that goes
    /// on writing as it turned away.
    #[test]
    #[ignore = "needs a running API with open sign-ups, set VAULTIME_E2E_API"]
    fn merge_through_device_sign_ins() {
        let api = std::env::var("VAULTIME_E2E_API").unwrap();
        let name = format!("e2e-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        let device = crate::cloud::account::ThisDevice {
            client_device_id: format!("{name}-install"),
            name: Some("Laptop".into()),
        };
        let recovery =
            crate::cloud::account::sign_up(&api, &name, "e2e password, long enough", None, &device)
                .unwrap()
                .key;
        assert!(crate::cloud::keys::RecoveryKey::parse(&recovery).is_some());
        let online = crate::cloud::session::Online::open().unwrap();
        let cloud = Cloud(&online);
        let laptop = Pc::new("laptop-device-e2e", "Laptop");
        let desktop = Pc::new("desktop-device-e2e", "Desktop");
        laptop.act();
        let hades = crate::db::repo::games::create_game(
            &laptop.db,
            &crate::db::models::CreateGame {
                title: "Hades".into(),
                executable_path: Some("/games/Hades.exe".into()),
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap()
        .id;
        let first = laptop.play(&hades);
        let uploaded = laptop.upload(&cloud);
        assert_eq!(uploaded.payload_summary.encryption, crypto::SCHEME_PADDED);

        // The server holds the laptop's key as the writer of its ledger.
        laptop.act();
        let key = ledger::key_id().unwrap();
        assert_eq!(uploaded.backup.writer_key.as_deref(), Some(key.as_str()));
        assert!(uploaded.backup.head_sequence.is_some());
        let registered = remote::registered_keys(&cloud).unwrap();
        let tag = Tags::of(&online.key).tag("laptop-device-e2e");
        assert_eq!(registered[&tag], HashSet::from([key]));

        desktop.act();
        let pcs = list_cloud_pcs(&desktop.db, &cloud).unwrap();
        let pc = pcs
            .iter()
            .find(|pc| pc.device_id == "laptop-device-e2e")
            .unwrap();
        assert_eq!(pc.name.as_deref(), Some("Laptop"));
        let merged = merge_cloud_backup(
            &desktop.db,
            &desktop.assets,
            &desktop.context,
            &cloud,
            &pc.backup_id,
            &[],
            false,
        )
        .unwrap();
        assert_eq!(merged.sessions_added, 1);
        let copy = laptop.copy("copy-device-e2e");

        // The laptop's next backup continues its ledger and comes in by itself.
        let second = laptop.play(&hades);
        let before_restore = laptop.upload(&cloud);
        let done = desktop.merge_due(&cloud);
        assert_eq!(done.len(), 1, "{done:?}");
        assert_eq!((done[0].outcome, done[0].sessions_added), ("merged", 1));
        let here: Vec<String> = crate::db::repo::sessions::list_all_sessions(&desktop.db)
            .unwrap()
            .into_iter()
            .map(|session| session.id)
            .collect();
        assert!(here.contains(&first) && here.contains(&second));

        // The copy's ledger forked from the laptop's, so the server, which
        // holds the laptop's newest entry, turns it away.
        copy.play(&hades);
        let refused = remote::upload_remote_backup(&copy.db, &copy.assets, &copy.context, &cloud)
            .unwrap_err();
        assert_eq!(refused.kind(), "writer_moved", "{refused}");

        a_restore_hands_the_laptop_over(
            &laptop,
            &desktop,
            &cloud,
            &hades,
            &before_restore.backup.id,
        );
        drop(laptop);
        ledger::act_as(None);
    }

    /// A restore gives the laptop a new key. The old one hands the server's
    /// ledger of it over, and the desktop takes the next backup without
    /// asking, while `older_backup`, the laptop's backup from before, is
    /// older now.
    fn a_restore_hands_the_laptop_over(
        laptop: &Pc,
        desktop: &Pc,
        cloud: &Cloud,
        game: &str,
        older_backup: &str,
    ) {
        laptop.act();
        let old_key = ledger::key_id().unwrap();
        laptop.restore_own();
        let third = laptop.play(game);
        let moved = laptop.upload(cloud);
        laptop.act();
        let new_key = ledger::key_id().unwrap();
        assert_ne!(new_key, old_key);
        assert_eq!(moved.backup.writer_key.as_deref(), Some(new_key.as_str()));
        let done = desktop.merge_due(cloud);
        assert_eq!(done.len(), 1, "{done:?}");
        assert_eq!((done[0].outcome, done[0].sessions_added), ("merged", 1));
        assert!(
            crate::db::repo::sessions::list_all_sessions(&desktop.db)
                .unwrap()
                .iter()
                .any(|session| session.id == third)
        );

        let refused = merge_cloud_backup(
            &desktop.db,
            &desktop.assets,
            &desktop.context,
            cloud,
            older_backup,
            &[],
            false,
        )
        .unwrap_err();
        assert!(
            refused.to_string().contains("older than one merged here"),
            "{refused}"
        );
    }

    /// The laptop lost its key file, so the server turns its next backup
    /// away until the player takes its place back. That backup then waits
    /// for the player on the desktop, and the check after that knows without
    /// downloading it again.
    fn a_new_key_waits_for_the_player(laptop: &mut Pc, desktop: &Pc, cloud: &Cloud, game: &str) {
        laptop.me = ledger::test_pc("laptop-e2e");
        laptop.play(game);
        laptop.act();
        let refused =
            remote::upload_remote_backup(&laptop.db, &laptop.assets, &laptop.context, cloud)
                .unwrap_err();
        assert_eq!(refused.kind(), "writer_moved", "{refused}");
        remote::reclaim_pc(&laptop.db, cloud.0).unwrap();
        let renewed = laptop.upload(cloud);
        let done = desktop.merge_due(cloud);
        assert_eq!(done.len(), 1, "{done:?}");
        assert_eq!(
            (done[0].outcome, done[0].backup_id.as_str()),
            ("new_key", renewed.backup.id.as_str())
        );
        assert!(
            !staging_folder(&desktop.context, &renewed.backup.id)
                .unwrap()
                .exists()
        );
        assert!(
            WAITING
                .lock()
                .unwrap()
                .contains_key(&(merge::db_key(&desktop.db), "laptop-e2e".into()))
        );
        assert_eq!(desktop.merge_due(cloud), done);

        // Merged by hand, it waits no more.
        merge_cloud_backup(
            &desktop.db,
            &desktop.assets,
            &desktop.context,
            cloud,
            &renewed.backup.id,
            &[],
            true,
        )
        .unwrap();
        assert!(desktop.merge_due(cloud).is_empty());
        assert!(
            !WAITING
                .lock()
                .unwrap()
                .keys()
                .any(|(of, _)| *of == merge::db_key(&desktop.db))
        );
    }

    #[test]
    fn merge_skips_only_previewed_copy() {
        let folder = crate::test_support::scratch("held-preview");
        let context = AppContext {
            app_dir: folder.to_path_buf(),
            device_id: "device".into(),
            app_version: "0.8.0".into(),
        };
        let backup_id = uuid::Uuid::new_v4().to_string();
        let held = staging_folder(&context, &backup_id).unwrap().join("backup");
        fs::create_dir_all(&held).unwrap();
        fs::write(held.join(crate::backup::BACKUP_MANIFEST_FILE), "{}").unwrap();
        PREVIEWS.show(&held);
        // Nothing may be asked of this server, which no connection reaches.
        let online = signed_in("http://127.0.0.1:0");
        let cloud = Cloud(&online);
        let pc = CloudPc {
            device_id: "laptop".into(),
            name: None,
            backup_id,
            backup_created_at: "2026-10-19T10:00:00Z".into(),
            sessions_count: 1,
            merged_before: true,
            newer: true,
        };

        let assets = AssetManager::new(folder.join(crate::constants::ASSET_CACHE_DIR));
        let db = database();
        let known = Known::new(Tags::of(&online.key), Vec::new());
        let merge = |pc| {
            merge_one(
                &db,
                &assets,
                &context,
                &cloud,
                (&HashMap::new(), &known),
                pc,
            )
        };
        assert_eq!(merge(pc.clone()), None);
        assert!(held.join(crate::backup::BACKUP_MANIFEST_FILE).is_file());

        // A copy a preview no longer shows, as one a let-go left behind,
        // stops nothing and is never taken.
        PREVIEWS.close(&held);
        let (outcome, _) = merge(pc).unwrap();
        assert_eq!(outcome.outcome, "error", "the server did not answer");
        assert!(!held.exists());
    }

    /// What the fake server answers for one automatic merge of a cloud
    /// backup: the listing, the registered keys, the record and, unless
    /// `download` is none, the download, else a hang up in its place.
    fn listing_and_download(
        listed: &RemoteBackupRecord,
        download: Option<Vec<u8>>,
    ) -> Vec<(&'static str, Vec<u8>)> {
        let ok = "200 OK";
        let listing = serde_json::to_vec(&[listed]).unwrap();
        let record = serde_json::to_vec(listed).unwrap();
        vec![
            (ok, listing),
            (ok, b"[]".to_vec()),
            (ok, record),
            match download {
                Some(bytes) => (ok, bytes),
                None => (crate::cloud::fake::NO_ANSWER, Vec::new()),
            },
        ]
    }

    /// The desktop, which merged the laptop's backup before, and a cloud
    /// backup listed as the laptop's.
    fn merged_laptop(laptop: &str) -> (crate::backup::testing::Pc, RemoteBackupRecord) {
        let desktop = crate::backup::testing::Pc::new("desktop");
        let laptop = crate::backup::testing::Pc::new(laptop);
        let game = laptop.game("Hades", None);
        laptop.play(&game, 20);
        desktop.merge(&laptop.back_up(), &[]);
        let listed = record(
            &uuid::Uuid::new_v4().to_string(),
            Some(&laptop.context.device_id),
            "2026-11-20T10:00:00Z",
            "2026-11-20T10:01:00Z",
            None,
        );
        (desktop, listed)
    }

    /// This device signed in to an account that moved from 0.7, whose
    /// backups of 0.7 open with `KEY`.
    fn signed_in(address: &str) -> crate::cloud::session::Online {
        let key = crate::cloud::keys::AccountKey::keeping(&KEY).unwrap();
        crate::cloud::fake::signed_in(address, "account", &key)
    }

    fn merge_due_from(desktop: &crate::backup::testing::Pc, address: &str) -> Vec<AutoMerge> {
        let online = signed_in(address);
        desktop.act();
        merge_due_cloud_backups(
            &desktop.db,
            &desktop.assets,
            &desktop.context,
            &Cloud(&online),
            &|| true,
        )
        .unwrap()
    }

    #[test]
    fn unkept_key_downloads_nothing() {
        let (desktop, _) = merged_laptop("laptop-unkept");
        // Nothing listens there, so a request would fail another way.
        let closed = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let online = signed_in(&format!("http://{closed}"));
        desktop.act();
        // A key no store took yet, which the next start may replace.
        ledger::keep_key_outside_store(false);
        let refused = merge_due_cloud_backups(
            &desktop.db,
            &desktop.assets,
            &desktop.context,
            &Cloud(&online),
            &|| true,
        );
        assert_eq!(refused.unwrap_err().kind(), "locked");
    }

    #[test]
    fn refused_backup_not_downloaded_again() {
        // The refusal came after the whole download.
        let (desktop, mut listed) = merged_laptop("laptop-refused");
        // The server hands out a backup of another device as the laptop's.
        let phone = crate::backup::testing::Pc::new("phone-refused");
        phone.play(&phone.game("Celeste", None), 10);
        let backup = phone.back_up();
        let staging = desktop.context.app_dir.join("sealing");
        fs::create_dir_all(&staging).unwrap();
        let (archive, sealed) = (staging.join("backup.zip"), staging.join("backup.enc"));
        super::super::files::create_archive(&backup, &archive, |_| true).unwrap();
        crypto::encrypt_file(&archive, &sealed, &KEY).unwrap();
        listed.checksum = super::super::hash_file(&sealed).unwrap().1;
        listed.size_bytes = i64::try_from(fs::metadata(&sealed).unwrap().len()).unwrap();

        let download = fs::read(&sealed).unwrap();
        let (address, served) =
            crate::cloud::fake::serve_bytes(listing_and_download(&listed, Some(download)));
        let done = merge_due_from(&desktop, &address);
        assert_eq!(served.join().unwrap().len(), 4);
        assert_eq!(done[0].outcome, "error");
        let key = (merge::db_key(&desktop.db), "laptop-refused".to_owned());
        assert!(WAITING.lock().unwrap().contains_key(&key));

        // The next check only lists, and the refusal still waits for a newer
        // backup, which a try that failed to reach the server would not.
        let listing = serde_json::to_string(&[&listed]).unwrap();
        let (address, served) = crate::cloud::fake::serve(vec![("200 OK", listing)]);
        assert_eq!(merge_due_from(&desktop, &address), done);
        assert_eq!(served.join().unwrap().len(), 1);
        assert!(WAITING.lock().unwrap().contains_key(&key));
    }

    #[test]
    fn cut_short_download_tried_again() {
        // It goes again at the next check and never waits for a newer backup.
        let (desktop, listed) = merged_laptop("laptop-cut");
        for _ in 0..2 {
            let (address, served) =
                crate::cloud::fake::serve_bytes(listing_and_download(&listed, None));
            let done = merge_due_from(&desktop, &address);
            assert_eq!(done[0].outcome, "error");
            let requests = served.join().unwrap();
            assert_eq!(requests.len(), 4, "the download is asked for each time");
            assert!(
                requests[3]
                    .head
                    .contains(&format!("/backups/{}/download", listed.id))
            );
        }
        let key = (merge::db_key(&desktop.db), "laptop-cut".to_owned());
        assert!(!WAITING.lock().unwrap().contains_key(&key));
    }

    #[test]
    fn failed_preview_lets_copy_go() {
        // The preview fails after the download, as the PC's keys never come.
        let laptop = crate::backup::testing::Pc::new("laptop");
        let backup = laptop.back_up();
        let desktop = crate::backup::testing::Pc::new("desktop");
        let backup_id = uuid::Uuid::new_v4().to_string();
        let staged = staging_folder(&desktop.context, &backup_id).unwrap();
        fs::create_dir_all(&staged).unwrap();
        fs::rename(&backup, staged.join("backup")).unwrap();
        // The keys the laptop registered never come.
        let (address, served) = crate::cloud::fake::serve(vec![(
            "500 Internal Server Error",
            r#"{"error":{"message":"down"}}"#.into(),
        )]);
        let online = signed_in(&address);
        let cloud = Cloud(&online);

        desktop.act();
        assert!(
            preview_cloud_merge(&desktop.db, &desktop.context, &cloud, &backup_id, false).is_err()
        );
        served.join().unwrap();
        assert!(!staged.exists());
    }

    #[test]
    fn auto_links_by_launcher_id() {
        // An automatic merge links new games only by launcher id, never by title.
        let game = |id: &str, because: Option<&str>, counts_as: Option<&str>| merge::MergeGame {
            game_id: id.into(),
            suggested_game_id: because.map(|_| format!("ours-{id}")),
            suggested_because: because.map(str::to_owned),
            counts_as: counts_as.map(str::to_owned),
            ..merge::MergeGame::default()
        };
        let preview = MergePreview {
            games: vec![
                game("hades", Some("launcher"), None),
                game("celeste", Some("title"), None),
                game("doom", None, None),
                game("hades-epic", None, Some("hades")),
            ],
            ..MergePreview::default()
        };
        let choices: Vec<(String, Option<String>)> = automatic_choices(&preview)
            .into_iter()
            .map(|choice| (choice.game_id, choice.linked_game_id))
            .collect();
        assert_eq!(
            choices,
            [
                ("hades".to_owned(), Some("ours-hades".to_owned())),
                ("celeste".to_owned(), None),
                ("doom".to_owned(), None),
            ]
        );
    }
}
