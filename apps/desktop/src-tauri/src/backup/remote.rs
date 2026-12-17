// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Cloud backups. A cloud backup is an encrypted archive with the database
//! and the manifest. Artwork is uploaded apart from it, encrypted once per
//! image, and every backup that shows the same image refers to the same
//! upload, so artwork takes its space on the server only once. The server
//! answers a new backup with the images it lacks, which go up before the
//! archive.
//!
//! A device binds every file to what it is and moves the newest entry of
//! its PC's ledger on the server with each backup, see `writer`. It names
//! its PC by its tag, see `cloud::tags`. Backups an account made with 0.7
//! still open with the key of its passphrase, which the move to 0.8 took
//! along.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use log::warn;
use reqwest::Method;
use reqwest::blocking::{Body, RequestBuilder, Response};
use reqwest::header::CONTENT_TYPE;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use walkdir::WalkDir;
use zeroize::Zeroizing;

use super::crypto::{self, ArtworkNamer, Opener};
use super::files::{create_archive, extract_archive, relative_path};
use super::fingerprint;
use super::manifest::{is_intact, read_manifest};
use super::merge::instant;
use super::writer::{self, OwnKeys, Step, Writer};
use crate::AppContext;
use crate::assets::AssetManager;
use crate::backup::{
    BackupFileEntry, LocalBackupSummary, cleanup_staging_dir, export_local_backup, hash_file,
};
use crate::cloud::client::{
    Answer, Refusal, TOO_SOON, answer_wait, json_body, json_body_within, read, read_answer,
    read_answer_within,
};
use crate::cloud::session::Online;
use crate::cloud::tags::{self, Known, Tags};
use crate::constants::{
    ASSET_CACHE_DIR, BACKUP_KEY_BYTES, CLOUD_AFTER_PLAY_INTERVAL_SECS, CLOUD_ANSWER_MAX_BYTES,
    CLOUD_AUTO_BACKUP_INTERVAL_SECS, CLOUD_AUTO_BACKUP_SETTING, CLOUD_BACKUP_LIST_MAX_BYTES,
    CLOUD_BACKUP_RECORD_MAX_BYTES, CLOUD_DEVICE_LIST_MAX_BYTES, CLOUD_IMAGE_ID_HEX_CHARS,
    CLOUD_IMAGE_PAGE_IDS, CLOUD_IMAGE_PAGE_MAX_BYTES, CLOUD_IMAGE_PAGES_MAX,
    CLOUD_LEAST_TRANSFER_BYTES_PER_SEC, CLOUD_LEDGER_KEY_LIST_MAX_BYTES,
    CLOUD_MISSED_ARTWORK_SETTING, CLOUD_PACE_MAX_SECS, CLOUD_REQUEST_TIMEOUT, CLOUD_TRANSFER_GRACE,
    CLOUD_UPLOAD_LOCK_WAIT, CLOUD_UPLOADED_SETTING, CLOUD_WRITER_LIST_MAX_BYTES, DATABASE_FILE,
    DEVICE_ID_MAX_CHARS, PHONE_CLOUD_BACKUP_INTERVAL_SECS, SERVER_ADDRESS_MAX_BYTES,
};
use crate::db::connection::Database;
use crate::db::repo::{devices, settings};
use crate::error::{Result, VaultimeError};
use crate::integrity::ledger;
use crate::tracking::engine::TrackingEngine;

/// Where cloud transfers stage their files, and cloud backups wait between
/// their merge preview and their merge.
pub(crate) const CLOUD_STAGING_DIR: &str = ".cloud-staging";
const ARCHIVE_FORMAT: &str = "zip";
/// Maps every artwork file of a backup to the blob that holds it.
const ARTWORK_INDEX_FILE: &str = "artwork.json";

/// The account whose server refused a backup of this device as too soon
/// after the last, and when it takes the next, by the monotonic clock, so a
/// clock set on this device moves it neither way.
static NEXT_TAKEN: Mutex<Option<(String, Instant)>> = Mutex::new(None);

/// Notes that the server of `account` takes the next backup in `secs`, at
/// most `CLOUD_PACE_MAX_SECS`.
fn note_pace(account: &str, secs: i64) {
    let wait = Duration::from_secs(secs.clamp(0, CLOUD_PACE_MAX_SECS).unsigned_abs());
    if let Some(taken) = Instant::now().checked_add(wait) {
        *NEXT_TAKEN.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((account.to_owned(), taken));
    }
}

/// How long after `now` the server of `account` takes the next backup of
/// this device, none when it takes one now.
fn paced(account: &str, now: Instant) -> Option<Duration> {
    NEXT_TAKEN
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .filter(|(paced, taken)| paced == account && now < *taken)
        .map(|(_, taken)| taken.saturating_duration_since(now))
}

/// How old this device's newest cloud backup must be before the automatic
/// one goes, see `back_up_if_due`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Floor {
    /// A day on a PC, and past the server's floor between two backups on a
    /// phone, which syncs through its backups.
    Usual,
    /// An hour, once play ended on a PC, see `after_play`.
    AfterPlay,
}

impl Floor {
    fn secs(self) -> i64 {
        match self {
            _ if cfg!(mobile) => PHONE_CLOUD_BACKUP_INTERVAL_SECS,
            Self::Usual => CLOUD_AUTO_BACKUP_INTERVAL_SECS,
            Self::AfterPlay => CLOUD_AFTER_PLAY_INTERVAL_SECS,
        }
    }
}

/// What a look at the automatic cloud backup came to.
#[derive(Debug)]
pub enum Checked {
    Uploaded(Box<RemoteBackupUploadResult>),
    /// None is due: the switch is off, this device holds nothing of the
    /// player's own, or nothing changed since its newest backup.
    Unneeded,
    /// One is due once the newest backup is as old as its floor asks, or
    /// once the server's pace lets the next one in, after the wait named,
    /// when it is known.
    Later(Option<Duration>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, rename = "CloudBackupPayloadSummary")
)]
pub struct RemoteBackupPayloadSummary {
    pub local_backup_id: String,
    pub backup_version: u32,
    pub created_at: String,
    pub app_version: String,
    pub source_device_id: String,
    pub overall_checksum: String,
    pub games_count: i64,
    pub sessions_count: i64,
    pub assets_count: i64,
    pub asset_file_count: usize,
    pub archive_format: String,
    pub encryption: String,
    pub archive_checksum: String,
    pub archive_size_bytes: u64,
    /// Size of the artwork the backup restores. It is stored apart from the
    /// archive, once for all backups.
    #[serde(default)]
    pub artwork_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, rename = "CloudBackupRestoreSummary")
)]
pub struct RemoteBackupRestoreSummary {
    pub created_at: String,
    pub source_device_id: String,
    pub overall_checksum: String,
    pub games_count: i64,
    pub sessions_count: i64,
    pub assets_count: i64,
    pub asset_file_count: usize,
    /// The PC this one continues as after the restore, if it took one over.
    pub continues_as: Option<crate::integrity::ledger::Takeover>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, rename = "CloudBackupRecord"))]
pub struct RemoteBackupRecord {
    pub id: String,
    pub label: Option<String>,
    pub storage_key: String,
    pub checksum: String,
    pub size_bytes: i64,
    pub backup_created_at: String,
    pub uploaded_at: String,
    pub status: String,
    pub client_device_id: Option<String>,
    pub metadata_json: Option<Value>,
    /// The key that wrote the backup's PC and the newest entry of its
    /// ledger the backup holds, for backups from 0.8 on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub writer_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub head_sequence: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub head_hash: Option<String>,
    /// Seconds since the server took the backup, by its own clock, so its
    /// age never depends on this device's. Servers from before it send none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub age_secs: Option<i64>,
}

impl RemoteBackupRecord {
    /// What the backup file is bound to, empty for one of 0.7: the PC as
    /// the server names it, by its tag or, before tags, its id. With
    /// `known`, as a file sealed before tags is, by the id it names.
    fn context(&self, account: &str, known: Option<&Known>) -> String {
        let listed = self
            .metadata_json
            .as_ref()
            .and_then(|metadata| metadata.get(SOURCE_PC_FIELD)?.as_str());
        let pc = match known {
            Some(known) => listed.and_then(|pc| known.id_of(pc)),
            None => listed,
        };
        match (pc, self.head_sequence, self.head_hash.as_deref()) {
            (Some(pc), Some(sequence), Some(hash)) => {
                crypto::backup_context(account, pc, (sequence, hash))
            }
            _ => String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, rename = "CloudBackupUploadResult")
)]
pub struct RemoteBackupUploadResult {
    pub backup: RemoteBackupRecord,
    pub payload_summary: RemoteBackupPayloadSummary,
    /// Artwork files that were new to the server.
    pub artwork_uploaded: usize,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, rename = "CloudBackupRestoreResult")
)]
pub struct RemoteBackupRestoreResult {
    pub backup: RemoteBackupRecord,
    pub restored_summary: RemoteBackupRestoreSummary,
}

/// A new backup. Its label, counts and times go sealed in its metadata.
#[derive(Debug, Serialize)]
struct CreateBackupRequest<'a> {
    checksum: &'a str,
    metadata_json: Value,
    blob_ids: &'a [String],
    #[serde(flatten)]
    ledger: &'a LedgerMove,
}

/// How a backup brings its PC's ledger on the server from the entry the
/// server holds, `base`, to `head`, signed by the key that writes it.
#[derive(Debug, Serialize)]
struct LedgerMove {
    ledger_device_id: String,
    writer_key: String,
    base_sequence: i64,
    base_hash: String,
    head_sequence: i64,
    head_hash: String,
    writer_signature: String,
    handover_signature: Option<String>,
}

/// A backup the server made, with the artwork it names that the account
/// lacks.
#[derive(Debug, Deserialize)]
struct CreatedBackup {
    #[serde(flatten)]
    backup: RemoteBackupRecord,
    missing_blob_ids: Vec<String>,
}

/// One artwork file of a backup and the blob it is stored as.
struct ArtworkFile {
    /// Path inside the backup folder, with forward slashes.
    path: String,
    blob_id: String,
    bytes: u64,
}

/// Where the account's backups are and the keys that open them: this
/// device's sign-in. The caller loads it, so backups never reach the
/// credential store.
pub struct Cloud<'a>(pub &'a Online);

/// The API a signed in device talks to.
struct Api<'a>(&'a Online);

impl<'a> Api<'a> {
    fn new(cloud: &Cloud<'a>) -> Result<Self> {
        Ok(Self(cloud.0))
    }

    /// Sends the request `build` makes for `route`, renewing the sign-in
    /// once when the server refuses its token.
    fn exchange(
        &self,
        method: &Method,
        route: &str,
        build: impl Fn(RequestBuilder) -> Result<RequestBuilder>,
    ) -> Result<Answer<Response>> {
        let path = format!("/v2{route}");
        self.0
            .exchange(|server, token| build(server.request(method.clone(), &path, Some(token))))
    }

    fn json<T: DeserializeOwned>(
        &self,
        method: Method,
        route: &str,
        body: Option<&impl Serialize>,
    ) -> Result<Answer<T>> {
        read_answer(self.exchange(&method, route, |request| {
            Ok(match body {
                Some(body) => json_body(request, body),
                None => request,
            })
        })?)
    }

    fn get<T: DeserializeOwned>(&self, route: &str) -> Result<T> {
        self.json(Method::GET, route, None::<&()>)?
            .map_err(Refusal::into_error)
    }

    /// The list at `route`, whose answer holds at most `largest` bytes,
    /// waited for as long as that takes.
    fn list<T: DeserializeOwned>(&self, route: &str, largest: usize) -> Result<T> {
        let answer = self.exchange(&Method::GET, route, |request| {
            Ok(request.timeout(answer_wait(0, largest)))
        })?;
        read_answer_within(answer, largest)?.map_err(Refusal::into_error)
    }

    /// Sends `body` to `route` and reads an answer of at most `largest`
    /// bytes, waiting for both as long as they take.
    fn post_within<T: DeserializeOwned>(
        &self,
        route: &str,
        body: &impl Serialize,
        largest: usize,
    ) -> Result<Answer<T>> {
        let answer = self.exchange(&Method::POST, route, |request| {
            Ok(json_body_within(request, body, largest))
        })?;
        read_answer_within(answer, largest)
    }

    /// Streams the answer to `route` into `destination`, which holds at
    /// most `at_most` bytes.
    fn download(&self, route: &str, destination: &Path, at_most: u64) -> Result<()> {
        match self.try_download(route, destination, at_most)? {
            Download::Came => Ok(()),
            Download::Gone => Err(VaultimeError::Cloud(
                "the cloud server no longer holds the file".into(),
            )),
            Download::TooLarge => Err(VaultimeError::Cloud(
                "the cloud server sent more than the file holds".into(),
            )),
        }
    }

    /// `download`, which tells a file the server no longer holds or sends
    /// larger than it is from the errors worth another try.
    fn try_download(&self, route: &str, destination: &Path, at_most: u64) -> Result<Download> {
        let answer = self.exchange(&Method::GET, route, |request| {
            Ok(request.timeout(transfer_wait(at_most)))
        })?;
        let mut response = match answer {
            Ok(response) => response,
            Err(refusal) if refusal.status == reqwest::StatusCode::NOT_FOUND => {
                return Ok(Download::Gone);
            }
            Err(refusal) => return Err(refusal.into_error()),
        };
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(map_backup_io)?;
        }
        let mut file = File::create(destination).map_err(map_backup_io)?;
        // A server that sends more than the file holds never fills the disk.
        let mut capped = response.by_ref().take(at_most.saturating_add(1));
        let copied = std::io::copy(&mut capped, &mut file).map_err(map_backup_io)?;
        if copied > at_most {
            drop(file);
            let _ = fs::remove_file(destination);
            return Ok(Download::TooLarge);
        }
        file.flush().map_err(map_backup_io)?;
        Ok(Download::Came)
    }

    /// Uploads the file at `source` to `route`.
    fn put_file<T: DeserializeOwned>(&self, route: &str, source: &Path) -> Result<T> {
        self.exchange(&Method::PUT, route, |request| {
            let file = File::open(source).map_err(map_backup_io)?;
            let size = file.metadata().map_err(map_backup_io)?.len();
            Ok(request
                .timeout(transfer_wait(size))
                .header(CONTENT_TYPE, "application/octet-stream")
                .body(Body::from(file)))
        })?
        .map_err(Refusal::into_error)
        .and_then(read)
    }
}

/// How long a transfer of `bytes` may take: what its size and the largest
/// answer that lists nothing take at the server's least rate after its
/// grace, the time of its answer and the longest an upload waits for
/// another of its account, so Vaultime never gives up on one the server
/// still takes.
fn transfer_wait(bytes: u64) -> Duration {
    let answer = u64::try_from(CLOUD_ANSWER_MAX_BYTES).unwrap_or(u64::MAX);
    let paced = Duration::from_secs(
        bytes
            .saturating_add(answer)
            .div_ceil(CLOUD_LEAST_TRANSFER_BYTES_PER_SEC),
    );
    CLOUD_UPLOAD_LOCK_WAIT + CLOUD_REQUEST_TIMEOUT + CLOUD_TRANSFER_GRACE + paced
}

/// How a download went, apart from errors worth another try.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Download {
    Came,
    /// The server no longer holds the file.
    Gone,
    /// The server sent more than the file holds, so it is another file.
    TooLarge,
}

/// The keys of the account's backups and the account they are bound to.
struct Keys {
    encrypt: Zeroizing<[u8; BACKUP_KEY_BYTES]>,
    names: Zeroizing<[u8; BACKUP_KEY_BYTES]>,
    namer: ArtworkNamer,
    /// How 0.7 named images, for an account that moved from it.
    namer_of_0_7: Option<ArtworkNamer>,
    legacy: Option<Zeroizing<[u8; BACKUP_KEY_BYTES]>>,
    account: String,
}

impl Keys {
    fn of(cloud: &Cloud) -> Result<Self> {
        let online = cloud.0;
        Ok(Self {
            encrypt: online.key.backup_key(),
            names: online.key.names_key(),
            namer: ArtworkNamer::with_key(&online.key.artwork_key())?,
            namer_of_0_7: online.key.legacy().map(ArtworkNamer::new).transpose()?,
            legacy: online.key.legacy().copied().map(Zeroizing::new),
            account: online.account_id.clone(),
        })
    }

    /// The id the image at `path` goes up under: the name 0.7 gave it where
    /// the account holds it so, among `held`, so it never goes up again,
    /// else the account's own. New images never take names of 0.7, which
    /// are only as hard to guess as the passphrase they came from. Both
    /// names come from one read, as `held_images` read the image once
    /// already.
    fn artwork_id(&self, path: &Path, held: &HashSet<String>) -> Result<String> {
        let Some(old_namer) = &self.namer_of_0_7 else {
            return self.namer.id(path);
        };
        let [old, own] = old_namer.ids_with(&self.namer, path)?;
        Ok(if held.contains(&old) { old } else { own })
    }

    /// The names 0.7 gives the images in `cache_dir` that the account holds
    /// so, read a page at a time. Only those stay in memory, and the pages
    /// end past the largest of them.
    fn held_images(&self, api: &Api, cache_dir: &Path) -> Result<HashSet<String>> {
        let Some(old_namer) = &self.namer_of_0_7 else {
            return Ok(HashSet::new());
        };
        let named = names_of_images(old_namer, cache_dir)?;
        let mut held = HashSet::new();
        let Some(largest) = named.last() else {
            return Ok(held);
        };
        let mut after: Option<String> = None;
        for _ in 0..CLOUD_IMAGE_PAGES_MAX {
            let route = match &after {
                Some(id) => format!("/blobs?after={id}"),
                None => "/blobs".to_owned(),
            };
            let page: Vec<String> = api.list(&route, CLOUD_IMAGE_PAGE_MAX_BYTES)?;
            let full = page.len() >= CLOUD_IMAGE_PAGE_IDS;
            let Some(last) = page.last().cloned() else {
                break;
            };
            held.extend(page.into_iter().filter(|id| named.contains(id)));
            // Ids are lowercase hex of one length, which the server orders
            // as their bytes. A page that does not go on ends the list too.
            if !full || last >= *largest || after.as_ref().is_some_and(|after| last <= *after) {
                break;
            }
            after = Some(last);
        }
        Ok(held)
    }

    /// Encrypts `plain` into `sealed`, bound to what `context` names for
    /// the account.
    fn seal(
        &self,
        plain: &Path,
        sealed: &Path,
        context: impl FnOnce(&str) -> String,
    ) -> Result<()> {
        crypto::encrypt_padded(plain, sealed, &self.encrypt, &context(&self.account))
    }

    /// Opens what `seal` sealed, and files of 0.7, which are bound to
    /// nothing, with the key of 0.7.
    fn open(
        &self,
        sealed: &Path,
        plain: &Path,
        context: impl FnOnce(&str) -> String,
    ) -> Result<()> {
        let context = context(&self.account);
        let opener = Opener {
            key: &self.encrypt,
            context: &context,
            before_tags: None,
            legacy: self.legacy.as_deref(),
        };
        crypto::open_file(sealed, plain, &opener)
    }

