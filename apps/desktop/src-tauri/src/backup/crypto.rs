// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Encryption of cloud backups. Files are encrypted chunk by chunk from file to
//! file, so a backup of any size needs only a few chunks of memory.
//!
//! Version 2 uses XChaCha20-Poly1305. Every file gets a random 16 byte nonce
//! prefix and the rest of the nonce counts its chunks, so the thousands of
//! artwork files of an account never share a nonce. Every chunk is bound to
//! whether it is the last one, so a file cut short does not decrypt.
//!
//! Version 3 works the same with a key made from the account key, and binds
//! every chunk to what the file is: a backup to its account, its PC and the
//! newest ledger entry it holds, artwork to its account and id. A server that
//! hands out a file as something else gets it refused.
//!
//! Version 4 is version 3 with the content padded: it starts with its length
//! and ends in zeros up to the size `padding::padme` gives, so the size of a
//! file tells the server only the top bits of what it holds.

use std::fs::File;
use std::io::{self as stdio, BufReader, BufWriter, Cursor, Read, Write};
use std::path::Path;

use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use hmac::{Hmac, Mac};
use sha2::Sha256;

use super::padding::padme;
use crate::constants::{
    BACKUP_KEY_BYTES, ENCRYPTION_CHUNK_BYTES, HASH_BUFFER_BYTES, KEY_CHECK_BYTES, SEALED_NAME_BYTES,
};
use crate::error::{Result, VaultimeError};

/// Name of the scheme of 0.7 in backup metadata.
pub const SCHEME: &str = "xchacha20poly1305-chunked-v2";
/// Name of the scheme of backups bound to what they are and padded.
pub const SCHEME_PADDED: &str = "xchacha20poly1305-chunked-v4";

const MAGIC_V2: &[u8; 8] = b"VTENC02\n";
const MAGIC_V3: &[u8; 8] = b"VTENC03\n";
const MAGIC_V4: &[u8; 8] = b"VTENC04\n";
const AAD_V2: &[u8] = b"vaultime-cloud-backup-v2";
const AAD_V3: &[u8] = b"vaultime-cloud-backup-v3\n";
const AAD_V4: &[u8] = b"vaultime-cloud-backup-v4\n";
/// The length in front of the content of a padded file.
const LENGTH_BYTES: u64 = 8;
pub(super) const TAG_BYTES: usize = 16;
/// The flags and the two lengths in front of every chunk.
const CHUNK_HEADER_BYTES: usize = 1 + 4 + 4;
const CHUNK_INDEX_BYTES: usize = 8;
pub(super) const V2_NONCE_BYTES: usize = 24;
const V2_NONCE_PREFIX_BYTES: usize = V2_NONCE_BYTES - CHUNK_INDEX_BYTES;
pub(super) const LAST_CHUNK: u8 = 1;
/// Derives the key that names artwork from the backup key.
const ARTWORK_ID_LABEL: &[u8] = b"vaultime artwork id v1";
const KEY_CHECK_LABEL: &[u8] = b"vaultime key check v1";
const SEALED_TEXT_AAD: &[u8] = b"vaultime sealed text v1";
const SEALED_SUMMARY_AAD: &[u8] = b"vaultime backup summary v1\n";

/// Encrypts `input_path` into `output_path` with the scheme of 0.7.
#[cfg(test)]
pub fn encrypt_file(
    input_path: &Path,
    output_path: &Path,
    key: &[u8; BACKUP_KEY_BYTES],
) -> Result<()> {
    let mut input = BufReader::new(File::open(input_path).map_err(io)?);
    encrypt(&mut input, output_path, key, *MAGIC_V2, AAD_V2)
}

/// Encrypts `input_path` into `output_path` padded and bound to `context`,
/// which names what the file is, see `backup_context` and
/// `artwork_context`.
pub fn encrypt_padded(
    input_path: &Path,
    output_path: &Path,
    key: &[u8; BACKUP_KEY_BYTES],
    context: &str,
) -> Result<()> {
    let file = File::open(input_path).map_err(io)?;
    let len = file.metadata().map_err(io)?.len();
    let padded = LENGTH_BYTES
        .checked_add(len)
        .and_then(padme)
        .ok_or_else(|| VaultimeError::Backup("the file is too large to pad".into()))?;
    let mut input = Cursor::new(len.to_be_bytes())
        .chain(BufReader::new(file).take(len))
        .chain(stdio::repeat(0).take(padded - LENGTH_BYTES - len));
    let aad = [AAD_V4, context.as_bytes()].concat();
    encrypt(&mut input, output_path, key, *MAGIC_V4, &aad)
}

