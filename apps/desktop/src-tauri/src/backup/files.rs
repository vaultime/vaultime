// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

use super::create_dir;
use super::manifest::read_manifest;
use super::{BACKUP_MANIFEST_FILE, BackupFileEntry, LocalBackupManifest, LocalBackupSummary};
use crate::assets::is_plain_name;
use crate::constants::{
    ARCHIVE_ENTRY_MAX_BYTES, ARCHIVE_FILE_MODE, ARCHIVE_MAX_BYTES, ARCHIVE_MAX_ENTRIES,
    ASSET_CACHE_DIR, HASH_BUFFER_BYTES, LINKED_READ_BYTES,
};
use crate::error::{Result, VaultimeError};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use walkdir::WalkDir;
use zip::CompressionMethod;
use zip::result::ZipError;
use zip::write::SimpleFileOptions;

/// The folder the macOS Finder adds beside what it zips, for file metadata.
const MACOS_METADATA_DIR: &str = "__MACOSX";

/// `asset-cache/<game id>/<file>`, the only shape cached artwork has. A
/// thumbnail or colors made from an image never count, even in a backup that
/// lists them, as the app makes them again from the image.
pub(super) fn is_artwork_path(relative_path: &str) -> bool {
    let mut parts = relative_path.split('/');
    matches!(
        (parts.next(), parts.next(), parts.next(), parts.next()),
        (Some(ASSET_CACHE_DIR), Some(game_id), Some(name), None)
            if is_plain_name(game_id)
                && is_plain_name(name)
                && !crate::assets::art::is_derived(Path::new(name))
    )
}

/// Every file of `backup_dir`, read again, as tests that craft a backup list
/// them.
#[cfg(test)]
pub(super) fn collect_backup_files(backup_dir: &Path) -> Result<Vec<BackupFileEntry>> {
    collect_files(backup_dir, false)
}

/// The files of `backup_dir` outside its artwork folder, whose files
/// `copy_artwork` lists as it copies them.
pub(super) fn collect_files_beside_artwork(backup_dir: &Path) -> Result<Vec<BackupFileEntry>> {
    collect_files(backup_dir, true)
}

fn collect_files(backup_dir: &Path, beside_artwork: bool) -> Result<Vec<BackupFileEntry>> {
    let mut files = Vec::new();
    let artwork = backup_dir.join(ASSET_CACHE_DIR);

    for entry in WalkDir::new(backup_dir)
        .min_depth(1)
        .into_iter()
        .filter_entry(|entry| !beside_artwork || entry.path() != artwork)
    {
        let entry = entry.map_err(|error| {
            VaultimeError::Backup(format!(
                "failed to walk backup directory {}: {error}",
                backup_dir.display()
            ))
        })?;

        if !entry.file_type().is_file() {
            continue;
        }

        let relative_path = entry
            .path()
            .strip_prefix(backup_dir)
            .map_err(|error| {
                VaultimeError::Backup(format!(
                    "failed to normalize backup path {}: {error}",
                    entry.path().display()
                ))
            })?
            .to_string_lossy()
            .replace('\\', "/");

        let (bytes, sha256) = hash_file(entry.path())?;
        files.push(BackupFileEntry {
            path: relative_path,
            bytes,
            sha256,
        });
    }

    files.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(files)
}

/// How `copy_artwork` reads the images it copies.
#[derive(Clone, Copy)]
pub(super) enum Images {
    /// Files of their own, or of the artwork while it cannot swap.
    Own,
    /// Links to the images of the artwork, see `taken`, read while it may
    /// swap, see `LinkedRead`.
    Linked,
}

impl Images {
    fn open(self, path: &Path) -> std::io::Result<Box<dyn Read>> {
        Ok(match self {
            Self::Own => Box::new(File::open(path)?),
            Self::Linked => Box::new(BufReader::with_capacity(
                LINKED_READ_BYTES,
                LinkedRead {
                    path: path.to_path_buf(),
                    offset: 0,
                },
            )),
        })
    }

    fn size(self, path: &Path) -> std::io::Result<u64> {
        // Asking for the size opens the file too.
        let _swap = matches!(self, Self::Linked).then(crate::assets::swapping_cache);
        fs::metadata(path).map(|metadata| metadata.len())
    }

    /// `hash_file` of the image at `path`.
    fn hash(self, path: &Path) -> Result<(u64, String)> {
        #[cfg(test)]
        READS.with(|reads| reads.borrow_mut().push(path.to_path_buf()));
        let input = self.open(path).map_err(|error| read_failed(path, &error))?;
        hash_read(input, path)
    }

