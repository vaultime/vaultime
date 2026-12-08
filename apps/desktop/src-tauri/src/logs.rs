// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The app's log files joined into one, for a device whose log folder no
//! file manager opens. Only `.txt` files are written, so the page cannot
//! put the log over anything else.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use crate::error::{Result, VaultimeError};

/// The extension of the log files the plugin writes and rotates.
const LOG_EXTENSION: &str = "log";

/// Writes every log file in `folder`, oldest first, into `to`, which must
/// end in `.txt`.
pub fn save_logs(folder: &Path, to: &Path) -> Result<()> {
    let is_text_path = to
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("txt"));
    if !is_text_path {
        return Err(VaultimeError::Invalid(
            "the log can only be saved as a .txt file".into(),
        ));
    }
    let failed =
        |error: io::Error| VaultimeError::Invalid(format!("could not save the log: {error}"));
    let files = log_files(folder).map_err(failed)?;
    if files.is_empty() {
        return Err(VaultimeError::Invalid(
            "Vaultime has written no log yet.".into(),
        ));
    }
    let mut out = BufWriter::new(File::create(to).map_err(failed)?);
    for file in files {
        io::copy(&mut File::open(file).map_err(failed)?, &mut out).map_err(failed)?;
    }
    out.flush().map_err(failed)
}

/// The log files in `folder`, oldest first. A rotated file was written to
/// last before the current one, so the time of the last write orders them,
/// and the name, which holds the time of the rotation, breaks a tie.
fn log_files(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let is_log =
            path.extension().and_then(|extension| extension.to_str()) == Some(LOG_EXTENSION);
        if is_log && entry.file_type()?.is_file() {
            files.push((entry.metadata()?.modified()?, path));
        }
    }
    files.sort();
    Ok(files.into_iter().map(|(_, path)| path).collect())
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use super::*;

    fn written(path: &Path, text: &str, seconds_ago: u64) {
        fs::write(path, text).unwrap();
        let file = File::options().write(true).open(path).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(seconds_ago))
            .unwrap();
    }

    #[test]
    fn logs_join_oldest_first() {
        let dir = crate::test_support::scratch("logs");
        let folder = dir.join("logs");
        fs::create_dir_all(&folder).unwrap();
        written(&folder.join("Vaultime.log"), "newest\n", 0);
        written(
            &folder.join("Vaultime_2026-12-01_10-00-00.log"),
            "oldest\n",
            200,
        );
        written(
            &folder.join("Vaultime_2026-12-02_10-00-00.log"),
            "middle\n",
            100,
        );
        written(&folder.join("notes.json"), "not a log\n", 50);

        let to = dir.join("vaultime-log.txt");
        save_logs(&folder, &to).unwrap();
        assert_eq!(fs::read_to_string(&to).unwrap(), "oldest\nmiddle\nnewest\n");
    }

    #[test]
    fn logs_only_as_text() {
        let dir = crate::test_support::scratch("logs-text");
        let folder = dir.join("logs");
        fs::create_dir_all(&folder).unwrap();
        written(&folder.join("Vaultime.log"), "line\n", 0);

        let other = dir.join("backup.zip");
        assert!(save_logs(&folder, &other).is_err());
        assert!(!other.exists());
        let refused = save_logs(&dir.join("none"), &dir.join("log.txt")).unwrap_err();
        assert!(refused.to_string().contains("no log yet"), "{refused}");
    }
}