/// The bound scheme without padding, which `open_file` still reads.
#[cfg(test)]
pub(crate) fn encrypt_bound(
    input_path: &Path,
    output_path: &Path,
    key: &[u8; BACKUP_KEY_BYTES],
    context: &str,
) -> Result<()> {
    let mut input = BufReader::new(File::open(input_path).map_err(io)?);
    let aad = [AAD_V3, context.as_bytes()].concat();
    encrypt(&mut input, output_path, key, *MAGIC_V3, &aad)
}

/// The most bytes a file of `plain_len` bytes takes sealed by any scheme
/// `open_file` reads, which caps its download. None past what a file can
/// hold.
pub fn sealed_len_at_most(plain_len: u64) -> Option<u64> {
    let content = LENGTH_BYTES.checked_add(plain_len).and_then(padme)?;
    let chunk_bytes = u64::try_from(ENCRYPTION_CHUNK_BYTES).ok()?;
    let chunks = content.div_ceil(chunk_bytes).max(1);
    let per_chunk = u64::try_from(CHUNK_HEADER_BYTES + TAG_BYTES).ok()?;
    let header = u64::try_from(MAGIC_V2.len() + V2_NONCE_PREFIX_BYTES).ok()?;
    chunks
        .checked_mul(per_chunk)?
        .checked_add(header)?
        .checked_add(content)
}

/// What a backup file is bound to: its account, its PC and the newest entry
/// of the PC's ledger it holds.
pub fn backup_context(account: &str, pc: &str, (sequence, hash): (i64, &str)) -> String {
    format!("backup\n{account}\n{pc}\n{sequence}:{hash}")
}

/// What an artwork file is bound to: its account and its id.
pub fn artwork_context(account: &str, blob_id: &str) -> String {
    format!("artwork\n{account}\n{blob_id}")
}

/// What opens a file: the key and what the file is bound to, and the key of
/// 0.7 for files made before the account moved to 0.8.
pub struct Opener<'a> {
    pub key: &'a [u8; BACKUP_KEY_BYTES],
    pub context: &'a str,
    /// What a file sealed before devices went by tags is bound to, its PC
    /// named by id, where that differs from `context`.
    pub before_tags: Option<&'a str>,
    pub legacy: Option<&'a [u8; BACKUP_KEY_BYTES]>,
}

fn encrypt(
    input: &mut impl Read,
    output_path: &Path,
    key: &[u8; BACKUP_KEY_BYTES],
    magic: [u8; 8],
    aad_prefix: &[u8],
) -> Result<()> {
    let cipher = XChaCha20Poly1305::new(key.into());
    let mut output = BufWriter::new(File::create(output_path).map_err(io)?);
    let mut prefix = [0_u8; V2_NONCE_PREFIX_BYTES];
    getrandom::fill(&mut prefix)
        .map_err(|error| VaultimeError::Backup(format!("no randomness for encryption: {error}")))?;
    output.write_all(&magic).map_err(io)?;
    output.write_all(&prefix).map_err(io)?;

    let mut current = vec![0_u8; ENCRYPTION_CHUNK_BYTES];
    let mut next = vec![0_u8; ENCRYPTION_CHUNK_BYTES];
    let mut current_len = read_full(input, &mut current)?;
    let mut index = 0_u64;
    loop {
        // A short chunk is the end of the file, a full one may be followed by more.
        let next_len = if current_len < ENCRYPTION_CHUNK_BYTES {
            0
        } else {
            read_full(input, &mut next)?
        };
        let flags = if next_len == 0 { LAST_CHUNK } else { 0 };
        let ciphertext = cipher
            .encrypt(
                &XNonce::from(nonce::<V2_NONCE_BYTES>(&prefix, index)),
                Payload {
                    msg: &current[..current_len],
                    aad: &aad(aad_prefix, flags),
                },
            )
            .map_err(|error| VaultimeError::Backup(format!("failed to encrypt: {error}")))?;
        write_chunk(&mut output, flags, current_len, &ciphertext)?;
        if flags == LAST_CHUNK {
            break;
        }
        std::mem::swap(&mut current, &mut next);
        current_len = next_len;
        index += 1;
    }
    output.flush().map_err(io)
}

/// Decrypts a file of the scheme of 0.7 into `output_path`.
#[cfg(test)]
pub fn decrypt_file(
    input_path: &Path,
    output_path: &Path,
    key: &[u8; BACKUP_KEY_BYTES],
) -> Result<()> {
    let opener = Opener {
        key,
        context: "",
        before_tags: None,
        legacy: Some(key),
    };
    open_file(input_path, output_path, &opener)
}

/// Decrypts a file of any scheme into `output_path`: one made before the
/// move to 0.8 with the key of 0.7, a bound one only as what `opener` says
/// it is, and a padded one only with the padding its scheme gives.
pub fn open_file(input_path: &Path, output_path: &Path, opener: &Opener) -> Result<()> {
    let input = File::open(input_path).map_err(io)?;
    let output = BufWriter::new(File::create(output_path).map_err(io)?);
    open_into(input, output, opener)
}