    /// `copy_hashed` of the image at `source`.
    fn copy(self, source: &Path, target: &Path) -> Result<(u64, String)> {
        #[cfg(test)]
        READS.with(|reads| reads.borrow_mut().push(source.to_path_buf()));
        let input = self
            .open(source)
            .map_err(|error| copy_failed(source, target, &error))?;
        copy_read(input, source, target)
    }
}

/// Reads the file at `path`, a link to an image of the artwork, each part
/// opened and closed again under the lock a restore swaps the artwork with,
/// see `assets::swapping_cache`. So no image of the artwork is open while
/// it swaps, by any link, as a file system may count a file opened through
/// one link as open in the folders of its other links too, and refuse to
/// move them, as `ReFS` does. The link keeps the bytes it was taken with, as an
/// image only ever moves into the artwork whole.
struct LinkedRead {
    path: PathBuf,
    offset: u64,
}

impl Read for LinkedRead {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let _swap = crate::assets::swapping_cache();
        let mut file = File::open(&self.path)?;
        file.seek(SeekFrom::Start(self.offset))?;
        let read = file.read(buffer)?;
        self.offset += u64::try_from(read).map_err(std::io::Error::other)?;
        Ok(read)
    }
}

/// Copies the artwork cache at `cache_dir` into the backup at `backup_dir`,
/// without the files made from its images, which the app makes again, and
/// returns each file as the manifest lists it, reading its images as
/// `images` says. A file that `previous_backup` holds at the same place
/// with the same bytes is hard linked from there instead, so it is stored
/// once however many backups share it. An image
/// and its earlier copy are read once each, and the new copy never. Where
/// links do not work, for example across drives or on FAT, the file is
/// copied, read once. An earlier copy that went bad or missing gets the
/// fresh one back, see `Earlier::repair`.
pub(super) fn copy_artwork(
    cache_dir: &Path,
    images: Images,
    backup_dir: &Path,
    previous_backup: Option<&Path>,
) -> Result<Vec<BackupFileEntry>> {
    let destination_dir = backup_dir.join(ASSET_CACHE_DIR);
    create_dir(&destination_dir)?;
    if !cache_dir.exists() {
        return Ok(Vec::new());
    }
    let mut earlier = previous_backup.map(Earlier::new);
    let mut files = Vec::new();
    let mut folders = vec![destination_dir.clone()];

    for entry in WalkDir::new(cache_dir).min_depth(1) {
        let entry = entry.map_err(|error| {
            VaultimeError::Backup(format!(
                "failed to walk source directory {}: {error}",
                cache_dir.display()
            ))
        })?;

        let relative_path = entry.path().strip_prefix(cache_dir).map_err(|error| {
            VaultimeError::Backup(format!(
                "failed to normalize source path {}: {error}",
                entry.path().display()
            ))
        })?;
        let target_path = destination_dir.join(relative_path);

        if entry.file_type().is_dir() {
            create_dir(&target_path)?;
            folders.push(target_path);
            continue;
        }
        if crate::assets::art::is_derived(entry.path()) {
            continue;
        }
        if let Some(parent) = target_path.parent() {
            create_dir(parent)?;
        }

        let path = format!(
            "{ASSET_CACHE_DIR}/{}",
            relative_path.to_string_lossy().replace('\\', "/")
        );
        let (bytes, sha256) = match earlier.as_mut() {
            Some(earlier) => {
                earlier.take((entry.path(), images), &path, relative_path, &target_path)?
            }
            None => images.copy(entry.path(), &target_path)?,
        };
        files.push(BackupFileEntry {
            path,
            bytes,
            sha256,
        });
    }

    if let Some(earlier) = &earlier {
        earlier.repair();
    }
    for folder in &folders {
        sync_dir(folder).map_err(|error| {
            VaultimeError::Backup(format!(
                "failed to write {} to the disk: {error}",
                folder.display()
            ))
        })?;
    }
    Ok(files)
}

