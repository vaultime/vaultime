// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Backups in an encrypted sync folder. Each PC seals its backups into a
//! folder named by a keyed tag of its id: for each backup a head with the
//! manifest, the PC's name and where its images are, a body with the
//! database deflated, and a pack with the images no pack of its kept
//! backups holds yet. Every file has a random name, so the folder names no
//! PC, game or time, and only the times its files change show when the PC
//! ran Vaultime.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::write::{DeflateDecoder, DeflateEncoder};
use log::{info, warn};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::key::{self, Ring};
use super::seal::{self, Binding, Kind, Refusal, Sealed};
use super::{Sort, is_checksum, is_link, let_go_of_damaged, note_published, put_file, remove};
use crate::backup::{
    BACKUP_MANIFEST_FILE, BackupFileEntry, LocalBackupManifest, compact_timestamp, create_dir,
    hash_file, is_artwork_path, resolve_manifest_file_path,
};
use crate::constants::{
    AUTO_BACKUP_PREFIX, DATABASE_FILE, SYNC_HEAD_MAX_BYTES, SYNC_OUTGOING_DIR, SYNC_PACK_MAX_BYTES,
    SYNC_PACK_REPACK_SHARE,
};
use crate::db::connection::Database;
use crate::db::repo::devices;
use crate::error::{Result, VaultimeError};

/// Random bytes in the name of a sealed file.
const NAME_BYTES: usize = 16;
/// Bytes of a PC tag, the name of its folder.
const TAG_BYTES: usize = 16;
/// Ending of the folder beside a staged backup where its packs are opened.
const SCRATCH_EXTENSION: &str = "packs";

/// A file of a sealed backup, as its head names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Part {
    pub(super) name: String,
    /// Its sealed length and the SHA-256 of that.
    pub(super) bytes: u64,
    pub(super) sha256: String,
    /// The length of what it holds.
    pub(super) plain: u64,
}

/// An image of a backup: its checksum, the pack it is in by its place in
/// the head's packs, and where it lies there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Image {
    pub(super) sha256: String,
    pub(super) pack: usize,
    pub(super) offset: u64,
    pub(super) bytes: u64,
}

/// What a head holds.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Head {
    /// The manifest as the PC wrote it, byte for byte.
    pub(super) manifest: String,
    /// The name of the PC, as it knows itself.
    pub(super) name: Option<String>,
    pub(super) app_version: String,
    pub(super) body: Part,
    pub(super) packs: Vec<Part>,
    pub(super) images: Vec<Image>,
    /// Whether it is a backup after play, kept apart from the daily ones,
    /// see `Sort`. Heads without it are daily ones.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) after_play: bool,
}

impl Head {
    fn sort(&self) -> Sort {
        if self.after_play {
            Sort::AfterPlay
        } else {
            Sort::Daily
        }
    }
}

/// A head that opened in a PC's folder: its file, what it holds and the
/// manifest in it.
pub(super) struct Found {
    pub(super) file: String,
    pub(super) head: Head,
    pub(super) manifest: LocalBackupManifest,
}

/// A new name for a sealed file of `kind`, which tells nothing.
fn random_name(kind: Kind) -> Result<String> {
    let mut bytes = [0; NAME_BYTES];
    getrandom::fill(&mut bytes)
        .map_err(|error| VaultimeError::Backup(format!("no randomness for a name: {error}")))?;
    Ok(format!(
        "{}.{}",
        crate::hex::encode(&bytes),
        extension(kind)
    ))
}

fn extension(kind: Kind) -> &'static str {
    match kind {
        Kind::Head => "head",
        Kind::Body => "body",
        Kind::Pack => "pack",
    }
}

/// The kind of a file named as Vaultime names sealed files, none for any
/// other name, like a copy a sync service made beside one.
fn kind_of(name: &str) -> Option<Kind> {
    let (stem, extension) = name.split_once('.')?;
    let kind = [Kind::Head, Kind::Body, Kind::Pack]
        .into_iter()
        .find(|kind| self::extension(*kind) == extension)?;
    is_hex(stem, NAME_BYTES).then_some(kind)
}

/// Whether `folder` is named as a PC's sealed folder is.
pub(super) fn is_tag(folder: &str) -> bool {
    is_hex(folder, TAG_BYTES)
}

fn is_hex(text: &str, bytes: usize) -> bool {
    text.len() == 2 * bytes
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether the folder `own` holds a file of a sealed backup.
pub(super) fn holds_files(own: &Path) -> bool {
    fs::read_dir(own)
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
        .any(|entry| kind_of(&entry.file_name().to_string_lossy()).is_some())
}

/// Whether the sync folder at `root` holds sealed files of any PC, so it is
/// encrypted even while its key file has not come.
pub(super) fn holds_sealed(root: &Path) -> bool {
    fs::read_dir(root)
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
        .filter(|entry| {
            entry.file_type().is_ok_and(|kind| kind.is_dir())
                && is_tag(&entry.file_name().to_string_lossy())
        })
        .any(|entry| holds_files(&entry.path()))
}

/// How `note_published` and the record of this copy's backups name a head:
/// the time its backup started, then its file, so they sort by time as the
/// names of plain backups do.
pub(super) fn noted_as(manifest: &LocalBackupManifest, file: &str) -> String {
    format!(
        "{AUTO_BACKUP_PREFIX}-{}~{file}",
        compact_timestamp(&manifest.created_at)
    )
}

/// The heads in `own`, the folder of the PC `tag` names, that open with
/// `ring`, whose manifest names a PC the tag belongs to, oldest first.
pub(super) fn heads_in(own: &Path, ring: &Ring, tag: &str) -> Vec<Found> {
    let mut found: Vec<Found> = head_files(own)
        .into_iter()
        .filter_map(|file| match read_head(own, &file, ring, tag) {
            Ok(found) => Some(found),
            Err(refusal) => {
                info!("the sealed head {file} in {tag} is left out: {refusal}");
                None
            }
        })
        .collect();
    found.sort_by(|a, b| {
        (a.manifest.created_at.as_str(), a.file.as_str())
            .cmp(&(b.manifest.created_at.as_str(), b.file.as_str()))
    });
    found
}

/// The names of the heads in `own`.
fn head_files(own: &Path) -> Vec<String> {
    fs::read_dir(own)
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|file| kind_of(file) == Some(Kind::Head))
        .collect()
}

/// The PC folders of the sync folder at `root`.
fn tag_folders(root: &Path) -> Vec<PathBuf> {
    fs::read_dir(root)
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
        .filter(|entry| {
            entry.file_type().is_ok_and(|kind| kind.is_dir())
                && is_tag(&entry.file_name().to_string_lossy())
        })
        .map(|entry| entry.path())
        .collect()
}

/// The checks of the keys the heads in `own` are sealed with, read from
/// their clear headers.
fn keys_named(own: &Path) -> Vec<String> {
    head_files(own)
        .iter()
        .filter_map(|file| File::open(own.join(file)).ok())
        .filter_map(|input| seal::key_named(input).ok())
        .map(|(_, check)| check)
        .collect()
}