    /// `open`, telling a failure of this device from what `sealed` holds:
    /// false where it does not open, an error where a read or a write
    /// failed here.
    fn opens(
        &self,
        sealed: &Path,
        plain: &Path,
        context: impl FnOnce(&str) -> String,
    ) -> Result<bool> {
        let input = File::open(sealed).map_err(map_backup_io)?;
        let output = std::io::BufWriter::new(File::create(plain).map_err(map_backup_io)?);
        self.opens_into(input, output, context)
    }

    /// `opens` from `input` into `output`.
    fn opens_into(
        &self,
        input: impl Read,
        output: impl Write,
        context: impl FnOnce(&str) -> String,
    ) -> Result<bool> {
        let context = context(&self.account);
        let opener = Opener {
            key: &self.encrypt,
            context: &context,
            before_tags: None,
            legacy: self.legacy.as_deref(),
        };
        let (mut input, mut output) = (Noting::new(input), Noting::new(output));
        let result = crypto::open_into(&mut input, &mut output, &opener);
        let failed = input.failed.take();
        match failed.or_else(|| output.failed.take()) {
            Some(error) => Err(map_backup_io(error)),
            None => Ok(result.is_ok()),
        }
    }

    /// Opens the archive of `backup`, also one sealed before devices went by
    /// tags, which is bound to its PC's id, as far as `known` names it.
    fn open_backup(
        &self,
        sealed: &Path,
        plain: &Path,
        backup: &RemoteBackupRecord,
        known: &Known,
    ) -> Result<()> {
        let context = backup.context(&self.account, None);
        let before_tags = backup.context(&self.account, Some(known));
        let opener = Opener {
            key: &self.encrypt,
            context: &context,
            before_tags: Some(before_tags.as_str()).filter(|before| *before != context),
            legacy: self.legacy.as_deref(),
        };
        crypto::open_file(sealed, plain, &opener)
    }
}

/// Passes reads and writes on and keeps the first error, so a failure of
/// this device is told apart from what a file holds.
struct Noting<T> {
    inner: T,
    failed: Option<std::io::Error>,
}

impl<T> Noting<T> {
    fn new(inner: T) -> Self {
        Self {
            inner,
            failed: None,
        }
    }

    fn note<V>(&mut self, result: std::io::Result<V>) -> std::io::Result<V> {
        if let Err(error) = &result
            && error.kind() != std::io::ErrorKind::Interrupted
            && self.failed.is_none()
        {
            self.failed = Some(std::io::Error::new(error.kind(), error.to_string()));
        }
        result
    }
}

impl<R: Read> Read for Noting<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let result = self.inner.read(buf);
        self.note(result)
    }
}

impl<W: Write> Write for Noting<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let result = self.inner.write(buf);
        self.note(result)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let result = self.inner.flush();
        self.note(result)
    }
}

/// The keys that open the PC names of the account's backups. An account
/// that moved from 0.7 has backups whose names its 0.7 key sealed.
pub(crate) fn names_keys(cloud: &Cloud) -> Vec<Zeroizing<[u8; BACKUP_KEY_BYTES]>> {
    let key = &cloud.0.key;
    [
        Some(key.names_key()),
        key.legacy().copied().map(Zeroizing::new),
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub fn upload_remote_backup(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    cloud: &Cloud,
) -> Result<RemoteBackupUploadResult> {
    // The server and the devices that read it would know a key or pins this
    // PC may not keep.
    ledger::ensure_shareable()?;
    let listed = list_backups(cloud)?;
    // Read before the export, so a change made meanwhile counts as not
    // uploaded yet.
    let fingerprint = Known::of(db, &cloud.0.key).and_then(|known| {
        fingerprint::of_upload(db, asset_manager.cache_dir(), &in_account(&listed, &known))
    });
    let result = upload(db, asset_manager, app_context, cloud, &listed, None)?;
    match fingerprint {
        Ok(fingerprint) => remember_upload(db, &result.backup.id, &fingerprint),
        Err(error) => warn!("no fingerprint for the cloud backup: {error}"),
    }
    Ok(result)
}

/// The id of this PC's last cloud backup and the fingerprint of what it
/// held.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Uploaded {
    backup_id: String,
    fingerprint: String,
}

/// Adds an upload to the history of backups, whichever started it. A
/// failure here fails no upload.
pub(crate) fn note_upload(db: &Database, result: &RemoteBackupUploadResult) {
    let summary = &result.payload_summary;
    if let Err(error) = crate::db::repo::backup_snapshots::create_snapshot(
        db,
        Some(&summary.source_device_id),
        &summary.overall_checksum,
        Some(&result.backup.storage_key),
        Some("Cloud backup"),
    ) {
        warn!("failed to record backup snapshot: {error}");
    }
}

fn remember_upload(db: &Database, backup_id: &str, fingerprint: &str) {
    let uploaded = Uploaded {
        backup_id: backup_id.to_owned(),
        fingerprint: fingerprint.to_owned(),
    };
    let stored = serde_json::to_string(&uploaded).unwrap_or_default();
    if let Err(error) = settings::set_setting(db, CLOUD_UPLOADED_SETTING, &stored) {
        warn!("could not note the cloud backup: {error}");
    }
}

/// Uploads this device's automatic cloud backup when one is due, once its
/// newest is as old as `floor` asks.
pub fn back_up_if_due(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    online: &Online,
    floor: Floor,
) -> Result<Checked> {
    if settings::get_setting(db, CLOUD_AUTO_BACKUP_SETTING)?.as_deref() == Some("false") {
        return Ok(Checked::Unneeded);
    }
    if !super::holds_own(db)? {
        return Ok(Checked::Unneeded);
    }
    // Its pins and the signature of its ledger wait for the key.
    ledger::ensure_shareable()?;
    // A server that paces backups more slowly said when it takes the next,
    // so none is made before.
    if let Some(wait) = paced(&online.account_id, Instant::now()) {
        return Ok(Checked::Later(Some(wait)));
    }
    let cloud = Cloud(online);
    let this = ledger::this_device()?;
    let listed = list_backups(&cloud)?;
    let known = Known::of(db, &online.key)?;
    let in_account = in_account(&listed, &known);
    // The server lists the backup it took last first, whatever its clock
    // said.
    let newest = listed.iter().find(|backup| {
        backup.status == "complete"
            && source_of(backup).is_some_and(|pc| known.tags().names(pc, &this))
    });
    let last: Option<Uploaded> = settings::get_setting(db, CLOUD_UPLOADED_SETTING)?
        .and_then(|stored| serde_json::from_str(&stored).ok());
    let fingerprint = fingerprint::of_upload(db, asset_manager.cache_dir(), &in_account)?;
    match due(
        newest,
        last.as_ref(),
        &fingerprint,
        Utc::now(),
        floor.secs(),
    ) {
        Due::Now => {}
        Due::Unchanged => return Ok(Checked::Unneeded),
        Due::In(wait) => return Ok(Checked::Later(Some(wait))),
    }
    let result = match upload(
        db,
        asset_manager,
        app_context,
        &cloud,
        &listed,
        Some(AUTOMATIC_LABEL),
    ) {
        // Too soon for the server is no failure, the next check goes on.
        Err(VaultimeError::Busy(_)) => {
            return Ok(Checked::Later(paced(&online.account_id, Instant::now())));
        }
        other => other?,
    };
    remember_upload(db, &result.backup.id, &fingerprint);
    Ok(Checked::Uploaded(Box::new(result)))
}

/// The devices `known` here with a complete backup among `listed`, the
/// account's.
fn in_account(listed: &[RemoteBackupRecord], known: &Known) -> HashSet<String> {
    listed
        .iter()
        .filter(|backup| backup.status == "complete")
        .filter_map(|backup| Some(known.id_of(source_of(backup)?)?.to_owned()))
        .collect()
}

/// The PC a backup is of, as the server names it.
pub(crate) fn source_of(backup: &RemoteBackupRecord) -> Option<&str> {
    backup
        .metadata_json
        .as_ref()?
        .get(SOURCE_PC_FIELD)?
        .as_str()
}

/// Whether the automatic cloud backup is due.
#[derive(Debug, PartialEq, Eq)]
enum Due {
    Now,
    /// Nothing changed since the newest backup.
    Unchanged,
    /// Something changed, and the newest backup is old enough after this.
    In(Duration),
}

/// Whether the automatic cloud backup is due: this PC has none on the
/// server, or it changed since `last`, its last upload, and its newest is
/// `interval_secs` old by the server's clock. Only a server that sends no
/// age leaves it to this device's clock, `now`.
fn due(
    newest: Option<&RemoteBackupRecord>,
    last: Option<&Uploaded>,
    fingerprint: &str,
    now: DateTime<Utc>,
    interval_secs: i64,
) -> Due {
    let Some(newest) = newest else {
        return Due::Now;
    };
    if last.is_some_and(|last| last.backup_id == newest.id && last.fingerprint == fingerprint) {
        return Due::Unchanged;
    }
    let age = match newest.age_secs {
        Some(age) => Some(age),
        None => instant(&newest.uploaded_at).map(|at| (now - at).num_seconds()),
    };
    match age {
        // A clock behind the backup waits no longer than the floor.
        Some(age) if age < interval_secs => Due::In(Duration::from_secs(
            (interval_secs - age).clamp(0, interval_secs).unsigned_abs(),
        )),
        _ => Due::Now,
    }
}

/// Uploads a backup of this PC to the account whose backups are `listed`.
fn upload(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    cloud: &Cloud,
    listed: &[RemoteBackupRecord],
    label: Option<&str>,
) -> Result<RemoteBackupUploadResult> {
    let _uploading = uploads();
    let staging_dir = create_staging_dir(&app_context.app_dir, "upload")?;

    let result = (|| {
        let online = cloud.0;
        let api = Api::new(cloud)?;
        let keys = Keys::of(cloud)?;
        // Read before anything goes up, so no read after it fails an upload
        // that went through.
        let known = Known::of(db, &online.key)?;
        let writers = move_to_tags(online, listed, &known)?;
        let images = keys.held_images(&api, asset_manager.cache_dir())?;
        // A PC another install backs up as learns it before the export. The
        // check reads the ledger as a restore leaves it, never halfway.
        let step = {
            let _ledger = super::ledger_moves(db);
            let tag = Tags::of(&online.key).tag(&ledger::this_device()?);
            let writer = writers.iter().find(|writer| writer.ledger_device_id == tag);
            db.with_conn(|conn| step_of(conn, online, (writer, &tag)))?
                .0
        };
        if step == Step::Moved {
            return Err(VaultimeError::WriterMoved(MOVED.into()));
        }
        // Reads, merges and restores wait only for the work on this PC,
        // never for the server.
        let prepared = {
            let _ledger = super::ledger_moves(db);
            let context = (asset_manager, app_context, staging_dir.as_path());
            prepare(db, context, online, (&keys, &images), &writers, label)?
        };
        let ledger = &prepared.ledger;
        if prepared.registers {
            let head = (ledger.head_sequence, ledger.head_hash.as_str());
            let key = (ledger.writer_key.as_str(), prepared.other_keys.as_slice());
            register_writer(online, &ledger.ledger_device_id, key, head)?;
        }
        let request = UploadRequest {
            pc_tag: &ledger.ledger_device_id,
            pc_name: prepared.pc_name.as_deref(),
            summary: &prepared.summary,
            checksum: &prepared.payload_summary.archive_checksum,
            blob_ids: &unique_blob_ids(&prepared.artwork),
            ledger,
        };

        let created = create_backup(&api, &request)?;
        let artwork_uploaded = upload_artwork(
            &api,
            &keys,
            &prepared.backup_dir,
            &prepared.artwork,
            &created.missing_blob_ids,
            &staging_dir,
        )?;
        let mut backup = api.put_file(
            &format!("/backups/{}/content", created.backup.id),
            &prepared.archive,
        )?;
        open_record(&mut backup, &keys.names, &known);

        Ok(RemoteBackupUploadResult {
            backup,
            payload_summary: prepared.payload_summary,
            artwork_uploaded,
        })
    })();

    cleanup_staging_dir(&staging_dir);
    result
}

/// Held while this PC moves its ledger on the server, so two uploads, or an
/// upload and taking the PC's place back, never continue the same entry.
static UPLOADS: Mutex<()> = Mutex::new(());

fn uploads() -> MutexGuard<'static, ()> {
    UPLOADS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A backup of this PC, sealed and signed, ready to go up.
struct Prepared {
    /// The exported backup, with its artwork, which goes up apart.
    backup_dir: PathBuf,
    artwork: Vec<ArtworkFile>,
    /// The sealed archive.
    archive: PathBuf,
    payload_summary: RemoteBackupPayloadSummary,
    ledger: LedgerMove,
    /// Whether the account registers the PC's key before the backup.
    registers: bool,
    /// The PC's other keys that come along, read with the ledger.
    other_keys: Vec<String>,
    pc_name: Option<String>,
    summary: String,
}

/// Exports, seals and signs a backup of this PC in a staging folder, from
/// `writers`, the server's writers of the account's PCs. The caller holds
/// the ledger lock, so the key that signs is the one of the ledger the
/// backup holds.
fn prepare(
    db: &Database,
    (asset_manager, app_context, staging_dir): (&AssetManager, &AppContext, &Path),
    online: &Online,
    (keys, images): (&Keys, &HashSet<String>),
    writers: &[Writer],
    label: Option<&str>,
) -> Result<Prepared> {
    db.with_transaction(ledger::begin_this_key)?.keep()?;
    let export_root = staging_dir.join("export");
    fs::create_dir_all(&export_root).map_err(map_backup_io)?;

    let local_summary = export_local_backup(db, asset_manager, app_context, &export_root)?;
    let backup_dir = PathBuf::from(&local_summary.backup_path);
    let pc = local_summary.source_device_id.clone();
    let tag = Tags::of(&online.key).tag(&pc);
    // The backup is bound to the newest entry of this PC's ledger it holds.
    let (head_sequence, head_hash) = backup_head(&backup_dir)?;
    let head = (head_sequence, head_hash.as_str());

    let artwork = index_artwork(&backup_dir, keys, images)?;
    write_artwork_index(&backup_dir, &artwork)?;

    let archive_path = staging_dir.join(format!("{}.zip", local_summary.backup_id));
    create_archive(&backup_dir, &archive_path, |path| {
        !path.starts_with(&format!("{ASSET_CACHE_DIR}/"))
    })?;
    let archive = staging_dir.join(format!("{}.enc", local_summary.backup_id));
    keys.seal(&archive_path, &archive, |account| {
        crypto::backup_context(account, &tag, head)
    })?;

    let (archive_size_bytes, archive_checksum) = hash_file(&archive)?;
    let payload_summary = payload_summary_from_local(
        &local_summary,
        (crypto::SCHEME_PADDED, archive_checksum),
        archive_size_bytes,
        artwork.iter().map(|file| file.bytes).sum(),
    );
    let writer = writers.iter().find(|writer| writer.ledger_device_id == tag);
    let (ledger, registers) = move_ledger(
        online,
        &backup_dir,
        (writer, &tag),
        head,
        &payload_summary.archive_checksum,
    )?;
    let pc_name = devices::get_device(db, &pc)
        .ok()
        .and_then(|device| device.name)
        .map(|name| crypto::seal_pc_name(&name, &keys.names))
        .transpose()?;
    let summary = seal_summary(&payload_summary, label, &keys.names)?;
    let other_keys = other_keys(&ledger.writer_key)?;
    Ok(Prepared {
        backup_dir,
        artwork,
        archive,
        payload_summary,
        ledger,
        registers,
        other_keys,
        pc_name,
        summary,
    })
}

/// The newest entry of this PC's ledger in the exported backup, which the
/// backup is bound to and brings the server's ledger of this PC to.
fn backup_head(backup_dir: &Path) -> Result<(i64, String)> {
    let conn = open_backup_db(backup_dir)?;
    ledger::this_tail(&conn)?.ok_or_else(|| {
        VaultimeError::Integrity(concat!("the ledger of this ", device!(), " is empty").into())
    })
}

fn open_backup_db(backup_dir: &Path) -> Result<Connection> {
    Connection::open_with_flags(
        backup_dir.join(DATABASE_FILE),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(|error| VaultimeError::Backup(format!("failed to read the exported backup: {error}")))
}

/// Shown when another install now backs up as this PC.
const MOVED: &str = concat!(
    "another Vaultime now backs up as this ",
    device!(),
    ". If this is the one you use, take its place back on the Cloud page."
);

/// How this backup moves the server's ledger of the PC `tag` names to
/// `head`: from the entry the server holds, that of `writer`, after a
/// handover by an earlier key of this PC, or from `head` itself when the
/// account registers the PC's key first, which the second value says.
fn move_ledger(
    online: &Online,
    backup_dir: &Path,
    (writer, tag): (Option<&Writer>, &str),
    head: (i64, &str),
    checksum: &str,
) -> Result<(LedgerMove, bool)> {
    let conn = open_backup_db(backup_dir)?;
    let account = &online.account_id;
    let (step, handover) = step_of(&conn, online, (writer, tag))?;
    let base: (i64, String) = match (step, writer) {
        (Step::Continue | Step::HandOver, Some(writer)) => {
            (writer.head_sequence, writer.head_hash.clone())
        }
        (Step::Register | Step::Reclaim, _) => (head.0, head.1.to_owned()),
        _ => return Err(VaultimeError::WriterMoved(MOVED.into())),
    };
    let message = writer::backup_message(account, tag, (base.0, &base.1), head, checksum);
    let (writer_key, writer_signature) = ledger::sign(message.as_bytes())?;
    let registers = matches!(step, Step::Register | Step::Reclaim);
    let ledger = LedgerMove {
        ledger_device_id: tag.to_owned(),
        writer_key,
        base_sequence: base.0,
        base_hash: base.1,
        head_sequence: head.0,
        head_hash: head.1.to_owned(),
        writer_signature,
        handover_signature: handover.filter(|_| step == Step::HandOver),
    };
    Ok((ledger, registers))
}

/// How this PC's next backup continues from `writer`, the server's writer
/// of the PC `tag` names, by the ledger in `conn`, and the handover an
/// earlier key of this PC signs for it.
fn step_of(
    conn: &Connection,
    online: &Online,
    (writer, tag): (Option<&Writer>, &str),
) -> Result<(Step, Option<String>)> {
    let current = ledger::key_id()?;
    let taken_over = ledger::taken_over_keys(conn)?;
    let own = OwnKeys {
        current: &current,
        taken_over: &taken_over,
    };
    // An earlier key of this PC, which a restore replaced, hands over to the
    // current one, from the newest entry the server holds.
    let handover = match writer {
        Some(writer) => {
            let message =
                writer::handover_message(&online.account_id, tag, writer.head(), &current);
            ledger::sign_as(&writer.key, message.as_bytes())?
        }
        None => None,
    };
    let step = writer::step(
        writer,
        &own,
        |key, (sequence, hash)| ledger::holds(conn, key, sequence, hash),
        |_| handover.is_some(),
    )?;
    Ok((step, handover))
}

/// A device of the account as the server lists it.
#[derive(Deserialize)]
struct ListedDevice {
    client_device_id: String,
}

/// Moves what the server files under the ids of devices this one knows to
/// their tags, as older apps named them by their ids, before this PC moves
/// its ledger, which the server holds under its tag. Its backups are
/// `listed`. Returns the writers of the account's PCs as they are then.
fn move_to_tags(
    online: &Online,
    listed: &[RemoteBackupRecord],
    known: &Known,
) -> Result<Vec<Writer>> {
    let writers: Vec<Writer> = online.list("/v2/writers", CLOUD_WRITER_LIST_MAX_BYTES)?;
    let registered: Vec<LedgerKeysRecord> =
        online.list("/v2/ledger-keys", CLOUD_LEDGER_KEY_LIST_MAX_BYTES)?;
    let devices: Vec<ListedDevice> = online.list("/v2/devices", CLOUD_DEVICE_LIST_MAX_BYTES)?;
    let clear: BTreeSet<String> = listed
        .iter()
        .filter_map(source_of)
        .chain(
            writers
                .iter()
                .map(|writer| writer.ledger_device_id.as_str()),
        )
        .chain(registered.iter().map(|pc| pc.ledger_device_id.as_str()))
        .chain(
            devices
                .iter()
                .map(|device| device.client_device_id.as_str()),
        )
        .filter(|name| !tags::is_tag(name) && known.knows(name))
        .map(str::to_owned)
        .collect();
    if clear.is_empty() {
        return Ok(writers);
    }
    let ids: Vec<&str> = clear.iter().map(String::as_str).collect();
    tags::move_listed(online, &ids)?;
    // Where a tag held a writer already, the server kept that one, so its
    // list says which stays.
    online.list("/v2/writers", CLOUD_WRITER_LIST_MAX_BYTES)
}

/// Lets `key` write the ledger of the PC `tag` names from `head` on, signed
/// by the account key, for the first backup of a PC or a PC this one took
/// over. The PC's other keys, `others` from `other_keys`, come along, so a
/// first merge of play they signed asks nothing.
fn register_writer(
    online: &Online,
    tag: &str,
    (key, others): (&str, &[String]),
    head: (i64, &str),
) -> Result<()> {
    let body = json!({
        "ledger_device_id": tag,
        "writer_key": key,
        "head_sequence": head.0,
        "head_hash": head.1,
        "other_keys": others,
    });
    online
        .change::<Value>(Method::POST, "/v2/writers", Some(&body))?
        .map(drop)
        .map_err(Refusal::into_error)
}

/// This PC's keys but `key`, the ones it signed with before and the ones it
/// took over, as many as the server keeps beside `key`, in a fixed order.
/// Read under the ledger lock, so a restore that takes another PC over
/// never brings its keys in between.
fn other_keys(key: &str) -> Result<Vec<String>> {
    Ok(ledger::named_keys(key, ledger::own_keys()?).split_off(1))
}

/// Takes this PC's place back from another install that now backs up as it,
/// once the player says this is the one they use: the account lets this
/// PC's key write its ledger on from the newest entry it holds.
pub fn reclaim_pc(db: &Database, online: &Online) -> Result<()> {
    ledger::ensure_shareable()?;
    let _uploading = uploads();
    // The key and the entry it registers are read together, never across
    // the network.
    let (pc, others, key, head) = {
        let _ledger = super::ledger_moves(db);
        let (begun, head) = db.with_transaction(|conn| {
            let begun = ledger::begin_this_key(conn)?;
            Ok((begun, ledger::this_tail(conn)?))
        })?;
        begun.keep()?;
        let key = ledger::key_id()?;
        (ledger::this_device()?, other_keys(&key)?, key, head)
    };
    let head = head.ok_or_else(|| {
        VaultimeError::Integrity(concat!("the ledger of this ", device!(), " is empty").into())
    })?;
    register_writer(
        online,
        &Tags::of(&online.key).tag(&pc),
        (&key, &others),
        (head.0, &head.1),
    )
}

/// Restores a cloud backup, `take_over` as in `import_local_backup`: fetches
/// it with tracking going on, as the download may take long, and brings it
/// in with tracking paused, see `TrackingEngine::while_paused`.
pub fn restore_remote_backup(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    engine: &TrackingEngine,
    cloud: &Cloud,
    backup_id: &str,
    take_over: bool,
) -> Result<RemoteBackupRestoreResult> {
    let recorded = TrackingEngine::may_restore(db)?;
    let fetched = fetch_for_restore(db, app_context, cloud, backup_id)?;
    engine.while_paused(db, || {
        recorded.check(db)?;
        fetched.restore(db, asset_manager, app_context, take_over)
    })
}

/// A cloud backup fetched for a restore into staging: downloaded, checked
/// and decrypted, with its artwork and its record opened. Its staging
/// folder goes as it drops.
struct FetchedRestore {
    staging_dir: PathBuf,
    extracted_dir: PathBuf,
    backup: RemoteBackupRecord,
    /// The images that did not come.
    missed: Vec<MissedImage>,
}

impl Drop for FetchedRestore {
    fn drop(&mut self) {
        cleanup_staging_dir(&self.staging_dir);
    }
}

/// Fetches the cloud backup `backup_id` into staging for a restore.
fn fetch_for_restore(
    db: &Database,
    app_context: &AppContext,
    cloud: &Cloud,
    backup_id: &str,
) -> Result<FetchedRestore> {
    let staging_dir = create_staging_dir(&app_context.app_dir, "restore")?;
    let fetched = (|| {
        let known = Known::of(db, &cloud.0.key)?;
        let (mut backup, extracted_dir) = fetch_backup(cloud, backup_id, &staging_dir, &known)?;
        let index = read_artwork_index(&extracted_dir)?;
        fs::remove_file(extracted_dir.join(ARTWORK_INDEX_FILE)).map_err(map_backup_io)?;
        put_in_place(cloud, &extracted_dir, &index)?;
        let missed = missed_in(&extracted_dir, &index)?;
        let names = cloud.0.key.names_key();
        open_record(&mut backup, &names, &known);
        Ok((backup, extracted_dir, missed))
    })();
    match fetched {
        Ok((backup, extracted_dir, missed)) => Ok(FetchedRestore {
            staging_dir,
            extracted_dir,
            backup,
            missed,
        }),
        Err(error) => {
            cleanup_staging_dir(&staging_dir);
            Err(error)
        }
    }
}

impl FetchedRestore {
    /// Brings the backup in, `take_over` as in `import_local_backup`.
    fn restore(
        &self,
        db: &Database,
        asset_manager: &AssetManager,
        app_context: &AppContext,
        take_over: bool,
    ) -> Result<RemoteBackupRestoreResult> {
        // The manifest check in the import confirms every artwork file too.
        let local_summary = super::import_backup(
            db,
            asset_manager,
            app_context,
            &self.extracted_dir,
            take_over,
            Some(&self.backup.id),
        )?;
        // The restored games keep the rows of the images that did not come.
        if !self.missed.is_empty()
            && let Err(error) = note_missed(db, &self.missed)
        {
            warn!("could not note the images to fetch again: {error}");
        }
        Ok(RemoteBackupRestoreResult {
            backup: self.backup.clone(),
            restored_summary: restore_summary_from_local(&local_summary),
        })
    }
}

/// Field of a backup's metadata that holds its PC's name, sealed with the
/// names key, so the server never reads it.
pub(crate) const PC_NAME_FIELD: &str = "pc_name";
/// Field of a backup's metadata that holds its summary and label, sealed
/// with the names key, so the server reads neither its counts nor its times.
const SUMMARY_FIELD: &str = "summary";
/// Field of a backup's metadata that names its PC: by its tag, or by its id
/// on backups from before tags. The server groups backups by it.
pub(crate) const SOURCE_PC_FIELD: &str = "source_device_id";
/// The label of the automatic cloud backup.
const AUTOMATIC_LABEL: &str = "Automatic";

/// Downloads the complete cloud backup `backup_id` into `staging_dir` and
/// checks and decrypts it, without its artwork, whose index stays in the
/// folder. Returns its record and the folder of the backup.
pub(crate) fn fetch_backup(
    cloud: &Cloud,
    backup_id: &str,
    staging_dir: &Path,
    known: &Known,
) -> Result<(RemoteBackupRecord, PathBuf)> {
    // The id comes from the server and ends up in request paths.
    let backup_id = uuid::Uuid::parse_str(backup_id)
        .map_err(|_| VaultimeError::Cloud("the server listed an invalid backup id".into()))?
        .to_string();
    let api = Api::new(cloud)?;
    let keys = Keys::of(cloud)?;
    let backup: RemoteBackupRecord = api.get(&format!("/backups/{backup_id}"))?;

    if backup.status != "complete" {
        return Err(VaultimeError::Cloud(
            "this cloud backup is not complete yet".into(),
        ));
    }

    let archive_path = staging_dir.join("backup.enc");
    let size = u64::try_from(backup.size_bytes)
        .map_err(|_| VaultimeError::Cloud("the server listed an invalid backup size".into()))?;
    api.download(
        &format!("/backups/{backup_id}/download"),
        &archive_path,
        size,
    )?;

    let (_, actual_checksum) = hash_file(&archive_path)?;
    if actual_checksum != backup.checksum {
        return Err(VaultimeError::Backup(
            "the downloaded cloud backup is damaged, try again".into(),
        ));
    }

    let decrypted_archive_path = staging_dir.join("backup.zip");
    keys.open_backup(&archive_path, &decrypted_archive_path, &backup, known)?;

    let extracted_dir = staging_dir.join("extracted");
    extract_archive(&decrypted_archive_path, &extracted_dir)?;
    Ok((backup, extracted_dir))
}

/// Puts the artwork files `paths` of the backup in `backup_dir`, fetched
/// without its artwork, in place from the index it holds. All are noted for
/// `fill_in_artwork` first, as the rows that name them are stored already
/// and Vaultime may end while they download. It lets go of those in place.
pub(crate) fn fetch_artwork(
    db: &Database,
    cloud: &Cloud,
    backup_dir: &Path,
    paths: &[String],
) -> Result<()> {
    let wanted: HashSet<&str> = paths.iter().map(String::as_str).collect();
    let index: BTreeMap<String, String> = read_artwork_index(backup_dir)?
        .into_iter()
        .filter(|(path, _)| wanted.contains(path.as_str()))
        .collect();
    let missing = missed_in(backup_dir, &index)?;
    if missing.is_empty() {
        return Ok(());
    }
    note_missed(db, &missing)?;
    put_in_place(cloud, backup_dir, &index)
}

/// Puts the artwork of `index` that the manifest in `backup_dir` lists in
/// place there, see `put_artwork`. The import ignores the rest.
fn put_in_place(cloud: &Cloud, backup_dir: &Path, index: &BTreeMap<String, String>) -> Result<()> {
    let listed: HashMap<String, u64> = read_manifest(backup_dir)?
        .files
        .into_iter()
        .map(|file| (file.path, file.bytes))
        .collect();
    let sealed_dir = backup_dir.join(".artwork");
    let put = fs::create_dir_all(&sealed_dir)
        .map_err(map_backup_io)
        .and_then(|()| {
            let (api, keys) = (Api::new(cloud)?, Keys::of(cloud)?);
            put_artwork(&api, &keys, backup_dir, (index, &listed), &sealed_dir)
        });
    let _ = fs::remove_dir_all(&sealed_dir);
    put
}

/// The images of `index` that the manifest in `backup_dir` lists and that
/// are not in place as it lists them.
fn missed_in(backup_dir: &Path, index: &BTreeMap<String, String>) -> Result<Vec<MissedImage>> {
    Ok(read_manifest(backup_dir)?
        .files
        .into_iter()
        .filter_map(|file| {
            let blob_id = index.get(&file.path)?;
            let target = artwork_target(backup_dir, &file.path).ok()?;
            (is_blob_id(blob_id) && !is_intact(&target, &file)).then(|| MissedImage {
                blob_id: blob_id.clone(),
                path: file.path,
                bytes: file.bytes,
                sha256: file.sha256,
            })
        })
        .collect())
}

/// An image a cloud merge took in without its file, which later merge
/// checks fetch again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct MissedImage {
    /// Its path in the backup, in the artwork folder.
    path: String,
    blob_id: String,
    /// Its size and SHA-256 as the backup's manifest lists them.
    bytes: u64,
    sha256: String,
}

fn missed_images(conn: &Connection) -> Result<Vec<MissedImage>> {
    let stored: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [CLOUD_MISSED_ARTWORK_SETTING],
            |row| row.get(0),
        )
        .optional()?;
    Ok(stored
        .and_then(|stored| serde_json::from_str(&stored).ok())
        .unwrap_or_default())
}

