// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Backups paired devices hand each other. A device hands over its backup
//! for paired devices (`auto::for_paired`) file by file. What comes in lands
//! in a folder of the device it came from, laid out as that device's folder
//! in a sync folder: its newest backup and its images by checksum, which
//! stay between syncs, so one cut short goes on where it stopped. It merges
//! as a backup from the sync folder does, by itself when it needs no choice
//! of the player, else it waits for them.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use log::{info, warn};

use super::cloud_merge::AutoMerge;
use super::folder::{is_checksum, merge_by_itself, put_together};
use super::merge::{self, GameChoice, MergePreview, MergeSummary, Retry, Standing, Via};
use super::{
    BACKUP_MANIFEST_FILE, LocalBackupManifest, auto, cleanup_staging_dir, create_dir,
    is_artwork_path, previews, resolve_manifest_file_path,
};
use crate::AppContext;
use crate::assets::{AssetManager, is_plain_name};
use crate::constants::{
    ASSET_CACHE_DIR, BACKUP_VERSION, DATABASE_FILE, PAIRING_ARTWORK_BYTES, PAIRING_DATABASE_BYTES,
    PAIRING_DIR, PAIRING_OWN_ARTWORK_BYTES, PAIRING_STAGING_DIR, SYNC_ARTWORK_DIR,
};
use crate::db::connection::Database;
use crate::error::{Result, VaultimeError};
use crate::integrity::ledger;

/// The newest backup a device handed over.
const BACKUP: &str = "backup";
/// The backup while it comes in.
const INCOMING: &str = ".incoming";
const PARTIAL: &str = ".partial";

/// Held while a handed over backup is put together, merged or let go.
static STAGING: Mutex<()> = Mutex::new(());
/// The copies the previews the player has open show, changed only under
/// `STAGING`.
static PREVIEWS: previews::Open = previews::Open::new();
/// What the backup held of each device waits for before a sync asks for it
/// again, by the folder it is held in, see `Retry`.
static HELD_WAITS: Mutex<Option<HashMap<PathBuf, Retry>>> = Mutex::new(None);

/// Notes what the backup of `device_id` held here waits for, or nothing.
fn note_wait(app_dir: &Path, device_id: &str, retry: Option<Retry>) {
    let Ok(folder) = folder_of(app_dir, device_id) else {
        return;
    };
    let mut waits = HELD_WAITS.lock().unwrap_or_else(PoisonError::into_inner);
    let waits = waits.get_or_insert_with(HashMap::new);
    match retry {
        Some(retry) => waits.insert(folder, retry),
        None => waits.remove(&folder),
    };
}
/// The folders a backup comes into now, so two syncs with one device, as
/// two PCs paired both ways have, never write into one at once.
static TAKING: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

/// Lets another sync take in a device's backup once this one is done.
struct Taking(PathBuf);

impl Taking {
    fn take(folder: &Path) -> Result<Self> {
        let mut taking = TAKING.lock().unwrap_or_else(PoisonError::into_inner);
        if !taking
            .get_or_insert_with(HashSet::new)
            .insert(folder.to_owned())
        {
            return Err(VaultimeError::Busy(
                "A backup of that device comes in already.".into(),
            ));
        }
        Ok(Self(folder.to_owned()))
    }
}

impl Drop for Taking {
    fn drop(&mut self) {
        if let Some(taking) = TAKING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
        {
            taking.remove(&self.0);
        }
    }
}

fn staging() -> MutexGuard<'static, ()> {
    STAGING.lock().unwrap_or_else(PoisonError::into_inner)
}

fn failed(what: &str, error: impl std::fmt::Display) -> VaultimeError {
    VaultimeError::Backup(format!("{what}: {error}"))
}

/// Why a backup that a paired device hands over is turned away when that
/// device continues as another one, as after it restored a backup of
/// another PC and continued as it.
pub const MOVED: &str = concat!(
    "The other device continues as another ",
    any_device!(),
    " since a restore. Remove it under Devices at home and pair again."
);

/// Why a backup of a newer Vaultime than this one reads is turned away.
pub const NEWER: &str = concat!(
    "The other device runs a newer Vaultime, whose backups this ",
    device!(),
    " cannot read. Update Vaultime here, then sync again."
);

/// A backup this device hands over.
pub struct Outgoing {
    /// Its id, which the other side names once it merged or holds it.
    pub backup_id: String,
    /// Its manifest as written, which the other side checks the files by.
    pub manifest: Vec<u8>,
    dir: PathBuf,
    files: Vec<super::BackupFileEntry>,
}

impl Outgoing {
    /// Where the file at `index` of the manifest is and how long it is.
    pub fn file(&self, index: usize) -> Result<(PathBuf, u64)> {
        let file = self
            .files
            .get(index)
            .ok_or_else(|| {
                VaultimeError::Invalid(
                    "The other device asked for a file the backup does not have. Update Vaultime on both, then sync again."
                        .into(),
                )
            })?;
        Ok((
            resolve_manifest_file_path(&self.dir, &file.path)?,
            file.bytes,
        ))
    }
}