/// The generation and check of the key every head in the sync folder at
/// `root` names in its clear header.
pub(super) fn keys_named_in(root: &Path) -> Vec<(u32, String)> {
    tag_folders(root)
        .iter()
        .flat_map(|own| {
            head_files(own)
                .into_iter()
                .filter_map(|file| File::open(own.join(file)).ok())
                .filter_map(|input| seal::key_named(input).ok())
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The checks of the keys any head in the sync folder at `root` is sealed
/// with.
pub(super) fn keys_in_use(root: &Path) -> HashSet<String> {
    tag_folders(root)
        .iter()
        .flat_map(|own| keys_named(own))
        .collect()
}

/// How many PC folders of the sync folder at `root` hold only heads sealed
/// with keys `ring` lacks of key files that check out, as another PC
/// changed the key at the same time with its own.
pub(super) fn unread(root: &Path, ring: &Ring) -> u32 {
    let lacked = key::lacked(ring);
    if lacked.is_empty() {
        return 0;
    }
    let count = tag_folders(root)
        .iter()
        .map(|own| keys_named(own))
        .filter(|named| {
            !named.iter().any(|check| ring.holds(check))
                && named.iter().any(|check| lacked.contains(check))
        })
        .count();
    u32::try_from(count).unwrap_or(u32::MAX)
}

fn read_head(
    own: &Path,
    file: &str,
    ring: &Ring,
    tag: &str,
) -> std::result::Result<Found, Refusal> {
    let input = File::open(own.join(file)).map_err(Refusal::Io)?;
    let mut plain = Vec::new();
    let binding = Binding {
        kind: Kind::Head,
        folder: ring.folder(),
        tag,
        name: file,
    };
    seal::open(
        BufReader::new(input),
        &mut plain,
        &ring.seal_keys(),
        &binding,
        SYNC_HEAD_MAX_BYTES,
    )?;
    let head: Head =
        serde_json::from_slice(&plain).map_err(|_| Refusal::Failed("a head that does not read"))?;
    let manifest: LocalBackupManifest = serde_json::from_str(&head.manifest)
        .map_err(|_| Refusal::Failed("a manifest that does not read"))?;
    // Every PC holds the key, so this only keeps a head in its own PC's folder.
    if !ring
        .tags(&manifest.source_device_id)
        .iter()
        .any(|ours| ours == tag)
    {
        return Err(Refusal::Failed("the head of another PC"));
    }
    // The names and sizes come from the folder, so a head names only files
    // of its own folder, and images of a size a backup holds.
    let named_well = kind_of(&head.body.name) == Some(Kind::Body)
        && head
            .packs
            .iter()
            .all(|pack| kind_of(&pack.name) == Some(Kind::Pack))
        && head.images.iter().all(|image| {
            image.pack < head.packs.len()
                && image.bytes <= crate::constants::ARCHIVE_ENTRY_MAX_BYTES
        });
    if !named_well {
        return Err(Refusal::Failed("a head that names files it may not"));
    }
    Ok(Found {
        file: file.to_owned(),
        head,
        manifest,
    })
}

/// Whether `part` is in `own` as its head names it, read whole.
fn is_there(own: &Path, part: &Part) -> bool {
    hash_file(&own.join(&part.name))
        .is_ok_and(|(bytes, sha256)| bytes == part.bytes && sha256 == part.sha256)
}

/// How a copy goes into the sync folder: the record it is noted in first,
/// see `note_published`, whether the player's pick takes this PC's folder
/// back, and the sort it is of.
pub(super) struct Copying<'a> {
    pub(super) record: Option<&'a Path>,
    pub(super) take: bool,
    pub(super) sort: Sort,
}

/// Seals the backup `backup` that `manifest` describes into this PC's
/// folder of the encrypted sync folder at `root` with the newest key of
/// `ring`, then deletes all but the newest few of each sort there, see
/// `Sort`, and what none of them uses. A backup there whole already is not
/// written again.
pub(super) fn copy(
    db: &Database,
    root: &Path,
    ring: &Ring,
    backup: &Path,
    manifest: &LocalBackupManifest,
    into: Copying<'_>,
) -> Result<()> {
    let tag = ring.newest().tag(&manifest.source_device_id);
    let own = root.join(&tag);
    if is_link(&own) {
        return Err(VaultimeError::Backup(format!(
            "{} is a link, which Vaultime never writes through",
            own.display()
        )));
    }
    create_dir(&own)?;
    let there = heads_in(&own, ring, &tag);
    let head_name = random_name(Kind::Head)?;
    if let Some(record) = into.record {
        let noted = there
            .iter()
            .map(|found| noted_as(&found.manifest, &found.file))
            .collect();
        note_published(
            record,
            &manifest.source_device_id,
            noted,
            &noted_as(manifest, &head_name),
            into.take,
        )?;
    }
    let same = |found: &&Found| found.manifest.backup_id == manifest.backup_id;
    let whole = there.iter().filter(same).find(|found| {
        found.manifest.overall_checksum == manifest.overall_checksum
            && is_there(&own, &found.head.body)
            && found.head.packs.iter().all(|pack| is_there(&own, pack))
    });
    // The head of the backup, there whole already or written now.
    let written = whole.map_or_else(|| head_name.clone(), |found| found.file.clone());
    if whole.is_none() {
        let writing = Writing {
            db,
            own: &own,
            ring,
            tag: &tag,
            backup,
            manifest,
            sort: into.sort,
        };
        writing.write(&there, &head_name)?;
        // A copy of the same backup that was not whole goes.
        for found in there.iter().filter(same) {
            remove(&own.join(&found.file));
        }
        info!("backup sealed into the sync folder at {}", own.display());
    }
    prune(&own, ring, &tag, Some(&written));
    // What this PC sealed with an older key goes once the newest holds it.
    for old in ring.tags(&manifest.source_device_id) {
        if old != tag && fs::symlink_metadata(root.join(&old)).is_ok() {
            info!("backups sealed with an older key go from the sync folder");
            remove(&root.join(&old));
        }
    }
    key::tidy(root, ring, &keys_in_use(root));
    Ok(())
}

/// One backup being sealed into a PC's folder.
struct Writing<'a> {
    db: &'a Database,
    own: &'a Path,
    ring: &'a Ring,
    tag: &'a str,
    backup: &'a Path,
    manifest: &'a LocalBackupManifest,
    sort: Sort,
}

impl Writing<'_> {
    fn write(&self, there: &[Found], head_name: &str) -> Result<()> {
        let (packs, images) = self.packs(there)?;
        let body = self.body()?;
        let manifest =
            fs::read_to_string(self.backup.join(BACKUP_MANIFEST_FILE)).map_err(|error| {
                VaultimeError::Backup(format!("could not read the manifest: {error}"))
            })?;
        let head = Head {
            manifest,
            name: devices::get_device(self.db, &self.manifest.source_device_id)
                .ok()
                .and_then(|device| device.name),
            app_version: self.manifest.app_version.clone(),
            body,
            packs,
            images,
            after_play: self.sort == Sort::AfterPlay,
        };
        let json =
            serde_json::to_vec(&head).map_err(|error| VaultimeError::Backup(error.to_string()))?;
        self.seal_into(head_name, Kind::Head, json.as_slice(), json.len() as u64)?;
        Ok(())
    }

    /// Seals `plain` into the file `name` of this PC's folder.
    fn seal_into(&self, name: &str, kind: Kind, plain: impl Read, len: u64) -> Result<Part> {
        let binding = Binding {
            kind,
            folder: self.ring.folder(),
            tag: self.tag,
            name,
        };
        let Sealed { bytes, sha256 } = put_file(self.own, name, |out| {
            seal::seal(plain, len, out, &self.ring.newest().seal_key(), &binding)
        })?;
        Ok(Part {
            name: name.to_owned(),
            bytes,
            sha256,
            plain: len,
        })
    }

    /// The packs of this backup and where its images lie in them: those of
    /// the kept backups that hold its images and stay, and new ones with the
    /// rest.
    fn packs(&self, there: &[Found]) -> Result<(Vec<Part>, Vec<Image>)> {
        let others: Vec<&Found> = there
            .iter()
            .filter(|found| found.manifest.backup_id != self.manifest.backup_id)
            .collect();
        let kept: Vec<&Found> = Sort::kept(&others, |found| found.head.sort(), Some(self.sort))
            .into_iter()
            .copied()
            .collect();
        let kept = kept.as_slice();
        let mut wanted: Vec<&BackupFileEntry> = Vec::new();
        let mut seen = HashSet::new();
        for file in &self.manifest.files {
            if is_artwork_path(&file.path)
                && is_checksum(&file.sha256)
                && seen.insert(file.sha256.as_str())
            {
                wanted.push(file);
            }
        }
        let lying = self.lying(kept, &wanted);
        let (mut packs, mut images, mut fresh) = (Vec::<Part>::new(), Vec::new(), Vec::new());
        for file in wanted {
            if let Some((pack, image)) = lying.get(file.sha256.as_str()) {
                let index = packs
                    .iter()
                    .position(|kept| kept.name == pack.name)
                    .unwrap_or_else(|| {
                        packs.push((*pack).clone());
                        packs.len() - 1
                    });
                images.push(Image {
                    pack: index,
                    ..(*image).clone()
                });
                continue;
            }
            let source = self.backup.join(&file.path);
            if !source.is_file() {
                warn!(
                    "the image {} is not in the backup, so it stays out of the sync folder",
                    file.path
                );
            } else if hash_file(&source)
                .is_ok_and(|(bytes, sha256)| bytes == file.bytes && sha256 == file.sha256)
            {
                fresh.push((source, file));
            } else {
                warn!(
                    "the image {} of the backup is damaged, so it stays out of the sync folder until the next backup",
                    file.path
                );
                let_go_of_damaged(self.backup, file);
            }
        }
        self.seal_packs(fresh, &mut packs, &mut images)?;
        Ok((packs, images))
    }

    /// Where the `wanted` images lie in the packs of the `kept` backups
    /// that are there whole and stay. A pack of which less than a share is
    /// listed by them and this backup stays only for the backups that list
    /// it, as its images still listed go into a new one, so it ages out.
    fn lying<'k>(
        &self,
        kept: &[&'k Found],
        wanted: &[&BackupFileEntry],
    ) -> HashMap<&'k str, (&'k Part, &'k Image)> {
        let mut lying: HashMap<&str, (&Part, &Image)> = HashMap::new();
        let mut sound: HashMap<&str, bool> = HashMap::new();
        for found in kept {
            for image in &found.head.images {
                let Some(pack) = found.head.packs.get(image.pack) else {
                    continue;
                };
                if *sound
                    .entry(&pack.name)
                    .or_insert_with(|| is_there(self.own, pack))
                {
                    lying.insert(&image.sha256, (pack, image));
                }
            }
        }
        let listed_by_kept = kept
            .iter()
            .flat_map(|found| found.head.images.iter().map(|image| image.sha256.as_str()));
        let listed: HashSet<&str> = listed_by_kept
            .chain(wanted.iter().map(|file| file.sha256.as_str()))
            .collect();
        let mut share: HashMap<&str, u64> = HashMap::new();
        for (pack, image) in listed.iter().filter_map(|sha256| lying.get(sha256)) {
            *share.entry(&pack.name).or_default() += image.bytes;
        }
        lying.retain(|_, (pack, _)| {
            share.get(pack.name.as_str()).copied().unwrap_or(0) * SYNC_PACK_REPACK_SHARE
                >= pack.plain
        });
        lying
    }

    /// Seals the `fresh` images into new packs of at most
    /// `SYNC_PACK_MAX_BYTES`, one image larger than that into a pack of its
    /// own, and notes them in `packs` and `images`.
    fn seal_packs(
        &self,
        fresh: Vec<(PathBuf, &BackupFileEntry)>,
        packs: &mut Vec<Part>,
        images: &mut Vec<Image>,
    ) -> Result<()> {
        let mut groups: Vec<Vec<(PathBuf, &BackupFileEntry)>> = Vec::new();
        let mut group_bytes = 0;
        for (source, file) in fresh {
            match groups.last_mut() {
                Some(group) if group_bytes + file.bytes <= SYNC_PACK_MAX_BYTES => {
                    group.push((source, file));
                }
                _ => {
                    groups.push(vec![(source, file)]);
                    group_bytes = 0;
                }
            }
            group_bytes += file.bytes;
        }
        for group in groups {
            let mut offset = 0;
            for (_, file) in &group {
                images.push(Image {
                    sha256: file.sha256.clone(),
                    pack: packs.len(),
                    offset,
                    bytes: file.bytes,
                });
                offset += file.bytes;
            }
            let reader = Images {
                files: group
                    .into_iter()
                    .rev()
                    .map(|(source, file)| (source, file.clone()))
                    .collect(),
                current: None,
            };
            packs.push(self.seal_into(&random_name(Kind::Pack)?, Kind::Pack, reader, offset)?);
        }
        Ok(())
    }

    /// The database deflated, checked against the manifest on the way, and
    /// sealed. A damaged one goes from the backup, so the next daily backup
    /// is made afresh.
    fn body(&self) -> Result<Part> {
        let database = self
            .manifest
            .files
            .iter()
            .find(|file| file.path == DATABASE_FILE)
            .ok_or_else(|| VaultimeError::Backup("the backup lists no database".into()))?;
        let outgoing = self
            .db
            .path()
            .and_then(Path::parent)
            .ok_or_else(|| {
                VaultimeError::Backup("no data folder for the sync folder's copy".into())
            })?
            .join(SYNC_OUTGOING_DIR);
        create_dir(&outgoing)?;
        let deflated = outgoing.join(random_name(Kind::Body)?);
        let made = deflate(&self.backup.join(DATABASE_FILE), &deflated).and_then(|read| {
            if read != (database.bytes, database.sha256.clone()) {
                let_go_of_damaged(self.backup, database);
                return Err(VaultimeError::Backup(
                    "the database of the backup is damaged, so the next backup goes in its place"
                        .into(),
                ));
            }
            let plain = File::open(&deflated).map_err(io_error)?;
            let len = plain.metadata().map_err(io_error)?.len();
            self.seal_into(
                &random_name(Kind::Body)?,
                Kind::Body,
                BufReader::new(plain),
                len,
            )
        });
        remove(&deflated);
        made
    }
}