/// Moves the files below `from` that `to` lacks there, to the same place.
/// Does nothing without a folder `from`.
pub(super) fn move_lacking(from: &Path, to: &Path) -> std::io::Result<()> {
    if !from.is_dir() {
        return Ok(());
    }
    for entry in WalkDir::new(from).min_depth(1) {
        let entry = entry?;
        let Ok(place) = entry.path().strip_prefix(from) else {
            continue;
        };
        let target = to.join(place);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&target)?;
        } else if !target.exists() {
            fs::rename(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// Makes the file at `path` reach the disk, as a backup that counts as whole
/// must still be whole after a power cut. Windows flushes only a file opened
/// for writing.
pub(super) fn sync_file(path: &Path) -> std::io::Result<()> {
    sync_written(&File::options().write(true).open(path)?)
}

/// Makes what was written to `file` reach the disk. On a Mac, Rust asks for
/// `F_FULLFSYNC`, which Apple's fcntl(2) says only HFS, FAT, UDF and APFS
/// implement, so a network share, a FUSE volume or a drive of another file
/// system refuses it, with ENOTSUP, EOPNOTSUPP, ENOTTY, EINVAL or ENOSYS.
/// Then plain fsync does, as SQLite's `full_fsync` in `os_unix.c` falls back
/// to it after any error of the full sync.
pub(crate) fn sync_written(file: &File) -> std::io::Result<()> {
    or_plain_fsync(file.sync_all(), || plain_fsync(file))
}

/// Whether `sync_all` asks for a full sync, which may fail where plain fsync
/// works.
const FULL_FSYNC: bool = cfg!(target_os = "macos");

/// Whether a full sync failed in this run, which the log says once.
static FULL_FSYNC_FAILED: AtomicBool = AtomicBool::new(false);

/// `full`, or `plain` when the full sync failed.
fn or_plain_fsync(
    full: std::io::Result<()>,
    plain: impl FnOnce() -> std::io::Result<()>,
) -> std::io::Result<()> {
    match full {
        Err(error) if FULL_FSYNC => {
            if !FULL_FSYNC_FAILED.swap(true, Ordering::Relaxed) {
                log::warn!("a full sync failed, so backups sync with plain fsync: {error}");
            }
            plain()
        }
        synced => synced,
    }
}

#[cfg(target_os = "macos")]
fn plain_fsync(file: &File) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: the descriptor belongs to `file`, which stays open meanwhile.
    if unsafe { libc::fsync(file.as_raw_fd()) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(target_os = "macos"))]
fn plain_fsync(file: &File) -> std::io::Result<()> {
    file.sync_all()
}

/// Makes the names in the folder `dir` reach the disk, so a power cut never
/// finds a file of a backup without its name. A file system that cannot
/// sync a folder at all says so with EINVAL, ENOTSUP, EOPNOTSUPP or EBADF,
/// which is no failure, as PostgreSQL's `fsync_fname_ext` in `fd.c` and
/// SQLite's `unixSync` in `os_unix.c` treat it. Windows syncs no folder, as
/// SQLite does not there either, and a move that has to reach the disk goes
/// through `move_durably`.
pub(crate) fn sync_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    if let Err(error) = File::open(dir).and_then(|dir| sync_written(&dir))
        && !folder_sync_refused(&error)
    {
        return Err(error);
    }
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// Moves the file `from` to `to`, replacing a file there, and returns once
/// the move reached the disk, so a power cut never brings back the file it
/// replaced. Windows does so with `MoveFileExW` and
/// `MOVEFILE_WRITE_THROUGH`, which returns only once the move is flushed, as
/// a plain rename may sit in the cache. Elsewhere the rename is followed by
/// a sync of the folder of `to`, see `sync_dir`.
pub(crate) fn move_durably(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::{
            MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
        };
        let (from, to) = (wide_path(from)?, wide_path(to)?);
        // SAFETY: both names end in a zero and live through the call.
        let moved = unsafe {
            MoveFileExW(
                from.as_ptr(),
                to.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if moved == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        fs::rename(from, to)?;
        to.parent().map_or(Ok(()), sync_dir)
    }
}

/// `path` as a wide name ending in a zero for a Windows call. A name of
/// `MAX_PATH` or more reaches the file only as a verbatim name of the full
/// path, which std's own file calls make the same way.
#[cfg(windows)]
fn wide_path(path: &Path) -> std::io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::MAX_PATH;
    let wide = |path: &Path| -> Vec<u16> { path.as_os_str().encode_wide().collect() };
    let plain = wide(path);
    let verbatim: Vec<u16> = r"\\?\".encode_utf16().collect();
    let mut name = if plain.len() < MAX_PATH as usize || plain.starts_with(&verbatim) {
        plain
    } else {
        let full = wide(&std::path::absolute(path)?);
        let unc: Vec<u16> = r"\\".encode_utf16().collect();
        match full.strip_prefix(unc.as_slice()) {
            Some(share) => r"\\?\UNC\"
                .encode_utf16()
                .chain(share.iter().copied())
                .collect(),
            None => verbatim.into_iter().chain(full).collect(),
        }
    };
    name.push(0);
    Ok(name)
}

/// Whether the file system cannot sync a folder at all.
#[cfg(unix)]
fn folder_sync_refused(error: &std::io::Error) -> bool {
    error.raw_os_error().is_some_and(|code| {
        [libc::EINVAL, libc::ENOTSUP, libc::EOPNOTSUPP, libc::EBADF].contains(&code)
    })
}

/// An earlier backup to link unchanged artwork from: its folder, whether
/// links work there, the PC that made it, the checksum its manifest lists
/// for each file, and the images whose copy there went bad or missing, each
/// by its checksum with the fresh copy.
struct Earlier {
    backup_dir: PathBuf,
    links: bool,
    device: Option<String>,
    listed: HashMap<String, String>,
    lost: Vec<(String, PathBuf)>,
}

impl Earlier {
    fn new(backup_dir: &Path) -> Self {
        let manifest = read_manifest(backup_dir).ok();
        Self {
            backup_dir: backup_dir.to_path_buf(),
            links: true,
            device: manifest
                .as_ref()
                .map(|manifest| manifest.source_device_id.clone()),
            listed: manifest
                .into_iter()
                .flat_map(|manifest| manifest.files)
                .map(|file| (file.path, file.sha256))
                .collect(),
            lost: Vec::new(),
        }
    }

    /// Links the earlier copy of the file at `source`, read as its `Images`
    /// say, listed as `path` and
    /// at `relative` in the artwork folder, to `target` when both hold the
    /// same bytes, else copies it, and returns its size and checksum. Both
    /// are read, as an earlier copy whose bytes went bad without a change of
    /// size or time must never be linked under the good checksum. Once a link
    /// fails, the rest are copied without reading their earlier copies. An
    /// earlier copy listed with the bytes copied that holds others or is gone
    /// is noted for `repair`.
    fn take(
        &mut self,
        (source, images): (&Path, Images),
        path: &str,
        relative: &Path,
        target: &Path,
    ) -> Result<(u64, String)> {
        let earlier = self.backup_dir.join(ASSET_CACHE_DIR).join(relative);
        let held = fs::symlink_metadata(&earlier)
            .ok()
            .filter(fs::Metadata::is_file);
        let mut held_read = None;
        if self.links
            && let Some(metadata) = &held
            && images.size(source).is_ok_and(|size| size == metadata.len())
            && let (Ok(read), Ok(earlier_read)) = (images.hash(source), hash_file(&earlier))
        {
            if read == earlier_read {
                self.links = fs::hard_link(&earlier, target).is_ok();
                if self.links {
                    return Ok(read);
                }
            }
            held_read = Some(earlier_read);
        }
        let copied = images.copy(source, target)?;
        let went_bad = held.is_none_or(|metadata| {
            metadata.len() != copied.0 || held_read.is_some_and(|read| read != copied)
        });
        if went_bad && self.listed.get(path) == Some(&copied.1) {
            self.lost.push((copied.1.clone(), target.to_path_buf()));
        }
        Ok(copied)
    }

    /// Puts the fresh copy of each image `take` noted in place of every copy
    /// that went bad or missing in the backups of the same PC beside the
    /// earlier one, which hard links let share one bad file, so restoring any
    /// of them brings the image back. A copy that holds the right bytes stays.
    fn repair(&self) {
        let (Some(device), Some(folder)) = (&self.device, self.backup_dir.parent()) else {
            return;
        };
        let fresh: HashMap<&str, &Path> = self
            .lost
            .iter()
            .map(|(sha256, copy)| (sha256.as_str(), copy.as_path()))
            .collect();
        if fresh.is_empty() {
            return;
        }
        let _tidying = super::auto::tidying(folder);
        let Ok(backups) = fs::read_dir(folder) else {
            return;
        };
        for backup in backups.flatten().map(|entry| entry.path()) {
            // The new backup has no manifest yet.
            let Ok(manifest) = read_manifest(&backup) else {
                continue;
            };
            if manifest.source_device_id != *device {
                continue;
            }
            for file in &manifest.files {
                let (Some(good), Ok(at)) = (
                    fresh.get(file.sha256.as_str()),
                    resolve_manifest_file_path(&backup, &file.path),
                ) else {
                    continue;
                };
                let sound =
                    hash_file(&at).is_ok_and(|read| read == (file.bytes, file.sha256.clone()));
                if sound || !is_artwork_path(&file.path) {
                    continue;
                }
                #[cfg(test)]
                if let Some(meanwhile) = REPAIRING.with(std::cell::RefCell::take) {
                    meanwhile();
                }
                match put_in_place(good, &at) {
                    Ok(()) => log::info!(
                        "put a sound copy of {} back into {}",
                        file.path,
                        backup.display()
                    ),
                    Err(error) => log::warn!(
                        "could not put a sound copy of {} back into {}: {error}",
                        file.path,
                        backup.display()
                    ),
                }
            }
        }
    }
}

/// Puts `good` at `at` through a passing name, as a link where links work.
fn put_in_place(good: &Path, at: &Path) -> std::io::Result<()> {
    if let Some(folder) = at.parent() {
        fs::create_dir_all(folder)?;
    }
    let passing = at.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let placed = fs::hard_link(good, &passing)
        .or_else(|_| fs::copy(good, &passing).and_then(|_| sync_file(&passing)))
        .and_then(|()| fs::rename(&passing, at));
    if placed.is_err() {
        let _ = fs::remove_file(&passing);
    }
    placed
}

#[cfg(test)]
thread_local! {
    /// The files `hash_file` and `copy_hashed` read on this thread, for
    /// tests that count how often a backup reads each.
    pub(super) static READS: std::cell::RefCell<Vec<PathBuf>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// Runs on this thread before a repair puts its first sound copy back,
    /// for tests of what goes on meanwhile.
    pub(super) static REPAIRING: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Copies `source` to `target` and returns the size and SHA-256 hex digest
/// of what it wrote, read once.
pub(super) fn copy_hashed(source: &Path, target: &Path) -> Result<(u64, String)> {
    #[cfg(test)]
    READS.with(|reads| reads.borrow_mut().push(source.to_path_buf()));
    let input = File::open(source).map_err(|error| copy_failed(source, target, &error))?;
    copy_read(input, source, target)
}

fn copy_failed(source: &Path, target: &Path, error: &std::io::Error) -> VaultimeError {
    VaultimeError::Backup(format!(
        "failed to copy {} to {}: {error}",
        source.display(),
        target.display()
    ))
}

/// `copy_hashed` of what `input` reads of `source`.
fn copy_read(mut input: impl Read, source: &Path, target: &Path) -> Result<(u64, String)> {
    let failed = |error: std::io::Error| copy_failed(source, target, &error);
    let mut output = File::create(target).map_err(failed)?;
    let mut hasher = Sha256::new();
    let mut bytes = 0_u64;
    let mut buffer = vec![0_u8; HASH_BUFFER_BYTES];
    loop {
        let read = input.read(&mut buffer).map_err(failed)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        output.write_all(&buffer[..read]).map_err(failed)?;
        bytes += u64::try_from(read)
            .map_err(|_| VaultimeError::Backup("backup file length overflow".into()))?;
    }
    // The copy counts once its name or a manifest says so, which a power
    // cut must never find ahead of its bytes.
    sync_written(&output).map_err(failed)?;
    Ok((bytes, crate::hex::encode(&hasher.finalize())))
}

pub(super) fn resolve_backup_dir(backup_path: &Path) -> Result<PathBuf> {
    if backup_path.is_dir() {
        return Ok(backup_path.to_path_buf());
    }

    if backup_path
        .file_name()
        .and_then(|file_name| file_name.to_str())
        == Some(BACKUP_MANIFEST_FILE)
    {
        return backup_path.parent().map(Path::to_path_buf).ok_or_else(|| {
            VaultimeError::Backup("backup manifest path has no parent directory".into())
        });
    }

    Err(VaultimeError::Backup(
        "backup import expects a backup directory or manifest.json file".into(),
    ))
}

pub(super) fn resolve_manifest_file_path(
    backup_dir: &Path,
    relative_path: &str,
) -> Result<PathBuf> {
    let relative = Path::new(relative_path);
    // Plain names only: no root, no drive like `C:` and no way up. Backups
    // write `/` between names on every system, so `\` and `:` never belong.
    if relative_path.is_empty()
        || relative_path.contains(['\\', ':'])
        || relative
            .components()
            .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return Err(VaultimeError::Refused(format!(
            "backup manifest contains an unsafe path: {relative_path}"
        )));
    }

    Ok(backup_dir.join(relative))
}

/// `path` below `root`, with `/` between names on every system.
pub(super) fn relative_path(root: &Path, path: &Path) -> Result<String> {
    Ok(path
        .strip_prefix(root)
        .map_err(|error| {
            VaultimeError::Backup(format!(
                "failed to normalize backup path {}: {error}",
                path.display()
            ))
        })?
        .to_string_lossy()
        .replace('\\', "/"))
}

/// Zips the files of `source_dir` whose relative path `include` accepts.
pub(super) fn create_archive(
    source_dir: &Path,
    destination_path: &Path,
    include: impl Fn(&str) -> bool,
) -> Result<()> {
    let archive_file = File::create(destination_path).map_err(archive_io)?;
    let mut archive = zip::ZipWriter::new(archive_file);
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .unix_permissions(ARCHIVE_FILE_MODE);

    for entry in WalkDir::new(source_dir).min_depth(1) {
        let entry = entry.map_err(|error| {
            VaultimeError::Backup(format!(
                "failed to walk backup directory {}: {error}",
                source_dir.display()
            ))
        })?;

        if !entry.file_type().is_file() {
            continue;
        }

        let relative_path = relative_path(source_dir, entry.path())?;
        if !include(&relative_path) {
            continue;
        }

        archive
            .start_file(relative_path, options)
            .map_err(archive_error)?;

        let mut file = File::open(entry.path()).map_err(archive_io)?;
        std::io::copy(&mut file, &mut archive).map_err(archive_io)?;
    }

    archive.finish().map_err(archive_error)?;
    Ok(())
}

/// Unpacks a backup archive into `destination_dir`. Entries are plain
/// relative names only, and no entry, nor all of them, may unpack past the
/// caps, whatever sizes the archive claims.
pub(super) fn extract_archive(archive_path: &Path, destination_dir: &Path) -> Result<()> {
    extract_capped(
        archive_path,
        destination_dir,
        ARCHIVE_MAX_ENTRIES,
        ARCHIVE_ENTRY_MAX_BYTES,
        ARCHIVE_MAX_BYTES,
    )
}

/// Whether the file at `path` opens as a zip archive Vaultime reads, as a
/// file picked for a restore may be anything, a cut off download included.
pub(super) fn holds_archive(path: &Path) -> Result<bool> {
    let file = File::open(path).map_err(archive_io)?;
    match zip::ZipArchive::new(file) {
        Ok(_) => Ok(true),
        Err(ZipError::InvalidArchive(_) | ZipError::UnsupportedArchive(_)) => Ok(false),
        Err(error) => Err(archive_error(error)),
    }
}

/// `extract_archive` with caps of its own: how many entries it may hold,
/// and how many bytes one entry and all of them may unpack to.
pub(super) fn extract_capped(
    archive_path: &Path,
    destination_dir: &Path,
    entries_max: usize,
    entry_max: u64,
    total_max: u64,
) -> Result<()> {
    fs::create_dir_all(destination_dir).map_err(archive_io)?;
    let archive_file = File::open(archive_path).map_err(archive_io)?;
    let mut archive = zip::ZipArchive::new(archive_file).map_err(unreadable_archive)?;
    if archive.len() > entries_max {
        return Err(VaultimeError::Refused(
            "the backup archive holds too many files".into(),
        ));
    }

    let mut unpacked = 0_u64;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(unreadable_archive)?;
        // Some tools, like PowerShell's Compress-Archive, write `\` between
        // names.
        let name = String::from_utf8_lossy(entry.name_raw()).replace('\\', "/");
        // Plain names below the folder only, as `resolve_manifest_file_path`
        // takes them from a manifest.
        let target_path = entry
            .enclosed_name()
            .and_then(|_| resolve_manifest_file_path(destination_dir, &name).ok())
            .ok_or_else(|| {
                VaultimeError::Refused(format!(
                    "backup archive entry contains an unsafe path: {name}"
                ))
            })?;

        if name.split('/').next() == Some(MACOS_METADATA_DIR) {
            continue;
        }
        if entry.is_dir() {
            fs::create_dir_all(&target_path).map_err(archive_io)?;
            continue;
        }

        if let Some(parent) = target_path.parent() {
            fs::create_dir_all(parent).map_err(archive_io)?;
        }

        let room = entry_max.min(total_max - unpacked);
        let mut file = File::create(&target_path).map_err(archive_io)?;
        // One byte past the room tells an entry that is too large.
        let written =
            std::io::copy(&mut (&mut entry).take(room + 1), &mut file).map_err(unpack_io)?;
        if written > room {
            return Err(VaultimeError::Refused(format!(
                "the backup archive unpacks too large at {name}"
            )));
        }
        unpacked += written;
        file.flush().map_err(archive_io)?;
    }

    Ok(())
}

