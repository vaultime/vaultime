// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Helpers that tests across the core share.

use std::ops::Deref;
use std::path::{Path, PathBuf};

/// A minute in milliseconds, as session times count.
pub(crate) const MINUTE: i64 = 60_000;

/// A path of its own under the system's temporary folder, removed with
/// everything in it once the test ends, also when it fails. It is not created,
/// so a test that wants a missing folder gets one. A test that leaves
/// something in it that cannot be removed, like a file still open, fails.
pub(crate) struct Scratch(PathBuf);

/// How often a removal is tried, as Windows may hold a file a moment after
/// its last handle closed.
const REMOVE_TRIES: u32 = 5;
/// The wait between two tries.
const REMOVE_RETRY: std::time::Duration = std::time::Duration::from_millis(20);

/// An X server of a test's own (Xvfb), ended when it drops. The tests that
/// start one are ignored and run in the Linux check.
#[cfg(target_os = "linux")]
pub(crate) struct Xvfb {
    child: std::process::Child,
    /// Its display, as `:1`.
    pub(crate) display: String,
}

#[cfg(target_os = "linux")]
impl Xvfb {
    pub(crate) fn start() -> Self {
        use std::io::BufRead;

        let mut child = std::process::Command::new("Xvfb")
            .args(["-displayfd", "1", "-nolisten", "tcp"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("Xvfb runs");
        let mut number = String::new();
        std::io::BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut number)
            .unwrap();
        Self {
            child,
            display: format!(":{}", number.trim()),
        }
    }

    /// Ends the X server, as gamescope's ends with Game Mode.
    pub(crate) fn end(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(target_os = "linux")]
impl Drop for Xvfb {
    fn drop(&mut self) {
        self.end();
    }
}

pub(crate) fn scratch(name: &str) -> Scratch {
    Scratch(std::env::temp_dir().join(format!("vaultime-{name}-{}", uuid::Uuid::new_v4())))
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
        let mut removed = remove(&self.0);
        for _ in 1..REMOVE_TRIES {
            if removed.is_ok() {
                break;
            }
            std::thread::sleep(REMOVE_RETRY);
            removed = remove(&self.0);
        }
        // A test that failed already says why.
        if let Err(error) = removed
            && !std::thread::panicking()
        {
            panic!("the scratch path {} stays: {error}", self.0.display());
        }
    }
}

/// Removes `path` with all it holds, a path that is not there too.
fn remove(path: &Path) -> std::io::Result<()> {
    let removed = if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    match removed {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scratch_removes_its_folder() {
        let dir = scratch("support");
        std::fs::create_dir_all(dir.join("inside")).unwrap();
        std::fs::write(dir.join("inside/file"), b"kept").unwrap();
        let path = dir.to_path_buf();
        drop(dir);
        assert!(!path.exists());
        // A path never made is no failure.
        drop(scratch("support-missing"));
    }

    #[cfg(windows)]
    #[test]
    fn scratch_fails_on_kept_file() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = scratch("support-open");
        std::fs::create_dir_all(&*dir).unwrap();
        let path = dir.to_path_buf();
        // A file held open without sharing, which Windows removes not.
        let open = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .share_mode(0)
            .open(path.join("open"))
            .unwrap();
        let kept = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(dir)));
        drop(open);
        std::fs::remove_dir_all(&path).unwrap();
        assert!(kept.is_err());
    }
}
