// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The sealed files of an encrypted sync folder: the cloud's chunked
//! XChaCha20-Poly1305 format of version 3 behind a clear header that names
//! the generation and the check of the key, so a reader takes the key or
//! says it lacks it. Every chunk is bound to that header and to what the
//! file is, its kind, folder, PC tag and name, so a file moved, renamed or
//! taken from another folder does not open. The payload starts with its
//! length and ends in zeros up to a padded size, so the size of a file tells
//! only the top bits of what it holds.

use std::fmt;
use std::io::{self, Read, Write};

use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::backup::crypto::{self, LAST_CHUNK, TAG_BYTES, V2_NONCE_BYTES};
use crate::constants::{
    BACKUP_KEY_BYTES, ENCRYPTION_CHUNK_BYTES, KEY_CHECK_BYTES, SYNC_HEAD_MIN_BYTES,
};
use crate::error::{Result, VaultimeError};

/// The start of a sealed file, with the version of its format.
const MAGIC: &[u8; 8] = b"VTSYNC1\n";
/// The start every version of the format shares, so a newer one says so.
const MAGIC_STEM: &[u8] = b"VTSYNC";
const GENERATION_BYTES: usize = 4;
const PREFIX_BYTES: usize = V2_NONCE_BYTES - CHUNK_INDEX_BYTES;
const CHUNK_INDEX_BYTES: usize = 8;
/// The clear header: magic, generation, key check and nonce prefix.
pub(super) const HEADER_BYTES: usize =
    MAGIC.len() + GENERATION_BYTES + KEY_CHECK_BYTES + PREFIX_BYTES;
const AAD_LABEL: &[u8] = b"vaultime sync v1\n";
/// The plain length in front of the payload.
const LENGTH_BYTES: u64 = 8;
/// Flags, plain length and sealed length in front of each chunk.
const CHUNK_HEAD_BYTES: usize = 9;

/// What a sealed file is, which its chunks are bound to and its padding
/// follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// A backup's manifest, the PC's name and the index of its images.
    Head,
    /// A backup's database, deflated.
    Body,
    /// Images back to back.
    Pack,
}

impl Kind {
    /// The size a payload of `len` bytes is padded to: a power of two from
    /// `SYNC_HEAD_MIN_BYTES` for heads, which stay few and small, the Padmé
    /// size for bodies and packs. None past what a file can hold.
    fn padded(self, len: u64) -> Option<u64> {
        match self {
            Self::Head => len.max(SYNC_HEAD_MIN_BYTES).checked_next_power_of_two(),
            Self::Body | Self::Pack => padme(len),
        }
    }
}

/// `len` rounded up so that only the top bits of its length show, at most
/// about 12 % above it and less the longer it is: under 3.2 % from 64 KiB.
/// Padmé, from "Reducing Metadata Leakage from Encrypted Files and
/// Communication with PURBs" (Nikitin and others, 2019).
pub(super) fn padme(len: u64) -> Option<u64> {
    if len < 2 {
        return Some(len);
    }
    let exponent = len.ilog2();
    let cleared = exponent.saturating_sub(exponent.ilog2() + 1);
    let mask = (1_u64 << cleared) - 1;
    Some(len.checked_add(mask)? & !mask)
}

/// Where a sealed file sits, which each of its chunks is bound to.
pub(super) struct Binding<'a> {
    pub(super) kind: Kind,
    /// The id of the folder, from its key file.
    pub(super) folder: &'a str,
    /// The folder of the PC that wrote it.
    pub(super) tag: &'a str,
    /// Its name in that folder.
    pub(super) name: &'a str,
}

impl Binding<'_> {
    fn context(&self) -> String {
        let kind = match self.kind {
            Kind::Head => "head",
            Kind::Body => "body",
            Kind::Pack => "pack",
        };
        format!("sync {kind}\n{}\n{}\n{}", self.folder, self.tag, self.name)
    }
}