fn archive_io(error: std::io::Error) -> VaultimeError {
    VaultimeError::Backup(error.to_string())
}

fn archive_error(error: ZipError) -> VaultimeError {
    VaultimeError::Backup(format!("archive error: {error}"))
}

/// An archive that does not read as one, refused as it is unless the disk
/// failed meanwhile.
fn unreadable_archive(error: ZipError) -> VaultimeError {
    match error {
        ZipError::Io(error) => archive_io(error),
        error => VaultimeError::Refused(format!("the backup archive is damaged: {error}")),
    }
}

/// A file of the archive that does not unpack, refused when its data is
/// damaged rather than the disk full.
fn unpack_io(error: std::io::Error) -> VaultimeError {
    if error.kind() == std::io::ErrorKind::InvalidData {
        VaultimeError::Refused(format!("the backup archive is damaged: {error}"))
    } else {
        archive_io(error)
    }
}

pub(super) fn compute_overall_checksum(
    backup_id: &str,
    created_at: &str,
    app_version: &str,
    source_device_id: &str,
    schema_migrations: &[String],
    files: &[BackupFileEntry],
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(backup_id.as_bytes());
    hasher.update(created_at.as_bytes());
    hasher.update(app_version.as_bytes());
    hasher.update(source_device_id.as_bytes());

    for migration in schema_migrations {
        hasher.update(migration.as_bytes());
        hasher.update(b"\n");
    }

    for file in files {
        hasher.update(file.path.as_bytes());
        hasher.update(b"\n");
        hasher.update(file.bytes.to_string().as_bytes());
        hasher.update(b"\n");
        hasher.update(file.sha256.as_bytes());
        hasher.update(b"\n");
    }

    crate::hex::encode(&hasher.finalize())
}

