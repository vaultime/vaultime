// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The merge and restore previews the player has open, by the staged copy
//! each one shows. An automatic merge leaves such a copy alone, while a copy
//! that a preview which failed or was let go left behind stops nothing.

use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use log::warn;

use crate::error::{Result, VaultimeError};

/// The staged copies the open previews of one way show. Each way keeps its
/// own and changes it only while it holds its staging lock, together with
/// the copies.
pub(super) struct Open(Mutex<BTreeSet<PathBuf>>);

impl Open {
    pub(super) const fn new() -> Self {
        Self(Mutex::new(BTreeSet::new()))
    }

    /// Notes that a preview the player has open shows the copy at `staged`.
    pub(super) fn show(&self, staged: &Path) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(staged.to_path_buf());
    }

    /// Whether a preview the player has open shows the copy at `staged`.
    pub(super) fn shows(&self, staged: &Path) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(staged)
    }

    /// Notes that no preview shows the copy at `staged` any more.
    pub(super) fn close(&self, staged: &Path) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(staged);
    }
}

/// Removes `folder`, where a preview's copy was staged, and says why when it
/// could not, as when another program holds a file in it. Every start clears
/// what is left.
pub(super) fn let_go(folder: &Path) -> Result<()> {
    match fs::remove_dir_all(folder) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => {
            warn!("could not let go of {}: {error}", folder.display());
            Err(VaultimeError::Backup(format!(
                "Vaultime could not remove the copy it put together for the preview, {}: {error}. Close the program that may hold it, like a virus scanner. The next start removes it",
                folder.display()
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_shown_copies_are_open() {
        let open = Open::new();
        let folder = crate::test_support::scratch("previews");
        let staged = folder.join("backup");
        fs::create_dir_all(&staged).unwrap();
        assert!(
            !open.shows(&staged),
            "a copy on the disk alone is no preview"
        );
        open.show(&staged);
        assert!(open.shows(&staged));
        open.close(&staged);
        assert!(!open.shows(&staged));
        let_go(&staged).unwrap();
        assert!(!staged.exists());
        let_go(&staged).unwrap();

        // One that cannot go says why.
        let not_a_folder = folder.join("held");
        fs::write(&not_a_folder, b"held").unwrap();
        let error = let_go(&not_a_folder).unwrap_err().to_string();
        assert!(error.contains("could not remove the copy"), "{error}");
    }
}