/// The key that seals the files of one generation of a folder key, with
/// the generation and check its clear header names.
pub(super) struct SealKey {
    pub(super) generation: u32,
    pub(super) check: [u8; KEY_CHECK_BYTES],
    pub(super) key: Zeroizing<[u8; BACKUP_KEY_BYTES]>,
}

/// A sealed file as written: its size and SHA-256, which a head names for
/// its body and packs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Sealed {
    pub(super) bytes: u64,
    pub(super) sha256: String,
}

/// Why a sealed file did not open.
#[derive(Debug)]
pub(super) enum Refusal {
    /// It ends before its last chunk, as one still syncing or cut short.
    Cut,
    /// A chunk does not open, or it holds what no holder of the key
    /// writes: damaged, changed by someone without the key, or moved from
    /// another place, which the AEAD cannot tell apart.
    Failed(&'static str),
    /// It is sealed with a key this PC lacks.
    NoKey { generation: u32 },
    /// It is of a newer version of the format.
    Newer,
    /// It could not be read, or what it holds could not be written.
    Io(io::Error),
}

impl fmt::Display for Refusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cut => write!(formatter, "it ends before its last chunk"),
            Self::Failed(why) => write!(formatter, "it does not open: {why}"),
            Self::NoKey { generation } => write!(formatter, "it takes key {generation}"),
            Self::Newer => write!(formatter, "it is of a newer Vaultime"),
            Self::Io(error) => write!(formatter, "{error}"),
        }
    }
}

/// Seals the `plain_len` bytes `plain` holds into `output`, as what
/// `binding` says the file is. Fails when `plain` holds another length, as
/// a file that changed meanwhile.
pub(super) fn seal(
    plain: impl Read,
    plain_len: u64,
    output: impl Write,
    key: &SealKey,
    binding: &Binding,
) -> Result<Sealed> {
    let mut prefix = [0; PREFIX_BYTES];
    getrandom::fill(&mut prefix)
        .map_err(|error| VaultimeError::Backup(format!("no randomness for encryption: {error}")))?;
    seal_with(plain, plain_len, output, key, binding, prefix)
}

fn seal_with(
    plain: impl Read,
    plain_len: u64,
    output: impl Write,
    key: &SealKey,
    binding: &Binding,
    prefix: [u8; PREFIX_BYTES],
) -> Result<Sealed> {
    let failed =
        |error: &dyn fmt::Display| VaultimeError::Backup(format!("could not seal: {error}"));
    let total = binding
        .kind
        .padded(LENGTH_BYTES + plain_len)
        .ok_or_else(|| failed(&"the file is too large"))?;
    let header = [
        &MAGIC[..],
        &key.generation.to_be_bytes(),
        &key.check,
        &prefix,
    ]
    .concat();
    let mut aad = [AAD_LABEL, &header, binding.context().as_bytes(), &[0]].concat();
    let cipher = XChaCha20Poly1305::new((&*key.key).into());
    let mut output = Hashing::new(output);
    output.write_all(&header).map_err(|error| failed(&error))?;

    let mut exact = Exact {
        inner: plain,
        left: plain_len,
    };
    let padding = total - LENGTH_BYTES - plain_len;
    let length = plain_len.to_be_bytes();
    let mut payload = (&length[..])
        .chain(&mut exact)
        .chain(io::repeat(0).take(padding));
    let mut chunk = vec![0; ENCRYPTION_CHUNK_BYTES];
    let (mut done, mut index) = (0_u64, 0_u64);
    loop {
        let len = usize::try_from((total - done).min(ENCRYPTION_CHUNK_BYTES as u64))
            .unwrap_or(ENCRYPTION_CHUNK_BYTES);
        payload
            .read_exact(&mut chunk[..len])
            .map_err(|error| failed(&error))?;
        done += len as u64;
        let flags = if done == total { LAST_CHUNK } else { 0 };
        if let Some(last) = aad.last_mut() {
            *last = flags;
        }
        let ciphertext = cipher
            .encrypt(
                &XNonce::from(crypto::nonce::<V2_NONCE_BYTES>(&prefix, index)),
                Payload {
                    msg: &chunk[..len],
                    aad: &aad,
                },
            )
            .map_err(|error| failed(&error))?;
        crypto::write_chunk(&mut output, flags, len, &ciphertext)?;
        if flags == LAST_CHUNK {
            break;
        }
        index += 1;
    }
    if exact.inner.read(&mut [0]).map_err(|error| failed(&error))? != 0 {
        return Err(failed(&"the file grew while it was sealed"));
    }
    output.flush().map_err(|error| failed(&error))?;
    Ok(output.sealed())
}