/// The backup to hand a paired device, none while this one holds no play
/// and nothing else of the player's own. Play merged from others counts, as
/// a paired device may reach them only through this one.
/// A backup made for paired devices less than `min_age` ago is handed over
/// rather than a new one. Fails as locked while this device may not share,
/// see `ledger::may_share`.
pub fn outgoing(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    min_age: std::time::Duration,
) -> Result<Option<Outgoing>> {
    // Play whose pins this device owes, or that a key held in memory alone
    // signed, stays here, which the sync notes as it goes on and takes the
    // other's.
    crate::integrity::ledger::ensure_shareable()?;
    let dir = auto::for_paired(db, asset_manager, app_context, min_age)?;
    let manifest = fs::read(dir.join(BACKUP_MANIFEST_FILE))
        .map_err(|error| failed("could not read the backup's manifest", error))?;
    let read: LocalBackupManifest = serde_json::from_slice(&manifest)
        .map_err(|error| failed("could not read the backup's manifest", error))?;
    if read.sessions_count == 0 && !super::holds_own(db)? {
        return Ok(None);
    }
    Ok(Some(Outgoing {
        backup_id: read.backup_id,
        manifest,
        dir,
        files: read.files,
    }))
}

/// The folder of the backups `device_id` handed over.
fn folder_of(app_dir: &Path, device_id: &str) -> Result<PathBuf> {
    if !is_plain_name(device_id) {
        return Err(VaultimeError::Invalid("Not a paired device.".into()));
    }
    Ok(app_dir.join(PAIRING_DIR).join(device_id))
}

/// The id of the backup `device_id` handed over that this device still
/// holds, so the next sync does not ask for it again while it waits for the
/// player.
pub fn held(app_dir: &Path, device_id: &str) -> Option<String> {
    let backup = folder_of(app_dir, device_id).ok()?.join(BACKUP);
    super::read_manifest(&backup)
        .ok()
        .filter(|manifest| manifest.source_device_id == device_id)
        .map(|manifest| manifest.backup_id)
}

/// Whether the backup of `device_id` held here still waits for the player:
/// it is there, did not merge, and holds entries of the device's ledger
/// past those merged since, which may have come another way, like through
/// the cloud.
pub fn still_waits(db: &Database, app_dir: &Path, device_id: &str) -> bool {
    let Some(held) = held(app_dir, device_id) else {
        return false;
    };
    // A record that does not read leaves the backup to the player, whose
    // merge says why it stops.
    let Ok(Some(merged)) = merge::merged(db).map(|mut merged| merged.remove(device_id)) else {
        return true;
    };
    if merged.paired.as_deref() == Some(held.as_str()) {
        return false;
    }
    // A ledger that cannot be read leaves the backup to the player.
    held_head(app_dir, device_id).is_none_or(|held| {
        merged
            .heads
            .iter()
            .find(|merged| merged.key == held.key)
            .is_none_or(|merged| held.sequence > merged.sequence)
    })
}

