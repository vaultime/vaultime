// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The types Steam gives its apps, like game, application or tool, from its
//! app cache, `appcache/appinfo.vdf`, as an app manifest names none. The
//! cache starts with its version and holds an entry for each app: its id,
//! the size of the rest, a head, and Valve's binary key values, whose
//! `appinfo/common/type` is the type. From version 29 on each key is a
//! number into a table of strings at the place the head of the file names.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use log::warn;

use crate::constants::{
    STEAM_APPINFO_DEPTH_MAX, STEAM_APPINFO_ENTRY_MAX_BYTES, STEAM_APPINFO_STRINGS_MAX,
};

/// The first four bytes of each version of the cache.
const MAGIC_V27: u32 = 0x0756_4427;
const MAGIC_V28: u32 = 0x0756_4428;
const MAGIC_V29: u32 = 0x0756_4429;
/// The head of an entry after its size: its state, when it changed, a token,
/// a hash of its text and its change number, from version 28 on with a hash
/// of its binary key values.
const ENTRY_HEAD_V27_BYTES: usize = 4 + 4 + 8 + 20 + 4;
const ENTRY_HEAD_V28_BYTES: usize = ENTRY_HEAD_V27_BYTES + 20;
/// The kinds of a binary key value, by the byte before its key.
const KIND_MAP: u8 = 0;
const KIND_STRING: u8 = 1;
const KIND_INT32: u8 = 2;
const KIND_FLOAT32: u8 = 3;
const KIND_POINTER: u8 = 4;
const KIND_WIDE_STRING: u8 = 5;
const KIND_COLOR: u8 = 6;
const KIND_UINT64: u8 = 7;
const KIND_END: u8 = 8;
const KIND_INT64: u8 = 10;
const KIND_END_ALT: u8 = 11;
/// Where the type lies in the key values of an app.
const TYPE_PATH: [&str; 3] = ["appinfo", "common", "type"];

/// The type the cache at `path` gives each of `ids`, lowercase, for the ids
/// it holds. A cache that breaks off keeps the types read before.
pub(crate) fn types(path: &Path, ids: &HashSet<u32>) -> HashMap<u32, String> {
    let mut types = HashMap::new();
    if ids.is_empty() {
        return types;
    }
    if let Err(error) = read_types(path, ids, &mut types) {
        // Without the path, as it may name the player.
        warn!("Steam's app cache did not read whole: {error}");
    }
    types
}

fn read_types(path: &Path, ids: &HashSet<u32>, types: &mut HashMap<u32, String>) -> io::Result<()> {
    let mut file = BufReader::new(File::open(path)?);
    let magic = read_u32(&mut file)?;
    let _universe = read_u32(&mut file)?;
    let (head, strings) = match magic {
        MAGIC_V27 => (ENTRY_HEAD_V27_BYTES, None),
        MAGIC_V28 => (ENTRY_HEAD_V28_BYTES, None),
        MAGIC_V29 => {
            let table_at = read_u64(&mut file)?;
            let entries_at = file.stream_position()?;
            file.seek(SeekFrom::Start(table_at))?;
            let strings = read_strings(&mut file)?;
            file.seek(SeekFrom::Start(entries_at))?;
            (ENTRY_HEAD_V28_BYTES, Some(strings))
        }
        _ => return Err(broken("of a version Vaultime does not know")),
    };
    let mut body = Vec::new();
    while types.len() < ids.len() {
        let id = read_u32(&mut file)?;
        if id == 0 {
            break;
        }
        let size = read_u32(&mut file)?;
        if size > STEAM_APPINFO_ENTRY_MAX_BYTES {
            return Err(broken("with an entry past any real size"));
        }
        if !ids.contains(&id) {
            file.seek_relative(i64::from(size))?;
            continue;
        }
        body.resize(usize::try_from(size).map_err(|_| broken("too large"))?, 0);
        file.read_exact(&mut body)?;
        let mut values = Values {
            data: body.get(head..).unwrap_or_default(),
            at: 0,
            strings: strings.as_deref(),
        };
        if let Ok(Some(kind)) = values.find(&TYPE_PATH, 0) {
            types.insert(id, kind.to_lowercase());
        }
    }
    Ok(())
}

