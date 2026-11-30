// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Helpers that tests across the core share.

use std::ops::Deref;
use std::path::{Path, PathBuf};

/// A minute in milliseconds, as session times count.
pub(crate) const MINUTE: i64 = 60_000;

/// A path of its own under the system's temporary folder, removed with
/// everything in it once the test ends, also when it fails. It is not created,
/// so a test that wants a missing folder gets one.
pub(crate) struct Scratch(PathBuf);

pub(crate) fn scratch(name: &str) -> Scratch {
    Scratch(scratch_path(name))
}

/// A path of its own under the temporary folder, for a folder that outlives
/// the function that made it, like one a test PC owns and removes itself.
pub(crate) fn scratch_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("vaultime-{name}-{}", uuid::Uuid::new_v4()))
}

impl Deref for Scratch {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for Scratch {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if self.0.is_dir() {
            let _ = std::fs::remove_dir_all(&self.0);
        } else {
            let _ = std::fs::remove_file(&self.0);
        }
    }
}