/// Size and SHA-256 hex digest of a file, read in chunks.
pub(super) fn hash_file(path: &Path) -> Result<(u64, String)> {
    #[cfg(test)]
    READS.with(|reads| reads.borrow_mut().push(path.to_path_buf()));
    let file = File::open(path).map_err(|error| read_failed(path, &error))?;
    hash_read(file, path)
}

fn read_failed(path: &Path, error: &std::io::Error) -> VaultimeError {
    VaultimeError::Backup(format!("failed to read {}: {error}", path.display()))
}

/// `hash_file` of what `file` reads of `path`.
fn hash_read(mut file: impl Read, path: &Path) -> Result<(u64, String)> {
    let read_error = |error: std::io::Error| read_failed(path, &error);
    let mut hasher = Sha256::new();
    let mut bytes = 0_u64;
    let mut buffer = vec![0_u8; HASH_BUFFER_BYTES];

    loop {
        let read = file.read(&mut buffer).map_err(read_error)?;
        if read == 0 {
            break;
        }

        bytes += u64::try_from(read)
            .map_err(|_| VaultimeError::Backup("backup file length overflow".into()))?;
        hasher.update(&buffer[..read]);
    }

    Ok((bytes, crate::hex::encode(&hasher.finalize())))
}

pub(super) fn summary_from_manifest(
    manifest: &LocalBackupManifest,
    backup_dir: &Path,
) -> LocalBackupSummary {
    let asset_file_count = manifest
        .files
        .iter()
        .filter(|file| file.path.starts_with(&format!("{ASSET_CACHE_DIR}/")))
        .count();

    LocalBackupSummary {
        backup_id: manifest.backup_id.clone(),
        backup_version: manifest.backup_version,
        created_at: manifest.created_at.clone(),
        app_version: manifest.app_version.clone(),
        source_device_id: manifest.source_device_id.clone(),
        overall_checksum: manifest.overall_checksum.clone(),
        games_count: manifest.games_count,
        sessions_count: manifest.sessions_count,
        assets_count: manifest.assets_count,
        asset_file_count,
        backup_path: backup_dir.to_string_lossy().to_string(),
        continues_as: None,
    }
}