/// The generation and the check of the key a sealed file names in its
/// clear header, as hex, for a reader that only looks which key a file
/// takes.
pub(super) fn key_named(mut input: impl Read) -> std::result::Result<(u32, String), Refusal> {
    let mut header = [0; HEADER_BYTES];
    read_exact(&mut input, &mut header)?;
    let (generation, check, _) = parse_header(&header)?;
    Ok((generation, crate::hex::encode(&check)))
}

fn parse_header(
    header: &[u8; HEADER_BYTES],
) -> std::result::Result<(u32, [u8; KEY_CHECK_BYTES], [u8; PREFIX_BYTES]), Refusal> {
    if !header.starts_with(MAGIC) {
        return Err(if header.starts_with(MAGIC_STEM) {
            Refusal::Newer
        } else {
            Refusal::Failed("no sealed file of a sync folder")
        });
    }
    let check_at = MAGIC.len() + GENERATION_BYTES;
    let prefix_at = check_at + KEY_CHECK_BYTES;
    Ok((
        u32::from_be_bytes(array(&header[MAGIC.len()..check_at])),
        array(&header[check_at..prefix_at]),
        array(&header[prefix_at..]),
    ))
}

/// Opens the sealed file `input` into `output`, as what `binding` says it
/// is, with the key of `keys` its header names, and returns the length of
/// what it held. One that holds more than `limit` bytes is refused before
/// any of it is written, so a crafted file cannot fill the disk. `output`
/// may hold the start of what it held when it is refused.
pub(super) fn open(
    mut input: impl Read,
    mut output: impl Write,
    keys: &[SealKey],
    binding: &Binding,
    limit: u64,
) -> std::result::Result<u64, Refusal> {
    let mut header = [0; HEADER_BYTES];
    read_exact(&mut input, &mut header)?;
    let (generation, check, prefix) = parse_header(&header)?;
    let key = keys
        .iter()
        .find(|key| key.generation == generation && key.check == check)
        .ok_or(Refusal::NoKey { generation })?;
    let cipher = XChaCha20Poly1305::new((&*key.key).into());
    let mut aad = [AAD_LABEL, &header, binding.context().as_bytes(), &[0]].concat();
    let mut ciphertext = Vec::new();
    let (mut index, mut total, mut delivered) = (0_u64, 0_u64, 0_u64);
    let mut plain_len = None;
    loop {
        let mut head = [0; CHUNK_HEAD_BYTES];
        read_exact(&mut input, &mut head)?;
        let flags = head[0];
        let chunk_len = length(&head[1..5]);
        let sealed_len = length(&head[5..]);
        if chunk_len > ENCRYPTION_CHUNK_BYTES || sealed_len != chunk_len + TAG_BYTES {
            return Err(Refusal::Failed("a chunk of a length no writer makes"));
        }
        ciphertext.resize(sealed_len, 0);
        read_exact(&mut input, &mut ciphertext)?;
        if let Some(last) = aad.last_mut() {
            *last = flags;
        }
        let chunk = cipher
            .decrypt(
                &XNonce::from(crypto::nonce::<V2_NONCE_BYTES>(&prefix, index)),
                Payload {
                    msg: &ciphertext,
                    aad: &aad,
                },
            )
            .map_err(|_| Refusal::Failed("a chunk does not open"))?;
        let last = flags == LAST_CHUNK;
        if chunk.len() != chunk_len || (!last && chunk_len != ENCRYPTION_CHUNK_BYTES) {
            return Err(Refusal::Failed("a chunk of a length no writer makes"));
        }
        total += chunk_len as u64;
        let mut data = chunk.as_slice();
        if plain_len.is_none() {
            let (stated, rest) = data
                .split_first_chunk::<8>()
                .ok_or(Refusal::Failed("no length in front"))?;
            let stated = u64::from_be_bytes(*stated);
            if stated > limit {
                return Err(Refusal::Failed("it holds more than such a file may"));
            }
            data = rest;
            plain_len = Some(stated);
        }
        let len = plain_len.unwrap_or_default();
        let wanted =
            usize::try_from(len - delivered).map_or(data.len(), |left| left.min(data.len()));
        output.write_all(&data[..wanted]).map_err(Refusal::Io)?;
        delivered += wanted as u64;
        if data[wanted..].iter().any(|byte| *byte != 0) {
            return Err(Refusal::Failed("padding that is not zeros"));
        }
        if last {
            break;
        }
        index += 1;
    }
    let len = plain_len.unwrap_or_default();
    if delivered != len || binding.kind.padded(LENGTH_BYTES + len) != Some(total) {
        return Err(Refusal::Failed("a size the format never pads to"));
    }
    if input.read(&mut [0]).map_err(Refusal::Io)? != 0 {
        return Err(Refusal::Failed("data after its last chunk"));
    }
    output.flush().map_err(Refusal::Io)?;
    Ok(len)
}