/// Changes the noted images with `change`, in one transaction.
fn change_missed(db: &Database, change: impl FnOnce(&mut Vec<MissedImage>)) -> Result<()> {
    Database::live_writes(|| {
        db.with_transaction(|conn| {
            let mut missed = missed_images(conn)?;
            change(&mut missed);
            let stored = serde_json::to_string(&missed).map_err(|error| {
                VaultimeError::Backup(format!("could not note the images: {error}"))
            })?;
            settings::put_setting(conn, CLOUD_MISSED_ARTWORK_SETTING, &stored)
        })
    })
}

fn note_missed(db: &Database, missed: &[MissedImage]) -> Result<()> {
    change_missed(db, |noted| {
        noted.retain(|image| !missed.iter().any(|new| new.path == image.path));
        noted.extend_from_slice(missed);
    })
}

/// Fetches the images that cloud merges took in without their files again,
/// each as its backup's manifest listed it, through a staging folder in
/// `app_dir`, and puts those that come in place. An image is let go once
/// its game or picture is gone here, the server no longer holds it, or what
/// it holds is not the image the backup listed, as none of these changes.
/// One that could not be fetched waits for the next check. Returns how many
/// came.
pub(crate) fn fill_in_artwork(
    db: &Database,
    asset_manager: &AssetManager,
    app_dir: &Path,
    cloud: &Cloud,
) -> usize {
    let missed = match db.with_conn(missed_images) {
        Ok(missed) if !missed.is_empty() => missed,
        Ok(_) => return 0,
        Err(error) => {
            warn!("could not read the images to fetch again: {error}");
            return 0;
        }
    };
    let opened = Api::new(cloud).and_then(|api| Ok((api, Keys::of(cloud)?)));
    let (api, keys) = match opened {
        Ok(opened) => opened,
        Err(error) => {
            warn!("could not fetch images again: {error}");
            return 0;
        }
    };
    let staging_dir = match create_staging_dir(app_dir, "artwork") {
        Ok(staging_dir) => staging_dir,
        Err(error) => {
            warn!("could not fetch images again: {error}");
            return 0;
        }
    };
    let mut came = 0;
    for image in missed {
        match fill_in(db, asset_manager, (&api, &keys, &staging_dir), &image) {
            Ok(filled) => {
                came += usize::from(filled == Filled::Came);
                if filled == Filled::Lost {
                    warn!("the image {} can no longer come", image.path);
                }
            }
            Err(error) => warn!("the image {} did not come again: {error}", image.path),
        }
    }
    cleanup_staging_dir(&staging_dir);
    came
}

/// How fetching a noted image again went, when it need not be tried again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Filled {
    Came,
    /// It is in place already, or its game no longer has it.
    NotWanted,
    /// The server no longer holds it, or holds another image under its id.
    Lost,
}

/// Puts `image` in place unless it is there or its game no longer has it,
/// fetched and opened in `staging_dir`, and forgets it once it need not be
/// tried again.
fn fill_in(
    db: &Database,
    asset_manager: &AssetManager,
    (api, keys, staging_dir): (&Api, &Keys, &Path),
    image: &MissedImage,
) -> Result<Filled> {
    // A merge copies the files of a game's folder, which name its rows.
    let parts: Vec<&str> = image.path.split('/').collect();
    let [ASSET_CACHE_DIR, game, name] = parts[..] else {
        return settled(db, image, Filled::Lost);
    };
    if artwork_target(Path::new(""), &image.path).is_err() || !is_blob_id(&image.blob_id) {
        return settled(db, image, Filled::Lost);
    }
    let target = asset_manager.cache_dir().join(game).join(name);
    let file = BackupFileEntry {
        path: image.path.clone(),
        bytes: image.bytes,
        sha256: image.sha256.clone(),
    };
    let wanted = || -> Result<bool> {
        let listed = db.with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM game_assets WHERE cache_path = ?1)",
                [target.to_string_lossy()],
                |row| row.get::<_, bool>(0),
            )?)
        })?;
        Ok(listed && !is_intact(&target, &file))
    };
    if !wanted()? {
        return settled(db, image, Filled::NotWanted);
    }
    let (sealed, plain) = (staging_dir.join("image.enc"), staging_dir.join("image"));
    let came = match crypto::sealed_len_at_most(image.bytes) {
        Some(at_most) => {
            api.try_download(&format!("/blobs/{}", image.blob_id), &sealed, at_most)?
        }
        None => Download::TooLarge,
    };
    if came != Download::Came {
        return settled(db, image, Filled::Lost);
    }
    // Only what the server sent lets an image go, never a read or a write
    // that failed here, as on a full disk.
    let opened = keys.opens(&sealed, &plain, |account| {
        crypto::artwork_context(account, &image.blob_id)
    })?;
    if !opened || !is_image(&plain, &file)? {
        return settled(db, image, Filled::Lost);
    }
    // A restore swaps the artwork, which must never hold a file still open
    // then, and a cover read meanwhile never finds half an image. So the
    // image comes together beside the artwork and moves in under the ledger
    // lock, once its row still wants it, as `fill_missing_artwork_from` does.
    let passing = crate::assets::passing_file(asset_manager.cache_dir()).map_err(map_backup_io)?;
    let placed = fs::copy(&plain, &passing)
        .map_err(map_backup_io)
        .and_then(|_| {
            let _ledger = super::ledger_moves(db);
            if !wanted()? {
                return settled_held(db, image, Filled::NotWanted);
            }
            target
                .parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|()| fs::rename(&passing, &target))
                .map_err(map_backup_io)?;
            settled_held(db, image, Filled::Came)
        });
    if passing.exists() {
        let _ = fs::remove_file(&passing);
    }
    placed
}

/// Whether the opened image at `plain` is `file`. An error where reading
/// it failed here, which lets no image go.
fn is_image(plain: &Path, file: &BackupFileEntry) -> Result<bool> {
    let (bytes, sha256) = super::files::hash_file(plain)?;
    Ok(bytes == file.bytes && sha256 == file.sha256)
}

/// Forgets `image` as `filled` settled it, under the ledger lock, so a
/// restore that notes images of its own never meets it halfway.
fn settled(db: &Database, image: &MissedImage, filled: Filled) -> Result<Filled> {
    let _ledger = super::ledger_moves(db);
    settled_held(db, image, filled)
}