/// Deflates `source` into `target` with the settings of backup archives,
/// and returns the length and SHA-256 of what it read.
fn deflate(source: &Path, target: &Path) -> Result<(u64, String)> {
    let mut input = BufReader::new(File::open(source).map_err(io_error)?);
    let mut out = DeflateEncoder::new(
        File::create(target).map_err(io_error)?,
        Compression::default(),
    );
    let mut hash = Sha256::new();
    let mut buffer = vec![0; crate::constants::HASH_BUFFER_BYTES];
    let mut bytes = 0;
    loop {
        let read = input.read(&mut buffer).map_err(io_error)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
        out.write_all(&buffer[..read]).map_err(io_error)?;
        bytes += read as u64;
    }
    out.finish()
        .and_then(|file| file.sync_all())
        .map_err(io_error)?;
    Ok((bytes, crate::hex::encode(&hash.finalize())))
}

fn io_error(error: io::Error) -> VaultimeError {
    VaultimeError::Backup(format!(
        "could not seal the backup for the sync folder: {error}"
    ))
}

/// The images of a new pack back to back, each checked as it is read, so
/// one that changed after its check fails the pack.
struct Images {
    /// Those still to read, the next one last.
    files: Vec<(PathBuf, BackupFileEntry)>,
    current: Option<(io::Take<File>, Sha256, String)>,
}