/// `open_file` from `input` into `output`.
pub fn open_into(input: impl Read, output: impl Write, opener: &Opener) -> Result<()> {
    let mut input = BufReader::new(input);
    let mut magic = [0_u8; MAGIC_V2.len()];
    input.read_exact(&mut magic).map_err(io)?;
    if &magic == MAGIC_V4 {
        let aad_prefix = [AAD_V4, opener.context.as_bytes()].concat();
        let mut unpadded = Unpad::new(output);
        open_chunks(&mut input, &mut unpadded, opener.key, &aad_prefix)?;
        return unpadded.finish();
    }

    let (key, aad_prefix) = if &magic == MAGIC_V2 {
        let legacy = opener.legacy.ok_or_else(|| {
            VaultimeError::Backup(
                "the backup was made with a passphrase this account no longer has".into(),
            )
        })?;
        (legacy, AAD_V2.to_vec())
    } else if &magic == MAGIC_V3 {
        let context = opener.before_tags.unwrap_or(opener.context);
        (opener.key, [AAD_V3, context.as_bytes()].concat())
    } else {
        return Err(VaultimeError::Backup(
            "the backup has an unknown encryption header".into(),
        ));
    };
    let mut output = output;
    open_chunks(&mut input, &mut output, key, &aad_prefix)
}

/// Decrypts the nonce prefix and chunks that follow a file's magic.
fn open_chunks(
    input: &mut impl Read,
    output: &mut impl Write,
    key: &[u8; BACKUP_KEY_BYTES],
    aad_prefix: &[u8],
) -> Result<()> {
    let cipher = XChaCha20Poly1305::new(key.into());
    let mut prefix = [0_u8; V2_NONCE_PREFIX_BYTES];
    input.read_exact(&mut prefix).map_err(io)?;
    decrypt_chunks(input, output, |index, flags, ciphertext| {
        cipher.decrypt(
            &XNonce::from(nonce::<V2_NONCE_BYTES>(&prefix, index)),
            Payload {
                msg: ciphertext,
                aad: &aad(aad_prefix, flags),
            },
        )
    })
}

/// Writes the content of a padded file and checks what goes around it: the
/// length in front, zeros after, and a size its scheme pads to.
struct Unpad<W> {
    inner: W,
    head: [u8; 8],
    head_len: usize,
    len: Option<u64>,
    written: u64,
    total: u64,
    stray: bool,
}

impl<W: Write> Unpad<W> {
    fn new(inner: W) -> Self {
        Self {
            inner,
            head: [0; 8],
            head_len: 0,
            len: None,
            written: 0,
            total: 0,
            stray: false,
        }
    }

    fn finish(mut self) -> Result<()> {
        let fits = self.len.is_some_and(|len| {
            self.written == len && LENGTH_BYTES.checked_add(len).and_then(padme) == Some(self.total)
        });
        if !fits || self.stray {
            return Err(VaultimeError::Backup(
                "the backup is padded in a way its scheme never pads".into(),
            ));
        }
        self.inner.flush().map_err(io)
    }
}

