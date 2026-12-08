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
use flate2::write::DeflateEncoder;
use log::{info, warn};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::key::Ring;
use super::seal::{self, Binding, Kind, Refusal, Sealed};
use super::{is_checksum, is_link, let_go_of_damaged, note_published, put_file, remove};
use crate::backup::{
    BACKUP_MANIFEST_FILE, BackupFileEntry, LocalBackupManifest, compact_timestamp, create_dir,
    hash_file, is_artwork_path,
};
use crate::constants::{
    AUTO_BACKUP_PREFIX, DATABASE_FILE, SYNC_BACKUP_KEEP, SYNC_HEAD_MAX_BYTES, SYNC_OUTGOING_DIR,
    SYNC_PACK_MAX_BYTES, SYNC_PACK_REPACK_SHARE,
};
use crate::db::connection::Database;
use crate::db::repo::devices;
use crate::error::{Result, VaultimeError};

/// Random bytes in the name of a sealed file.
const NAME_BYTES: usize = 16;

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
    (stem.len() == 2 * NAME_BYTES
        && stem
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')))
    .then_some(kind)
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
    let mut found: Vec<Found> = fs::read_dir(own)
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| {
            let file = entry.file_name().to_string_lossy().into_owned();
            (kind_of(&file) == Some(Kind::Head)).then_some(file)
        })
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

/// Seals the backup `backup` that `manifest` describes, `name` among the
/// automatic backups, into this PC's folder of the encrypted sync folder at
/// `root` with the newest key of `ring`, then deletes all but the newest
/// `SYNC_BACKUP_KEEP` there and what none of them uses. A backup there whole
/// already is not written again. It is noted in `record` first, see
/// `note_published`.
pub(super) fn copy(
    db: &Database,
    root: &Path,
    ring: &Ring,
    backup: &Path,
    manifest: &LocalBackupManifest,
    record: Option<&Path>,
    take: bool,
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
    if let Some(record) = record {
        let noted = there
            .iter()
            .map(|found| noted_as(&found.manifest, &found.file))
            .collect();
        note_published(record, noted, &noted_as(manifest, &head_name), take)?;
    }
    let same = |found: &&Found| found.manifest.backup_id == manifest.backup_id;
    let whole = there.iter().filter(same).any(|found| {
        found.manifest.overall_checksum == manifest.overall_checksum
            && is_there(&own, &found.head.body)
            && found.head.packs.iter().all(|pack| is_there(&own, pack))
    });
    if !whole {
        let writing = Writing {
            db,
            own: &own,
            ring,
            tag: &tag,
            backup,
            manifest,
        };
        writing.write(&there, &head_name)?;
        // A copy of the same backup that was not whole goes.
        for found in there.iter().filter(same) {
            remove(&own.join(&found.file));
        }
        info!("backup sealed into the sync folder at {}", own.display());
    }
    prune(&own, ring, &tag, SYNC_BACKUP_KEEP);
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
        let kept = &others[others.len().saturating_sub(SYNC_BACKUP_KEEP - 1)..];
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

/// Deletes all but the newest `keep` backups in this PC's folder `own`,
/// heads that do not open with `ring`, bodies and packs no kept backup
/// uses, and every file with a name Vaultime does not give, like a copy
/// cut short or one a sync service made beside one.
pub(super) fn prune(own: &Path, ring: &Ring, tag: &str, keep: usize) {
    if is_link(own) {
        return;
    }
    let heads = heads_in(own, ring, tag);
    let surplus = heads.len().saturating_sub(keep);
    for found in &heads[..surplus] {
        remove(&own.join(&found.file));
    }
    let kept = &heads[surplus..];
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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::super::key::{self, Access, Reading};
    use super::super::tests::{art, back_up, played, sync_folder};
    use super::*;
    use crate::backup::testing::Pc;
    use crate::constants::ASSET_CACHE_DIR;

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
        prune(&own, &ring, &tag, SYNC_BACKUP_KEEP);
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
}