impl Read for Images {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            if let Some((file, hash, expected)) = &mut self.current {
                let read = file.read(buffer)?;
                if read > 0 {
                    hash.update(&buffer[..read]);
                    return Ok(read);
                }
                if crate::hex::encode(&std::mem::take(hash).finalize()) != *expected {
                    return Err(io::Error::other("an image changed while it was sealed"));
                }
                self.current = None;
            }
            let Some((source, file)) = self.files.pop() else {
                return Ok(0);
            };
            self.current = Some((
                File::open(source)?.take(file.bytes),
                Sha256::new(),
                file.sha256,
            ));
        }
    }
}

/// Deletes all but the newest few backups of each sort in this PC's folder
/// `own`, see `Sort`, never the head `written` names, the one just copied
/// in, see `Sort::kept_with`, heads that do not open with `ring`, bodies and
/// packs no kept backup uses, and every file with a name Vaultime does not
/// give, like a copy cut short or one a sync service made beside one.
pub(super) fn prune(own: &Path, ring: &Ring, tag: &str, written: Option<&str>) {
    if is_link(own) {
        return;
    }
    let heads = heads_in(own, ring, tag);
    let kept = Sort::kept_with(
        &heads,
        |found| found.head.sort(),
        |found| Some(found.file.as_str()) == written,
    );
    let opened: HashSet<&str> = kept.iter().map(|found| found.file.as_str()).collect();
    let used: HashSet<&str> = kept
        .iter()
        .flat_map(|found| std::iter::once(&found.head.body).chain(&found.head.packs))
        .map(|part| part.name.as_str())
        .collect();
    for entry in fs::read_dir(own)
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
    {
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let keeps = match kind_of(&name) {
            Some(Kind::Head) => opened.contains(name.as_str()),
            Some(Kind::Body | Kind::Pack) => used.contains(name.as_str()),
            None => false,
        };
        if !keeps {
            remove(&entry.path());
        }
    }
}

/// Opens `part` of a backup in `own` into `output`, checked against what
/// its head names: cut while it is shorter, failed when longer, or when
/// it opens to other bytes.
fn open_part(
    own: &Path,
    ring: &Ring,
    tag: &str,
    part: &Part,
    kind: Kind,
    output: impl Write,
) -> std::result::Result<(), Refusal> {
    let file = File::open(own.join(&part.name)).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => Refusal::Cut,
        _ => Refusal::Io(error),
    })?;
    let len = file.metadata().map_err(Refusal::Io)?.len();
    if len < part.bytes {
        return Err(Refusal::Cut);
    }
    if len > part.bytes {
        return Err(Refusal::Failed("longer than its head says"));
    }
    let mut input = Hashed {
        inner: BufReader::new(file),
        hash: Sha256::new(),
    };
    let binding = Binding {
        kind,
        folder: ring.folder(),
        tag,
        name: &part.name,
    };
    let plain = seal::open(&mut input, output, &ring.seal_keys(), &binding, part.plain)?;
    if plain != part.plain || crate::hex::encode(&input.hash.finalize()) != part.sha256 {
        return Err(Refusal::Failed("other bytes than its head names"));
    }
    Ok(())
}

/// Puts together the backup `found` of the PC whose folder is `own` in
/// `staged`: the database inflated, stopped at the length its manifest
/// names, the manifest, and the images cut out of their packs, of which one
/// whose pack has not come is left out. A body still syncing fails with
/// `still_coming`.
pub(super) fn put_together(
    own: &Path,
    ring: &Ring,
    tag: &str,
    found: &Found,
    staged: &Path,
    still_coming: &'static str,
) -> Result<()> {
    let damaged = |why: &dyn std::fmt::Display| {
        VaultimeError::Invalid(format!(
            "A backup in the sync folder does not open, as when it is damaged, so it is left out: {why}."
        ))
    };
    let database = found
        .manifest
        .files
        .iter()
        .find(|file| file.path == DATABASE_FILE)
        .ok_or_else(|| damaged(&"it lists no database"))?;
    if database.bytes > crate::constants::ARCHIVE_ENTRY_MAX_BYTES {
        return Err(damaged(&"its database is larger than a backup holds"));
    }
    create_dir(staged)?;
    let target = File::create(staged.join(DATABASE_FILE)).map_err(io_error)?;
    let mut inflating = DeflateDecoder::new(Capped {
        inner: io::BufWriter::new(target),
        left: database.bytes,
        hash: Sha256::new(),
    });
    match open_part(own, ring, tag, &found.head.body, Kind::Body, &mut inflating) {
        Ok(()) => {}
        Err(Refusal::Cut) => return Err(VaultimeError::Invalid(still_coming.into())),
        Err(refusal) => return Err(damaged(&refusal)),
    }
    let mut capped = inflating.finish().map_err(|error| damaged(&error))?;
    capped.inner.flush().map_err(io_error)?;
    let inflated = (
        database.bytes - capped.left,
        crate::hex::encode(&capped.hash.finalize()),
    );
    if inflated != (database.bytes, database.sha256.clone()) {
        return Err(damaged(&"its database is not the one its manifest names"));
    }
    fs::write(staged.join(BACKUP_MANIFEST_FILE), &found.head.manifest).map_err(io_error)?;
    let scratch = staged.with_extension(SCRATCH_EXTENSION);
    cut_images(own, ring, tag, found, &scratch, &|image| {
        found
            .manifest
            .files
            .iter()
            .filter(|file| file.sha256 == image.sha256 && is_artwork_path(&file.path))
            .filter_map(|file| resolve_manifest_file_path(staged, &file.path).ok())
            .collect()
    });
    super::validate_staged(staged, still_coming)
}

/// Cuts the images of `found` that `targets` names places for out of their
/// packs, each into every place it names, through `scratch`, which it
/// clears after. An image whose pack has not come whole, or which does not
/// match its checksum, is left out. Returns how many images came.
pub(super) fn cut_images(
    own: &Path,
    ring: &Ring,
    tag: &str,
    found: &Found,
    scratch: &Path,
    targets: &dyn Fn(&Image) -> Vec<PathBuf>,
) -> usize {
    let mut cut = 0;
    for (index, pack) in found.head.packs.iter().enumerate() {
        let wanted: Vec<(&Image, Vec<PathBuf>)> = found
            .head
            .images
            .iter()
            .filter(|image| image.pack == index)
            .map(|image| (image, targets(image)))
            .filter(|(_, targets)| !targets.is_empty())
            .collect();
        if wanted.is_empty() || create_dir(scratch).is_err() {
            continue;
        }
        let opened = scratch.join(&pack.name);
        let read = File::create(&opened)
            .map_err(Refusal::Io)
            .and_then(|file| open_part(own, ring, tag, pack, Kind::Pack, io::BufWriter::new(file)));
        if let Err(refusal) = read {
            info!("the pack {} of {tag} is left out: {refusal}", pack.name);
            continue;
        }
        for (image, targets) in wanted {
            match cut_one(&opened, image, &targets) {
                Ok(()) => cut += 1,
                Err(error) => warn!("an image of the pack {} is left out: {error}", pack.name),
            }
        }
    }
    remove(scratch);
    cut
}