impl<W: Write> Write for Unpad<W> {
    fn write(&mut self, buf: &[u8]) -> stdio::Result<usize> {
        self.total = self
            .total
            .saturating_add(u64::try_from(buf.len()).unwrap_or(u64::MAX));
        let mut rest = buf;
        if self.len.is_none() {
            let take = (self.head.len() - self.head_len).min(rest.len());
            self.head[self.head_len..self.head_len + take].copy_from_slice(&rest[..take]);
            self.head_len += take;
            rest = &rest[take..];
            if self.head_len == self.head.len() {
                self.len = Some(u64::from_be_bytes(self.head));
            }
        }
        if let Some(len) = self.len {
            let left = usize::try_from(len - self.written).unwrap_or(usize::MAX);
            let take = left.min(rest.len());
            self.inner.write_all(&rest[..take])?;
            self.written += u64::try_from(take).unwrap_or(u64::MAX);
            self.stray |= rest[take..].iter().any(|byte| *byte != 0);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> stdio::Result<()> {
        self.inner.flush()
    }
}

/// Names artwork by its content, keyed with the backup key. The same image
/// always gets the same id, so it is stored once, and without the key an id
/// tells nothing about the image.
#[derive(Clone)]
pub struct ArtworkNamer {
    mac: Hmac<Sha256>,
}

impl ArtworkNamer {
    pub fn new(key: &[u8; BACKUP_KEY_BYTES]) -> Result<Self> {
        let mut derive = new_mac(key)?;
        derive.update(ARTWORK_ID_LABEL);
        Ok(Self {
            // Read in place, as the output wipes itself once it drops.
            mac: new_mac(derive.finalize().as_bytes())?,
        })
    }

    /// Names artwork with a key made for nothing else, like the artwork key
    /// of an account.
    pub fn with_key(key: &[u8; BACKUP_KEY_BYTES]) -> Result<Self> {
        Ok(Self { mac: new_mac(key)? })
    }

    pub fn id(&self, path: &Path) -> Result<String> {
        let [id] = name_file(path, [&self.mac])?;
        Ok(id)
    }

    /// The names this and `other` give the file at `path`, read once.
    pub fn ids_with(&self, other: &Self, path: &Path) -> Result<[String; 2]> {
        name_file(path, [&self.mac, &other.mac])
    }
}

/// The names each of `macs` gives the content of the file at `path`.
fn name_file<const N: usize>(path: &Path, macs: [&Hmac<Sha256>; N]) -> Result<[String; N]> {
    let mut file = File::open(path).map_err(io)?;
    let mut macs = macs.map(Clone::clone);
    let mut buffer = vec![0_u8; HASH_BUFFER_BYTES];
    loop {
        let read = file.read(&mut buffer).map_err(io)?;
        if read == 0 {
            break;
        }
        for mac in &mut macs {
            mac.update(&buffer[..read]);
        }
    }
    Ok(macs.map(|mac| crate::hex::encode(&mac.finalize().into_bytes())))
}

/// A short value that tells whether two backup keys are the same, stored with
/// every cloud backup. Without the key it reveals nothing about it.
pub fn key_check(key: &[u8; BACKUP_KEY_BYTES]) -> Result<String> {
    let mut mac = new_mac(key)?;
    mac.update(KEY_CHECK_LABEL);
    Ok(crate::hex::encode(
        &mac.finalize().into_bytes()[..KEY_CHECK_BYTES],
    ))
}

/// A short text sealed with the backup key, like a PC's name in the
/// metadata the server stores readable: a random nonce and the ciphertext,
/// as hex.
pub fn seal_text(text: &str, key: &[u8; BACKUP_KEY_BYTES]) -> Result<String> {
    seal_with(text, key, SEALED_TEXT_AAD)
}

/// The summary of a backup, sealed like a text and bound to the checksum of
/// its archive, so a server cannot hand it out with another backup.
pub fn seal_summary(json: &str, key: &[u8; BACKUP_KEY_BYTES], checksum: &str) -> Result<String> {
    seal_with(
        json,
        key,
        &[SEALED_SUMMARY_AAD, checksum.as_bytes()].concat(),
    )
}

/// The summary `seal_summary` sealed for the backup of `checksum`.
pub fn open_summary(sealed: &str, key: &[u8; BACKUP_KEY_BYTES], checksum: &str) -> Option<String> {
    open_with(
        sealed,
        key,
        &[SEALED_SUMMARY_AAD, checksum.as_bytes()].concat(),
    )
}

fn seal_with(text: &str, key: &[u8; BACKUP_KEY_BYTES], aad: &[u8]) -> Result<String> {
    let cipher = XChaCha20Poly1305::new(key.into());
    let mut nonce = [0_u8; V2_NONCE_BYTES];
    getrandom::fill(&mut nonce)
        .map_err(|error| VaultimeError::Backup(format!("no randomness for encryption: {error}")))?;
    let sealed = cipher
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: text.as_bytes(),
                aad,
            },
        )
        .map_err(|error| VaultimeError::Backup(format!("failed to encrypt: {error}")))?;
    Ok(crate::hex::encode(&[&nonce[..], &sealed].concat()))
}

/// Seals a PC name, cleaned like a rename and padded with spaces to
/// `SEALED_NAME_BYTES`, so the server cannot tell names apart by their
/// length and every one fits its cap, also one a backup brought.
pub fn seal_pc_name(name: &str, key: &[u8; BACKUP_KEY_BYTES]) -> Result<String> {
    let name = crate::db::repo::devices::clean_name(name);
    let padding = " ".repeat(SEALED_NAME_BYTES.saturating_sub(name.len()));
    seal_text(&format!("{name}{padding}"), key)
}

/// A PC name `seal_pc_name` sealed, or one sealed without padding before,
/// cleaned like a rename. None where `key` does not open it or nothing of it
/// is left.
pub fn open_pc_name(sealed: &str, key: &[u8; BACKUP_KEY_BYTES]) -> Option<String> {
    let name = crate::db::repo::devices::clean_name(&open_text(sealed, key)?);
    (!name.is_empty()).then_some(name)
}

/// The text `seal_text` sealed. `None` with another key or when it was changed.
pub fn open_text(sealed: &str, key: &[u8; BACKUP_KEY_BYTES]) -> Option<String> {
    open_with(sealed, key, SEALED_TEXT_AAD)
}

