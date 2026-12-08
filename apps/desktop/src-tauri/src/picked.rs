// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the phone app asks Android to copy of a document the player picked
//! in its file picker. The plugin that asks lives in `phone/documents.rs`,
//! and what it asks is decided here, so it runs and is tested on every
//! platform.

use std::path::Path;

use serde::Serialize;

use crate::constants::{OPENED_DOCUMENT_MAX_BYTES, OPENED_PICTURE_MAX_BYTES};

/// A staged file and the document the player picked, as the Kotlin side
/// reads them.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DocumentCopy<'a> {
    uri: &'a str,
    path: &'a Path,
    max_bytes: u64,
}

impl<'a> DocumentCopy<'a> {
    /// A file copied as it is, as large as a backup at most.
    pub(crate) fn file(uri: &'a str, path: &'a Path) -> Self {
        DocumentCopy {
            uri,
            path,
            max_bytes: OPENED_DOCUMENT_MAX_BYTES,
        }
    }

    /// A picture, as large as the core reads one at most.
    pub(crate) fn picture(uri: &'a str, path: &'a Path) -> Self {
        DocumentCopy {
            uri,
            path,
            max_bytes: OPENED_PICTURE_MAX_BYTES,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_copied_as_large_as_the_core_reads_one_and_a_file_as_a_backup() {
        let path = Path::new("/cache/documents/1/document");
        let picture =
            serde_json::to_value(DocumentCopy::picture("content://media/7", path)).unwrap();
        assert_eq!(picture["uri"], "content://media/7");
        assert_eq!(picture["path"], "/cache/documents/1/document");
        assert_eq!(picture["maxBytes"], OPENED_PICTURE_MAX_BYTES);
        let file = serde_json::to_value(DocumentCopy::file("content://downloads/7", path)).unwrap();
        assert_eq!(file["maxBytes"], OPENED_DOCUMENT_MAX_BYTES);
    }
}
