// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Folders whose entries reach the disk before a row names what they hold,
//! so a power cut never leaves a stored backup or image whose name the file
//! system lost, which the hourly sweep would then take for an upload that
//! never finished, and files written whole.

use std::io::{self, ErrorKind, Write};
use std::path::Path;

use tokio::fs;

/// The extension of a file `write_whole` writes before it takes its name.
const WRITING_EXTENSION: &str = "writing";

/// Writes the entries of `folder` to disk, as a file renamed into it or a
/// folder made in it. The server runs on Linux. Elsewhere only its tests
/// run, and there this does nothing.
pub fn sync_folder_now(folder: &Path) -> io::Result<()> {
    #[cfg(unix)]
    std::fs::File::open(folder)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = folder;
    Ok(())
}

/// `sync_folder_now` on the pool for blocking work.
pub async fn sync_folder(folder: &Path) -> io::Result<()> {
    let folder = folder.to_owned();
    tokio::task::spawn_blocking(move || sync_folder_now(&folder))
        .await
        .map_err(io::Error::other)?
}

/// Writes `contents` to `path` whole: into a file of its own beside it,
/// written to disk and moved in place, and then the folder's entries, so a
/// power cut leaves the file as it was or as written, never in between.
/// `private` keeps it to the server's user.
pub fn write_whole(path: &Path, contents: &[u8], private: bool) -> io::Result<()> {
    let mut writing = path.as_os_str().to_owned();
    writing.push(format!(".{WRITING_EXTENSION}"));
    let writing = Path::new(&writing);
    // One a cut write left may have other permissions.
    match std::fs::remove_file(writing) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    let mut file = options.open(writing)?;
    file.write_all(contents)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(writing, path)?;
    path.parent().map_or(Ok(()), sync_folder_now)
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

    #[test]
    fn whole_file_replaces_the_old() {
        let folder = std::env::temp_dir().join(format!("vaultime-api-whole-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("key.pem");
        // What a write cut short left.
        std::fs::write(folder.join("key.pem.writing"), b"half").unwrap();
        write_whole(&path, b"first", true).unwrap();
        write_whole(&path, b"second", true).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        let names: Vec<_> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["key.pem"]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn missing_folder_fails_its_sync() {
        let missing = std::env::temp_dir().join(format!("vaultime-api-none-{}", Uuid::new_v4()));
        assert!(sync_folder(&missing).await.is_err());
    }
}