/// The bytes of a slice whose length the format fixes.
fn array<const N: usize>(bytes: &[u8]) -> [u8; N] {
    bytes.try_into().unwrap_or([0; N])
}

fn length(bytes: &[u8]) -> usize {
    usize::try_from(u32::from_be_bytes(array(bytes))).unwrap_or(usize::MAX)
}

/// `read_exact`, where a file that ends early is cut.
fn read_exact(input: &mut impl Read, buffer: &mut [u8]) -> std::result::Result<(), Refusal> {
    input.read_exact(buffer).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            Refusal::Cut
        } else {
            Refusal::Io(error)
        }
    })
}

/// Reads exactly `left` bytes of `inner`, and fails when it ends first,
/// where a chain would go on with the padding.
struct Exact<R> {
    inner: R,
    left: u64,
}

impl<R: Read> Read for Exact<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 {
            return Ok(0);
        }
        let room = usize::try_from(self.left).map_or(buffer.len(), |left| left.min(buffer.len()));
        let read = self.inner.read(&mut buffer[..room])?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the file shrank while it was sealed",
            ));
        }
        self.left -= read as u64;
        Ok(read)
    }
}

/// Counts and hashes what goes through to the file.
struct Hashing<W> {
    inner: W,
    hash: Sha256,
    bytes: u64,
}

impl<W: Write> Hashing<W> {
    fn new(inner: W) -> Self {
        Self {
            inner,
            hash: Sha256::new(),
            bytes: 0,
        }
    }

    fn sealed(self) -> Sealed {
        Sealed {
            bytes: self.bytes,
            sha256: crate::hex::encode(&self.hash.finalize()),
        }
    }
}

