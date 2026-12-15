// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The log of a run for Game Mode, which runs without Tauri and so without
//! its log plugin. Each line goes to the standard error, which the system's
//! journal keeps, and to `GAME_MODE_LOG_FILE` in the log folder, written as
//! the plugin writes its lines, with the home folder as `~`. The file moves
//! to `GAME_MODE_OLD_LOG_FILE` once it grows past `LOG_MAX_FILE_BYTES`, so
//! the two hold the last runs and never grow further.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use log::{LevelFilter, Log, Metadata, Record};

use crate::constants::{
    GAME_MODE_LOG_FILE, GAME_MODE_LOG_FOLDER, GAME_MODE_OLD_LOG_FILE, LOG_MAX_FILE_BYTES,
};

/// The lines a run logs, as the log plugin keeps them on the desktop.
const LEVEL: LevelFilter = LevelFilter::Info;

/// Logs this run to the standard error and to the log folder of the data
/// folder `app_dir`. A logger set before, as in tests, stays.
pub(super) fn start(app_dir: &Path) {
    let logger = FileLog::open(app_dir.join(GAME_MODE_LOG_FOLDER));
    if log::set_boxed_logger(Box::new(logger)).is_ok() {
        log::set_max_level(LEVEL);
    }
}

/// The log file and how many bytes it holds, None where it did not open.
struct FileLog {
    folder: PathBuf,
    file: Mutex<Option<(File, u64)>>,
}

impl FileLog {
    fn open(folder: PathBuf) -> Self {
        let file = Mutex::new(open_in(&folder).ok());
        Self { folder, file }
    }
}

/// The log file in `folder`, for writing at its end, with its size.
fn open_in(folder: &Path) -> std::io::Result<(File, u64)> {
    std::fs::create_dir_all(folder)?;
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(folder.join(GAME_MODE_LOG_FILE))?;
    let size = file.metadata()?.len();
    Ok((file, size))
}

/// One line as the log plugin writes it on the desktop.
fn line(record: &Record<'_>) -> String {
    let message = record.args().to_string();
    format!(
        "{}[{}][{}] {}\n",
        chrono::Utc::now().format("[%Y-%m-%d][%H:%M:%S]"),
        record.target(),
        record.level(),
        crate::paths::without_home(&message)
    )
}

/// Whether a file of `size` bytes moves aside before `line` bytes more.
fn moves_aside(size: u64, line: usize) -> bool {
    u128::from(size) + line as u128 > LOG_MAX_FILE_BYTES
}

impl Log for FileLog {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= LEVEL
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = line(record);
        // A closed standard error loses it, as a panic would log again.
        let _ = std::io::stderr().write_all(line.as_bytes());
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        if file
            .as_ref()
            .is_some_and(|(_, size)| moves_aside(*size, line.len()))
        {
            *file = None;
            let _ = std::fs::rename(
                self.folder.join(GAME_MODE_LOG_FILE),
                self.folder.join(GAME_MODE_OLD_LOG_FILE),
            );
            *file = open_in(&self.folder).ok();
        }
        // A line the file does not take is still in the journal.
        if let Some((file, size)) = file.as_mut()
            && file.write_all(line.as_bytes()).is_ok()
        {
            *size += line.len() as u64;
        }
    }

    fn flush(&self) {
        if let Some((file, _)) = self
            .file
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
        {
            let _ = file.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_lines_like_plugin() {
        let folder = crate::test_support::scratch("game-mode-log");
        let log = FileLog::open(folder.to_path_buf());
        log.log(
            &Record::builder()
                .args(format_args!("runs for Game Mode on :0"))
                .level(log::Level::Info)
                .target("vaultime::game_mode")
                .build(),
        );
        log.log(
            &Record::builder()
                .args(format_args!("left out"))
                .level(log::Level::Debug)
                .build(),
        );
        log.flush();
        let written = std::fs::read_to_string(folder.join(GAME_MODE_LOG_FILE)).unwrap();
        assert!(written.ends_with("[vaultime::game_mode][INFO] runs for Game Mode on :0\n"));
        assert_eq!(written.lines().count(), 1);
        drop(log);
    }

    #[test]
    fn full_log_moves_aside() {
        let size = u64::try_from(LOG_MAX_FILE_BYTES).unwrap();
        assert!(!moves_aside(size - 10, 10));
        assert!(moves_aside(size - 10, 11));
        let folder = crate::test_support::scratch("game-mode-log-full");
        std::fs::create_dir_all(&*folder).unwrap();
        std::fs::write(folder.join(GAME_MODE_LOG_FILE), vec![b'x'; 16]).unwrap();
        let log = FileLog::open(folder.to_path_buf());
        // As if it held all it may.
        log.file.lock().unwrap().as_mut().unwrap().1 = size;
        log.log(
            &Record::builder()
                .args(format_args!("next run"))
                .level(log::Level::Warn)
                .build(),
        );
        log.flush();
        assert_eq!(
            std::fs::read(folder.join(GAME_MODE_OLD_LOG_FILE))
                .unwrap()
                .len(),
            16
        );
        let written = std::fs::read_to_string(folder.join(GAME_MODE_LOG_FILE)).unwrap();
        assert!(written.ends_with("next run\n"));
        drop(log);
    }
}