/// `settled` for a caller that holds the ledger lock.
fn settled_held(db: &Database, image: &MissedImage, filled: Filled) -> Result<Filled> {
    change_missed(db, |noted| noted.retain(|noted| noted != image))?;
    Ok(filled)
}

/// Whether `id` is a blob id as the server takes it.
fn is_blob_id(id: &str) -> bool {
    id.len() == CLOUD_IMAGE_ID_HEX_CHARS && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Every backup of the account, the newest upload first.
pub(crate) fn list_backups(cloud: &Cloud) -> Result<Vec<RemoteBackupRecord>> {
    Api::new(cloud)?.list("/backups", CLOUD_BACKUP_LIST_MAX_BYTES)
}

/// The account's backups as the page shows them, see `open_record`.
pub fn shown_backups(db: &Database, cloud: &Cloud) -> Result<Vec<RemoteBackupRecord>> {
    opened_backups(cloud, &Known::of(db, &cloud.0.key)?)
}

/// The account's backups, each with its summary opened, see `open_record`.
pub(crate) fn opened_backups(cloud: &Cloud, known: &Known) -> Result<Vec<RemoteBackupRecord>> {
    let key = cloud.0.key.names_key();
    let mut listed = list_backups(cloud)?;
    for backup in &mut listed {
        open_record(backup, &key, known);
    }
    Ok(listed)
}

/// What a backup's sealed summary holds.
#[derive(Serialize, Deserialize)]
struct Sealed {
    #[serde(flatten)]
    payload: RemoteBackupPayloadSummary,
    label: Option<String>,
}

/// The summary of a backup at its widest: every field at its longest, the
/// PC by an id as long as the server took one in the clear, and the
/// longest label Vaultime gives a backup.
fn widest_summary() -> Sealed {
    use sha2::Digest;
    // A SHA-256 digest in hex.
    let hex = "a".repeat(sha2::Sha256::output_size() * 2);
    Sealed {
        payload: RemoteBackupPayloadSummary {
            local_backup_id: uuid::Uuid::nil().to_string(),
            backup_version: u32::MAX,
            created_at: crate::integrity::format_timestamp(DateTime::<Utc>::MAX_UTC),
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            // A character at its widest in JSON, which escapes a control
            // character to six bytes, as the server counts it.
            source_device_id: '\u{1}'.to_string().repeat(DEVICE_ID_MAX_CHARS),
            overall_checksum: hex.clone(),
            games_count: i64::MAX,
            sessions_count: i64::MAX,
            assets_count: i64::MAX,
            asset_file_count: usize::MAX,
            archive_format: ARCHIVE_FORMAT.to_owned(),
            encryption: crypto::SCHEME_PADDED.to_owned(),
            archive_checksum: hex,
            archive_size_bytes: u64::MAX,
            artwork_bytes: u64::MAX,
        },
        label: Some(AUTOMATIC_LABEL.to_owned()),
    }
}

/// The summary of a backup and its label, padded with spaces to the length
/// of the widest, so its sealed length tells the server nothing of its
/// label, counts or PC, and sealed with `key` for its archive.
fn seal_summary(
    payload: &RemoteBackupPayloadSummary,
    label: Option<&str>,
    key: &[u8; BACKUP_KEY_BYTES],
) -> Result<String> {
    let sealed = Sealed {
        payload: payload.clone(),
        label: label
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .map(str::to_owned),
    };
    let written = |sealed: &Sealed| {
        serde_json::to_string(sealed).map_err(|error| {
            VaultimeError::Cloud(format!("failed to write the backup's summary: {error}"))
        })
    };
    let json = written(&sealed)?;
    let widest = written(&widest_summary())?.len();
    // One longer would tell its length, and none Vaultime writes is.
    if json.len() > widest {
        return Err(VaultimeError::Cloud(
            "the backup's summary is longer than any Vaultime writes".into(),
        ));
    }
    let padded = format!("{json}{}", " ".repeat(widest - json.len()));
    crypto::seal_summary(&padded, key, &payload.archive_checksum)
}

/// Opens the sealed summary of `backup` with `key` into its metadata, label
/// and time of creation as the page reads them, naming its PC by its id: as
/// the summary tells it, which has to be the PC the server names, else as
/// `known` reads the server's name. One whose summary does not open keeps
/// only its PC and the name, and one from before summaries what it has.
fn open_record(backup: &mut RemoteBackupRecord, key: &[u8; BACKUP_KEY_BYTES], known: &Known) {
    let Some(metadata) = backup.metadata_json.as_mut() else {
        return;
    };
    let listed = metadata
        .get(SOURCE_PC_FIELD)
        .and_then(Value::as_str)
        .map(str::to_owned);
    if let Some(id) = listed.as_deref().and_then(|pc| known.id_of(pc)) {
        metadata[SOURCE_PC_FIELD] = id.into();
    }
    let Some(sealed) = metadata.get(SUMMARY_FIELD).and_then(Value::as_str) else {
        return;
    };
    let opened = crypto::open_summary(sealed, key, &backup.checksum)
        .and_then(|json| serde_json::from_str::<Sealed>(&json).ok())
        .filter(|opened| {
            listed
                .as_deref()
                .is_some_and(|pc| known.tags().names(pc, &opened.payload.source_device_id))
        });
    let pc_name = metadata.get(PC_NAME_FIELD).cloned();
    let Some(opened) = opened else {
        warn!(
            "the summary of the cloud backup {} does not open",
            backup.id
        );
        if let Some(fields) = metadata.as_object_mut() {
            fields.retain(|field, _| field == SOURCE_PC_FIELD || field == PC_NAME_FIELD);
        }
        return;
    };
    let mut shown = serde_json::to_value(&opened.payload).unwrap_or_default();
    if let Some(pc_name) = pc_name {
        shown[PC_NAME_FIELD] = pc_name;
    }
    backup.metadata_json = Some(shown);
    backup.backup_created_at = opened.payload.created_at;
    backup.label = opened.label;
}

/// Deletes a backup of the account, a change the account signs.
pub fn delete_backup(online: &Online, backup_id: &str) -> Result<()> {
    // The id names a path, so it has to be a plain uuid.
    let backup_id = uuid::Uuid::parse_str(backup_id)
        .map_err(|_| VaultimeError::Invalid("not a backup of the account".into()))?;
    online
        .change::<()>(
            Method::DELETE,
            &format!("/v2/backups/{backup_id}"),
            None::<&()>,
        )?
        .map_err(Refusal::into_error)
}

/// How much room the account takes on the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct CloudStorage {
    pub backup_bytes: i64,
    pub artwork_bytes: i64,
    pub limit_bytes: i64,
    /// For how many seconds the server's hourly cleanup of the account has
    /// failed, by its own clock, None while it works.
    #[serde(default)]
    pub cleanup_failing_secs: Option<i64>,
}

pub fn storage(online: &Online) -> Result<CloudStorage> {
    online.call(Method::GET, "/v2/storage", None::<&()>)
}

#[derive(Debug, Deserialize)]
struct LedgerKeysRecord {
    ledger_device_id: String,
    public_keys: Vec<String>,
}

/// The ledger keys each PC of the account registered, by the server's name
/// of each PC, see `registered_of`.
pub(crate) fn registered_keys(cloud: &Cloud) -> Result<HashMap<String, HashSet<String>>> {
    let records: Vec<LedgerKeysRecord> =
        Api::new(cloud)?.list("/ledger-keys", CLOUD_LEDGER_KEY_LIST_MAX_BYTES)?;
    Ok(records
        .into_iter()
        .map(|record| {
            (
                record.ledger_device_id,
                record.public_keys.into_iter().collect(),
            )
        })
        .collect())
}

/// The keys of `registered` the PC `device_id` registered: by its tag, and
/// by its id on rows from before tags.
pub(crate) fn registered_of(
    registered: &HashMap<String, HashSet<String>>,
    tags: &Tags,
    device_id: &str,
) -> HashSet<String> {
    [device_id.to_owned(), tags.tag(device_id)]
        .iter()
        .filter_map(|name| registered.get(name))
        .flatten()
        .cloned()
        .collect()
}

/// How the app names itself to a cloud server, as some proxies refuse
/// requests that name nothing.
pub(crate) const USER_AGENT: &str = concat!("Vaultime/", env!("CARGO_PKG_VERSION"));

/// The token only goes over https, plain http only to a server on this PC,
/// as in the round trip test.
pub(crate) fn checked_base_url(raw: &str) -> Result<String> {
    let base_url = raw.trim().trim_end_matches('/');
    let not_an_address = || VaultimeError::Cloud("that is not a server address.".into());
    // The sign-in record keeps the address as it is, in JSON, where these
    // would take more room than they count. No address holds one.
    if base_url
        .chars()
        .any(|c| c.is_control() || c == '"' || c == '\\')
    {
        return Err(not_an_address());
    }
    if base_url.len() > SERVER_ADDRESS_MAX_BYTES {
        return Err(VaultimeError::Cloud(format!(
            "this server address is too long. Vaultime takes addresses of up to \
             {SERVER_ADDRESS_MAX_BYTES} plain letters, digits and signs, where an \
             accented or other special letter counts as two or more."
        )));
    }
    let url = reqwest::Url::parse(base_url).map_err(|_| not_an_address())?;
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if url.scheme() == "https" || (url.scheme() == "http" && local) {
        Ok(base_url.to_string())
    } else {
        Err(VaultimeError::Cloud(
            concat!("Vaultime reaches servers over https only. Plain http works only for a server on this ", device!(), ".").into(),
        ))
    }
}

/// The names `namer` gives the images of `cache_dir`, as an upload copies
/// them. One that goes meanwhile is left out, as the backup then lacks it.
fn names_of_images(namer: &ArtworkNamer, cache_dir: &Path) -> Result<BTreeSet<String>> {
    let mut ids = BTreeSet::new();
    if !cache_dir.exists() {
        return Ok(ids);
    }
    for entry in WalkDir::new(cache_dir).min_depth(1) {
        let entry = entry.map_err(|error| {
            VaultimeError::Backup(format!("failed to read the artwork: {error}"))
        })?;
        if !entry.file_type().is_file() || crate::assets::art::is_derived(entry.path()) {
            continue;
        }
        match namer.id(entry.path()) {
            Ok(id) => {
                ids.insert(id);
            }
            Err(_) if !entry.path().exists() => {}
            Err(error) => return Err(error),
        }
    }
    Ok(ids)
}

/// Names every artwork file of a backup folder by its content.
fn index_artwork(
    backup_dir: &Path,
    keys: &Keys,
    held: &HashSet<String>,
) -> Result<Vec<ArtworkFile>> {
    let asset_dir = backup_dir.join(ASSET_CACHE_DIR);
    let mut artwork = Vec::new();
    if !asset_dir.exists() {
        return Ok(artwork);
    }
    for entry in WalkDir::new(&asset_dir).min_depth(1) {
        let entry = entry.map_err(|error| {
            VaultimeError::Backup(format!("failed to read the artwork of a backup: {error}"))
        })?;
        if !entry.file_type().is_file() {
            continue;
        }
        artwork.push(ArtworkFile {
            path: relative_path(backup_dir, entry.path())?,
            blob_id: keys.artwork_id(entry.path(), held)?,
            bytes: entry
                .metadata()
                .map_err(|error| {
                    VaultimeError::Backup(format!("failed to read artwork size: {error}"))
                })?
                .len(),
        });
    }
    artwork.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(artwork)
}

fn write_artwork_index(backup_dir: &Path, artwork: &[ArtworkFile]) -> Result<()> {
    let index: BTreeMap<&str, &str> = artwork
        .iter()
        .map(|file| (file.path.as_str(), file.blob_id.as_str()))
        .collect();
    let json = serde_json::to_vec_pretty(&index).map_err(|error| {
        VaultimeError::Backup(format!("failed to write artwork index: {error}"))
    })?;
    fs::write(backup_dir.join(ARTWORK_INDEX_FILE), json).map_err(map_backup_io)
}

fn unique_blob_ids(artwork: &[ArtworkFile]) -> Vec<String> {
    let mut seen = HashSet::new();
    artwork
        .iter()
        .filter(|file| seen.insert(file.blob_id.as_str()))
        .map(|file| file.blob_id.clone())
        .collect()
}

/// Uploads `missing`, the artwork of the backup the server does not hold
/// yet. Returns how many files went up.
fn upload_artwork(
    api: &Api,
    keys: &Keys,
    backup_dir: &Path,
    artwork: &[ArtworkFile],
    missing: &[String],
    staging_dir: &Path,
) -> Result<usize> {
    let by_id: HashMap<&str, &ArtworkFile> = artwork
        .iter()
        .map(|file| (file.blob_id.as_str(), file))
        .collect();
    let sealed = staging_dir.join("artwork.enc");
    for id in missing {
        let file = by_id.get(id.as_str()).ok_or_else(|| {
            VaultimeError::Cloud(format!("the server asked for unknown artwork {id}"))
        })?;
        keys.seal(&backup_dir.join(&file.path), &sealed, |account| {
            crypto::artwork_context(account, id)
        })?;
        let _: Value = api.put_file(&format!("/blobs/{id}"), &sealed)?;
    }
    let _ = fs::remove_file(&sealed);
    Ok(missing.len())
}

/// The artwork index of an extracted backup: each file's path and blob id.
fn read_artwork_index(extracted_dir: &Path) -> Result<BTreeMap<String, String>> {
    serde_json::from_slice(
        &fs::read(extracted_dir.join(ARTWORK_INDEX_FILE)).map_err(map_backup_io)?,
    )
    .map_err(|error| VaultimeError::Backup(format!("the artwork index is damaged: {error}")))
}

/// Puts the artwork of `index` that `listed` names with its size in bytes
/// into the extracted backup folder, each image downloaded once and never
/// larger than that size sealed, through a sealed file in `staging_dir`. An
/// image that does not come leaves only its game without the picture.
fn put_artwork(
    api: &Api,
    keys: &Keys,
    extracted_dir: &Path,
    (index, listed): (&BTreeMap<String, String>, &HashMap<String, u64>),
    staging_dir: &Path,
) -> Result<()> {
    let sealed = staging_dir.join("artwork.enc");
    let mut restored: HashMap<&str, PathBuf> = HashMap::new();
    for (path, blob_id) in index {
        let target = artwork_target(extracted_dir, path)?;
        let Some(&bytes) = listed.get(path) else {
            continue;
        };
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(map_backup_io)?;
        }
        if let Some(earlier) = restored.get(blob_id.as_str()) {
            fs::copy(earlier, &target).map_err(map_backup_io)?;
            continue;
        }
        if !is_blob_id(blob_id) {
            return Err(VaultimeError::Backup(format!(
                "the artwork index names an invalid id for {path}"
            )));
        }
        let fetched = crypto::sealed_len_at_most(bytes)
            .ok_or_else(|| VaultimeError::Backup(format!("the manifest lists {path} too large")))
            .and_then(|at_most| api.download(&format!("/blobs/{blob_id}"), &sealed, at_most))
            .and_then(|()| {
                keys.open(&sealed, &target, |account| {
                    crypto::artwork_context(account, blob_id)
                })
            });
        match fetched {
            Ok(()) => {
                restored.insert(blob_id, target);
            }
            Err(error) => warn!("the image {path} of the backup did not come: {error}"),
        }
    }
    let _ = fs::remove_file(&sealed);
    Ok(())
}

/// Where an artwork file of the index goes. Only plain paths inside the
/// artwork folder are accepted.
fn artwork_target(extracted_dir: &Path, path: &str) -> Result<PathBuf> {
    let relative = Path::new(path);
    let plain = relative
        .components()
        .all(|component| matches!(component, Component::Normal(_)));
    if !plain || !relative.starts_with(ASSET_CACHE_DIR) {
        return Err(VaultimeError::Backup(format!(
            "the artwork index names an unsafe path: {path}"
        )));
    }
    Ok(extracted_dir.join(relative))
}

struct UploadRequest<'a> {
    /// The tag of the backup's PC, which its metadata names it by.
    pc_tag: &'a str,
    /// The PC's name, sealed with the names key.
    pc_name: Option<&'a str>,
    /// The backup's summary, see `seal_summary`.
    summary: &'a str,
    /// The checksum of the sealed archive.
    checksum: &'a str,
    blob_ids: &'a [String],
    ledger: &'a LedgerMove,
}

/// The metadata of a new backup, which the server lists readable: its
/// PC's tag, its sealed summary and the PC's sealed name.
fn backup_metadata(pc_tag: &str, summary: &str, pc_name: Option<&str>) -> Value {
    let mut metadata = json!({
        SOURCE_PC_FIELD: pc_tag,
        SUMMARY_FIELD: summary,
    });
    if let Some(pc_name) = pc_name {
        metadata[PC_NAME_FIELD] = pc_name.into();
    }
    metadata
}

/// Creates the backup, which waits for its artwork and its archive.
fn create_backup(api: &Api, upload: &UploadRequest) -> Result<CreatedBackup> {
    let request = CreateBackupRequest {
        checksum: upload.checksum,
        metadata_json: backup_metadata(upload.pc_tag, upload.summary, upload.pc_name),
        blob_ids: upload.blob_ids,
        ledger: upload.ledger,
    };

    let largest = created_answer_max(upload.blob_ids.len());
    match api.post_within::<CreatedBackup>("/backups", &request, largest)? {
        Ok(created) => Ok(created),
        Err(refusal) => {
            if let (Some(TOO_SOON), Some(secs)) =
                (refusal.code.as_deref(), refusal.retry_after_secs)
            {
                note_pace(&api.0.account_id, secs);
            }
            Err(refusal.into_error())
        }
    }
}