pub(super) fn compact_timestamp(value: &str) -> String {
    value.chars().filter(char::is_ascii_alphanumeric).collect()
}

pub(super) fn sqlite_string_literal(value: &str) -> String {
    value.replace('\'', "''")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::BACKUP_MANIFEST_FILE;

    #[test]
    fn durable_move_replaces_file() {
        let dir = crate::test_support::scratch("durable-move");
        // Past MAX_PATH, which Windows reaches only by a verbatim name.
        let deep = (0..6).fold(dir.to_path_buf(), |path, step| {
            path.join(format!("{step}-{}", "x".repeat(48)))
        });
        fs::create_dir_all(&deep).unwrap();
        let (from, to) = (deep.join("new"), deep.join("current"));
        fs::write(&from, "new").unwrap();
        fs::write(&to, "old").unwrap();
        move_durably(&from, &to).unwrap();
        assert_eq!(fs::read_to_string(&to).unwrap(), "new");
        assert!(!from.exists());
    }

    #[test]
    fn refused_full_sync_falls_back() {
        // A plain fsync takes over where the file system refuses a full one.
        let synced = |full: std::io::Error| {
            let mut plain = false;
            let done = or_plain_fsync(Err(full), || {
                plain = true;
                Ok(())
            });
            (done.is_ok(), plain)
        };
        // A Mac falls back after any error of the full sync, elsewhere an
        // error is one.
        let fell_back = (FULL_FSYNC, FULL_FSYNC);
        assert_eq!(synced(std::io::Error::other("refused")), fell_back);
        #[cfg(unix)]
        for refused in [libc::ENOTSUP, libc::EOPNOTSUPP, libc::ENOTTY, libc::ENOSYS] {
            let refused = std::io::Error::from_raw_os_error(refused);
            assert_eq!(synced(refused), fell_back);
        }
    }

    #[cfg(unix)]
    #[test]
    fn refused_folder_sync_is_fine() {
        for refused in [libc::EINVAL, libc::ENOTSUP, libc::EOPNOTSUPP, libc::EBADF] {
            assert!(folder_sync_refused(&std::io::Error::from_raw_os_error(
                refused
            )));
        }
        assert!(!folder_sync_refused(&std::io::Error::from_raw_os_error(
            libc::EIO
        )));
    }

    fn zip_of(path: &Path, entries: &[(&str, &[u8])]) {
        let mut archive = zip::ZipWriter::new(File::create(path).unwrap());
        for (name, bytes) in entries {
            archive
                .start_file(*name, SimpleFileOptions::default())
                .unwrap();
            archive.write_all(bytes).unwrap();
        }
        archive.finish().unwrap();
    }

    #[test]
    fn escaping_entry_is_refused() {
        // A zip entry whose path climbs out of the folder it unpacks into.
        let root = crate::test_support::scratch("zip-slip");
        fs::create_dir_all(&root).unwrap();
        let archive = root.join("evil.zip");
        for name in [
            "../evil.txt",
            "/evil.txt",
            "\\evil.txt",
            "C:/evil.txt",
            "C:\\evil.txt",
            "asset-cache\\..\\..\\evil.txt",
            "asset-cache/../../evil.txt",
            "__MACOSX/../../evil.txt",
        ] {
            zip_of(&archive, &[(BACKUP_MANIFEST_FILE, b"{}"), (name, b"evil")]);
            let into = root.join("into").join("deeper");
            assert!(extract_archive(&archive, &into).is_err(), "{name}");
            assert!(!root.join("evil.txt").exists(), "{name}");
            assert!(!root.join("into").join("evil.txt").exists(), "{name}");
        }
    }

    #[test]
    fn unpack_refuses_past_size_caps() {
        let root = crate::test_support::scratch("zip-caps");
        fs::create_dir_all(&root).unwrap();
        let archive = root.join("large.zip");
        let into = root.join("into");

        zip_of(&archive, &[("a", &[0; 11])]);
        assert!(
            extract_capped(&archive, &into, 2, 10, 100).is_err(),
            "one entry too large"
        );
        zip_of(&archive, &[("a", &[0; 6]), ("b", &[0; 6])]);
        assert!(
            extract_capped(&archive, &into, 2, 10, 10).is_err(),
            "too large in all"
        );
        zip_of(&archive, &[("a", &[0; 5]), ("b", &[0; 5])]);
        extract_capped(&archive, &into, 2, 10, 10).unwrap();
        assert_eq!(fs::read(into.join("b")).unwrap(), [0; 5]);
    }

    #[test]
    fn unpack_refuses_past_entry_cap() {
        let root = crate::test_support::scratch("zip-entries");
        fs::create_dir_all(&root).unwrap();
        let archive = root.join("many.zip");
        let into = root.join("into");
        zip_of(&archive, &[("a", b"a"), ("b", b"b"), ("c", b"c")]);

        let refused = extract_capped(&archive, &into, 2, 10, 10).err().unwrap();
        assert!(refused.to_string().contains("too many files"), "{refused}");
        assert!(
            fs::read_dir(&into).unwrap().next().is_none(),
            "nothing unpacked"
        );
        extract_capped(&archive, &into, 3, 10, 10).unwrap();
        assert_eq!(fs::read(into.join("c")).unwrap(), b"c");
    }

    #[test]
    fn symlink_entry_unpacks_as_file() {
        // Its target is never followed, also for a file through a linked folder.
        let root = crate::test_support::scratch("zip-symlink");
        fs::create_dir_all(&root).unwrap();
        let outside = root.join("outside.txt");
        fs::write(&outside, b"kept").unwrap();
        let target = outside.to_string_lossy().into_owned();
        let archive = root.join("links.zip");
        let into = root.join("into");
        let options = SimpleFileOptions::default();

        let mut zip = zip::ZipWriter::new(File::create(&archive).unwrap());
        zip.add_symlink("cover.png", &target, options).unwrap();
        zip.finish().unwrap();
        extract_archive(&archive, &into).unwrap();
        let unpacked = into.join("cover.png");
        assert!(
            fs::symlink_metadata(&unpacked)
                .unwrap()
                .file_type()
                .is_file()
        );
        assert_eq!(fs::read_to_string(&unpacked).unwrap(), target);

        // A link to a folder outside, then a file through it.
        let mut zip = zip::ZipWriter::new(File::create(&archive).unwrap());
        let up = root.to_string_lossy().into_owned();
        zip.add_symlink("asset-cache", &up, options).unwrap();
        zip.start_file("asset-cache/outside.txt", options).unwrap();
        zip.write_all(b"evil").unwrap();
        zip.finish().unwrap();
        assert!(extract_archive(&archive, &root.join("again")).is_err());
        assert_eq!(fs::read(&outside).unwrap(), b"kept");
    }
}