fn open_with(sealed: &str, key: &[u8; BACKUP_KEY_BYTES], aad: &[u8]) -> Option<String> {
    let bytes = crate::hex::decode(sealed)?;
    let (nonce, ciphertext) = bytes.split_at_checked(V2_NONCE_BYTES)?;
    let nonce: [u8; V2_NONCE_BYTES] = nonce.try_into().ok()?;
    let text = XChaCha20Poly1305::new(key.into())
        .decrypt(
            &XNonce::from(nonce),
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .ok()?;
    String::from_utf8(text).ok()
}

fn new_mac(key: &[u8]) -> Result<Hmac<Sha256>> {
    <Hmac<Sha256> as hmac::KeyInit>::new_from_slice(key)
        .map_err(|error| VaultimeError::Backup(format!("invalid artwork key: {error}")))
}

fn decrypt_chunks(
    input: &mut impl Read,
    output: &mut impl Write,
    open: impl Fn(u64, u8, &[u8]) -> std::result::Result<Vec<u8>, chacha20poly1305::Error>,
) -> Result<()> {
    let mut ciphertext = Vec::new();
    let mut index = 0_u64;
    loop {
        let mut flags = [0_u8; 1];
        input.read_exact(&mut flags).map_err(io)?;
        let plaintext_len = read_len(input)?;
        let ciphertext_len = read_len(input)?;
        // The limit keeps a damaged header from asking for any amount of memory.
        if plaintext_len > ENCRYPTION_CHUNK_BYTES
            || ciphertext_len > ENCRYPTION_CHUNK_BYTES + TAG_BYTES
        {
            return Err(VaultimeError::Backup(
                "the backup has an oversized chunk".into(),
            ));
        }
        ciphertext.resize(ciphertext_len, 0);
        input.read_exact(&mut ciphertext).map_err(io)?;

        let plaintext = open(index, flags[0], &ciphertext).map_err(|_| {
            VaultimeError::Backup(
                "the backup does not decrypt, it is damaged or was sealed with another key".into(),
            )
        })?;
        if plaintext.len() != plaintext_len {
            return Err(VaultimeError::Backup(
                "a decrypted backup chunk has the wrong length".into(),
            ));
        }
        output.write_all(&plaintext).map_err(io)?;

        if flags[0] & LAST_CHUNK == LAST_CHUNK {
            break;
        }
        index += 1;
    }

    if input.read(&mut [0_u8; 1]).map_err(io)? != 0 {
        return Err(VaultimeError::Backup(
            "the backup has data after its last chunk".into(),
        ));
    }
    output.flush().map_err(io)
}

pub(super) fn nonce<const N: usize>(prefix: &[u8], index: u64) -> [u8; N] {
    let mut nonce = [0_u8; N];
    let split = N - CHUNK_INDEX_BYTES;
    nonce[..split].copy_from_slice(&prefix[..split]);
    nonce[split..].copy_from_slice(&index.to_be_bytes());
    nonce
}

fn aad(prefix: &[u8], flags: u8) -> Vec<u8> {
    let mut aad = prefix.to_vec();
    aad.push(flags);
    aad
}

pub(super) fn write_chunk(
    output: &mut impl Write,
    flags: u8,
    plaintext_len: usize,
    ciphertext: &[u8],
) -> Result<()> {
    let len = |value: usize| {
        u32::try_from(value)
            .map_err(|_| VaultimeError::Backup("backup chunk length overflow".into()))
    };
    output.write_all(&[flags]).map_err(io)?;
    output
        .write_all(&len(plaintext_len)?.to_be_bytes())
        .map_err(io)?;
    output
        .write_all(&len(ciphertext.len())?.to_be_bytes())
        .map_err(io)?;
    output.write_all(ciphertext).map_err(io)
}

fn read_len(input: &mut impl Read) -> Result<usize> {
    let mut bytes = [0_u8; 4];
    input.read_exact(&mut bytes).map_err(io)?;
    usize::try_from(u32::from_be_bytes(bytes))
        .map_err(|_| VaultimeError::Backup("backup chunk length overflow".into()))
}

/// Fills `buffer` unless the input ends first. Returns the bytes read.
fn read_full(input: &mut impl Read, buffer: &mut [u8]) -> Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        let read = input.read(&mut buffer[filled..]).map_err(io)?;
        if read == 0 {
            break;
        }
        filled += read;
    }
    Ok(filled)
}