impl<W: Write> Write for Hashing<W> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(buffer)?;
        self.hash.update(&buffer[..written]);
        self.bytes += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(generation: u32, check: u8) -> SealKey {
        SealKey {
            generation,
            check: [check; KEY_CHECK_BYTES],
            key: Zeroizing::new([7; BACKUP_KEY_BYTES]),
        }
    }

    fn at(kind: Kind) -> Binding<'static> {
        Binding {
            kind,
            folder: "5f0c9a7e2b1d4c8a9e6f3b2d1c0a9f8e",
            tag: "1f9a6c0e5b7d2a4c8e3f6b1d9a0c7e25",
            name: "a8d3.body",
        }
    }

    fn sealed(plain: &[u8], kind: Kind) -> Vec<u8> {
        let mut out = Vec::new();
        seal(plain, plain.len() as u64, &mut out, &key(1, 1), &at(kind)).unwrap();
        out
    }

    fn opened(file: &[u8], binding: &Binding) -> std::result::Result<Vec<u8>, Refusal> {
        let mut out = Vec::new();
        open(file, &mut out, &[key(2, 1), key(1, 1)], binding, u64::MAX)?;
        Ok(out)
    }

    fn fails(file: &[u8], binding: &Binding) -> bool {
        matches!(opened(file, binding), Err(Refusal::Failed(_)))
    }

    // Folders written today must open with every later version.
    #[test]
    fn sealed_format_bytes_fixed() {
        let fixed = |plain: &[u8], kind| {
            let mut out = Vec::new();
            let written = seal_with(
                plain,
                plain.len() as u64,
                &mut out,
                &key(1, 1),
                &at(kind),
                [9; PREFIX_BYTES],
            );
            assert_eq!(
                written.unwrap(),
                Sealed {
                    bytes: out.len() as u64,
                    sha256: crate::hex::encode(&Sha256::digest(&out))
                }
            );
            out
        };
        assert_eq!(
            crate::hex::encode(&fixed(b"vaultime", Kind::Body)),
            "565453594e43310a00000001010101010101010101010101010101010909090909090909090909090909090901000000100000002068dc67747532c2d955f0778a71b8586f5e5c78ac3b78322ce709499f099f9909"
        );
        let head = fixed(b"{}", Kind::Head);
        assert_eq!(
            head.len() as u64,
            HEADER_BYTES as u64 + 9 + SYNC_HEAD_MIN_BYTES + TAG_BYTES as u64
        );
        assert_eq!(
            crate::hex::encode(&Sha256::digest(&head)),
            "b522ec96b2a6a410b3e8cfc91baa5bdfcce5a6fb710e1d435479b47e4c8c36ce"
        );
    }

    #[test]
    fn any_length_round_trips() {
        for len in [
            0,
            1,
            ENCRYPTION_CHUNK_BYTES - 8,
            ENCRYPTION_CHUNK_BYTES,
            2 * ENCRYPTION_CHUNK_BYTES + 17,
        ] {
            let plain: Vec<u8> = (0..len).map(|index| (index % 251) as u8).collect();
            for kind in [Kind::Head, Kind::Body, Kind::Pack] {
                assert_eq!(
                    opened(&sealed(&plain, kind), &at(kind)).unwrap(),
                    plain,
                    "{kind:?} {len}"
                );
            }
        }
        // Heads are as long until they pass the floor.
        assert_eq!(
            sealed(b"{}", Kind::Head).len(),
            sealed(&[b' '; 900], Kind::Head).len()
        );
    }

    #[test]
    fn padme_keeps_top_bits() {
        assert_eq!(
            (padme(0), padme(16), padme(17)),
            (Some(0), Some(16), Some(18))
        );
        assert_eq!(padme(64 * 1024 + 1), Some(64 * 1024 + 2048));
        for len in [100_u64, 65_537, 1_000_003, 16_500_000, 49_300_000] {
            let padded = padme(len).unwrap();
            assert_eq!(padme(padded), Some(padded), "a padded size pads to itself");
            assert!(
                padded >= len && (len < 64 * 1024 || (padded - len) * 1000 < len * 32),
                "{len}"
            );
        }
        assert_eq!(padme(u64::MAX), None);
        assert_eq!(
            Kind::Head.padded(SYNC_HEAD_MIN_BYTES + 1),
            Some(2 * SYNC_HEAD_MIN_BYTES)
        );
    }

    #[test]
    fn changed_header_refused() {
        let file = sealed(b"the database", Kind::Body);
        // The nonce prefix, as the generation and the check pick the key.
        for place in HEADER_BYTES - PREFIX_BYTES..HEADER_BYTES {
            let mut changed = file.clone();
            changed[place] ^= 1;
            assert!(fails(&changed, &at(Kind::Body)), "header byte {place}");
        }
        for other in [
            Binding {
                kind: Kind::Pack,
                ..at(Kind::Body)
            },
            Binding {
                folder: "another folder",
                ..at(Kind::Body)
            },
            Binding {
                tag: "another pc",
                ..at(Kind::Body)
            },
            Binding {
                name: "b9e4.body",
                ..at(Kind::Body)
            },
        ] {
            assert!(fails(&file, &other), "{}", other.context());
        }
        let mut flagged = file.clone();
        flagged[HEADER_BYTES] ^= LAST_CHUNK;
        assert!(fails(&flagged, &at(Kind::Body)));
    }

    #[test]
    fn cut_at_chunk_reads_cut() {
        let file = sealed(&vec![5_u8; 2 * ENCRYPTION_CHUNK_BYTES + 100], Kind::Pack);
        let chunk = CHUNK_HEAD_BYTES + ENCRYPTION_CHUNK_BYTES + TAG_BYTES;
        let mut cuts = vec![0, 3, HEADER_BYTES, HEADER_BYTES + 4, file.len() - 1];
        for boundary in 1..=2 {
            let at = HEADER_BYTES + boundary * chunk;
            cuts.extend([at - 1, at, at + 1, at + CHUNK_HEAD_BYTES]);
        }
        for cut in cuts {
            assert!(
                matches!(opened(&file[..cut], &at(Kind::Pack)), Err(Refusal::Cut)),
                "cut at {cut}"
            );
        }
        // Cut after a chunk that then says it is the last fails instead.
        let mut marked = file[..HEADER_BYTES + chunk].to_vec();
        marked[HEADER_BYTES] = LAST_CHUNK;
        assert!(fails(&marked, &at(Kind::Pack)));
    }

    #[test]
    fn flipped_byte_fails() {
        let file = sealed(&vec![5_u8; ENCRYPTION_CHUNK_BYTES + 100], Kind::Body);
        for place in [
            HEADER_BYTES + CHUNK_HEAD_BYTES,
            HEADER_BYTES + 300,
            file.len() - 1,
        ] {
            let mut flipped = file.clone();
            flipped[place] ^= 0x40;
            assert!(fails(&flipped, &at(Kind::Body)), "byte {place}");
        }
        let mut longer = file.clone();
        longer.push(0);
        assert!(fails(&longer, &at(Kind::Body)));
        assert!(fails(
            b"SQLite format 3\0 and then a database of some length",
            &at(Kind::Body)
        ));
    }

    #[test]
    fn other_key_or_version_named() {
        let file = sealed(b"the database", Kind::Body);
        let mut out = Vec::new();
        let missing = open(
            file.as_slice(),
            &mut out,
            &[key(1, 2)],
            &at(Kind::Body),
            u64::MAX,
        );
        assert!(
            matches!(missing, Err(Refusal::NoKey { generation: 1 })),
            "{missing:?}"
        );
        assert_eq!(key_named(file.as_slice()).unwrap().0, 1);
        // The right check with another key fails like any forgery.
        let forged = SealKey {
            key: Zeroizing::new([8; BACKUP_KEY_BYTES]),
            ..key(1, 1)
        };
        assert!(matches!(
            open(
                file.as_slice(),
                &mut out,
                &[forged],
                &at(Kind::Body),
                u64::MAX
            ),
            Err(Refusal::Failed(_))
        ));
        let mut newer = file.clone();
        newer[6] = b'2';
        assert!(matches!(
            opened(&newer, &at(Kind::Body)),
            Err(Refusal::Newer)
        ));
    }

    #[test]
    fn oversized_file_refused() {
        let file = sealed(&[3; 4096], Kind::Body);
        let mut out = Vec::new();
        let refused = open(
            file.as_slice(),
            &mut out,
            &[key(1, 1)],
            &at(Kind::Body),
            4095,
        );
        assert!(matches!(refused, Err(Refusal::Failed(_))) && out.is_empty());
        // A plain that is shorter or longer than it said is refused.
        assert!(seal(&[1_u8; 10][..], 11, &mut out, &key(1, 1), &at(Kind::Body)).is_err());
        assert!(seal(&[1_u8; 10][..], 9, &mut out, &key(1, 1), &at(Kind::Body)).is_err());
    }
}
