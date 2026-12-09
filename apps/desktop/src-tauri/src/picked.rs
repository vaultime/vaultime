// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the phone app asks Android to copy of a document the player picked
//! in its file picker, and the name the copy is staged under. The plugin
//! that asks lives in `phone/documents.rs`, and what it asks is decided
//! here, so it runs and is tested on every platform.

use std::path::{Component, Path, PathBuf};

use serde::Serialize;

use crate::assets::is_plain_name;
use crate::backup::BACKUP_MANIFEST_FILE;
use crate::constants::{
    BACKGROUND_SOURCE_MAX_BYTES, MAX_ARTWORK_SOURCE_BYTES, OPENED_DOCUMENT_MAX_BYTES,
    OPENED_PHOTO_MAX_SIDE_PX, OPENED_PICTURE_MAX_BYTES,
};

/// The name a staged file takes when the page offers none that fits.
pub(crate) const UNNAMED: &str = "document";

/// The extension of a photo Android turned into PNG.
const PNG_EXTENSION: &str = "png";

/// Bytes of a pixel of that PNG, RGBA in 8 bits.
const PNG_BYTES_PER_PIXEL: u64 = 4;

/// Most bytes that PNG takes: its pixels stored without compression, and as
/// much again for its row filters, blocks and chunks.
const PNG_MAX_BYTES: u64 =
    2 * PNG_BYTES_PER_PIXEL * (OPENED_PHOTO_MAX_SIDE_PX as u64) * (OPENED_PHOTO_MAX_SIDE_PX as u64);
// So the core reads every photo Android turned into PNG.
const _: () = assert!(
    PNG_MAX_BYTES <= MAX_ARTWORK_SOURCE_BYTES && PNG_MAX_BYTES <= BACKGROUND_SOURCE_MAX_BYTES
);

/// A staged file and the document the player picked, as the Kotlin side
/// reads them.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DocumentCopy<'a> {
    uri: &'a str,
    path: &'a Path,
    max_bytes: u64,
    /// Longest side of a photo Android turns into PNG, for a picture only.
    #[serde(skip_serializing_if = "Option::is_none")]
    max_side_px: Option<u32>,
}

impl<'a> DocumentCopy<'a> {
    /// A file copied as it is, as large as a backup at most.
    pub(crate) fn file(uri: &'a str, path: &'a Path) -> Self {
        DocumentCopy {
            uri,
            path,
            max_bytes: OPENED_DOCUMENT_MAX_BYTES,
            max_side_px: None,
        }
    }

    /// A picture, as large as the core reads one at most, and a photo the
    /// core cannot read, like HEIC, as a PNG no longer than it keeps one.
    pub(crate) fn picture(uri: &'a str, path: &'a Path) -> Self {
        DocumentCopy {
            uri,
            path,
            max_bytes: OPENED_PICTURE_MAX_BYTES,
            max_side_px: Some(OPENED_PHOTO_MAX_SIDE_PX),
        }
    }
}

/// The name a document named `name` is staged under: its own, with the
/// extension of a PNG once Android turned it into one. A name that is no
/// plain name, or that passes for the manifest of a backup folder, gives way
/// to `UNNAMED`.
pub(crate) fn staged_name(name: &str, png: bool) -> String {
    let named = |name: &str| {
        if png {
            Path::new(name)
                .with_extension(PNG_EXTENSION)
                .to_string_lossy()
                .into_owned()
        } else {
            name.to_owned()
        }
    };
    let staged = named(name);
    if is_plain_name(&staged) && staged != BACKUP_MANIFEST_FILE {
        staged
    } else {
        named(UNNAMED)
    }
}

/// The folder of the file at `path` when it is a staged one, a file in a
/// folder of its own right under `root`. A path outside `root`, one that
/// steps up or one at another depth gives none.
pub(crate) fn staged_in(root: &Path, path: &Path) -> Option<PathBuf> {
    let rest = path.strip_prefix(root).ok()?;
    let staged = rest.components().count() == 2
        && rest
            .components()
            .all(|component| matches!(component, Component::Normal(_)));
    if !staged {
        return None;
    }
    path.parent().map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_and_backups_copied_apart() {
        let path = Path::new("/cache/documents/1/document");
        let picture =
            serde_json::to_value(DocumentCopy::picture("content://media/7", path)).unwrap();
        assert_eq!(picture["uri"], "content://media/7");
        assert_eq!(picture["path"], "/cache/documents/1/document");
        assert_eq!(picture["maxBytes"], OPENED_PICTURE_MAX_BYTES);
        assert_eq!(picture["maxSidePx"], OPENED_PHOTO_MAX_SIDE_PX);
        let file = serde_json::to_value(DocumentCopy::file("content://downloads/7", path)).unwrap();
        assert_eq!(file["maxBytes"], OPENED_DOCUMENT_MAX_BYTES);
        // The Kotlin side reads no size where none came.
        assert!(file.get("maxSidePx").is_none());
    }

    #[test]
    fn converted_photo_staged_once() {
        assert_eq!(staged_name("IMG_2041.HEIC", true), "IMG_2041.png");
        assert_eq!(staged_name("beach.avif", true), "beach.png");
        assert_eq!(staged_name("scan", true), "scan.png");
        assert_eq!(staged_name("cover.png", false), "cover.png");
        assert_eq!(staged_name("laptop.zip", false), "laptop.zip");
    }

    #[test]
    fn only_staged_paths_pass() {
        let root = Path::new("/cache/documents");
        assert_eq!(
            staged_in(root, Path::new("/cache/documents/1/vaultime-log.txt")),
            Some(PathBuf::from("/cache/documents/1"))
        );
        for path in [
            "/cache/documents/../vaultime-log.txt",
            "/cache/documents/1/../vaultime-log.txt",
            "/cache/documents/1/2/vaultime-log.txt",
            "/cache/documents/vaultime-log.txt",
            "/cache/documents",
            "/cache/documents-other/1/vaultime-log.txt",
            "/cache/other/1/vaultime-log.txt",
            "/data/vaultime.db",
        ] {
            assert_eq!(staged_in(root, Path::new(path)), None, "{path}");
        }
    }

    #[test]
    fn unsafe_names_never_staged() {
        for name in ["../IMG_2041.heic", "..", "folder/IMG_2041.heic", ""] {
            assert_eq!(staged_name(name, true), "document.png", "{name}");
            assert_eq!(staged_name(name, false), UNNAMED, "{name}");
        }
        assert_eq!(staged_name(BACKUP_MANIFEST_FILE, false), UNNAMED);
    }
}