/// Copies `image` out of the opened pack at `opened` into each of
/// `targets`, once its checksum matched.
fn cut_one(opened: &Path, image: &Image, targets: &[PathBuf]) -> Result<()> {
    use std::io::Seek;
    let mut pack = File::open(opened).map_err(io_error)?;
    pack.seek(io::SeekFrom::Start(image.offset))
        .map_err(io_error)?;
    let mut bytes = Vec::new();
    pack.take(image.bytes)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    if bytes.len() as u64 != image.bytes
        || crate::hex::encode(&Sha256::digest(&bytes)) != image.sha256
    {
        return Err(VaultimeError::Backup(
            "it does not match its checksum".into(),
        ));
    }
    for target in targets {
        if let Some(parent) = target.parent() {
            create_dir(parent)?;
        }
        fs::write(target, &bytes).map_err(io_error)?;
    }
    Ok(())
}

/// How many images of `found` lie in packs that are not in `own` at their
/// full length yet, as a sync service brings files in any order.
pub(super) fn missing_images(own: &Path, found: &Found) -> usize {
    let there: Vec<bool> = found
        .head
        .packs
        .iter()
        .map(|pack| fs::metadata(own.join(&pack.name)).is_ok_and(|meta| meta.len() == pack.bytes))
        .collect();
    found
        .head
        .images
        .iter()
        .filter(|image| !there.get(image.pack).copied().unwrap_or(false))
        .count()
}

/// Hashes what is read through it, as the sealed bytes of a file.
struct Hashed<R> {
    inner: R,
    hash: Sha256,
}

impl<R: Read> Read for Hashed<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buffer)?;
        self.hash.update(&buffer[..read]);
        Ok(read)
    }
}

/// Takes at most `left` bytes and hashes them, so an inflating body stops
/// at the length its manifest names and never fills the disk.
struct Capped<W> {
    inner: W,
    left: u64,
    hash: Sha256,
}