/// The longest answer to a new backup that names `images`: the backup and
/// each of them as an image the account lacks.
fn created_answer_max(images: usize) -> usize {
    CLOUD_BACKUP_RECORD_MAX_BYTES
        + r#","missing_blob_ids":[]"#.len()
        + images * (r#""","#.len() + CLOUD_IMAGE_ID_HEX_CHARS)
}

fn payload_summary_from_local(
    local_summary: &LocalBackupSummary,
    (encryption, archive_checksum): (&str, String),
    archive_size_bytes: u64,
    artwork_bytes: u64,
) -> RemoteBackupPayloadSummary {
    RemoteBackupPayloadSummary {
        local_backup_id: local_summary.backup_id.clone(),
        backup_version: local_summary.backup_version,
        created_at: local_summary.created_at.clone(),
        app_version: local_summary.app_version.clone(),
        source_device_id: local_summary.source_device_id.clone(),
        overall_checksum: local_summary.overall_checksum.clone(),
        games_count: local_summary.games_count,
        sessions_count: local_summary.sessions_count,
        assets_count: local_summary.assets_count,
        asset_file_count: local_summary.asset_file_count,
        archive_format: ARCHIVE_FORMAT.to_string(),
        encryption: encryption.to_string(),
        archive_checksum,
        archive_size_bytes,
        artwork_bytes,
    }
}

fn restore_summary_from_local(local_summary: &LocalBackupSummary) -> RemoteBackupRestoreSummary {
    RemoteBackupRestoreSummary {
        created_at: local_summary.created_at.clone(),
        source_device_id: local_summary.source_device_id.clone(),
        overall_checksum: local_summary.overall_checksum.clone(),
        games_count: local_summary.games_count,
        sessions_count: local_summary.sessions_count,
        assets_count: local_summary.assets_count,
        asset_file_count: local_summary.asset_file_count,
        continues_as: local_summary.continues_as.clone(),
    }
}

fn create_staging_dir(app_dir: &Path, operation: &str) -> Result<PathBuf> {
    let staging_dir = app_dir
        .join(CLOUD_STAGING_DIR)
        .join(format!("{operation}-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&staging_dir).map_err(map_backup_io)?;
    Ok(staging_dir)
}

fn map_backup_io(error: std::io::Error) -> VaultimeError {
    VaultimeError::Backup(error.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn token_only_https_or_local() {
        use super::checked_base_url;
        assert_eq!(
            checked_base_url(" https://vaultime.example/ ").unwrap(),
            "https://vaultime.example"
        );
        assert!(checked_base_url("http://127.0.0.1:19005").is_ok());
        assert!(checked_base_url("http://localhost:9005").is_ok());
        assert!(checked_base_url("http://vaultime.example").is_err());
        assert!(checked_base_url("http://127.0.0.1.example.com").is_err());
        assert!(checked_base_url("file:///etc/passwd").is_err());
    }

    #[test]
    fn address_fits_sign_in_record() {
        use super::checked_base_url;
        let start = "https://a.example/";
        let longest = format!(
            "{start}{}",
            "p".repeat(SERVER_ADDRESS_MAX_BYTES - start.len())
        );
        assert_eq!(checked_base_url(&longest).unwrap(), longest);
        let error = checked_base_url(&format!("{longest}p")).unwrap_err();
        assert!(error.to_string().contains("too long"), "{error}");
        // Fewer characters than the cap, which counts bytes.
        let accented = format!("{start}{}", "é".repeat(SERVER_ADDRESS_MAX_BYTES / 2));
        assert!(accented.chars().count() < SERVER_ADDRESS_MAX_BYTES);
        let error = checked_base_url(&accented).unwrap_err();
        assert!(
            error.to_string().contains("counts as two or more"),
            "{error}"
        );
        for odd in [
            "https://a.example/x\ty",
            "https://a.example/\"x",
            "https://a.example\\x",
        ] {
            assert!(checked_base_url(odd).is_err(), "{odd}");
        }
    }

    use super::*;
    use crate::backup::testing::Pc;

    #[test]
    fn transfer_waits_by_size() {
        let rate = CLOUD_LEAST_TRANSFER_BYTES_PER_SEC;
        let answer = u64::try_from(CLOUD_ANSWER_MAX_BYTES).unwrap();
        let answer_and_grace = CLOUD_UPLOAD_LOCK_WAIT
            + CLOUD_REQUEST_TIMEOUT
            + CLOUD_TRANSFER_GRACE
            + Duration::from_secs(answer.div_ceil(rate));
        assert_eq!(transfer_wait(0), answer_and_grace);
        // A byte past the second the answer begins takes another.
        let spare = answer.next_multiple_of(rate) - answer;
        assert_eq!(
            transfer_wait(spare + 1),
            answer_and_grace + Duration::from_secs(1)
        );
        // 512 MiB at 8 KiB a second take 18 h 12 min.
        assert_eq!(
            transfer_wait(512 * 1024 * 1024),
            answer_and_grace + Duration::from_secs(65_536)
        );
    }

    #[test]
    fn server_pace_holds_its_account() {
        // A pace holds at most a day, and the upload after play waits for it.
        // Accounts of its own, as other tests may back up meanwhile.
        let now = Instant::now();
        note_pace("paced-account", i64::MAX);
        assert!(paced("paced-account", now).is_some());
        assert!(paced("another-account", now).is_none());
        let day = Duration::from_secs(CLOUD_PACE_MAX_SECS.unsigned_abs());
        assert!(paced("paced-account", now + day / 2).is_some());
        assert!(paced("paced-account", Instant::now() + day).is_none());
        note_pace("paced-account", -5);
        assert!(paced("paced-account", Instant::now()).is_none());

        // The upload after play waits for it, without asking the server.
        let pc = backed_up_pc("paced");
        note_pace("paced-account", 600);
        let Checked::Later(Some(wait)) = pc.check("paced-account") else {
            panic!("the pace holds the upload");
        };
        assert!(wait <= Duration::from_secs(600) && wait > Duration::from_secs(590));
        note_pace("paced-account", -5);
        ledger::act_as(None);
    }

    #[test]
    fn widest_metadata_fits() {
        use crate::constants::{
            CLOUD_BACKUP_METADATA_MAX_BYTES, DEVICE_NAME_MAX_CHARS, DEVICE_TAG_HEX_CHARS,
        };

        let key = [3; BACKUP_KEY_BYTES];
        let widest = widest_summary();
        let summary = seal_summary(&widest.payload, widest.label.as_deref(), &key).unwrap();
        // A character at its widest in UTF-8.
        let name = char::MAX.to_string().repeat(DEVICE_NAME_MAX_CHARS);
        let name = crypto::seal_pc_name(&name, &key).unwrap();
        let tag = "a".repeat(DEVICE_TAG_HEX_CHARS);
        let metadata = backup_metadata(&tag, &summary, Some(&name));
        let bytes = serde_json::to_vec(&metadata).unwrap().len();
        assert!(bytes <= CLOUD_BACKUP_METADATA_MAX_BYTES, "{bytes} bytes");
    }

    #[test]
    fn summaries_seal_to_one_length() {
        let key = [3; BACKUP_KEY_BYTES];
        let short = RemoteBackupPayloadSummary {
            local_backup_id: uuid::Uuid::nil().to_string(),
            backup_version: 1,
            created_at: "2026-12-11T09:00:00Z".to_owned(),
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            source_device_id: "pc".to_owned(),
            overall_checksum: String::new(),
            games_count: 0,
            sessions_count: 0,
            assets_count: 0,
            asset_file_count: 0,
            archive_format: ARCHIVE_FORMAT.to_owned(),
            encryption: crypto::SCHEME_PADDED.to_owned(),
            archive_checksum: "a".repeat(64),
            archive_size_bytes: 0,
            artwork_bytes: 0,
        };
        let long = RemoteBackupPayloadSummary {
            source_device_id: "a-computer-with-a-long-name".to_owned(),
            games_count: 1_234,
            sessions_count: 98_765,
            ..short.clone()
        };
        let sealed = [
            seal_summary(&short, None, &key).unwrap(),
            seal_summary(&long, Some(AUTOMATIC_LABEL), &key).unwrap(),
        ];
        assert_eq!(sealed[0].len(), sealed[1].len());
        // It opens as it was.
        let opened = crypto::open_summary(&sealed[1], &key, &long.archive_checksum).unwrap();
        let opened: Sealed = serde_json::from_str(&opened).unwrap();
        assert_eq!(opened.payload.sessions_count, 98_765);
        assert_eq!(opened.label.as_deref(), Some(AUTOMATIC_LABEL));
    }

    #[test]
    fn artwork_paths_stay_inside_folder() {
        let root = Path::new("extracted");
        assert!(artwork_target(root, "asset-cache/game/cover.jpg").is_ok());
        assert!(artwork_target(root, "asset-cache/../vaultime.db").is_err());
        assert!(artwork_target(root, "vaultime.db").is_err());
        assert!(artwork_target(root, "/etc/passwd").is_err());
        assert!(artwork_target(root, "asset-cache/game/../../x").is_err());
    }

    /// Writes a manifest that lists `files` with their content into
    /// `folder`.
    fn list_in_manifest(folder: &Path, files: &[(&str, &[u8])]) {
        use sha2::{Digest, Sha256};
        let files: Vec<Value> = files
            .iter()
            .map(|(path, content)| {
                json!({
                    "path": path, "bytes": content.len(),
                    "sha256": crate::hex::encode(&Sha256::digest(content)),
                })
            })
            .collect();
        let manifest = json!({
            "backup_id": uuid::Uuid::new_v4().to_string(), "backup_version": 1,
            "created_at": "2026-12-02T12:00:00Z", "app_version": "0.8.0",
            "source_device_id": "desk", "schema_migrations": [], "overall_checksum": "",
            "games_count": 0, "sessions_count": 0, "assets_count": 0, "files": files,
        });
        fs::write(
            folder.join(super::super::BACKUP_MANIFEST_FILE),
            manifest.to_string(),
        )
        .unwrap();
    }

    #[test]
    fn failed_image_still_fetches_next() {
        let folder = crate::test_support::scratch("artwork-fetch");
        fs::create_dir_all(&*folder).unwrap();
        let db = crate::playtime::testing::database();
        let ids = ["a".repeat(64), "b".repeat(64)];
        let artwork: Vec<ArtworkFile> = ids
            .iter()
            .zip(["first", "second"])
            .map(|(id, game)| ArtworkFile {
                path: format!("{ASSET_CACHE_DIR}/{game}/cover.jpg"),
                blob_id: id.clone(),
                bytes: 1,
            })
            .collect();
        write_artwork_index(&folder, &artwork).unwrap();
        list_in_manifest(
            &folder,
            &[(&artwork[0].path, b"first"), (&artwork[1].path, b"second")],
        );
        let refused = || {
            (
                "500 Internal Server Error",
                r#"{"error":{"message":"down"}}"#.to_owned(),
            )
        };
        let (address, served) = crate::cloud::fake::serve(vec![refused(), refused()]);
        let key = crate::cloud::keys::AccountKey::new().unwrap();
        let online = crate::cloud::fake::signed_in(&address, "account", &key);
        let paths: Vec<String> = artwork.iter().map(|file| file.path.clone()).collect();

        assert!(fetch_artwork(&db, &Cloud(&online), &folder, &paths).is_ok());
        let requests = served.join().unwrap();
        for (request, id) in requests.iter().zip(&ids) {
            assert!(
                request.head.starts_with(&format!("GET /v2/blobs/{id} ")),
                "{}",
                request.head
            );
        }
        // Both are fetched again later, as the manifest lists them.
        let missed = db.with_conn(missed_images).unwrap();
        let noted: Vec<(&str, &str, u64)> = missed
            .iter()
            .map(|image| (image.path.as_str(), image.blob_id.as_str(), image.bytes))
            .collect();
        assert_eq!(
            noted,
            [
                (paths[0].as_str(), ids[0].as_str(), 5),
                (paths[1].as_str(), ids[1].as_str(), 6)
            ]
        );
    }

    #[test]
    fn restore_notes_missed_images() {
        use crate::cloud::fake::serve_bytes_with;
        use crate::cloud::keys::AccountKey;
        use crate::db::repo::game_assets;

        let laptop = Pc::new("laptop-cover");
        let game = laptop.game("Hades", None);
        let cover = laptop.assets.cache_dir().join(&game).join("cover.jpg");
        fs::create_dir_all(cover.parent().unwrap()).unwrap();
        fs::write(&cover, b"cover").unwrap();
        let cached = cover.to_string_lossy().into_owned();
        game_assets::create_asset(
            &laptop.db,
            &game,
            "cover",
            "local_import",
            "cover.jpg",
            Some(&cached),
            None,
        )
        .unwrap();
        let backup = laptop.back_up();
        // As an upload leaves it: the cover goes apart, named in the index.
        let path = format!("{ASSET_CACHE_DIR}/{game}/cover.jpg");
        fs::remove_file(backup.join(&path)).unwrap();
        let blob_id = "a".repeat(64);
        let artwork = ArtworkFile {
            path: path.clone(),
            blob_id: blob_id.clone(),
            bytes: 5,
        };
        let legacy = [5; BACKUP_KEY_BYTES];
        let (id, mut answers) = on_server(&laptop, &backup, &[artwork], &legacy);
        answers.push(("500 Internal Server Error", b"{}".to_vec()));
        // Tracking goes on while the backup and its images download.
        let engine = std::sync::Arc::new(TrackingEngine::idle());
        let watched = std::sync::Arc::clone(&engine);
        let (address, served) = serve_bytes_with(answers, move |_| assert!(!watched.is_paused()));
        let key = AccountKey::keeping(&legacy).unwrap();
        let online = crate::cloud::fake::signed_in(&address, "account", &key);
        let desktop = Pc::new("desktop-cover");
        desktop.act();

        let (db, assets, context) = (&desktop.db, &desktop.assets, &desktop.context);
        let cloud = Cloud(&online);
        restore_remote_backup(db, assets, context, &engine, &cloud, &id, false).unwrap();
        assert_eq!(served.join().unwrap().len(), 3);
        let missed = db.with_conn(missed_images).unwrap();
        let noted: Vec<(&str, &str, u64)> = missed
            .iter()
            .map(|image| (image.path.as_str(), image.blob_id.as_str(), image.bytes))
            .collect();
        assert_eq!(noted, [(path.as_str(), blob_id.as_str(), 5)]);
    }

    /// The backup of `pc` at `backup` with its images `artwork` as an
    /// account of 0.7 holds it, sealed with `key`: its id and what the
    /// server answers for its record and its file.
    fn on_server(
        pc: &Pc,
        backup: &Path,
        artwork: &[ArtworkFile],
        key: &[u8; BACKUP_KEY_BYTES],
    ) -> (String, Vec<(&'static str, Vec<u8>)>) {
        write_artwork_index(backup, artwork).unwrap();
        let staging = pc.context.app_dir.join("sealing");
        fs::create_dir_all(&staging).unwrap();
        let (archive, sealed) = (staging.join("backup.zip"), staging.join("backup.enc"));
        create_archive(backup, &archive, |_| true).unwrap();
        crypto::encrypt_file(&archive, &sealed, key).unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let record = json!({
            "id": id, "label": null, "storage_key": "k",
            "checksum": hash_file(&sealed).unwrap().1,
            "size_bytes": fs::metadata(&sealed).unwrap().len(),
            "backup_created_at": "2026-12-02T12:00:00Z", "uploaded_at": "2026-12-02T12:00:00Z",
            "status": "complete", "client_device_id": null, "metadata_json": null,
        });
        let answers = vec![
            ("200 OK", record.to_string().into_bytes()),
            ("200 OK", fs::read(&sealed).unwrap()),
        ];
        (id, answers)
    }

    #[test]
    fn play_meanwhile_stops_restore() {
        use crate::cloud::fake::{serve_bytes, serve_bytes_with, signed_in};
        use crate::cloud::keys::AccountKey;
        use crate::db::repo::sessions::list_all_sessions;

        let laptop = Pc::new("laptop-meanwhile");
        let from_laptop = laptop.play(&laptop.game("Hades", None), 30);
        let legacy = [5; BACKUP_KEY_BYTES];
        let (id, answers) = on_server(&laptop, &laptop.back_up(), &[], &legacy);
        let key = AccountKey::keeping(&legacy).unwrap();

        let desktop = std::sync::Arc::new(Pc::new("desktop-meanwhile"));
        let game = desktop.game("Celeste", None);
        desktop.play(&game, 30);
        let restore = |address: &str| {
            desktop.act();
            let online = signed_in(address, "account", &key);
            let (assets, context) = (&desktop.assets, &desktop.context);
            let (db, engine) = (&desktop.db, TrackingEngine::idle());
            restore_remote_backup(db, assets, context, &engine, &Cloud(&online), &id, false)
        };
        // A game runs and ends while the backup downloads.
        let playing = std::sync::Arc::clone(&desktop);
        let (address, served) = serve_bytes_with(answers.clone(), move |request| {
            if request == 1 {
                playing.play(&game, 20);
            }
        });
        let refused = restore(&address).unwrap_err().user_message();
        served.join().unwrap();
        assert!(refused.contains("recorded play"), "{refused}");
        assert_eq!(list_all_sessions(&desktop.db).unwrap().len(), 2);

        // Started again, it knows of that play and goes on.
        let (address, served) = serve_bytes(answers);
        restore(&address).unwrap();
        served.join().unwrap();
        let restored = list_all_sessions(&desktop.db).unwrap();
        assert!(restored.iter().all(|session| session.id == from_laptop));
    }

    #[test]
    fn pre_tag_backup_opens() {
        use crate::cloud::fake::serve_bytes;
        use crate::cloud::keys::AccountKey;

        let root = crate::test_support::scratch("before-tags");
        let folder = root.join("backup");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("vaultime.db"), b"database").unwrap();
        let (zip, sealed) = (root.join("backup.zip"), root.join("backup.enc"));
        create_archive(&folder, &zip, |_| true).unwrap();
        let key = AccountKey::new().unwrap();
        let head = "ab".repeat(32);
        // Sealed for the PC by its id, which the server then moved to its tag.
        let by_id = crypto::backup_context("account-1", "desk", (3, &head));
        crypto::encrypt_bound(&zip, &sealed, &key.backup_key(), &by_id).unwrap();
        let tags = Tags::of(&key);
        let id = uuid::Uuid::new_v4().to_string();
        let record = json!({
            "id": id, "label": null, "storage_key": "k",
            "checksum": hash_file(&sealed).unwrap().1,
            "size_bytes": fs::metadata(&sealed).unwrap().len(),
            "backup_created_at": "2026-12-02T12:00:00Z", "uploaded_at": "2026-12-02T12:00:00Z",
            "status": "complete", "client_device_id": null,
            "metadata_json": { SOURCE_PC_FIELD: tags.tag("desk") },
            "writer_key": "cd".repeat(32), "head_sequence": 3, "head_hash": head,
        });
        let (address, served) = serve_bytes(vec![
            ("200 OK", record.to_string().into_bytes()),
            ("200 OK", fs::read(&sealed).unwrap()),
        ]);
        let online = crate::cloud::fake::signed_in(&address, "account-1", &key);
        let known = Known::new(tags, ["desk".to_owned()]);
        let staging = root.join("staging");
        fs::create_dir_all(&staging).unwrap();

        let (_, extracted) = fetch_backup(&Cloud(&online), &id, &staging, &known).unwrap();
        served.join().unwrap();
        assert_eq!(
            fs::read(extracted.join("vaultime.db")).unwrap(),
            b"database"
        );
    }

    #[test]
    fn created_answer_fits() {
        // A backup as long as the server names one, lacking every image.
        let images = 3;
        let mut record = json!({ "id": "b1", "metadata_json": { "summary": "" } });
        let short = serde_json::to_vec(&record).unwrap().len();
        record["metadata_json"]["summary"] =
            json!("a".repeat(CLOUD_BACKUP_RECORD_MAX_BYTES - short));
        record["missing_blob_ids"] = json!(vec!["a".repeat(CLOUD_IMAGE_ID_HEX_CHARS); images]);
        let answer = serde_json::to_vec(&record).unwrap().len();
        // Only a comma after the last image is spare.
        assert_eq!(created_answer_max(images), answer + 1);
    }

    #[test]
    fn cleared_metadata_restores() {
        use crate::cloud::fake::serve_bytes;
        use crate::cloud::keys::AccountKey;

        let root = crate::test_support::scratch("cleared-metadata");
        let folder = root.join("backup");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("vaultime.db"), b"database").unwrap();
        let zip = root.join("backup.zip");
        create_archive(&folder, &zip, |_| true).unwrap();
        let legacy = [5; BACKUP_KEY_BYTES];
        let key = AccountKey::keeping(&legacy).unwrap();
        let known = Known::new(Tags::of(&key), ["desk".to_owned()]);
        let tag = Tags::of(&key).tag("desk");
        let head = (7, "b".repeat(64));
        // A backup of 0.7, bound to nothing, and one of 0.8, bound to its PC
        // and the newest entry of its ledger.
        let (old, new) = (root.join("old.enc"), root.join("new.enc"));
        crypto::encrypt_file(&zip, &old, &legacy).unwrap();
        let context = crypto::backup_context("account-1", &tag, (head.0, &head.1));
        crypto::encrypt_padded(&zip, &new, &key.backup_key(), &context).unwrap();
        let record = |sealed: &Path, metadata: Value| {
            json!({
                "id": uuid::Uuid::new_v4().to_string(), "label": null, "storage_key": "k",
                "checksum": hash_file(sealed).unwrap().1,
                "size_bytes": fs::metadata(sealed).unwrap().len(),
                "backup_created_at": "2026-12-02T12:00:00Z",
                "uploaded_at": "2026-12-02T12:00:00Z", "status": "complete",
                "client_device_id": null, "metadata_json": metadata,
            })
        };
        let mut bound = record(&new, json!({ "source_device_id": tag }));
        bound["writer_key"] = json!("c".repeat(64));
        bound["head_sequence"] = json!(head.0);
        bound["head_hash"] = json!(head.1);

        // As the server leaves those whose metadata passed its cap: the one
        // of 0.7 empty, the one of 0.8 with its PC alone.
        for (sealed, record, shown) in [
            (&old, record(&old, json!({})), json!({})),
            (&new, bound, json!({ "source_device_id": "desk" })),
        ] {
            // It lists without a summary or a name, as one Vaultime cannot
            // read.
            let mut listed: RemoteBackupRecord = serde_json::from_value(record.clone()).unwrap();
            open_record(&mut listed, &key.names_key(), &known);
            assert_eq!(listed.metadata_json, Some(shown));
            let (address, served) = serve_bytes(vec![
                ("200 OK", record.to_string().into_bytes()),
                ("200 OK", fs::read(sealed).unwrap()),
            ]);
            let online = crate::cloud::fake::signed_in(&address, "account-1", &key);
            let staging = root.join(&listed.id);
            fs::create_dir_all(&staging).unwrap();

            let (_, extracted) =
                fetch_backup(&Cloud(&online), &listed.id, &staging, &known).unwrap();
            served.join().unwrap();
            assert_eq!(
                fs::read(extracted.join("vaultime.db")).unwrap(),
                b"database"
            );
        }
    }

    #[test]
    fn download_stops_past_size() {
        use crate::cloud::fake::serve_bytes;

        let root = crate::test_support::scratch("download-cap");
        let id = uuid::Uuid::new_v4().to_string();
        let record = json!({
            "id": id, "label": null, "storage_key": "k", "checksum": "c", "size_bytes": 99,
            "backup_created_at": "2026-12-02T12:00:00Z", "uploaded_at": "2026-12-02T12:00:00Z",
            "status": "complete", "client_device_id": null, "metadata_json": null,
        });
        let (address, served) = serve_bytes(vec![
            ("200 OK", vec![1; 100]),
            ("200 OK", vec![1; 100]),
            ("200 OK", record.to_string().into_bytes()),
            ("200 OK", vec![1; 100]),
        ]);
        let key = crate::cloud::keys::AccountKey::new().unwrap();
        let online = crate::cloud::fake::signed_in(&address, "account", &key);
        let api = Api::new(&Cloud(&online)).unwrap();
        let file = root.join("file");

        let route = format!("/blobs/{}", "a".repeat(64));
        let first = api.try_download(&route, &file, 99).unwrap();
        assert_eq!((first, file.exists()), (Download::TooLarge, false));
        assert_eq!(
            api.try_download(&route, &file, 100).unwrap(),
            Download::Came
        );
        assert_eq!(fs::read(&file).unwrap(), [1; 100]);
        // A backup larger than the server listed it never comes down.
        let known = Known::new(Tags::of(&key), []);
        let fetched = fetch_backup(&Cloud(&online), &id, &root, &known);
        assert!(fetched.is_err_and(|error| error.to_string().contains("more than")));
        assert!(!root.join("backup.enc").exists());
        served.join().unwrap();
    }

    #[test]
    fn missed_images_filled_later() {
        use crate::cloud::fake::serve_bytes;
        use crate::cloud::keys::AccountKey;
        use crate::db::repo::{game_assets, games};
        use sha2::{Digest, Sha256};

        let (root, _context, db, assets) = pc("fill-in");
        let game = games::create_game(
            &db,
            &crate::db::models::CreateGame {
                title: "Hades".into(),
                executable_path: None,
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();
        let target = |name: &str| assets.cache_dir().join(&game.id).join(name);
        for name in [
            "cover.jpg",
            "banner.jpg",
            "gone.jpg",
            "other.jpg",
            "large.jpg",
        ] {
            let cache_path = target(name).to_string_lossy().into_owned();
            game_assets::create_asset(
                &db,
                &game.id,
                "cover",
                "cloud",
                name,
                Some(&cache_path),
                None,
            )
            .unwrap();
        }
        let image = |name: &str, blob: char, content: &[u8]| MissedImage {
            path: format!("{ASSET_CACHE_DIR}/{}/{name}", game.id),
            blob_id: blob.to_string().repeat(64),
            bytes: content.len() as u64,
            sha256: crate::hex::encode(&Sha256::digest(content)),
        };
        // The cover comes and the banner fails again. The server no longer
        // holds one, holds another image under the ids of the next two, one
        // larger than it, and the game lost its icon.
        let missed = [
            image("cover.jpg", 'a', b"cover"),
            image("banner.jpg", 'b', b"banner"),
            image("gone.jpg", 'c', b"gone"),
            image("other.jpg", 'd', b"other"),
            image("large.jpg", 'f', b"large"),
            image("icon.png", 'e', b"icon"),
        ];
        note_missed(&db, &missed).unwrap();
        let key = AccountKey::new().unwrap();
        let online = crate::cloud::fake::signed_in("http://127.0.0.1:9", "account", &key);
        let keys = Keys::of(&Cloud(&online)).unwrap();
        let sealed = |content: &[u8], blob_id: &str| {
            let (plain, sealed) = (root.join("plain"), root.join("sealed"));
            fs::write(&plain, content).unwrap();
            keys.seal(&plain, &sealed, |account| {
                crypto::artwork_context(account, blob_id)
            })
            .unwrap();
            fs::read(&sealed).unwrap()
        };
        let (address, served) = serve_bytes(vec![
            ("200 OK", sealed(b"cover", &missed[0].blob_id)),
            ("500 Internal Server Error", b"{}".to_vec()),
            ("404 Not Found", b"{}".to_vec()),
            ("200 OK", sealed(b"OTHER", &missed[3].blob_id)),
            ("200 OK", sealed(&[1; 4096], &missed[4].blob_id)),
        ]);
        let online = crate::cloud::fake::signed_in(&address, "account", &key);

        assert_eq!(fill_in_artwork(&db, &assets, &root, &Cloud(&online)), 1);
        assert_eq!(served.join().unwrap().len(), 5);
        assert_eq!(fs::read(target("cover.jpg")).unwrap(), b"cover");
        assert!(!target("banner.jpg").exists());
        assert_eq!(db.with_conn(missed_images).unwrap(), [missed[1].clone()]);
        let left: Vec<_> = fs::read_dir(assets.cache_dir().join(&game.id))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left, ["cover.jpg"]);
        assert!(
            !root
                .join(CLOUD_STAGING_DIR)
                .read_dir()
                .unwrap()
                .any(|_| true)
        );
    }

    #[test]
    fn images_noted_until_in_place() {
        // So a Vaultime that ends as they download fetches them again.
        let (root, _context, db, assets) = pc("noted-until");
        let game = crate::db::repo::games::create_game(
            &db,
            &crate::db::models::CreateGame {
                title: "Hades".into(),
                executable_path: None,
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();
        let folder = root.join("fetched");
        fs::create_dir_all(&folder).unwrap();
        let image = ArtworkFile {
            path: format!("{ASSET_CACHE_DIR}/{}/cover.jpg", game.id),
            blob_id: "a".repeat(64),
            bytes: 5,
        };
        write_artwork_index(&folder, std::slice::from_ref(&image)).unwrap();
        list_in_manifest(&folder, &[(&image.path, b"cover")]);
        let key = crate::cloud::keys::AccountKey::new().unwrap();
        let away = crate::cloud::fake::signed_in("http://127.0.0.1:9", "account", &key);
        let (plain, sealed) = (root.join("plain"), root.join("sealed"));
        fs::write(&plain, b"cover").unwrap();
        Keys::of(&Cloud(&away))
            .unwrap()
            .seal(&plain, &sealed, |account| {
                crypto::artwork_context(account, &image.blob_id)
            })
            .unwrap();
        let (address, served) =
            crate::cloud::fake::serve_bytes(vec![("200 OK", fs::read(&sealed).unwrap())]);
        let online = crate::cloud::fake::signed_in(&address, "account", &key);

        fetch_artwork(
            &db,
            &Cloud(&online),
            &folder,
            std::slice::from_ref(&image.path),
        )
        .unwrap();
        assert_eq!(served.join().unwrap().len(), 1);
        assert!(folder.join(&image.path).is_file());
        assert_eq!(db.with_conn(missed_images).unwrap().len(), 1);

        // The merge puts it in place, and the next check asks for nothing.
        let target = assets.cache_dir().join(&game.id).join("cover.jpg");
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::copy(folder.join(&image.path), &target).unwrap();
        crate::db::repo::game_assets::create_asset(
            &db,
            &game.id,
            "cover",
            "cloud",
            "cover.jpg",
            Some(&target.to_string_lossy()),
            None,
        )
        .unwrap();
        assert_eq!(fill_in_artwork(&db, &assets, &root, &Cloud(&away)), 0);
        assert!(db.with_conn(missed_images).unwrap().is_empty());
    }

    /// A cover of a new game noted to come again, sealed as the server
    /// holds it.
    struct MissedCover {
        image: MissedImage,
        target: PathBuf,
        sealed: Vec<u8>,
        key: crate::cloud::keys::AccountKey,
    }

    fn missed_cover(
        name: &str,
    ) -> (
        crate::test_support::Scratch,
        Database,
        AssetManager,
        MissedCover,
    ) {
        use crate::cloud::keys::AccountKey;
        use crate::db::repo::{game_assets, games};
        use sha2::{Digest, Sha256};

        let (root, _context, db, assets) = pc(name);
        let game = games::create_game(
            &db,
            &crate::db::models::CreateGame {
                title: "Hades".into(),
                executable_path: None,
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();
        let target = assets.cache_dir().join(&game.id).join("cover.jpg");
        let cache_path = target.to_string_lossy().into_owned();
        game_assets::create_asset(
            &db,
            &game.id,
            "cover",
            "cloud",
            "cover.jpg",
            Some(&cache_path),
            None,
        )
        .unwrap();
        let image = MissedImage {
            path: format!("{ASSET_CACHE_DIR}/{}/cover.jpg", game.id),
            blob_id: "a".repeat(64),
            bytes: 5,
            sha256: crate::hex::encode(&Sha256::digest(b"cover")),
        };
        note_missed(&db, std::slice::from_ref(&image)).unwrap();
        let key = AccountKey::new().unwrap();
        let online = crate::cloud::fake::signed_in("http://127.0.0.1:9", "account", &key);
        let (plain, sealed) = (root.join("plain"), root.join("sealed"));
        fs::write(&plain, b"cover").unwrap();
        Keys::of(&Cloud(&online))
            .unwrap()
            .seal(&plain, &sealed, |account| {
                crypto::artwork_context(account, &image.blob_id)
            })
            .unwrap();
        let sealed = fs::read(&sealed).unwrap();
        let cover = MissedCover {
            image,
            target,
            sealed,
            key,
        };
        (root, db, assets, cover)
    }

    #[test]
    fn filled_image_waits_for_ledger() {
        use crate::cloud::fake::serve_bytes;

        let (root, db, assets, cover) = missed_cover("fill-in-lock");
        let target = &cover.target;
        let (address, served) = serve_bytes(vec![("200 OK", cover.sealed.clone())]);
        let online = crate::cloud::fake::signed_in(&address, "account", &cover.key);

        // A restore that swaps the artwork holds the ledger meanwhile.
        let held = super::super::ledger_moves(&db);
        let (waits, waited) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let filling = scope.spawn(|| {
                super::super::WAITS_FOR_LEDGER.with(|slot| *slot.borrow_mut() = Some(waits));
                fill_in_artwork(&db, &assets, &root, &Cloud(&online))
            });
            waited.recv().unwrap();
            assert!(
                !target.exists(),
                "nothing moved in while the ledger was held"
            );
            drop(held);
            assert_eq!(filling.join().unwrap(), 1);
        });
        assert_eq!(fs::read(target).unwrap(), b"cover");
        assert!(db.with_conn(missed_images).unwrap().is_empty());
        served.join().unwrap();
    }

    /// Takes `room` bytes, then fails as a full disk does, or fails to
    /// flush once it took them all.
    struct Full {
        room: usize,
        flushes: bool,
    }

    impl Write for Full {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if self.room == 0 {
                return Err(std::io::ErrorKind::StorageFull.into());
            }
            let taken = buf.len().min(self.room);
            self.room -= taken;
            Ok(taken)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            if self.flushes {
                Ok(())
            } else {
                Err(std::io::ErrorKind::StorageFull.into())
            }
        }
    }

    #[test]
    fn full_disk_keeps_image() {
        let key = crate::cloud::keys::AccountKey::new().unwrap();
        let online = crate::cloud::fake::signed_in("http://127.0.0.1:9", "account", &key);
        let keys = Keys::of(&Cloud(&online)).unwrap();
        let root = crate::test_support::scratch("full-disk");
        fs::create_dir_all(&root).unwrap();
        let (plain, sealed) = (root.join("plain"), root.join("sealed"));
        fs::write(&plain, vec![7; 100_000]).unwrap();
        let context = |account: &str| crypto::artwork_context(account, "blob");
        keys.seal(&plain, &sealed, context).unwrap();
        let sealed = fs::read(&sealed).unwrap();
        let full = |room, flushes| Full { room, flushes };
        assert!(
            keys.opens_into(&sealed[..], full(10, true), context)
                .is_err()
        );
        assert!(
            keys.opens_into(&sealed[..], full(usize::MAX, false), context)
                .is_err()
        );
        // Only what the server sent lets an image go.
        let mut changed = sealed.clone();
        let last = changed.len() - 1;
        changed[last] ^= 1;
        assert!(!keys.opens_into(&changed[..], Vec::new(), context).unwrap());
        assert!(keys.opens_into(&sealed[..], Vec::new(), context).unwrap());
    }

    #[test]
    fn unread_image_waits() {
        use sha2::{Digest, Sha256};

        let root = crate::test_support::scratch("unread-image");
        fs::create_dir_all(&root).unwrap();
        let file = BackupFileEntry {
            path: "cover.jpg".into(),
            bytes: 5,
            sha256: crate::hex::encode(&Sha256::digest(b"cover")),
        };
        fs::write(root.join("other"), b"other").unwrap();
        assert!(!is_image(&root.join("other"), &file).unwrap());
        // Reading failed here, so the image is not let go.
        assert!(is_image(&root.join("missing"), &file).is_err());
    }

    #[test]
    fn failed_write_keeps_image() {
        use crate::cloud::fake::serve_bytes;

        let (root, db, assets, cover) = missed_cover("fill-in-write");
        let (address, served) = serve_bytes(vec![("200 OK", cover.sealed.clone())]);
        let online = crate::cloud::fake::signed_in(&address, "account", &cover.key);
        let staging = root.join("staging");
        // Where the opened image goes is taken, as by a full disk.
        fs::create_dir_all(staging.join("image")).unwrap();
        let (api, keys) = (
            Api::new(&Cloud(&online)).unwrap(),
            Keys::of(&Cloud(&online)).unwrap(),
        );

        assert!(fill_in(&db, &assets, (&api, &keys, &staging), &cover.image).is_err());
        assert_eq!(db.with_conn(missed_images).unwrap(), [cover.image]);
        served.join().unwrap();
    }

    /// A complete backup the server took at `uploaded_at`.
    fn backup_at(uploaded_at: &str) -> RemoteBackupRecord {
        serde_json::from_value(json!({
            "id": "b1", "label": null, "storage_key": "k", "checksum": "c",
            "size_bytes": 1, "backup_created_at": uploaded_at, "uploaded_at": uploaded_at,
            "status": "complete", "client_device_id": null, "metadata_json": null,
        }))
        .unwrap()
    }

    fn noon() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-02T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn auto_backup_waits_for_change() {
        // It also waits a day after the newest backup.
        let uploaded = |backup_id: &str, fingerprint: &str| Uploaded {
            backup_id: backup_id.into(),
            fingerprint: fingerprint.into(),
        };
        let fresh = backup_at("2026-12-02T08:00:00Z");
        let old = backup_at("2026-12-01T11:00:00Z");
        let due_after = |newest: Option<&RemoteBackupRecord>, last: Option<Uploaded>| {
            due(
                newest,
                last.as_ref(),
                "f1",
                noon(),
                CLOUD_AUTO_BACKUP_INTERVAL_SECS,
            ) == Due::Now
        };

        assert!(due_after(None, None));
        assert!(!due_after(Some(&fresh), None));
        assert!(due_after(Some(&old), None));
        // Unchanged since that backup, so it waits however old it is.
        assert!(!due_after(Some(&old), Some(uploaded("b1", "f1"))));
        assert!(due_after(Some(&old), Some(uploaded("b1", "f0"))));
        // The server lost it, or it is another one.
        assert!(due_after(Some(&old), Some(uploaded("b0", "f1"))));
    }

    #[test]
    fn phone_backs_up_when_allowed() {
        let due_after = |uploaded_at: &str| {
            let newest = backup_at(uploaded_at);
            due(
                Some(&newest),
                None,
                "f1",
                noon(),
                PHONE_CLOUD_BACKUP_INTERVAL_SECS,
            ) == Due::Now
        };
        // Within the server's 15 minutes and the room past them, then due.
        assert!(!due_after("2026-12-02T11:46:00Z"));
        assert!(!due_after("2026-12-02T11:41:00Z"));
        assert!(due_after("2026-12-02T11:39:00Z"));
    }

    #[test]
    fn due_by_server_clock() {
        let due_at = |age_secs: i64| {
            // This device's clock runs a day ahead of the server's.
            let mut newest = backup_at("2026-12-01T12:00:00Z");
            newest.age_secs = Some(age_secs);
            due(
                Some(&newest),
                None,
                "f1",
                noon(),
                PHONE_CLOUD_BACKUP_INTERVAL_SECS,
            ) == Due::Now
        };
        assert!(!due_at(PHONE_CLOUD_BACKUP_INTERVAL_SECS - 1));
        assert!(due_at(PHONE_CLOUD_BACKUP_INTERVAL_SECS));
    }

    #[test]
    fn after_play_waits_an_hour() {
        let after = |uploaded_at: &str, age_secs: Option<i64>| {
            let mut newest = backup_at(uploaded_at);
            newest.age_secs = age_secs;
            due(Some(&newest), None, "f1", noon(), Floor::AfterPlay.secs())
        };
        assert_eq!(Floor::AfterPlay.secs(), CLOUD_AFTER_PLAY_INTERVAL_SECS);
        // It names the wait, by the server's age where it sends one.
        let half = CLOUD_AFTER_PLAY_INTERVAL_SECS / 2;
        assert_eq!(
            after("2026-12-02T11:30:00Z", None),
            Due::In(Duration::from_secs(half.unsigned_abs()))
        );
        assert_eq!(
            after("2026-12-01T11:30:00Z", Some(half)),
            Due::In(Duration::from_secs(half.unsigned_abs()))
        );
        assert_eq!(after("2026-12-02T10:59:00Z", None), Due::Now);
        // A clock behind the backup waits no longer than the floor.
        assert_eq!(
            after("2026-12-03T12:00:00Z", None),
            Due::In(Duration::from_secs(
                CLOUD_AFTER_PLAY_INTERVAL_SECS.unsigned_abs()
            ))
        );
    }

    /// A PC that holds a change of the player's own, as it acts now.
    struct BackedUp {
        context: AppContext,
        db: Database,
        assets: AssetManager,
        /// Last, so the database has closed when the folder goes.
        _root: crate::test_support::Scratch,
    }

    fn backed_up_pc(name: &str) -> BackedUp {
        let (root, context, db, assets) = pc(name);
        ledger::act_as(Some(&ledger::test_pc(name)));
        db.with_transaction(|conn| ledger::begin_if_empty(conn, "first_start"))
            .unwrap();
        let game = crate::db::repo::games::create_game(
            &db,
            &crate::db::models::CreateGame {
                title: "Hades".into(),
                executable_path: None,
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();
        crate::db::repo::annotations::set_game_status(&db, &game.id, "playing").unwrap();
        BackedUp {
            context,
            db,
            assets,
            _root: root,
        }
    }

    impl BackedUp {
        /// The upload after play to the server of `account`, which takes no
        /// request, so asking it at all fails the test.
        fn check(&self, account: &str) -> Checked {
            let (address, served) = crate::cloud::fake::serve(Vec::new());
            let online = signed_in(address, account);
            let checked = back_up_if_due(
                &self.db,
                &self.assets,
                &self.context,
                &online,
                Floor::AfterPlay,
            );
            assert!(served.join().unwrap().is_empty());
            checked.unwrap()
        }
    }

    #[test]
    fn after_play_keeps_the_switch() {
        let pc = backed_up_pc("switched-off");
        settings::set_setting(&pc.db, CLOUD_AUTO_BACKUP_SETTING, "false").unwrap();
        assert!(matches!(pc.check("switch-account"), Checked::Unneeded));
        ledger::act_as(None);
    }

    #[test]
    fn moved_names_open_old_key() {
        // Names of an account that moved from 0.7 open with the new key too.
        use crate::cloud::keys::AccountKey;
        use crate::cloud::session::{self, Stored};
        use chrono::{TimeDelta, Utc};

        let key = AccountKey::keeping(&[4; BACKUP_KEY_BYTES]).unwrap();
        let stored = Stored {
            server: "https://cloud.example.com".into(),
            account_id: "account-1".into(),
            username: "anna".into(),
            device_id: "device-1".into(),
            access_token: "access".into(),
            refresh_token: "refresh".into(),
            expires_at: Utc::now() + TimeDelta::minutes(15),
            refresh_expires_at: Utc::now() + TimeDelta::days(30),
        };
        session::keep(&stored, &key, crate::cloud::record::Trust::None).unwrap();
        let online = Online::open().unwrap();
        assert_eq!(
            names_keys(&Cloud(&online)),
            [key.names_key(), Zeroizing::new([4; BACKUP_KEY_BYTES])]
        );
    }

    /// This device signed in to `account` on the server at `address`.
    fn signed_in(address: String, account: &str) -> Online {
        use crate::cloud::keys::AccountKey;
        use crate::cloud::session::{self, Stored};
        use chrono::{TimeDelta, Utc};

        let stored = Stored {
            server: address,
            account_id: account.into(),
            username: "anna".into(),
            device_id: "this-row".into(),
            access_token: "access".into(),
            refresh_token: "refresh".into(),
            expires_at: Utc::now() + TimeDelta::minutes(15),
            refresh_expires_at: Utc::now() + TimeDelta::days(30),
        };
        session::keep_over(&stored, &AccountKey::new().unwrap()).unwrap();
        Online::open().unwrap()
    }

    #[test]
    fn new_key_uploads_and_reclaims() {
        use crate::cloud::fake::serve;

        let (_root, context, db, assets) = pc("new-key");
        ledger::act_as(Some(&ledger::test_pc("desk")));
        db.with_transaction(|conn| ledger::begin_if_empty(conn, "first_start"))
            .unwrap();
        // The key file was damaged, so the PC goes on under a new key.
        ledger::act_as(Some(&ledger::test_pc("desk")));
        let (address, served) = serve(vec![
            // The backups of the account, which tell what an upload brings it.
            ("200 OK", "[]".into()),
            ("500 Internal Server Error", "{}".into()),
            ("200 OK", r#"{"challenge":"c1"}"#.into()),
            ("200 OK", "{}".into()),
        ]);
        let online = signed_in(address, "account-1");

        // The upload gets as far as the server.
        let cloud = Cloud(&online);
        let refused = upload_remote_backup(&db, &assets, &context, &cloud).unwrap_err();
        assert_ne!(refused.kind(), "integrity", "{refused}");
        reclaim_pc(&db, &online).unwrap();

        let requests = served.join().unwrap();
        assert!(requests[0].head.starts_with("GET /v2/backups "));
        assert!(requests[1].head.starts_with("GET /v2/writers "));
        let tail = db.with_conn(ledger::this_tail).unwrap().unwrap();
        assert_eq!(tail.0, 1);
        assert_eq!(
            requests[3].json()["writer_key"],
            json!(ledger::key_id().unwrap())
        );
        assert_eq!(requests[3].json()["head_hash"], json!(tail.1));
        ledger::act_as(None);
    }

    #[test]
    fn artwork_goes_up_first() {
        use crate::cloud::fake::serve;
        use crate::cloud::keys::AccountKey;

        let (root, context, db, assets) = pc("artwork-order");
        ledger::act_as(Some(&ledger::test_pc("order")));
        db.with_transaction(|conn| ledger::begin_if_empty(conn, "first_start"))
            .unwrap();
        fs::create_dir_all(artwork(&root, "one")).unwrap();
        fs::write(artwork(&root, "one/cover.jpg"), b"cover").unwrap();
        fs::write(artwork(&root, "one/banner.jpg"), b"banner").unwrap();
        let key = AccountKey::new().unwrap();
        let namer = ArtworkNamer::with_key(&key.artwork_key()).unwrap();
        let cover = namer.id(&artwork(&root, "one/cover.jpg")).unwrap();
        let record = json!({
            "id": "b1", "label": null, "storage_key": "k", "checksum": "c",
            "size_bytes": 1, "backup_created_at": "2026-12-02T12:00:00Z",
            "uploaded_at": "2026-12-02T12:00:00Z", "status": "pending",
            "client_device_id": null, "metadata_json": null,
        });
        let mut created = record.clone();
        created["missing_blob_ids"] = json!([cover]);
        let mut answers = account_lists("[]");
        answers.extend([
            // The first registration of the PC.
            ("200 OK", r#"{"challenge":"c1"}"#.into()),
            ("204 No Content", String::new()),
            // The backup, which lacks the cover only.
            ("201 Created", created.to_string()),
            ("201 Created", String::new()),
            ("200 OK", record.to_string()),
        ]);
        let (address, served) = serve(answers);
        let online = crate::cloud::fake::signed_in(&address, "account-1", &key);

        let uploaded = upload_remote_backup(&db, &assets, &context, &Cloud(&online)).unwrap();
        assert_eq!(uploaded.artwork_uploaded, 1);
        let requests = served.join().unwrap();
        let created = sent(&requests, "POST /v2/backups ");
        assert_eq!(created.json()["blob_ids"].as_array().unwrap().len(), 2);
        // The PC goes by its tag alone.
        let tag = Tags::of(&key).tag("order");
        assert_eq!(created.json()["ledger_device_id"], json!(tag));
        assert_eq!(created.json()["metadata_json"][SOURCE_PC_FIELD], json!(tag));
        // Counts, times and the label go sealed.
        let fields: BTreeSet<String> = created.json()["metadata_json"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        assert_eq!(
            fields,
            BTreeSet::from([SOURCE_PC_FIELD.to_owned(), SUMMARY_FIELD.to_owned()])
        );
        assert!(created.json().get("label").is_none());
        assert!(created.json().get("backup_created_at").is_none());
        let sealed = created.json()["metadata_json"][SUMMARY_FIELD].clone();
        let checksum = created.json()["checksum"].as_str().unwrap().to_owned();
        let opened =
            crypto::open_summary(sealed.as_str().unwrap(), &key.names_key(), &checksum).unwrap();
        let opened: Value = serde_json::from_str(&opened).unwrap();
        assert_eq!(opened["source_device_id"], "order");
        assert_eq!(opened["asset_file_count"], 2);
        let registered = sent(&requests, "POST /v2/writers ");
        assert_eq!(registered.json()["ledger_device_id"], json!(tag));
        assert!(
            !requests
                .iter()
                .any(|request| request.body.contains("\"order\""))
        );
        let order: Vec<&str> = requests
            .iter()
            .filter_map(|request| request.head.split(" HTTP").next())
            .filter(|line| line.starts_with("PUT "))
            .collect();
        assert_eq!(
            order,
            [
                format!("PUT /v2/blobs/{cover}"),
                "PUT /v2/backups/b1/content".into()
            ]
        );
        ledger::act_as(None);
    }

    #[test]
    fn images_read_in_pages() {
        use crate::cloud::fake::serve;
        use crate::cloud::keys::AccountKey;

        let root = crate::test_support::scratch("image-pages");
        let cache = root.join("asset-cache");
        fs::create_dir_all(cache.join("one")).unwrap();
        let legacy = [7; BACKUP_KEY_BYTES];
        let namer = ArtworkNamer::new(&legacy).unwrap();
        let mut images = Vec::new();
        for (file, bytes) in [("one/cover.jpg", "cover"), ("one/banner.jpg", "banner")] {
            fs::write(cache.join(file), bytes).unwrap();
            images.push((namer.id(&cache.join(file)).unwrap(), file, bytes));
        }
        images.sort();
        let [(small, small_file, _), (large, large_file, large_bytes)] = images.try_into().unwrap();
        // A thumbnail goes with no backup, so it is never asked about.
        fs::write(cache.join("one/cover.thumb.jpg"), b"thumb").unwrap();
        assert_eq!(names_of_images(&namer, &cache).unwrap().len(), 2);
        // Ids far below both, so a full page ends with the smaller name.
        let below = |count: usize| (0..count).map(|id| format!("{id:064x}"));
        let mut page: Vec<String> = below(CLOUD_IMAGE_PAGE_IDS - 1).collect();
        page.push(small.clone());
        let other = "f".repeat(CLOUD_IMAGE_ID_HEX_CHARS);
        let (address, served) = serve(vec![
            ("200 OK", json!(page).to_string()),
            ("200 OK", json!([large, other]).to_string()),
            ("200 OK", json!(page).to_string()),
            ("200 OK", json!(below(3).collect::<Vec<_>>()).to_string()),
        ]);
        let key = AccountKey::keeping(&legacy).unwrap();
        let online = crate::cloud::fake::signed_in(&address, "account", &key);
        let cloud = Cloud(&online);
        let (api, keys) = (Api::new(&cloud).unwrap(), Keys::of(&cloud).unwrap());

        let held = keys.held_images(&api, &cache).unwrap();
        assert_eq!(held, HashSet::from([small.clone(), large.clone()]));
        // A full page that ends past the largest name asks no further.
        fs::remove_file(cache.join(large_file)).unwrap();
        let held = keys.held_images(&api, &cache).unwrap();
        assert_eq!(held, HashSet::from([small.clone()]));
        // A shorter page is the last.
        fs::write(cache.join(large_file), large_bytes).unwrap();
        fs::remove_file(cache.join(small_file)).unwrap();
        assert!(keys.held_images(&api, &cache).unwrap().is_empty());
        let requests = served.join().unwrap();
        assert_eq!(requests.len(), 4);
        assert!(requests[0].head.starts_with("GET /v2/blobs "));
        let after = format!("GET /v2/blobs?after={small} ");
        assert!(requests[1].head.starts_with(&after), "{}", requests[1].head);
    }

    #[test]
    fn moved_account_keeps_image_names() {
        use crate::cloud::fake::serve;
        use crate::cloud::keys::AccountKey;

        let (root, context, db, assets) = pc("moved-artwork");
        ledger::act_as(Some(&ledger::test_pc("moved-art")));
        db.with_transaction(|conn| ledger::begin_if_empty(conn, "first_start"))
            .unwrap();
        fs::create_dir_all(artwork(&root, "one")).unwrap();
        fs::write(artwork(&root, "one/cover.jpg"), b"cover").unwrap();
        fs::write(artwork(&root, "one/banner.jpg"), b"banner").unwrap();
        let legacy = [7; BACKUP_KEY_BYTES];
        let key = AccountKey::keeping(&legacy).unwrap();
        let named = |namer: ArtworkNamer, path: &str| namer.id(&artwork(&root, path)).unwrap();
        let of_0_7 = |path: &str| named(ArtworkNamer::new(&legacy).unwrap(), path);
        let own = |path: &str| named(ArtworkNamer::with_key(&key.artwork_key()).unwrap(), path);
        let mut answers = account_lists("[]");
        answers.extend([
            // The account holds the cover from a backup of 0.7.
            (
                "200 OK",
                json!([of_0_7("one/cover.jpg"), "e".repeat(64)]).to_string(),
            ),
            ("200 OK", r#"{"challenge":"c1"}"#.into()),
            ("204 No Content", String::new()),
            // Only what the backup asks for counts here.
            ("500 Internal Server Error", "{}".into()),
        ]);
        let (address, served) = serve(answers);
        let online = crate::cloud::fake::signed_in(&address, "account-1", &key);

        upload_remote_backup(&db, &assets, &context, &Cloud(&online)).unwrap_err();
        let requests = served.join().unwrap();
        let created = sent(&requests, "POST /v2/backups ");
        let ids = json!([own("one/banner.jpg"), of_0_7("one/cover.jpg")]);
        assert_eq!(created.json()["blob_ids"], ids);
        ledger::act_as(None);
    }

    #[test]
    fn auto_backup_needs_players_own() {
        use crate::cloud::fake::serve;
        use crate::db::repo::{annotations, devices, games, sessions};

        let (_root, context, db, assets) = pc("no-play");
        ledger::act_as(Some(&ledger::test_pc("fresh")));
        db.with_transaction(|conn| ledger::begin_if_empty(conn, "first_start"))
            .unwrap();
        // A game found through a launcher and play merged from another
        // device are not this device's own.
        let input = crate::db::models::CreateGame {
            title: "Hades".into(),
            executable_path: Some("/games/hades.exe".into()),
            install_folder: None,
            launcher_source: Some("steam".into()),
        };
        let game = db
            .with_conn(|conn| games::create_game_in(conn, &input))
            .unwrap();
        devices::ensure_device(&db, "laptop", "linux", "0.1.0").unwrap();
        sessions::create_session(&db, &game.id, "laptop").unwrap();
        // A server that takes no request, so asking it at all fails.
        let (address, served) = serve(Vec::new());
        let online = signed_in(address, "account-1");
        assert!(matches!(
            back_up_if_due(&db, &assets, &context, &online, Floor::Usual).unwrap(),
            Checked::Unneeded
        ));
        assert!(served.join().unwrap().is_empty());

        // A status the player gives a game is, so the server is asked.
        annotations::set_game_status(&db, &game.id, "playing").unwrap();
        let (address, served) = serve(vec![("500 Internal Server Error", "{}".into())]);
        let online = signed_in(address, "account-1");
        assert!(back_up_if_due(&db, &assets, &context, &online, Floor::Usual).is_err());
        let requests = served.join().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(
            requests[0].head.starts_with("GET /v2/backups "),
            "{}",
            requests[0].head
        );
        ledger::act_as(None);
    }

    #[test]
    fn phone_uploads_for_own_changes() {
        // Play that a merge brought asks for no upload.
        use crate::backup::merge::GameChoice;
        use crate::cloud::fake::serve;

        let pc = Pc::new("pc");
        let theirs = pc.game("Hades", None);
        pc.play(&theirs, 30);
        let phone = Pc::phone("phone");
        let own = phone.game("Neon Drift", None);
        phone.play(&own, 20);
        phone.merge(
            &pc.back_up(),
            &[GameChoice {
                game_id: theirs.clone(),
                linked_game_id: None,
            }],
        );
        // The account's backups: an old one of the phone, and one of the pc
        // that came in whole or still comes in.
        let listed = |pc_status: &str| {
            let record = |id: &str, device: &str, status: &str| {
                let mut record = json!({
                    "id": id, "label": null, "storage_key": "k", "checksum": "c",
                    "size_bytes": 1, "backup_created_at": "2026-01-01T08:00:00Z",
                    "uploaded_at": "2026-01-01T08:00:00Z", "status": status,
                    "client_device_id": null, "metadata_json": {},
                });
                record["metadata_json"][SOURCE_PC_FIELD] = json!(device);
                record
            };
            json!([
                record("phone-backup", "phone", "complete"),
                record("pc-backup", "pc", pc_status)
            ])
            .to_string()
        };
        phone.act();
        let listing: Vec<RemoteBackupRecord> = serde_json::from_str(&listed("complete")).unwrap();
        let known = Known::new(
            Tags::of(&crate::cloud::keys::AccountKey::new().unwrap()),
            Vec::new(),
        );
        let in_account = in_account(&listing, &known);
        let print =
            fingerprint::of_upload(&phone.db, phone.assets.cache_dir(), &in_account).unwrap();
        remember_upload(&phone.db, "phone-backup", &print);
        // Checks against a server that lists `listing` and refuses an upload
        // that starts, whether one was due.
        let due = |listing: String, expected: bool| {
            let mut answers = vec![("200 OK", listing)];
            if expected {
                answers.push(("500 Internal Server Error", "{}".to_owned()));
            }
            let asked = answers.len();
            let (address, served) = serve(answers);
            let online = signed_in(address, "phone-account");
            phone.act();
            let checked = back_up_if_due(
                &phone.db,
                &phone.assets,
                &phone.context,
                &online,
                Floor::Usual,
            );
            assert_eq!(checked.is_err(), expected, "{checked:?}");
            assert_eq!(served.join().unwrap().len(), asked);
        };

        due(listed("complete"), false);
        pc.play(&theirs, 10);
        phone.merge(&pc.back_up(), &[]);
        due(listed("complete"), false);
        // The account lacks the play of the pc while its backup comes in.
        due(listed("pending"), true);
        crate::db::repo::annotations::set_game_status(&phone.db, &theirs, "finished").unwrap();
        due(listed("complete"), true);
    }

    #[test]
    fn reclaim_sends_newest_ledger_entry() {
        // This PC takes its place back on the server.
        use crate::cloud::fake::serve;

        ledger::act_as(Some(&ledger::test_pc("desk")));
        let db = crate::playtime::testing::database();
        db.with_transaction(|conn| ledger::begin_if_empty(conn, "first_start"))
            .unwrap();
        let (address, served) = serve(vec![
            ("200 OK", r#"{"challenge":"c1"}"#.into()),
            ("200 OK", "{}".into()),
        ]);
        let online = signed_in(address, "account-1");
        reclaim_pc(&db, &online).unwrap();

        let requests = served.join().unwrap();
        assert!(requests[1].head.starts_with("POST /v2/writers "));
        assert!(requests[1].header("vaultime-signature").is_some());
        let tail = db.with_conn(ledger::this_tail).unwrap().unwrap();
        assert_eq!(
            requests[1].json(),
            json!({
                "ledger_device_id": Tags::of(&online.key).tag("desk"),
                "writer_key": ledger::key_id().unwrap(),
                "head_sequence": tail.0,
                "head_hash": tail.1,
                "other_keys": [],
            })
        );
        ledger::act_as(None);
    }

    #[test]
    fn writer_moves_to_tag() {
        use crate::cloud::fake::serve;

        let (_root, context, db, assets) = pc("clear-writer");
        ledger::act_as(Some(&ledger::test_pc("desk")));
        db.with_transaction(|conn| ledger::begin_if_empty(conn, "first_start"))
            .unwrap();
        let tail = db.with_conn(ledger::this_tail).unwrap().unwrap();
        let key = crate::cloud::keys::AccountKey::new().unwrap();
        let tag = Tags::of(&key).tag("desk");
        let writer = |pc: &str, head: (i64, &str)| {
            json!({
                "ledger_device_id": pc, "writer_key": ledger::key_id().unwrap(),
                "head_sequence": head.0, "head_hash": head.1,
                "updated_at": "2026-12-02T12:00:00Z",
            })
        };
        // As an app from before tags left it, beside a writer its tag holds,
        // which the server keeps.
        let stale = "ff".repeat(32);
        let listed = json!([writer("desk", (9, &stale)), writer(&tag, (tail.0, &tail.1))]);
        let mut answers = account_lists("[]");
        answers[1].1 = listed.to_string();
        answers.extend([
            ("200 OK", r#"{"challenge":"c1"}"#.into()),
            ("204 No Content", String::new()),
            (
                "200 OK",
                json!([writer(&tag, (tail.0, &tail.1))]).to_string(),
            ),
            ("500 Internal Server Error", "{}".into()),
        ]);
        let (address, served) = serve(answers);
        let online = crate::cloud::fake::signed_in(&address, "account-1", &key);
        upload_remote_backup(&db, &assets, &context, &Cloud(&online)).unwrap_err();

        let requests = served.join().unwrap();
        assert_eq!(
            sent(&requests, "POST /v2/tags ").json(),
            json!({ "tags": [{ "device_id": "desk", "tag": tag }] })
        );
        // The backup continues the writer's chain as its tag.
        let created = sent(&requests, "POST /v2/backups ").json();
        assert_eq!(created["ledger_device_id"], json!(tag));
        assert_eq!(created["base_sequence"], json!(tail.0));
        ledger::act_as(None);
    }

    #[test]
    fn listed_ids_move_to_tags() {
        use crate::cloud::fake::serve;

        let (_root, context, db, assets) = pc("sweep");
        ledger::act_as(Some(&ledger::test_pc("desk")));
        db.with_transaction(|conn| ledger::begin_if_empty(conn, "first_start"))
            .unwrap();
        devices::ensure_device(&db, "laptop", "linux", "0.7.0").unwrap();
        let backup = |pc: &str| {
            let mut record = backup_at("2026-12-01T08:00:00Z");
            let mut metadata = json!({});
            metadata[SOURCE_PC_FIELD] = json!(pc);
            record.metadata_json = Some(metadata);
            record
        };
        // A device never seen here stays as the server names it.
        let listed = json!([backup("laptop"), backup("stranger")]);
        let mut answers = account_lists(&listed.to_string());
        answers[2].1 = r#"[{"ledger_device_id":"old-pc","public_keys":[]}]"#.into();
        answers[3].1 = r#"[{"client_device_id":"desk"}]"#.into();
        answers.extend([
            ("200 OK", r#"{"challenge":"c1"}"#.into()),
            ("204 No Content", String::new()),
            ("200 OK", "[]".into()),
            ("500 Internal Server Error", "{}".into()),
        ]);
        let (address, served) = serve(answers);
        let online = signed_in(address, "account-1");
        upload_remote_backup(&db, &assets, &context, &Cloud(&online)).unwrap_err();

        let requests = served.join().unwrap();
        let tags = Tags::of(&online.key);
        assert_eq!(
            sent(&requests, "POST /v2/tags ").json(),
            json!({ "tags": [
                { "device_id": "desk", "tag": tags.tag("desk") },
                { "device_id": "laptop", "tag": tags.tag("laptop") },
            ] })
        );
        ledger::act_as(None);
    }

    #[test]
    fn registration_brings_own_keys() {
        use crate::cloud::fake::serve;

        let (_root, _context, db, _assets) = pc("every-key");
        ledger::act_as(Some(&ledger::test_pc("restored")));
        db.with_transaction(|conn| ledger::begin_if_empty(conn, "first_start"))
            .unwrap();
        let first = ledger::key_id().unwrap();
        ledger::NewKey::begin().unwrap().keep();
        let (address, served) = serve(vec![
            ("200 OK", r#"{"challenge":"c1"}"#.into()),
            ("204 No Content", String::new()),
        ]);
        let online = signed_in(address, "account-1");

        reclaim_pc(&db, &online).unwrap();
        let requests = served.join().unwrap();
        let registered = sent(&requests, "POST /v2/writers ").json();
        assert_eq!(registered["writer_key"], json!(ledger::key_id().unwrap()));
        assert_eq!(registered["other_keys"], json!([first]));
        ledger::act_as(None);
    }

    #[test]
    fn moved_pc_stops_before_export() {
        use crate::cloud::fake::serve;
        use crate::cloud::keys::AccountKey;

        let (_root, context, db, assets) = pc("moved-early");
        ledger::act_as(Some(&ledger::test_pc("moved")));
        db.with_transaction(|conn| ledger::begin_if_empty(conn, "first_start"))
            .unwrap();
        // A key whose chain the export would begin, so an export shows.
        ledger::NewKey::begin().unwrap().keep();
        let before = db.with_conn(ledger::this_tail).unwrap();
        let key = AccountKey::new().unwrap();
        // Another install writes as this PC, from an entry this one lacks.
        let writers = json!([{
            "ledger_device_id": Tags::of(&key).tag("moved"),
            "writer_key": "ab".repeat(32),
            "head_sequence": 5,
            "head_hash": "cd".repeat(32),
        }]);
        let mut answers = account_lists("[]");
        answers[1].1 = writers.to_string();
        let (address, served) = serve(answers);
        let online = crate::cloud::fake::signed_in(&address, "account-1", &key);

        let refused = upload_remote_backup(&db, &assets, &context, &Cloud(&online));
        assert_eq!(refused.unwrap_err().kind(), "writer_moved");
        assert_eq!(served.join().unwrap().len(), 4);
        assert_eq!(db.with_conn(ledger::this_tail).unwrap(), before);
        ledger::act_as(None);
    }

    #[test]
    fn no_network_under_ledger_lock() {
        use crate::cloud::fake::serve_with;
        use crate::cloud::keys::AccountKey;
        use std::sync::Arc;

        let (_root, context, db, assets) = pc("lock-free");
        let db = Arc::new(db);
        ledger::act_as(Some(&ledger::test_pc("free")));
        db.with_transaction(|conn| ledger::begin_if_empty(conn, "first_start"))
            .unwrap();
        let record = json!({
            "id": "b1", "label": null, "storage_key": "k", "checksum": "c",
            "size_bytes": 1, "backup_created_at": "2026-12-02T12:00:00Z",
            "uploaded_at": "2026-12-02T12:00:00Z", "status": "pending",
            "client_device_id": null, "metadata_json": null,
        });
        let mut created = record.clone();
        created["missing_blob_ids"] = json!([]);
        let mut answers = account_lists("[]");
        answers.extend([
            ("200 OK", r#"{"challenge":"c1"}"#.into()),
            ("204 No Content", String::new()),
            ("201 Created", created.to_string()),
            ("200 OK", record.to_string()),
            // Taking the place back registers the key again.
            ("200 OK", r#"{"challenge":"c2"}"#.into()),
            ("204 No Content", String::new()),
        ]);
        let held = Arc::new(Mutex::new(Vec::new()));
        let (watched, seen) = (Arc::clone(&db), Arc::clone(&held));
        let (address, served) = serve_with(answers, move |request| {
            if watched.ledger_lock().try_lock().is_none() {
                seen.lock().unwrap().push(request);
            }
        });
        let key = AccountKey::new().unwrap();
        let online = crate::cloud::fake::signed_in(&address, "account-1", &key);

        upload_remote_backup(&db, &assets, &context, &Cloud(&online)).unwrap();
        reclaim_pc(&db, &online).unwrap();
        assert_eq!(served.join().unwrap().len(), 10);
        assert!(
            held.lock().unwrap().is_empty(),
            "{:?}",
            held.lock().unwrap()
        );
        ledger::act_as(None);
    }

    /// What the server answers first to an upload: the account's backups,
    /// `listed`, then its writers, keys and devices, all empty.
    fn account_lists(listed: &str) -> Vec<(&'static str, String)> {
        vec![
            ("200 OK", listed.to_owned()),
            ("200 OK", "[]".into()),
            ("200 OK", "[]".into()),
            ("200 OK", "[]".into()),
        ]
    }

    /// The request that `head` starts.
    fn sent<'a>(
        requests: &'a [crate::cloud::fake::Request],
        head: &str,
    ) -> &'a crate::cloud::fake::Request {
        requests
            .iter()
            .find(|request| request.head.starts_with(head))
            .unwrap_or_else(|| panic!("no {head}"))
    }

    #[test]
    fn page_reads_tags_as_ids() {
        use crate::cloud::fake::serve;

        let (_root, _context, db, _assets) = pc("shown");
        ledger::act_as(Some(&ledger::test_pc("desk")));
        let key = crate::cloud::keys::AccountKey::new().unwrap();
        let tags = Tags::of(&key);
        let record = |id: &str, pc: &str| {
            let mut record = json!({
                "id": id, "label": null, "storage_key": "k", "checksum": "c",
                "size_bytes": 1, "backup_created_at": "2026-12-02T12:00:00Z",
                "uploaded_at": "2026-12-02T12:00:00Z", "status": "complete",
                "client_device_id": null, "metadata_json": {},
            });
            record["metadata_json"][SOURCE_PC_FIELD] = json!(pc);
            record
        };
        let stranger = tags.tag("deck");
        // A backup whose sealed summary names `pc`, with `sessions` in it.
        let sealed = |id: &str, listed: &str, pc: &str, sessions: i64| {
            let mut record = record(id, listed);
            let payload: RemoteBackupPayloadSummary = serde_json::from_value(json!({
                "local_backup_id": "l", "backup_version": 1, "created_at": "2026-12-01T20:00:00Z",
                "app_version": "0.8.0", "source_device_id": pc, "overall_checksum": "o",
                "games_count": 2, "sessions_count": sessions, "assets_count": 0,
                "asset_file_count": 0, "archive_format": "zip", "encryption": "e",
                "archive_checksum": "c", "archive_size_bytes": 1,
            }))
            .unwrap();
            record["metadata_json"][SUMMARY_FIELD] =
                json!(seal_summary(&payload, Some("Evening"), &key.names_key()).unwrap());
            record
        };
        let listed = json!([
            record("b1", &tags.tag("desk")),
            record("b2", "laptop"),
            record("b3", &stranger),
            sealed("b4", &stranger, "deck", 7),
            // A server that hands out the summary of another PC's backup.
            sealed("b5", &stranger, "laptop", 9),
        ]);
        let (address, served) = serve(vec![("200 OK", listed.to_string())]);
        let online = crate::cloud::fake::signed_in(&address, "account-1", &key);
        let shown = shown_backups(&db, &Cloud(&online)).unwrap();
        served.join().unwrap();
        let sources: Vec<&str> = shown.iter().filter_map(source_of).collect();
        assert_eq!(
            sources,
            ["desk", "laptop", &stranger, "deck", stranger.as_str()]
        );
        let sessions = |backup: &RemoteBackupRecord| {
            backup
                .metadata_json
                .as_ref()?
                .get("sessions_count")?
                .as_i64()
        };
        assert_eq!(
            (sessions(&shown[3]), shown[3].label.as_deref()),
            (Some(7), Some("Evening"))
        );
        assert_eq!(shown[3].backup_created_at, "2026-12-01T20:00:00Z");
        assert_eq!(
            (sessions(&shown[4]), shown[4].label.as_deref()),
            (None, None)
        );
        ledger::act_as(None);
    }

    /// A PC with its own data folder, database and artwork.
    fn pc(
        name: &str,
    ) -> (
        crate::test_support::Scratch,
        AppContext,
        Database,
        AssetManager,
    ) {
        let root = crate::test_support::scratch(&format!("e2e-{name}"));
        fs::create_dir_all(root.join("asset-cache")).unwrap();
        let context = AppContext {
            app_dir: root.to_path_buf(),
            device_id: format!("{name}-device"),
            app_version: "0.1.0".into(),
        };
        let db = Database::open(&root.join("vaultime.db")).unwrap();
        let assets = AssetManager::new(root.join("asset-cache"));
        (root, context, db, assets)
    }

    fn artwork(root: &Path, path: &str) -> PathBuf {
        root.join("asset-cache").join(path)
    }

    /// Runs against a real API with open sign-ups that keeps two backups,
    /// allows back to back backups and keeps unused artwork for the shortest
    /// time it allows, longer than the test runs:
    /// `VAULTIME_OPEN_SIGNUPS=true`,
    /// `VAULTIME_MAX_COMPLETE_BACKUPS_PER_ACCOUNT=2`,
    /// `VAULTIME_MIN_BACKUP_INTERVAL_SECONDS=0` and
    /// `VAULTIME_STALE_PENDING_BACKUP_SECONDS=180`.
    #[test]
    #[ignore = "needs a running API with open sign-ups, set VAULTIME_E2E_API"]
    fn artwork_uploads_once_and_restores() {
        use crate::cloud::account::{self, ThisDevice};
        use crate::cloud::keys::AccountKey;
        use crate::cloud::session;

        let api = std::env::var("VAULTIME_E2E_API").unwrap();
        let name = format!("art-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        let device = ThisDevice {
            client_device_id: "source-device".into(),
            name: None,
        };
        account::sign_up(&api, &name, "e2e password, long enough", None, &device).unwrap();
        let online = Online::open().unwrap();
        let cloud = Cloud(&online);
        let (root, context, db, assets) = pc("source");
        fs::create_dir_all(artwork(&root, "one")).unwrap();
        fs::create_dir_all(artwork(&root, "two")).unwrap();
        fs::write(artwork(&root, "one/cover.jpg"), b"cover-a").unwrap();
        fs::write(artwork(&root, "one/banner.jpg"), b"shared").unwrap();
        fs::write(artwork(&root, "two/banner.jpg"), b"shared").unwrap();
        let upload = || upload_remote_backup(&db, &assets, &context, &cloud);

        let first = upload().unwrap();
        assert_eq!(first.artwork_uploaded, 2, "the shared image goes up once");
        assert_eq!(first.payload_summary.artwork_bytes, 19);
        assert_eq!(upload().unwrap().artwork_uploaded, 0, "nothing new");

        fs::write(artwork(&root, "one/cover.jpg"), b"cover-b").unwrap();
        let third = upload().unwrap();
        assert_eq!(third.artwork_uploaded, 1);
        // Keeping two backups, the first is gone and the second still needs
        // cover-a. Once no backup needs it, it stays until it is older than
        // the stale age, as an upload may still name it.
        let with_both = storage(&online).unwrap().artwork_bytes;
        assert_eq!(upload().unwrap().artwork_uploaded, 0);
        let unused = storage(&online).unwrap().artwork_bytes;
        assert_eq!(unused, with_both, "cover-a waits for the stale age");

        let (other_root, other_context, other_db, other_assets) = pc("restore");
        let engine = TrackingEngine::idle();
        restore_remote_backup(
            &other_db,
            &other_assets,
            &other_context,
            &engine,
            &cloud,
            &third.backup.id,
            true,
        )
        .unwrap();
        for (path, bytes) in [
            ("one/cover.jpg", &b"cover-b"[..]),
            ("one/banner.jpg", b"shared"),
            ("two/banner.jpg", b"shared"),
        ] {
            assert_eq!(
                fs::read(artwork(&other_root, path)).unwrap(),
                bytes,
                "{path}"
            );
        }

        // The same sign-in with a key of another account opens nothing.
        session::keep_over(&online.tokens(), &AccountKey::new().unwrap()).unwrap();
        let wrong_key = restore_remote_backup(
            &other_db,
            &other_assets,
            &other_context,
            &engine,
            &Cloud(&Online::open().unwrap()),
            &third.backup.id,
            true,
        );
        assert!(wrong_key.is_err());

        drop((db, other_db));
        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(other_root).unwrap();
    }

    #[test]
    fn same_artwork_is_listed_once() {
        let file = |path: &str, id: &str| ArtworkFile {
            path: path.into(),
            blob_id: id.into(),
            bytes: 1,
        };
        let ids = unique_blob_ids(&[file("a", "1"), file("b", "2"), file("c", "1")]);
        assert_eq!(ids, vec!["1".to_string(), "2".to_string()]);
    }
}