fn broken(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("a cache {what}"))
}

fn read_u32(file: &mut impl Read) -> io::Result<u32> {
    let mut bytes = [0; 4];
    file.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

fn read_u64(file: &mut impl Read) -> io::Result<u64> {
    let mut bytes = [0; 8];
    file.read_exact(&mut bytes)?;
    Ok(u64::from_le_bytes(bytes))
}

/// The table of strings of version 29: their count, then each one ended by
/// a zero.
fn read_strings(file: &mut impl BufRead) -> io::Result<Vec<String>> {
    let count = read_u32(file)?;
    if count > STEAM_APPINFO_STRINGS_MAX {
        return Err(broken("with more strings than any real one"));
    }
    let mut strings = Vec::new();
    let mut text = Vec::new();
    for _ in 0..count {
        text.clear();
        file.read_until(0, &mut text)?;
        if text.pop() != Some(0) {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        strings.push(String::from_utf8_lossy(&text).into_owned());
    }
    Ok(strings)
}

/// Key values that break off before their end.
struct BrokenOff;

/// The binary key values of one app, read from where `at` stands.
struct Values<'a> {
    data: &'a [u8],
    at: usize,
    /// The table of strings the keys point into, from version 29 on.
    strings: Option<&'a [String]>,
}

impl<'a> Values<'a> {
    fn take(&mut self, bytes: usize) -> Option<&'a [u8]> {
        let taken = self.data.get(self.at..self.at.checked_add(bytes)?)?;
        self.at += bytes;
        Some(taken)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|bytes| bytes[0])
    }

    /// A string ended by a zero, without it.
    fn text(&mut self) -> Option<&'a [u8]> {
        let rest = self.data.get(self.at..)?;
        let end = rest.iter().position(|byte| *byte == 0)?;
        self.at += end + 1;
        Some(&rest[..end])
    }

    /// A string of two bytes a letter ended by two zeros, skipped.
    fn skip_wide(&mut self) -> Option<()> {
        loop {
            if self.take(2)? == [0, 0] {
                return Some(());
            }
        }
    }

    fn key(&mut self) -> Option<Cow<'a, str>> {
        match self.strings {
            Some(strings) => {
                let index = u32::from_le_bytes(self.take(4)?.try_into().ok()?);
                strings
                    .get(usize::try_from(index).ok()?)
                    .map(|key| Cow::Borrowed(key.as_str()))
            }
            None => self.text().map(String::from_utf8_lossy),
        }
    }

    /// The string `path` leads to in the map that starts here, or none where
    /// the map ends without it. Fails where the values break off.
    fn find(&mut self, path: &[&str], depth: usize) -> Result<Option<String>, BrokenOff> {
        if depth > STEAM_APPINFO_DEPTH_MAX {
            return Err(BrokenOff);
        }
        loop {
            let kind = self.byte().ok_or(BrokenOff)?;
            if kind == KIND_END || kind == KIND_END_ALT {
                return Ok(None);
            }
            let key = self.key().ok_or(BrokenOff)?;
            let wanted = path
                .first()
                .is_some_and(|step| key.eq_ignore_ascii_case(step));
            match kind {
                KIND_MAP => {
                    let rest = if wanted { &path[1..] } else { &[] };
                    if let Some(found) = self.find(rest, depth + 1)? {
                        return Ok(Some(found));
                    }
                }
                KIND_STRING => {
                    let value = self.text().ok_or(BrokenOff)?;
                    if wanted && path.len() == 1 {
                        return Ok(Some(String::from_utf8_lossy(value).into_owned()));
                    }
                }
                KIND_INT32 | KIND_FLOAT32 | KIND_POINTER | KIND_COLOR => {
                    self.take(4).ok_or(BrokenOff)?;
                }
                KIND_UINT64 | KIND_INT64 => {
                    self.take(8).ok_or(BrokenOff)?;
                }
                KIND_WIDE_STRING => self.skip_wide().ok_or(BrokenOff)?,
                _ => return Err(BrokenOff),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes a cache of `version` that holds `apps`, each an id with the
    /// type it names, if any.
    fn cache(version: u32, apps: &[(u32, Option<&str>)]) -> Vec<u8> {
        let mut strings: Vec<String> = Vec::new();
        let mut key = |out: &mut Vec<u8>, name: &str| {
            if version == MAGIC_V29 {
                let index = strings
                    .iter()
                    .position(|each| each == name)
                    .unwrap_or_else(|| {
                        strings.push(name.to_owned());
                        strings.len() - 1
                    });
                out.extend(u32::try_from(index).unwrap().to_le_bytes());
            } else {
                out.extend(name.as_bytes());
                out.push(0);
            }
        };
        let mut entries = Vec::new();
        for (id, kind) in apps {
            let mut values = Vec::new();
            values.push(KIND_MAP);
            key(&mut values, "appinfo");
            values.push(KIND_INT32);
            key(&mut values, "appid");
            values.extend(id.to_le_bytes());
            values.push(KIND_MAP);
            key(&mut values, "common");
            values.push(KIND_STRING);
            key(&mut values, "name");
            values.extend(b"Some app\0");
            values.push(KIND_UINT64);
            key(&mut values, "size");
            values.extend(7_u64.to_le_bytes());
            if let Some(kind) = kind {
                values.push(KIND_STRING);
                key(&mut values, "type");
                values.extend(kind.as_bytes());
                values.push(0);
            }
            values.push(KIND_END);
            values.push(KIND_END);
            values.push(KIND_END);
            let head = if version == MAGIC_V27 {
                ENTRY_HEAD_V27_BYTES
            } else {
                ENTRY_HEAD_V28_BYTES
            };
            entries.extend(id.to_le_bytes());
            entries.extend(u32::try_from(head + values.len()).unwrap().to_le_bytes());
            entries.extend(vec![0; head]);
            entries.extend(values);
        }
        entries.extend(0_u32.to_le_bytes());
        let mut file = Vec::new();
        file.extend(version.to_le_bytes());
        file.extend(1_u32.to_le_bytes());
        if version == MAGIC_V29 {
            let table_at = 16 + entries.len();
            file.extend(u64::try_from(table_at).unwrap().to_le_bytes());
            file.extend(entries);
            file.extend(u32::try_from(strings.len()).unwrap().to_le_bytes());
            for each in &strings {
                file.extend(each.as_bytes());
                file.push(0);
            }
        } else {
            file.extend(entries);
        }
        file
    }

    fn read(bytes: &[u8], ids: &[u32]) -> HashMap<u32, String> {
        let dir = crate::test_support::scratch("appinfo");
        std::fs::create_dir_all(&*dir).unwrap();
        let path = dir.join("appinfo.vdf");
        std::fs::write(&path, bytes).unwrap();
        types(&path, &ids.iter().copied().collect())
    }

    #[test]
    fn reads_each_app_type() {
        let apps = [
            (10, Some("Game")),
            (20, Some("Application")),
            (30, None),
            (40, Some("tool")),
        ];
        for version in [MAGIC_V27, MAGIC_V28, MAGIC_V29] {
            let found = read(&cache(version, &apps), &[10, 20, 30, 50]);
            assert_eq!(
                found,
                HashMap::from([(10, "game".into()), (20, "application".into())]),
                "{version:x}"
            );
        }
    }

    #[test]
    fn broken_cache_keeps_read_types() {
        let mut bytes = cache(MAGIC_V28, &[(10, Some("game")), (20, Some("game"))]);
        bytes.truncate(bytes.len() - 12);
        assert_eq!(
            read(&bytes, &[10, 20]),
            HashMap::from([(10, "game".into())])
        );
        let mut unknown = cache(MAGIC_V28, &[(10, Some("game"))]);
        unknown[0] = 0x30;
        assert!(read(&unknown, &[10]).is_empty());
    }
}