impl<W: Write> Write for Capped<W> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if buffer.len() as u64 > self.left {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "it inflates past the length its manifest names",
            ));
        }
        let written = self.inner.write(buffer)?;
        self.hash.update(&buffer[..written]);
        self.left -= written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::time::Duration;

    use super::super::key::{self, Access, Reading};
    use super::super::tests::{art, back_up, played, sync_folder};
    use super::*;
    use crate::backup::testing::Pc;
    use crate::constants::{ASSET_CACHE_DIR, SYNC_BACKUP_KEEP};

    /// `pc` with an encrypted sync folder, its folder and its ring.
    pub(in crate::backup::folder) fn encrypted(pc: &Pc) -> (PathBuf, Ring) {
        let root = sync_folder(pc, &pc.context.app_dir.join("Dropbox"));
        let (made, _) = key::make(&root).unwrap();
        key::keep(&pc.db, vec![made]).unwrap();
        let Access::Open(ring) = key::access(&pc.db, &root, Reading::Background).unwrap() else {
            panic!("the folder did not open");
        };
        (root, ring)
    }

    fn files(own: &Path, kind: Kind) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(own)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| kind_of(name) == Some(kind))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn sealed_folder_names_no_pc() {
        let laptop = Pc::new("laptop");
        let (root, ring) = encrypted(&laptop);
        let game = played(&laptop);
        art(&laptop, &game, "cover.jpg", b"cover");
        art(&laptop, &game, "banner.jpg", b"banner");
        let backup = back_up(&laptop);
        super::super::publish(&laptop.db, &backup).unwrap();

        let tag = ring.newest().tag("laptop");
        let own = root.join(&tag);
        assert!(!root.join("laptop").exists());
        let names: Vec<String> = fs::read_dir(&own)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names.len(), 3, "a head, a body and a pack: {names:?}");
        assert!(
            names.iter().all(|name| kind_of(name).is_some()),
            "{names:?}"
        );
        let [found] = heads_in(&own, &ring, &tag).try_into().ok().unwrap();
        assert_eq!(found.head.name.as_deref(), Some("laptop"));
        assert_eq!(
            found.manifest.backup_id,
            crate::backup::read_manifest(&backup).unwrap().backup_id
        );
        assert_eq!((found.head.packs.len(), found.head.images.len()), (1, 2));
        assert_eq!(found.head.packs[0].plain, 11);
        assert!(
            !laptop
                .context
                .app_dir
                .join(SYNC_OUTGOING_DIR)
                .read_dir()
                .unwrap()
                .any(|_| true)
        );

        // The same backup again writes nothing.
        let written = fs::metadata(own.join(&found.file))
            .unwrap()
            .modified()
            .unwrap();
        std::thread::sleep(Duration::from_millis(50));
        super::super::publish(&laptop.db, &backup).unwrap();
        assert_eq!(
            fs::metadata(own.join(&found.file))
                .unwrap()
                .modified()
                .unwrap(),
            written
        );
        // One whose body went bad is written again, and the bad copy goes.
        fs::write(own.join(&found.head.body.name), b"cut short").unwrap();
        super::super::publish(&laptop.db, &backup).unwrap();
        assert_eq!(files(&own, Kind::Head).len(), 1);
        assert_ne!(files(&own, Kind::Head), [found.file]);
    }

    #[test]
    fn packs_only_new_images() {
        let laptop = Pc::new("laptop");
        let (root, ring) = encrypted(&laptop);
        let own = root.join(ring.newest().tag("laptop"));
        let game = played(&laptop);
        art(&laptop, &game, "cover.jpg", &[1; 1000]);
        art(&laptop, &game, "banner.jpg", &[2; 100]);
        super::super::publish(&laptop.db, &back_up(&laptop)).unwrap();
        let first = files(&own, Kind::Pack);

        // An unchanged library reuses the pack, a new image gets one of its own.
        laptop.play(&game, 5);
        art(&laptop, &game, "logo.png", &[3; 50]);
        super::super::publish(&laptop.db, &back_up(&laptop)).unwrap();
        let packs = files(&own, Kind::Pack);
        assert_eq!(packs.len(), 2);
        assert!(packs.contains(&first[0]));

        // With the big cover gone and the backups that listed it too, less
        // than a share of the first pack is listed, so its banner moves into
        // the next pack.
        fs::remove_file(laptop.assets.cache_dir().join(&game).join("cover.jpg")).unwrap();
        let tag = ring.newest().tag("laptop");
        let banner_pack = || {
            let newest = heads_in(&own, &ring, &tag).pop().unwrap();
            let banner = newest
                .head
                .images
                .iter()
                .find(|image| image.bytes == 100)
                .unwrap();
            newest.head.packs[banner.pack].name.clone()
        };
        let mut moved_after = None;
        for copies in 1..=SYNC_BACKUP_KEEP {
            laptop.play(&game, 5);
            super::super::publish(&laptop.db, &back_up(&laptop)).unwrap();
            if banner_pack() != first[0] {
                moved_after = Some(copies);
                break;
            }
            assert!(files(&own, Kind::Pack).contains(&first[0]));
        }
        assert_eq!(
            moved_after,
            Some(SYNC_BACKUP_KEEP),
            "once no kept backup lists the cover"
        );
        // Once no kept backup lists it, it goes.
        for _ in 0..SYNC_BACKUP_KEEP {
            laptop.play(&game, 5);
            super::super::publish(&laptop.db, &back_up(&laptop)).unwrap();
        }
        assert!(!files(&own, Kind::Pack).contains(&first[0]));
        assert_eq!(files(&own, Kind::Head).len(), SYNC_BACKUP_KEEP);
        assert_eq!(files(&own, Kind::Body).len(), SYNC_BACKUP_KEEP);
    }

    #[test]
    fn after_play_heads_keep_two() {
        // Apart from the daily backups, which keep their own count.
        use crate::constants::SYNC_AFTER_PLAY_KEEP;

        let laptop = Pc::new("laptop");
        let (root, ring) = encrypted(&laptop);
        let tag = ring.newest().tag("laptop");
        let own = root.join(&tag);
        let game = played(&laptop);
        art(&laptop, &game, "cover.jpg", b"cover");
        for _ in 0..SYNC_BACKUP_KEEP {
            laptop.play(&game, 5);
            super::super::publish(&laptop.db, &back_up(&laptop)).unwrap();
        }
        for _ in 0..=SYNC_AFTER_PLAY_KEEP {
            laptop.play(&game, 5);
            laptop.act();
            let handed = crate::backup::auto::hand_over_after_play(
                &laptop.db,
                &laptop.assets,
                &laptop.context,
            );
            assert!(handed.unwrap());
        }
        let heads = heads_in(&own, &ring, &tag);
        let after_play = heads.iter().filter(|found| found.head.after_play).count();
        assert_eq!(
            (heads.len() - after_play, after_play),
            (SYNC_BACKUP_KEEP, SYNC_AFTER_PLAY_KEEP)
        );
        // Every kept backup reads its cover from the one pack, and the
        // bodies of the backups that went went with them.
        assert_eq!(files(&own, Kind::Pack).len(), 1);
        assert_eq!(files(&own, Kind::Body).len(), heads.len());
        // Nothing plain of it reaches the folder.
        assert!(!root.join("laptop").exists());
    }

    #[test]
    fn clock_ahead_keeps_new_head() {
        use crate::constants::SYNC_AFTER_PLAY_KEEP;

        let laptop = Pc::new("laptop");
        let (root, ring) = encrypted(&laptop);
        let tag = ring.newest().tag("laptop");
        let game = played(&laptop);
        let seal = |made_at: Option<&str>| {
            laptop.play(&game, 5);
            let backup = back_up(&laptop);
            if let Some(made_at) = made_at {
                let path = backup.join(BACKUP_MANIFEST_FILE);
                let mut manifest: serde_json::Value =
                    serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
                manifest["created_at"] = made_at.into();
                fs::write(&path, manifest.to_string()).unwrap();
            }
            let manifest = crate::backup::read_manifest(&backup).unwrap();
            let into = Copying {
                record: None,
                take: false,
                sort: Sort::AfterPlay,
            };
            copy(&laptop.db, &root, &ring, &backup, &manifest, into).unwrap();
            manifest.backup_id
        };
        // Two went in while the clock ran ahead over two hour starts.
        seal(Some("2999-12-31T01:00:00.000Z"));
        seal(Some("2999-12-31T02:00:00.000Z"));
        // Back on time, the next one is the oldest by its time, and it stays.
        let newest = seal(None);
        let after_play: Vec<String> = heads_in(&root.join(&tag), &ring, &tag)
            .into_iter()
            .filter(|found| found.head.after_play)
            .map(|found| found.manifest.backup_id)
            .collect();
        assert_eq!(after_play.len(), SYNC_AFTER_PLAY_KEEP);
        assert!(after_play.contains(&newest));
    }

    #[test]
    fn foreign_files_go() {
        let laptop = Pc::new("laptop");
        let (root, ring) = encrypted(&laptop);
        let tag = ring.newest().tag("laptop");
        let own = root.join(&tag);
        let game = played(&laptop);
        art(&laptop, &game, "cover.jpg", b"cover");
        super::super::publish(&laptop.db, &back_up(&laptop)).unwrap();
        let head = files(&own, Kind::Head).remove(0);
        let mut forged = fs::read(own.join(&head)).unwrap();
        let last = forged.len() - 1;
        forged[last] ^= 1;
        let forged_head = random_name(Kind::Head).unwrap();
        fs::write(own.join(&forged_head), forged).unwrap();
        fs::write(own.join(format!("{head} (conflicted copy)")), b"copy").unwrap();
        fs::write(own.join(format!(".{head}.partial")), b"cut").unwrap();
        fs::write(own.join(random_name(Kind::Pack).unwrap()), b"left over").unwrap();
        prune(&own, &ring, &tag, None);
        assert_eq!(fs::read_dir(&own).unwrap().count(), 3);
        assert!(own.join(&head).is_file());
    }

    #[test]
    fn damaged_files_stay_out() {
        let laptop = Pc::new("laptop");
        let (root, ring) = encrypted(&laptop);
        let own = root.join(ring.newest().tag("laptop"));
        let game = played(&laptop);
        art(&laptop, &game, "cover.jpg", b"cover");
        let backup = back_up(&laptop);
        let local = backup.join(ASSET_CACHE_DIR).join(&game).join("cover.jpg");
        fs::write(&local, b"c0ver").unwrap();
        super::super::publish(&laptop.db, &backup).unwrap();
        assert!(files(&own, Kind::Pack).is_empty() && !local.exists());
        assert_eq!(files(&own, Kind::Head).len(), 1, "the rest goes in");

        let next = back_up(&laptop);
        let mut damaged = fs::read(next.join(DATABASE_FILE)).unwrap();
        damaged[0] ^= 1;
        fs::write(next.join(DATABASE_FILE), damaged).unwrap();
        let refused = super::super::publish(&laptop.db, &next).unwrap_err();
        assert!(refused.to_string().contains("damaged"), "{refused}");
        assert!(!next.join(DATABASE_FILE).exists());
        assert_eq!(files(&own, Kind::Head).len(), 1);
    }

    /// Two PCs that share an encrypted sync folder and its key, with the
    /// folder and the keys.
    pub(in crate::backup::folder) fn sharing(laptop: &Pc, desktop: &Pc) -> (PathBuf, Ring) {
        let (root, ring) = encrypted(laptop);
        sync_folder(desktop, &laptop.context.app_dir.join("Dropbox"));
        laptop.act();
        let key::Held::Keys(keys) = key::held(&laptop.db, Reading::Player).unwrap() else {
            panic!("no key");
        };
        key::keep(&desktop.db, keys).unwrap();
        (root, ring)
    }

    fn link(game: &str) -> crate::backup::merge::GameChoice {
        crate::backup::merge::GameChoice {
            game_id: game.into(),
            linked_game_id: None,
        }
    }

    /// Every file under `folder` with its path from there.
    fn every_file(folder: &Path) -> Vec<(String, Vec<u8>)> {
        walkdir::WalkDir::new(folder)
            .into_iter()
            .filter_map(std::result::Result::ok)
            .map(|entry| {
                let path = entry.path().strip_prefix(folder).unwrap();
                let bytes = if entry.file_type().is_file() {
                    fs::read(entry.path()).unwrap()
                } else {
                    Vec::new()
                };
                (path.to_string_lossy().into_owned(), bytes)
            })
            .collect()
    }

    #[test]
    fn no_trace() {
        let laptop = Pc::new("kim-laptop-7f3a");
        let desktop = Pc::new("kim-desktop-9c1e");
        let (root, _) = sharing(&laptop, &desktop);
        devices::rename_device(&laptop.db, "kim-laptop-7f3a", "Kim Okafor's Laptop").unwrap();
        let game = laptop.game("Velvet Static Overdrive", Some("2290410"));
        let cover = b"VELVET-STATIC-COVER-IMAGE-BYTES-0123456789".repeat(40);
        art(&laptop, &game, "cover.jpg", &cover);
        let cached = laptop.assets.cache_dir().join(&game).join("cover.jpg");
        crate::db::repo::game_assets::create_asset(
            &laptop.db,
            &game,
            "cover",
            "user_picked",
            "/games/cover.jpg",
            Some(&cached.to_string_lossy()),
            Some("cover-hash"),
        )
        .unwrap();
        laptop.play(&game, 90);
        super::super::publish(&laptop.db, &back_up(&laptop)).unwrap();

        desktop.act();
        let pcs = super::super::list_pcs(&desktop.db).unwrap();
        assert_eq!(pcs.len(), 1);
        assert_eq!(pcs[0].name.as_deref(), Some("Kim Okafor's Laptop"));
        super::super::preview_merge(&desktop.db, &desktop.context, "kim-laptop-7f3a", false)
            .unwrap();
        let merged = super::super::merge_backup(
            &desktop.db,
            &desktop.assets,
            &desktop.context,
            "kim-laptop-7f3a",
            &[link(&game)],
            false,
        )
        .unwrap();
        assert_eq!(merged.sessions_added, 1);
        assert_eq!(
            fs::read(desktop.assets.cache_dir().join(&game).join("cover.jpg")).unwrap(),
            cover
        );
        played(&desktop);
        super::super::publish(&desktop.db, &back_up(&desktop)).unwrap();
        assert_eq!(super::super::list_pcs(&desktop.db).unwrap().len(), 2);

        let cover_sha = crate::hex::encode(&Sha256::digest(&cover));
        let secrets: [&[u8]; 9] = [
            b"kim-laptop-7f3a",
            b"kim-desktop-9c1e",
            b"Kim Okafor",
            b"Velvet Static",
            b"2290410",
            b"SQLite format 3",
            b"VELVET-STATIC-COVER",
            cover_sha.as_bytes(),
            &Sha256::digest(&cover),
        ];
        let files = every_file(&root);
        assert!(
            files.len() > 6,
            "{:?}",
            files.iter().map(|(path, _)| path).collect::<Vec<_>>()
        );
        for (path, bytes) in &files {
            for secret in secrets {
                let shows = |haystack: &[u8]| {
                    haystack
                        .windows(secret.len())
                        .any(|window| window == secret)
                };
                assert!(
                    !shows(path.as_bytes()),
                    "{path} names {}",
                    String::from_utf8_lossy(secret)
                );
                assert!(
                    !shows(bytes),
                    "{path} holds {}",
                    String::from_utf8_lossy(secret)
                );
            }
        }
    }

    #[test]
    fn head_names_checked() {
        let laptop = Pc::new("laptop");
        let (root, ring) = encrypted(&laptop);
        played(&laptop);
        super::super::publish(&laptop.db, &back_up(&laptop)).unwrap();
        let tag = ring.newest().tag("laptop");
        let own = root.join(&tag);
        let mut found = heads_in(&own, &ring, &tag).remove(0);
        found.head.packs.push(Part {
            name: "../../vaultime.db".into(),
            bytes: 1,
            sha256: String::new(),
            plain: 1,
        });
        let json = serde_json::to_vec(&found.head).unwrap();
        let name = random_name(Kind::Head).unwrap();
        let binding = Binding {
            kind: Kind::Head,
            folder: ring.folder(),
            tag: &tag,
            name: &name,
        };
        put_file(&own, &name, |out| {
            seal::seal(
                json.as_slice(),
                json.len() as u64,
                out,
                &ring.newest().seal_key(),
                &binding,
            )
        })
        .unwrap();
        assert!(read_head(&own, &name, &ring, &tag).is_err());
        assert!(read_head(&own, &found.file, &ring, &tag).is_ok());
    }

    #[test]
    fn damaged_newest_gives_way() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let (root, ring) = sharing(&laptop, &desktop);
        let game = played(&laptop);
        super::super::publish(&laptop.db, &back_up(&laptop)).unwrap();
        let older = laptop.play(&game, 10);
        let newer = laptop.play(&game, 10);
        let tag = ring.newest().tag("laptop");
        let own = root.join(&tag);
        let before = heads_in(&own, &ring, &tag).len();
        super::super::publish(&laptop.db, &back_up(&laptop)).unwrap();
        let newest = heads_in(&own, &ring, &tag).pop().unwrap();
        assert_eq!(heads_in(&own, &ring, &tag).len(), before + 1);

        // Damaged, its body still opens to nothing that checks out.
        let body = own.join(&newest.head.body.name);
        let mut bytes = fs::read(&body).unwrap();
        let middle = bytes.len() / 2;
        bytes[middle] ^= 1;
        fs::write(&body, &bytes).unwrap();
        desktop.act();
        let seen = super::super::inspect(&desktop.db, &desktop.context, "laptop").unwrap();
        assert_ne!(seen.backup_id, newest.manifest.backup_id);
        assert_eq!(
            seen.sessions_count, 1,
            "the older backup, without {older} and {newer}"
        );

        // Cut short, it waits as one still syncing.
        bytes.truncate(middle);
        fs::write(&body, &bytes).unwrap();
        let waiting = super::super::inspect(&desktop.db, &desktop.context, "laptop").unwrap_err();
        assert!(
            waiting.to_string().contains("still be syncing"),
            "{waiting}"
        );
    }

    #[test]
    fn syncing_images_filled_in_later() {
        let shed = Pc::new("shed");
        let desktop = Pc::new("desktop");
        let (root, ring) = sharing(&shed, &desktop);
        let game = played(&shed);
        art(&shed, &game, "cover.jpg", b"cover");
        let cached = shed.assets.cache_dir().join(&game).join("cover.jpg");
        crate::db::repo::game_assets::create_asset(
            &shed.db,
            &game,
            "cover",
            "user_picked",
            "/games/cover.jpg",
            Some(&cached.to_string_lossy()),
            Some("cover-hash"),
        )
        .unwrap();
        super::super::publish(&shed.db, &back_up(&shed)).unwrap();
        let tag = ring.newest().tag("shed");
        let found = heads_in(&root.join(&tag), &ring, &tag).pop().unwrap();
        let pack = root.join(&tag).join(&found.head.packs[0].name);
        let away = root.join("on-its-way");
        fs::rename(&pack, &away).unwrap();

        desktop.act();
        assert!(super::super::wait_for_images(&desktop.db, "shed").is_err());
        super::super::preview_merge(&desktop.db, &desktop.context, "shed", false).unwrap();
        super::super::merge_backup(
            &desktop.db,
            &desktop.assets,
            &desktop.context,
            "shed",
            &[link(&game)],
            false,
        )
        .unwrap();
        let cover = desktop.assets.cache_dir().join(&game).join("cover.jpg");
        assert!(!cover.exists(), "the player's merge goes without it");
        fs::rename(&away, &pack).unwrap();
        super::super::wait_for_images(&desktop.db, "shed").unwrap();
        assert_eq!(
            super::super::fill_in_images(&desktop.db, &desktop.assets),
            1
        );
        assert_eq!(fs::read(&cover).unwrap(), b"cover");
        assert!(
            !desktop
                .context
                .app_dir
                .join(SYNC_OUTGOING_DIR)
                .join(format!("images-{tag}"))
                .exists()
        );
    }

    #[test]
    fn sealed_stay_out_without_key() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        encrypted(&laptop);
        let shared = laptop.context.app_dir.join("Dropbox");
        sync_folder(&desktop, &shared);
        played(&laptop);
        super::super::publish(&laptop.db, &back_up(&laptop)).unwrap();
        desktop.act();
        assert!(super::super::list_pcs(&desktop.db).unwrap().is_empty());
        let refused = super::super::inspect(&desktop.db, &desktop.context, "laptop").unwrap_err();
        assert!(refused.to_string().contains("no backup"), "{refused}");
    }

    fn bytes_in(path: &Path) -> u64 {
        fs::read_dir(path).map_or(0, |entries| {
            entries
                .flatten()
                .map(|entry| match entry.file_type() {
                    Ok(kind) if kind.is_dir() => bytes_in(&entry.path()),
                    _ => entry.metadata().map_or(0, |meta| meta.len()),
                })
                .sum()
        })
    }

    /// Sessions of `minutes` from `start` on, one a day, with a checkpoint
    /// every 30 s as the tracker writes them.
    fn evenings(pc: &Pc, games: &[String], sessions: i64, minutes: i64) {
        use chrono::{TimeDelta, Utc};
        use serde_json::json;

        use crate::integrity;
        let first = Utc::now() - TimeDelta::days(sessions + 1);
        for day in 0..sessions {
            let game = &games[usize::try_from(day).unwrap() % games.len()];
            let start = first + TimeDelta::days(day);
            let session =
                crate::db::repo::sessions::create_session_at(&pc.db, game, "laptop", start)
                    .unwrap();
            pc.db
                .with_transaction(|conn| {
                    let total = minutes * 60_000;
                    let mut at = 0;
                    while at + 30_000 < total {
                        at += 30_000;
                        integrity::append_session_event(
                            conn,
                            &session.id,
                            "heartbeat",
                            &integrity::format_timestamp(start + TimeDelta::milliseconds(at)),
                            Some(at),
                            &json!({
                                "runtime_ms": at, "active_ms": at, "idle_ms": 0,
                                "wall_elapsed_ms": at, "drift_ms": 0, "integrity_status": "local",
                            })
                            .to_string(),
                        )?;
                    }
                    let end = integrity::format_timestamp(start + TimeDelta::milliseconds(total));
                    integrity::append_session_event(
                        conn,
                        &session.id,
                        "ended",
                        &end,
                        Some(total),
                        &json!({
                            "runtime_ms": total, "active_ms": total, "idle_ms": 0,
                            "integrity_status": "local", "closed_cleanly": true,
                        })
                        .to_string(),
                    )?;
                    conn.execute(
                        "UPDATE sessions SET ended_at_wall = ?1, runtime_ms = ?2,
                             elapsed_monotonic_ms = ?2, active_ms = ?2, closed_cleanly = 1
                         WHERE id = ?3",
                        rusqlite::params![end, total, session.id],
                    )?;
                    Ok(())
                })
                .unwrap();
        }
    }

    #[test]
    #[ignore = "builds 1,000 hours of play and prints timings"]
    fn sealed_copy_timings() {
        let laptop = Pc::new("laptop");
        let desktop = Pc::new("desktop");
        let (root, ring) = sharing(&laptop, &desktop);
        laptop.act();
        // 1,000 hours over 40 games, each with a cover of 300 KB that does
        // not compress, as a photo does.
        let games: Vec<String> = (0..40)
            .map(|index| {
                let game = laptop.game(&format!("Game {index}"), None);
                let mut cover = vec![0; 300 * 1024];
                getrandom::fill(&mut cover).unwrap();
                art(&laptop, &game, "cover.jpg", &cover);
                let cached = laptop.assets.cache_dir().join(&game).join("cover.jpg");
                crate::db::repo::game_assets::create_asset(
                    &laptop.db,
                    &game,
                    "cover",
                    "user_picked",
                    "/games/cover.jpg",
                    Some(&cached.to_string_lossy()),
                    None,
                )
                .unwrap();
                game
            })
            .collect();
        let built = std::time::Instant::now();
        evenings(&laptop, &games, 667, 90);
        println!("built 1,000 hours in {:?}", built.elapsed());

        let timed = |label: &str, run: &mut dyn FnMut()| {
            let begin = std::time::Instant::now();
            run();
            println!("{label}: {:?}", begin.elapsed());
        };
        let mut backup = PathBuf::new();
        timed("local backup", &mut || backup = back_up(&laptop));
        let manifest = crate::backup::read_manifest(&backup).unwrap();
        let database = fs::metadata(backup.join(crate::constants::DATABASE_FILE))
            .unwrap()
            .len();
        println!(
            "backup: {} bytes, database {database} bytes",
            bytes_in(&backup)
        );
        timed("first sealed copy", &mut || {
            super::super::publish(&laptop.db, &backup).unwrap();
        });
        let own = root.join(ring.newest().tag("laptop"));
        println!(
            "sealed folder: {} bytes, body {} bytes",
            bytes_in(&own),
            files(&own, Kind::Body)
                .iter()
                .map(|name| fs::metadata(own.join(name)).unwrap().len())
                .sum::<u64>()
        );
        // A plain folder picked for the comparison, and the sealed one again
        // after it.
        let sealed_at = super::super::picked(&laptop.db).unwrap();
        let plain_at = laptop.context.app_dir.join("Plain");
        let plain = sync_folder(&laptop, &plain_at);
        timed("plain copy, for comparison", &mut || {
            let at = (plain_at.as_path(), plain.as_path());
            super::super::copy_plain(
                &laptop.db,
                at,
                &backup,
                None,
                &manifest,
                Reading::Background,
            )
            .unwrap();
        });
        println!("plain folder: {} bytes", bytes_in(&plain));
        sync_folder(&laptop, &sealed_at);

        evenings(&laptop, &games[..1], 1, 90);
        timed("next sealed copy, no new image", &mut || {
            super::super::publish(&laptop.db, &back_up(&laptop)).unwrap();
        });
        desktop.act();
        timed("list the PCs", &mut || {
            assert_eq!(super::super::list_pcs(&desktop.db).unwrap().len(), 1);
        });
        timed("put the backup together on another PC", &mut || {
            super::super::staged(
                &desktop.db,
                &desktop.context,
                "laptop",
                false,
                key::Reading::Background,
            )
            .unwrap();
        });
    }
}
