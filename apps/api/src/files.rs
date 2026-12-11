// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Folders whose entries reach the disk before a row names what they hold,
//! so a power cut never leaves a stored backup or image whose name the file
//! system lost, which the hourly sweep would then take for an upload that
//! never finished.

use std::io;
use std::path::Path;

use tokio::fs;

/// Writes the entries of `folder` to disk, as a file renamed into it or a
/// folder made in it. The server runs on Linux. Elsewhere only its tests
/// run, and there this does nothing.
pub async fn sync_folder(folder: &Path) -> io::Result<()> {
    #[cfg(unix)]
    fs::File::open(folder).await?.sync_all().await?;
    #[cfg(not(unix))]
    let _ = folder;
    Ok(())
}

/// Makes `folder` with the folders above it that are missing and writes
/// the entry of each in the one above to disk, up to `top`, which holds
/// them, or with no `top` up to the first folder of the path.
pub async fn make_folder(folder: &Path, top: Option<&Path>) -> io::Result<()> {
    fs::create_dir_all(folder).await?;
    let mut at = folder;
    while Some(at) != top {
        let Some(parent) = at.parent() else {
            break;
        };
        // A relative path ends in the current folder.
        if parent.as_os_str().is_empty() {
            return sync_folder(Path::new(".")).await;
        }
        sync_folder(parent).await?;
        at = parent;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;

    #[tokio::test]
    async fn folders_made_below_top() {
        let top = std::env::temp_dir().join(format!("vaultime-api-folders-{}", Uuid::new_v4()));
        let folder = top.join("account").join("blobs");
        make_folder(&top, None).await.unwrap();
        make_folder(&folder, Some(&top)).await.unwrap();
        assert!(folder.is_dir());
        // A folder that is there already.
        make_folder(&folder, Some(&top)).await.unwrap();
        sync_folder(&folder).await.unwrap();
        std::fs::remove_dir_all(top).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn missing_folder_fails_its_sync() {
        let missing = std::env::temp_dir().join(format!("vaultime-api-none-{}", Uuid::new_v4()));
        assert!(sync_folder(&missing).await.is_err());
    }
}