fn io(error: std::io::Error) -> VaultimeError {
    VaultimeError::Backup(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const KEY: [u8; BACKUP_KEY_BYTES] = [7_u8; BACKUP_KEY_BYTES];

    fn scratch() -> crate::test_support::Scratch {
        let dir = crate::test_support::scratch("crypto");
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn round_trip(dir: &Path, bytes: &[u8]) -> Result<Vec<u8>> {
        let (plain, sealed, opened) = (dir.join("plain"), dir.join("sealed"), dir.join("opened"));
        fs::write(&plain, bytes).unwrap();
        encrypt_file(&plain, &sealed, &KEY)?;
        decrypt_file(&sealed, &opened, &KEY)?;
        Ok(fs::read(opened).unwrap())
    }

    #[test]
    fn sealed_text_needs_its_key() {
        let key = [7_u8; BACKUP_KEY_BYTES];
        let sealed = seal_text("Laptop", &key).unwrap();
        assert_ne!(
            sealed,
            seal_text("Laptop", &key).unwrap(),
            "every seal has its own nonce"
        );
        assert!(!sealed.contains("Laptop"));
        assert_eq!(open_text(&sealed, &key).as_deref(), Some("Laptop"));
        assert_eq!(open_text(&sealed, &[8_u8; BACKUP_KEY_BYTES]), None);
        let mut changed = sealed.clone();
        let last = changed.pop().unwrap();
        changed.push(if last == '0' { '1' } else { '0' });
        assert_eq!(open_text(&changed, &key), None);
        assert_eq!(open_text("not hex", &key), None);
        assert_eq!(open_text("00", &key), None);
    }

    #[test]
    fn summary_opens_with_its_backup() {
        let sealed = seal_summary("{}", &KEY, "sum-1").unwrap();
        assert_eq!(open_summary(&sealed, &KEY, "sum-1").as_deref(), Some("{}"));
        assert_eq!(open_summary(&sealed, &KEY, "sum-2"), None);
        assert_eq!(open_text(&sealed, &KEY), None);
        assert_eq!(open_summary(&sealed, &[8; BACKUP_KEY_BYTES], "sum-1"), None);
    }

    #[test]
    fn any_file_length_round_trips() {
        let dir = scratch();
        for len in [
            0,
            1,
            ENCRYPTION_CHUNK_BYTES,
            ENCRYPTION_CHUNK_BYTES * 2 + 17,
        ] {
            let bytes: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            assert_eq!(round_trip(&dir, &bytes).unwrap(), bytes, "length {len}");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn hash_states_wipe_on_drop() {
        use hmac::digest::block_api::CoreProxy;
        fn wiped<T: zeroize::ZeroizeOnDrop>() {}
        // An HMAC state holds the cores of hashes that took in its key.
        wiped::<<Sha256 as CoreProxy>::Core>();
        wiped::<Sha256>();
        wiped::<hmac::digest::CtOutput<Hmac<Sha256>>>();
    }

    #[test]
    fn sealed_size_within_cap() {
        let dir = scratch();
        let (plain, sealed) = (dir.join("plain"), dir.join("sealed"));
        let sealed_len = || fs::metadata(&sealed).unwrap().len();
        for len in [
            0,
            1,
            4,
            100,
            ENCRYPTION_CHUNK_BYTES - 8,
            ENCRYPTION_CHUNK_BYTES * 2 + 17,
        ] {
            fs::write(&plain, vec![3_u8; len]).unwrap();
            let cap = sealed_len_at_most(len as u64).unwrap();
            encrypt_padded(&plain, &sealed, &KEY, "c").unwrap();
            assert_eq!(sealed_len(), cap, "padded, length {len}");
            encrypt_bound(&plain, &sealed, &KEY, "c").unwrap();
            assert!(sealed_len() <= cap, "bound, length {len}");
            encrypt_file(&plain, &sealed, &KEY).unwrap();
            assert!(sealed_len() <= cap, "of 0.7, length {len}");
        }
        assert_eq!(sealed_len_at_most(u64::MAX - 4), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn file_cut_after_chunk_fails() {
        let dir = scratch();
        let (plain, sealed, opened) = (dir.join("plain"), dir.join("sealed"), dir.join("opened"));
        fs::write(&plain, vec![1_u8; ENCRYPTION_CHUNK_BYTES * 2]).unwrap();
        encrypt_file(&plain, &sealed, &KEY).unwrap();

        // Keep the first chunk and mark it as the last one.
        let mut bytes = fs::read(&sealed).unwrap();
        let header = MAGIC_V2.len() + V2_NONCE_PREFIX_BYTES;
        bytes.truncate(header + 1 + 8 + ENCRYPTION_CHUNK_BYTES + TAG_BYTES);
        bytes[header] = LAST_CHUNK;
        fs::write(&sealed, &bytes).unwrap();
        assert!(decrypt_file(&sealed, &opened, &KEY).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tampering_and_wrong_keys_fail() {
        let dir = scratch();
        let (plain, sealed, opened) = (dir.join("plain"), dir.join("sealed"), dir.join("opened"));
        fs::write(&plain, b"vaultime backup").unwrap();
        encrypt_file(&plain, &sealed, &KEY).unwrap();
        assert!(decrypt_file(&sealed, &opened, &[8_u8; BACKUP_KEY_BYTES]).is_err());

        let mut bytes = fs::read(&sealed).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        fs::write(&sealed, &bytes).unwrap();
        assert!(decrypt_file(&sealed, &opened, &KEY).is_err());

        bytes[last] ^= 1;
        bytes.push(0);
        fs::write(&sealed, &bytes).unwrap();
        assert!(
            decrypt_file(&sealed, &opened, &KEY).is_err(),
            "trailing data"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn every_file_gets_own_nonce() {
        let dir = scratch();
        let plain = dir.join("plain");
        fs::write(&plain, b"same content").unwrap();
        encrypt_file(&plain, &dir.join("a"), &KEY).unwrap();
        encrypt_file(&plain, &dir.join("b"), &KEY).unwrap();
        assert_ne!(
            fs::read(dir.join("a")).unwrap(),
            fs::read(dir.join("b")).unwrap()
        );
        fs::remove_dir_all(dir).unwrap();
    }

    // Existing cloud backups must stay decryptable across crate upgrades.
    #[test]
    fn chunk_output_is_stable() {
        let v2 = XChaCha20Poly1305::new((&KEY).into())
            .encrypt(
                &XNonce::from(nonce::<V2_NONCE_BYTES>(&[9; V2_NONCE_PREFIX_BYTES], 3)),
                Payload {
                    msg: b"vaultime",
                    aad: &aad(AAD_V2, LAST_CHUNK),
                },
            )
            .unwrap();
        assert_eq!(
            crate::hex::encode(&v2),
            "ed24a28318f282075b0d7e57953b01d9ea4b00ea56635d2b"
        );
    }

    #[test]
    fn bound_file_needs_its_context() {
        // It opens only as the account, PC and key it was bound to.
        let dir = scratch();
        let (plain, sealed, opened) = (dir.join("plain"), dir.join("sealed"), dir.join("opened"));
        fs::write(&plain, vec![3_u8; ENCRYPTION_CHUNK_BYTES + 5]).unwrap();
        let context = backup_context("account-1", "desk", (12, "ab"));
        encrypt_bound(&plain, &sealed, &KEY, &context).unwrap();
        let open = |context: &str, key: &[u8; BACKUP_KEY_BYTES]| {
            open_file(
                &sealed,
                &opened,
                &Opener {
                    key,
                    context,
                    before_tags: None,
                    legacy: Some(&KEY),
                },
            )
        };
        open(&context, &KEY).unwrap();
        assert_eq!(fs::read(&opened).unwrap(), fs::read(&plain).unwrap());
        for other in [
            backup_context("account-2", "desk", (12, "ab")),
            backup_context("account-1", "laptop", (12, "ab")),
            backup_context("account-1", "desk", (11, "ab")),
            artwork_context("account-1", "desk"),
            String::new(),
        ] {
            assert!(open(&other, &KEY).is_err(), "{other:?}");
        }
        // As 0.8 accounts have no passphrase.
        let error = open(&context, &[8_u8; BACKUP_KEY_BYTES]).unwrap_err();
        assert!(error.to_string().contains("another key"), "{error}");
        assert!(decrypt_file(&sealed, &opened, &KEY).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    /// Opens `sealed` as bound to `context` with `KEY`, into `opened`.
    fn open_as(sealed: &Path, opened: &Path, context: &str) -> Result<Vec<u8>> {
        let by = Opener {
            key: &KEY,
            context,
            before_tags: None,
            legacy: None,
        };
        open_file(sealed, opened, &by)?;
        Ok(fs::read(opened).unwrap())
    }

    #[test]
    fn padding_hides_low_bits() {
        let dir = scratch();
        let (plain, sealed, opened) = (dir.join("plain"), dir.join("sealed"), dir.join("opened"));
        let context = artwork_context("account-1", "cover");
        let mut sizes = Vec::new();
        for len in [0, 1, 1000, 1003, ENCRYPTION_CHUNK_BYTES * 2 + 17] {
            let bytes: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            fs::write(&plain, &bytes).unwrap();
            encrypt_padded(&plain, &sealed, &KEY, &context).unwrap();
            assert_eq!(open_as(&sealed, &opened, &context).unwrap(), bytes, "{len}");
            assert!(open_as(&sealed, &opened, "another").is_err());
            sizes.push(fs::metadata(&sealed).unwrap().len());
        }
        assert_eq!(sizes[2], sizes[3], "close sizes seal alike");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn off_scheme_padding_refused() {
        let dir = scratch();
        let (sealed, opened) = (dir.join("sealed"), dir.join("opened"));
        let context = artwork_context("account-1", "cover");
        let aad = [AAD_V4, context.as_bytes()].concat();
        // The length in front, the content and what follows it.
        let seal = |len: u64, content: &[u8], after: &[u8]| {
            let stream = [&len.to_be_bytes()[..], content, after].concat();
            encrypt(&mut stream.as_slice(), &sealed, &KEY, *MAGIC_V4, &aad).unwrap();
            open_as(&sealed, &opened, &context)
        };
        // Twelve bytes in all, as `padme` gives them for four of content.
        assert_eq!(seal(4, b"cove", &[]).unwrap(), b"cove");
        assert!(seal(4, b"cove", &[0]).is_err(), "a size it never pads to");
        assert!(seal(3, b"cov", &[1]).is_err(), "padding that is not zeros");
        assert!(seal(9, b"cove", &[]).is_err(), "a length past the end");
        assert_eq!(seal(5, b"cover", &[0]).unwrap(), b"cover");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn old_file_needs_old_key() {
        // A file sealed by Vaultime 0.7 opens only with the key of 0.7.
        let dir = scratch();
        let (plain, sealed, out) = (dir.join("plain"), dir.join("sealed"), dir.join("out"));
        fs::write(&plain, b"made before the move").unwrap();
        encrypt_file(&plain, &sealed, &KEY).unwrap();
        let new = [8_u8; BACKUP_KEY_BYTES];
        let mut opener = Opener {
            key: &new,
            context: "anything",
            before_tags: None,
            legacy: Some(&KEY),
        };
        open_file(&sealed, &out, &opener).unwrap();
        assert_eq!(fs::read(&out).unwrap(), b"made before the move");
        opener.legacy = None;
        let error = open_file(&sealed, &out, &opener).unwrap_err();
        assert!(error.to_string().contains("passphrase"), "{error}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn key_checks_tell_keys_apart() {
        let key = [7_u8; BACKUP_KEY_BYTES];
        let check = key_check(&key).unwrap();
        assert_eq!(check, key_check(&key).unwrap());
        assert_eq!(check.len(), KEY_CHECK_BYTES * 2);
        assert_ne!(check, key_check(&[8_u8; BACKUP_KEY_BYTES]).unwrap());
    }

    #[test]
    fn keyed_artwork_ids_follow_content() {
        let dir = scratch();
        fs::write(dir.join("a"), b"cover").unwrap();
        fs::write(dir.join("b"), b"cover").unwrap();
        fs::write(dir.join("c"), b"other").unwrap();
        let namer = ArtworkNamer::new(&KEY).unwrap();
        let id = namer.id(&dir.join("a")).unwrap();
        assert_eq!(id.len(), 64);
        assert_eq!(id, namer.id(&dir.join("b")).unwrap());
        assert_ne!(id, namer.id(&dir.join("c")).unwrap());
        let other_key = ArtworkNamer::new(&[8_u8; BACKUP_KEY_BYTES]).unwrap();
        assert_ne!(id, other_key.id(&dir.join("a")).unwrap());
        let account = ArtworkNamer::with_key(&KEY).unwrap();
        assert_ne!(id, account.id(&dir.join("a")).unwrap());
        assert_eq!(
            account.id(&dir.join("a")).unwrap(),
            account.id(&dir.join("b")).unwrap()
        );
        let [first, second] = namer.ids_with(&account, &dir.join("a")).unwrap();
        assert_eq!((first, second), (id, account.id(&dir.join("a")).unwrap()));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sealed_pc_names_share_length() {
        // A name past the limit opens trimmed to it.
        let key = [7_u8; BACKUP_KEY_BYTES];
        let longest = "\u{1F3AE}".repeat(crate::constants::DEVICE_NAME_MAX_CHARS);
        let too_long = format!("{longest}\u{1F3AE}");
        let sealed: Vec<String> = ["PC", "Living room", &longest, &too_long]
            .iter()
            .map(|name| seal_pc_name(name, &key).unwrap())
            .collect();
        assert!(sealed.iter().all(|text| text.len() == sealed[0].len()));
        // The server's `MAX_SEALED_NAME_CHARS`, worked out from the longest.
        assert_eq!(sealed[0].len(), 400);
        let opened: Vec<Option<String>> =
            sealed.iter().map(|text| open_pc_name(text, &key)).collect();
        assert_eq!(
            opened,
            [
                Some("PC".into()),
                Some("Living room".into()),
                Some(longest.clone()),
                Some(longest)
            ]
        );
        // Names sealed before padding still open, cleaned.
        let older = seal_text(" Deck\u{7}", &key).unwrap();
        assert_eq!(open_pc_name(&older, &key).as_deref(), Some("Deck"));
        assert_eq!(
            open_pc_name(&seal_text("\u{1b}", &key).unwrap(), &key),
            None
        );
        assert_eq!(open_pc_name(&sealed[0], &[8_u8; BACKUP_KEY_BYTES]), None);
    }
}