/// The newest entry of the ledger the backup of `device_id` held here
/// holds.
fn held_head(app_dir: &Path, device_id: &str) -> Option<ledger::Head> {
    let conn = rusqlite::Connection::open_with_flags(
        folder_of(app_dir, device_id)
            .ok()?
            .join(BACKUP)
            .join(DATABASE_FILE),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .ok()?;
    ledger::backup_head(&conn, device_id).ok()?
}

/// The id of the backup of `device_id` that this device holds while it
/// waits for what may let it in, else of the one it merged from it last,
/// the backup a sync tells the device it needs no more. Ids, not times, as
/// a device's clock may run ahead for a while. One that failed in a way the
/// next try may not is asked for again, and so is one whose wait may be
/// over or once Vaultime started again, and one whose images did not all
/// fit into one sync, so the rest come with the next.
pub fn since(db: &Database, app_dir: &Path, device_id: &str) -> Option<String> {
    if lacks_images(app_dir, device_id) {
        return None;
    }
    let retry = folder_of(app_dir, device_id).ok().and_then(|folder| {
        HELD_WAITS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .and_then(|waits| waits.get(&folder).copied())
    });
    let unmoved = retry.is_some_and(|retry| !retry.due(db));
    unmoved
        .then(|| held(app_dir, device_id))
        .flatten()
        // A record that does not read asks for the newest backup, whose
        // merge then says why it stops.
        .or_else(|| merge::merged(db).ok()?.remove(device_id)?.paired)
}

/// Whether the backup `device_id` handed over lists images that did not
/// come, as more than fit into one sync.
fn lacks_images(app_dir: &Path, device_id: &str) -> bool {
    let Ok(folder) = folder_of(app_dir, device_id) else {
        return false;
    };
    let Ok(manifest) = super::read_manifest(&folder.join(BACKUP)) else {
        return false;
    };
    let artwork = folder.join(SYNC_ARTWORK_DIR);
    manifest.files.iter().any(|file| {
        is_artwork_path(&file.path)
            && is_checksum(&file.sha256)
            && file.bytes <= PAIRING_ARTWORK_BYTES
            && !artwork.join(&file.sha256).is_file()
    })
}

/// A backup that comes in from a paired device.
pub struct Incoming {
    folder: PathBuf,
    manifest: LocalBackupManifest,
    raw: Vec<u8>,
    /// In the order of the manifest.
    wanted: Vec<usize>,
    kept: HashSet<usize>,
    _taking: Taking,
}

/// Starts taking in the backup whose manifest `raw` is, from `device_id`.
/// It has to be that device's own, of a version this one reads, and hold
/// only a database and images.
pub fn incoming(app_dir: &Path, device_id: &str, raw: Vec<u8>) -> Result<Incoming> {
    incoming_taking(app_dir, device_id, raw, PAIRING_OWN_ARTWORK_BYTES)
}

/// `incoming` that takes back at most `own_bytes` of this device's own
/// images in one sync.
fn incoming_taking(
    app_dir: &Path,
    device_id: &str,
    raw: Vec<u8>,
    own_bytes: u64,
) -> Result<Incoming> {
    let refused = |why: &str| {
        VaultimeError::Invalid(format!(
            "The other device sent {why}. Update Vaultime on both, then sync again."
        ))
    };
    let manifest: LocalBackupManifest =
        serde_json::from_slice(&raw).map_err(|_| refused("no backup"))?;
    if manifest.source_device_id != device_id {
        return Err(VaultimeError::Invalid(MOVED.into()));
    }
    if manifest.backup_version > BACKUP_VERSION {
        return Err(VaultimeError::Invalid(NEWER.into()));
    }
    if manifest.backup_version == 0 {
        return Err(refused("no backup"));
    }
    let folder = folder_of(app_dir, device_id)?;
    let taking = Taking::take(&folder)?;
    let artwork = folder.join(SYNC_ARTWORK_DIR);
    create_dir(&artwork)?;
    let own_artwork = app_dir.join(ASSET_CACHE_DIR);
    let mut wanted = Vec::new();
    let mut asked: HashSet<&str> = HashSet::new();
    let mut artwork_bytes = 0_u64;
    let mut taken_bytes = 0_u64;
    let mut database = false;
    for (index, file) in manifest.files.iter().enumerate() {
        if file.path == DATABASE_FILE && !database {
            if file.bytes > PAIRING_DATABASE_BYTES {
                return Err(refused("a database too large to take"));
            }
            database = true;
            wanted.push(index);
        } else if is_artwork_path(&file.path) && is_checksum(&file.sha256) {
            let stored = artwork.join(&file.sha256);
            if stored.is_file() || asked.contains(file.sha256.as_str()) {
                continue;
            }
            // One larger than all that is taken back in a sync is asked for,
            // as it would never come from here.
            if let Some(own) = own_copy(&own_artwork, file).filter(|_| file.bytes <= own_bytes) {
                // Only as much as the other side waits for, the rest of
                // them comes from here with the next sync.
                if taken_bytes.saturating_add(file.bytes) > own_bytes {
                    continue;
                }
                if take_own(&own, file, &stored) {
                    taken_bytes += file.bytes;
                    continue;
                }
            }
            // Images too many for one sync come with the next.
            if artwork_bytes.saturating_add(file.bytes) <= PAIRING_ARTWORK_BYTES {
                asked.insert(&file.sha256);
                artwork_bytes += file.bytes;
                wanted.push(index);
            }
        } else {
            return Err(refused("a backup with files of another kind"));
        }
    }
    if !database {
        return Err(refused("a backup without a database"));
    }
    create_dir(&folder.join(INCOMING))?;
    Ok(Incoming {
        folder,
        manifest,
        raw,
        wanted,
        kept: HashSet::new(),
        _taking: taking,
    })
}

/// This device's own copy in `own_artwork` of the image `file` names, at
/// the same place and of the same size, as one it handed over comes back in
/// the other device's backup.
fn own_copy(own_artwork: &Path, file: &super::BackupFileEntry) -> Option<PathBuf> {
    let own = file
        .path
        .strip_prefix(&format!("{ASSET_CACHE_DIR}/"))
        .map(|inside| own_artwork.join(inside))?;
    fs::symlink_metadata(&own)
        .is_ok_and(|meta| meta.is_file() && meta.len() == file.bytes)
        .then_some(own)
}

/// Takes `own`, this device's copy of the image `file` names, to `stored`,
/// where it would come in, when it has the same checksum. Whether it did.
fn take_own(own: &Path, file: &super::BackupFileEntry, stored: &Path) -> bool {
    let mut partial = stored.as_os_str().to_owned();
    partial.push(PARTIAL);
    let partial = PathBuf::from(partial);
    // Checked as it is copied, so one that changed meanwhile never takes the
    // name of another.
    let taken = super::copy_hashed(own, &partial)
        .is_ok_and(|(bytes, sha256)| bytes == file.bytes && sha256 == file.sha256)
        && fs::rename(&partial, stored).is_ok();
    if !taken {
        let _ = fs::remove_file(&partial);
    }
    taken
}

impl Incoming {
    /// The files to send, by their place in the manifest: the database and
    /// the images not here yet.
    pub fn wanted(&self) -> &[usize] {
        &self.wanted
    }

    pub fn backup_id(&self) -> &str {
        &self.manifest.backup_id
    }

    fn file(&self, index: usize) -> Result<&super::BackupFileEntry> {
        self.manifest
            .files
            .get(index)
            .filter(|_| self.wanted.binary_search(&index).is_ok())
            .ok_or_else(|| {
                VaultimeError::Invalid(
                    "The other device sent a file unasked. Update Vaultime on both, then sync again."
                        .into(),
                )
            })
    }

    fn kept_at(&self, index: usize) -> Result<PathBuf> {
        let file = self.file(index)?;
        Ok(if file.path == DATABASE_FILE {
            self.folder.join(INCOMING).join(DATABASE_FILE)
        } else {
            self.folder.join(SYNC_ARTWORK_DIR).join(&file.sha256)
        })
    }

    /// Where the file at `index` is written while it comes in, how long it
    /// is and its checksum.
    pub fn receive_to(&self, index: usize) -> Result<(PathBuf, u64, String)> {
        let file = self.file(index)?;
        let mut partial = self.kept_at(index)?.into_os_string();
        partial.push(PARTIAL);
        Ok((PathBuf::from(partial), file.bytes, file.sha256.clone()))
    }

    /// Keeps the file at `index`, which came in whole and checked.
    pub fn keep(&mut self, index: usize) -> Result<()> {
        let (partial, _, _) = self.receive_to(index)?;
        fs::rename(&partial, self.kept_at(index)?)
            .map_err(|error| failed("could not keep a file that came in", error))?;
        self.kept.insert(index);
        Ok(())
    }

    /// Puts the manifest in last, which makes the backup whole, in place of
    /// the one before, and lets go of images no backup here shows. Every
    /// file asked for has to be there.
    pub fn finish(self) -> Result<()> {
        if self.kept.len() != self.wanted.len() {
            return Err(VaultimeError::Invalid(
                "The other device left out a file it was asked for. Update Vaultime on both, then sync again."
                    .into(),
            ));
        }
        // A preview may be putting the backup before together.
        let _staging = staging();
        let incoming = self.folder.join(INCOMING);
        fs::write(incoming.join(BACKUP_MANIFEST_FILE), &self.raw)
            .map_err(|error| failed("could not keep the backup's manifest", error))?;
        let backup = self.folder.join(BACKUP);
        if backup.exists() {
            fs::remove_dir_all(&backup)
                .map_err(|error| failed("could not let go of the backup before", error))?;
        }
        fs::rename(&incoming, &backup)
            .map_err(|error| failed("could not keep the backup that came in", error))?;
        let shown: HashSet<&str> = self
            .manifest
            .files
            .iter()
            .map(|file| file.sha256.as_str())
            .collect();
        for entry in fs::read_dir(self.folder.join(SYNC_ARTWORK_DIR))
            .into_iter()
            .flatten()
            .filter_map(std::result::Result::ok)
        {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !shown.contains(name.as_str())
                && let Err(error) = fs::remove_file(entry.path())
            {
                warn!("could not let go of an image a paired device no longer shows: {error}");
            }
        }
        Ok(())
    }
}

/// The handed over backup of `device_id`, put together in staging and
/// checked. With `reuse`, the copy an open preview shows stays, so a merge
/// takes the backup its preview showed.
fn staged(app_context: &AppContext, device_id: &str, reuse: bool) -> Result<PathBuf> {
    let folder = folder_of(&app_context.app_dir, device_id)?;
    let staging = staging_of(app_context, device_id);
    let staged = staging.join(BACKUP);
    if reuse && PREVIEWS.shows(&staged) && staged.join(BACKUP_MANIFEST_FILE).is_file() {
        return Ok(staged);
    }
    let backup = folder.join(BACKUP);
    let manifest = super::read_manifest(&backup)
        .map_err(|_| VaultimeError::Invalid("That device handed over no backup yet.".into()))?;
    if manifest.source_device_id != device_id {
        return Err(VaultimeError::Invalid(
            "That backup is not one of the paired device.".into(),
        ));
    }
    cleanup_staging_dir(&staging);
    let still_coming = "The backup of that device is not whole yet. The next sync brings the rest.";
    if let Err(error) = put_together(
        &backup,
        &manifest,
        &folder.join(SYNC_ARTWORK_DIR),
        &staged,
        still_coming,
    ) {
        cleanup_staging_dir(&staging);
        return Err(error);
    }
    Ok(staged)
}

/// Where the handed over backup of `device_id` is put together.
fn staging_of(app_context: &AppContext, device_id: &str) -> PathBuf {
    app_context
        .app_dir
        .join(PAIRING_STAGING_DIR)
        .join(device_id)
}

/// Lets the copy of the backup of `device_id` go, which no preview shows
/// from then on, and says why when it could not.
fn discard_staged(app_context: &AppContext, device_id: &str) -> Result<()> {
    if !is_plain_name(device_id) {
        return Ok(());
    }
    let staging = staging_of(app_context, device_id);
    PREVIEWS.close(&staging.join(BACKUP));
    previews::let_go(&staging)
}

/// Merges the backup `device_id` handed over by itself, or says why it
/// waits for the player. None while a preview the player has open keeps
/// the copy it shows, which the player's merge then takes.
pub fn merge_received(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    device_id: &str,
    name: Option<String>,
) -> Option<AutoMerge> {
    let _staging = staging();
    if PREVIEWS.shows(&staging_of(app_context, device_id).join(BACKUP)) {
        return None;
    }
    let before = Standing::of(db);
    let merged = staged(app_context, device_id, false).and_then(|staged| {
        let backup_id = super::read_manifest(&staged)?.backup_id;
        Ok((
            backup_id,
            merge_by_itself(db, asset_manager, app_context, &staged, Via::Paired)?,
        ))
    });
    // A copy that stays behind stops nothing, and the next start clears it.
    let _ = discard_staged(app_context, device_id);
    let retry = Retry::after(
        db,
        device_id,
        before,
        merged.as_ref().map(|(_, merged)| merged),
    );
    let mut outcome = AutoMerge {
        device_id: device_id.to_owned(),
        name,
        backup_id: String::new(),
        outcome: "merged",
        sessions_added: 0,
        sessions_grown: 0,
    };
    let named = crate::pairing::log_name(device_id);
    match merged {
        Ok((backup_id, Ok(summary))) => {
            info!(
                "merged the backup the paired {named} handed over by itself: {} new, {} grown",
                summary.sessions_added, summary.sessions_grown
            );
            outcome.backup_id = backup_id;
            outcome.sessions_added = summary.sessions_added;
            outcome.sessions_grown = summary.sessions_grown;
        }
        Ok((backup_id, Err(reason))) => {
            info!("the backup the paired {named} handed over waits for the player: {reason}");
            outcome.backup_id = backup_id;
            outcome.outcome = reason;
        }
        Err(error) => {
            warn!("the backup the paired {named} handed over did not merge: {error}");
            outcome.outcome = "error";
        }
    }
    note_wait(&app_context.app_dir, device_id, retry);
    Some(outcome)
}

/// What merging the backup `device_id` handed over would bring in. It stays
/// put together until it is merged or let go, and a preview that fails lets
/// it go at once.
pub fn preview_merge(
    db: &Database,
    app_context: &AppContext,
    device_id: &str,
    trust_new_keys: bool,
) -> Result<MergePreview> {
    let _staging = staging();
    let preview = staged(app_context, device_id, false).and_then(|staged| {
        let preview = merge::preview(db, app_context, &staged, trust_new_keys)?;
        PREVIEWS.show(&staged);
        Ok(preview)
    });
    if preview.is_err() {
        let _ = discard_staged(app_context, device_id);
    }
    preview
}

/// Merges the backup the preview put together with the player's choices,
/// and fills in the images missing here that it holds.
pub fn merge_backup(
    db: &Database,
    asset_manager: &AssetManager,
    app_context: &AppContext,
    device_id: &str,
    choices: &[GameChoice],
    trust_new_keys: bool,
) -> Result<MergeSummary> {
    let _staging = staging();
    let staged = staged(app_context, device_id, true)?;
    let summary = merge::apply_via(
        db,
        asset_manager,
        app_context,
        &staged,
        choices,
        trust_new_keys,
        Via::Paired,
    );
    if summary.is_ok() {
        super::fill_missing_artwork(db, asset_manager, &staged);
    }
    let _ = discard_staged(app_context, device_id);
    summary
}

/// Lets the backup a preview put together go, and says why when it could
/// not.
pub fn discard(app_context: &AppContext, device_id: &str) -> Result<()> {
    let _staging = staging();
    discard_staged(app_context, device_id)
}

/// Lets go of everything `device_id` handed over, once it is no longer
/// paired.
pub fn forget(app_context: &AppContext, device_id: &str) {
    let _staging = staging();
    let _ = discard_staged(app_context, device_id);
    if let Ok(folder) = folder_of(&app_context.app_dir, device_id) {
        cleanup_staging_dir(&folder);
    }
}

/// Clears what an earlier run left in staging.
pub fn sweep(app_dir: &Path) {
    cleanup_staging_dir(&app_dir.join(PAIRING_STAGING_DIR));
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::backup::testing::Pc;

    /// What `from` hands over, with a cover for its game.
    fn handed_over(from: &Pc) -> Outgoing {
        let game = from.game("Velvet Static", None);
        from.play(&game, 30);
        let covers = from.context.app_dir.join(ASSET_CACHE_DIR).join(&game);
        fs::create_dir_all(&covers).unwrap();
        fs::write(covers.join("cover.png"), b"not really a png").unwrap();
        from.act();
        outgoing(&from.db, &from.assets, &from.context, Duration::ZERO)
            .unwrap()
            .expect("a backup with play")
    }

    /// Writes the wanted files as a sync would, from `outgoing`.
    fn bring(incoming: &mut Incoming, outgoing: &Outgoing) {
        for index in incoming.wanted().to_vec() {
            let (source, _) = outgoing.file(index).unwrap();
            let (partial, _, _) = incoming.receive_to(index).unwrap();
            fs::copy(source, partial).unwrap();
            incoming.keep(index).unwrap();
        }
    }

    #[test]
    fn takes_only_own_known_backups() {
        // Only the paired device's own backup, of a kind this version reads.
        let laptop = Pc::new("laptop");
        let phone = Pc::new("phone");
        let outgoing = handed_over(&laptop);
        let app_dir = &phone.context.app_dir;
        assert!(incoming(app_dir, "laptop", outgoing.manifest.clone()).is_ok());
        let other = incoming(app_dir, "desktop", outgoing.manifest.clone());
        assert!(other.err().unwrap().to_string().contains("as another"));

        let mut manifest: serde_json::Value = serde_json::from_slice(&outgoing.manifest).unwrap();
        manifest["backup_version"] = (BACKUP_VERSION + 1).into();
        let newer = incoming(app_dir, "laptop", serde_json::to_vec(&manifest).unwrap());
        assert!(newer.err().unwrap().to_string().contains("cannot read"));

        let mut manifest: serde_json::Value = serde_json::from_slice(&outgoing.manifest).unwrap();
        manifest["files"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({ "path": "notes.txt", "bytes": 1, "sha256": "00" }));
        let odd = incoming(app_dir, "laptop", serde_json::to_vec(&manifest).unwrap());
        assert!(odd.err().unwrap().to_string().contains("another kind"));
        assert!(incoming(app_dir, "../laptop", outgoing.manifest).is_err());
    }

    #[test]
    fn asks_only_for_newer_backups() {
        // Images that came once stay for the next backup.
        let laptop = Pc::new("laptop");
        let phone = Pc::new("phone");
        let outgoing = handed_over(&laptop);
        let app_dir = &phone.context.app_dir;
        assert_eq!(held(app_dir, "laptop"), None);

        let mut first = incoming(app_dir, "laptop", outgoing.manifest.clone()).unwrap();
        assert_eq!(first.wanted().len(), 2, "the database and the cover");
        bring(&mut first, &outgoing);
        first.finish().unwrap();
        assert_eq!(held(app_dir, "laptop"), Some(outgoing.backup_id.clone()));
        phone.act();
        // Held counts while it waits for what may let it in: one refused for
        // what it holds for a newer one, one with a new key until this device
        // trusts another key. One that did not merge otherwise is asked for
        // again.
        assert_eq!(since(&phone.db, app_dir, "laptop"), None);
        let held_id = Some(outgoing.backup_id.clone());
        let before = Standing::of(&phone.db);
        let refused = VaultimeError::Refused("too new".into());
        let after = |outcome| Retry::after(&phone.db, "laptop", before, outcome);
        note_wait(app_dir, "laptop", after(Err(&refused)));
        assert_eq!(since(&phone.db, app_dir, "laptop"), held_id);
        note_wait(app_dir, "laptop", after(Ok(&Err(merge::NEW_KEY))));
        assert_eq!(since(&phone.db, app_dir, "laptop"), held_id);
        let tablet = HashSet::from(["tablet-key".to_owned()]);
        phone
            .db
            .with_conn(|conn| ledger::trust_keys(conn, "tablet", &tablet))
            .unwrap();
        assert_eq!(since(&phone.db, app_dir, "laptop"), None);
        let busy = VaultimeError::Busy("locked".into());
        note_wait(app_dir, "laptop", after(Err(&busy)));
        assert_eq!(since(&phone.db, app_dir, "laptop"), None);

        let mut again = incoming(app_dir, "laptop", outgoing.manifest.clone()).unwrap();
        assert_eq!(again.wanted().len(), 1, "the cover is here already");
        bring(&mut again, &outgoing);
        again.finish().unwrap();

        let staged = staged(&phone.context, "laptop", false).unwrap();
        assert!(staged.join(DATABASE_FILE).is_file());
        discard(&phone.context, "laptop").unwrap();
        forget(&phone.context, "laptop");
        assert_eq!(held(app_dir, "laptop"), None);
    }

    #[test]
    fn own_images_come_back_locally() {
        // Images this device handed over before come back in the other's backup.
        let laptop = Pc::new("laptop");
        let phone = Pc::new("phone");
        let from_laptop = handed_over(&laptop);
        let cover = from_laptop
            .files
            .iter()
            .find(|file| is_artwork_path(&file.path))
            .unwrap()
            .clone();
        // The phone took the laptop's cover in, as a merge copies it, and
        // has one of its own.
        let took = phone.context.app_dir.join(&cover.path);
        fs::create_dir_all(took.parent().unwrap()).unwrap();
        fs::copy(laptop.context.app_dir.join(&cover.path), &took).unwrap();
        let game = phone.game("Neon Drift", None);
        phone.play(&game, 20);
        let own = phone.context.app_dir.join(ASSET_CACHE_DIR).join(&game);
        fs::create_dir_all(&own).unwrap();
        fs::write(own.join("cover.png"), b"the phone's own png").unwrap();
        phone.act();
        let back = outgoing(&phone.db, &phone.assets, &phone.context, Duration::ZERO)
            .unwrap()
            .unwrap();

        let first = incoming(&laptop.context.app_dir, "phone", back.manifest.clone()).unwrap();
        let asked: Vec<&str> = first
            .wanted()
            .iter()
            .map(|index| back.files[*index].path.as_str())
            .collect();
        assert_eq!(asked.len(), 2, "the database and the phone's own cover");
        assert!(asked.contains(&DATABASE_FILE));
        assert!(!asked.contains(&cover.path.as_str()));
        let kept = laptop
            .context
            .app_dir
            .join(PAIRING_DIR)
            .join("phone")
            .join(SYNC_ARTWORK_DIR)
            .join(&cover.sha256);
        assert_eq!(
            fs::read(kept).unwrap(),
            fs::read(laptop.context.app_dir.join(&cover.path)).unwrap()
        );
        drop(first);

        // One that changed here since is asked for.
        fs::remove_dir_all(laptop.context.app_dir.join(PAIRING_DIR)).unwrap();
        fs::write(laptop.context.app_dir.join(&cover.path), b"another png").unwrap();
        let second = incoming(&laptop.context.app_dir, "phone", back.manifest).unwrap();
        assert_eq!(second.wanted().len(), 3);
    }

    #[test]
    fn large_own_image_asked_for() {
        let laptop = Pc::new("laptop");
        let phone = Pc::new("phone");
        let game = phone.game("Neon Drift", None);
        phone.play(&game, 20);
        // Images both have, as after a merge, one larger than all that a
        // sync takes back from this device's own files.
        for pc in [&laptop, &phone] {
            let covers = pc.context.app_dir.join(ASSET_CACHE_DIR).join(&game);
            fs::create_dir_all(&covers).unwrap();
            fs::write(covers.join("cover.png"), b"cover").unwrap();
            fs::write(covers.join("hero.png"), b"a larger hero image").unwrap();
        }
        phone.act();
        let back = outgoing(&phone.db, &phone.assets, &phone.context, Duration::ZERO)
            .unwrap()
            .unwrap();
        let app_dir = &laptop.context.app_dir;

        let mut came = incoming_taking(app_dir, "phone", back.manifest.clone(), 10).unwrap();
        let mut asked: Vec<&str> = came
            .wanted()
            .iter()
            .map(|index| back.files[*index].path.as_str())
            .collect();
        asked.sort_unstable();
        let hero = format!("{ASSET_CACHE_DIR}/{game}/hero.png");
        assert_eq!(asked, [hero.as_str(), DATABASE_FILE]);
        bring(&mut came, &back);
        came.finish().unwrap();
        laptop.act();
        waits_for_a_newer(&laptop.db, app_dir, "phone");
        assert!(
            since(&laptop.db, app_dir, "phone").is_some(),
            "nothing is left to come"
        );
    }

    /// Notes that the backup `device_id` handed over and held here waits for
    /// a newer one, as one refused for what it holds, so a sync names it.
    fn waits_for_a_newer(db: &Database, app_dir: &Path, device_id: &str) {
        let before = Standing::of(db);
        let refused = VaultimeError::Refused("too new".into());
        note_wait(
            app_dir,
            device_id,
            Retry::after(db, device_id, before, Err(&refused)),
        );
    }

    #[test]
    fn backup_missing_images_asked_again() {
        let laptop = Pc::new("laptop");
        let phone = Pc::new("phone");
        let outgoing = handed_over(&laptop);
        let app_dir = &phone.context.app_dir;
        let mut first = incoming(app_dir, "laptop", outgoing.manifest.clone()).unwrap();
        // The cover did not fit into this sync.
        first
            .wanted
            .retain(|index| outgoing.files[*index].path == DATABASE_FILE);
        bring(&mut first, &outgoing);
        first.finish().unwrap();
        phone.act();
        waits_for_a_newer(&phone.db, app_dir, "laptop");
        assert_eq!(since(&phone.db, app_dir, "laptop"), None);

        let mut again = incoming(app_dir, "laptop", outgoing.manifest.clone()).unwrap();
        assert_eq!(again.wanted().len(), 2, "the database and the cover");
        bring(&mut again, &outgoing);
        again.finish().unwrap();
        assert_eq!(
            since(&phone.db, app_dir, "laptop"),
            Some(outgoing.backup_id)
        );
    }

    #[test]
    fn confirmed_merge_fills_missing_images() {
        let laptop = Pc::new("laptop");
        let phone = Pc::new("phone");
        let game = laptop.game("Velvet Static", None);
        laptop.play(&game, 30);
        let cover = laptop.assets.cache_dir().join(&game).join("cover.jpg");
        fs::create_dir_all(cover.parent().unwrap()).unwrap();
        fs::write(&cover, b"cover").unwrap();
        crate::db::repo::game_assets::create_asset(
            &laptop.db,
            &game,
            "cover",
            "user_picked",
            "/games/cover.jpg",
            Some(&cover.to_string_lossy()),
            None,
        )
        .unwrap();
        let take = |choices: &[GameChoice]| {
            laptop.act();
            let outgoing = outgoing(&laptop.db, &laptop.assets, &laptop.context, Duration::ZERO)
                .unwrap()
                .unwrap();
            let mut came =
                incoming(&phone.context.app_dir, "laptop", outgoing.manifest.clone()).unwrap();
            bring(&mut came, &outgoing);
            came.finish().unwrap();
            phone.act();
            preview_merge(&phone.db, &phone.context, "laptop", true).unwrap();
            merge_backup(
                &phone.db,
                &phone.assets,
                &phone.context,
                "laptop",
                choices,
                true,
            )
            .unwrap();
        };
        take(&[GameChoice {
            game_id: game.clone(),
            linked_game_id: None,
        }]);
        let here = phone.assets.cache_dir().join(&game).join("cover.jpg");
        assert_eq!(fs::read(&here).unwrap(), b"cover");

        fs::remove_file(&here).unwrap();
        laptop.act();
        laptop.play(&game, 10);
        take(&[]);
        assert_eq!(fs::read(&here).unwrap(), b"cover");
    }

    #[test]
    fn backups_come_singly_and_whole() {
        // A second backup of the device while one comes in is refused.
        let laptop = Pc::new("laptop");
        let phone = Pc::new("phone");
        let outgoing = handed_over(&laptop);
        let app_dir = &phone.context.app_dir;
        let first = incoming(app_dir, "laptop", outgoing.manifest.clone()).unwrap();
        let second = incoming(app_dir, "laptop", outgoing.manifest.clone());
        assert!(second.err().unwrap().to_string().contains("already"));
        // A sender that leaves out a file it was asked for makes nothing whole.
        let error = first.finish().err().unwrap();
        assert!(error.to_string().contains("left out"));
        assert_eq!(held(app_dir, "laptop"), None);
        assert!(incoming(app_dir, "laptop", outgoing.manifest.clone()).is_ok());
    }

    #[test]
    fn open_preview_holds_paired_merge() {
        let laptop = Pc::new("laptop");
        let phone = Pc::new("phone");
        let outgoing = handed_over(&laptop);
        let mut came =
            incoming(&phone.context.app_dir, "laptop", outgoing.manifest.clone()).unwrap();
        bring(&mut came, &outgoing);
        came.finish().unwrap();
        phone.act();
        let merge = || merge_received(&phone.db, &phone.assets, &phone.context, "laptop", None);

        // A copy a let-go left behind, as when another program held a file
        // in it, stops nothing.
        let left = staging_of(&phone.context, "laptop").join(BACKUP);
        fs::create_dir_all(&left).unwrap();
        fs::write(left.join(BACKUP_MANIFEST_FILE), b"{}").unwrap();
        assert!(merge().is_some());

        preview_merge(&phone.db, &phone.context, "laptop", true).unwrap();
        assert!(merge().is_none(), "an open preview keeps its copy");
        discard(&phone.context, "laptop").unwrap();
        assert!(merge().is_some());

        // Nor does it stand in for the backup in a merge the player starts.
        fs::create_dir_all(&left).unwrap();
        fs::write(left.join(BACKUP_MANIFEST_FILE), b"{}").unwrap();
        merge_backup(
            &phone.db,
            &phone.assets,
            &phone.context,
            "laptop",
            &[],
            true,
        )
        .unwrap();
    }

    #[test]
    fn no_play_hands_over_nothing() {
        let phone = Pc::new("phone");
        phone.act();
        assert!(
            outgoing(&phone.db, &phone.assets, &phone.context, Duration::ZERO)
                .unwrap()
                .is_none()
        );
    }
}
