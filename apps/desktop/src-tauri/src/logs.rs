// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! A phone's log: one logger for the whole process, which writes the log
//! files the window and work in the background share, and those files
//! joined into one, for a device whose log folder no file manager opens.
//! Only `.txt` files are written, so the page cannot put the log over
//! anything else.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once, PoisonError};

use log::{LevelFilter, Log, Metadata, Record};

use crate::constants::{LOG_FILE_STEM, LOG_FILES_KEPT, LOG_MAX_FILE_BYTES};
use crate::error::{Result, VaultimeError};

/// The extension of the log files the logger writes and rotates.
const LOG_EXTENSION: &str = "log";

/// The level the log keeps from, as on a desktop.
const LEVEL: LevelFilter = LevelFilter::Info;

/// Sets the process's logger up once, writing into `folder`, whichever
/// comes first, the window's start or a pass in the background. A process
/// takes only one logger, so later calls change nothing, and the log
/// plugin is built without one.
pub fn attach(folder: &Path) {
    static ATTACHED: Once = Once::new();
    ATTACHED.call_once(|| {
        let file = match Rotating::open(folder, LOG_MAX_FILE_BYTES, LOG_FILES_KEPT) {
            Ok(file) => Some(file),
            Err(error) => {
                eprintln!("the log file did not open: {error}");
                None
            }
        };
        let logger = PhoneLog {
            file: Mutex::new(file),
        };
        if log::set_boxed_logger(Box::new(logger)).is_ok() {
            log::set_max_level(LEVEL);
        }
    });
}

/// Writes each line as the log plugin does on a phone, `[target] message`
/// with the home folder written as `~`, into the rotated files and to
/// logcat on Android.
struct PhoneLog {
    file: Mutex<Option<Rotating>>,
}

impl Log for PhoneLog {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= LEVEL
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = line_of(record);
        #[cfg(target_os = "android")]
        android_logger::log(
            &Record::builder()
                .level(record.level())
                .target(record.target())
                .module_path(record.module_path())
                .args(format_args!("{line}"))
                .build(),
        );
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(file) = file.as_mut()
            && let Err(error) = file.write_line(&line)
        {
            eprintln!("the log file was not written: {error}");
        }
    }

    fn flush(&self) {}
}

/// The line of `record` in the log.
fn line_of(record: &Record) -> String {
    let message = record.args().to_string();
    format!(
        "[{}] {}",
        record.target(),
        crate::paths::without_home(&message)
    )
}

/// The log file, `LOG_FILE_STEM` in its folder, renamed with the time once
/// it holds `max_bytes`, of which the newest `kept` stay beside it, as the
/// log plugin names and keeps them.
struct Rotating {
    folder: PathBuf,
    file: File,
    written: u128,
    max_bytes: u128,
    kept: usize,
}

impl Rotating {
    fn open(folder: &Path, max_bytes: u128, kept: usize) -> io::Result<Self> {
        fs::create_dir_all(folder)?;
        let file = Self::current(folder)?;
        let written = u128::from(file.metadata()?.len());
        let mut rotating = Self {
            folder: folder.to_owned(),
            file,
            written,
            max_bytes,
            kept,
        };
        if rotating.written >= max_bytes {
            rotating.rotate()?;
        }
        Ok(rotating)
    }

    fn path(folder: &Path) -> PathBuf {
        folder.join(LOG_FILE_STEM).with_extension(LOG_EXTENSION)
    }

    fn current(folder: &Path) -> io::Result<File> {
        File::options()
            .create(true)
            .append(true)
            .open(Self::path(folder))
    }

    fn write_line(&mut self, line: &str) -> io::Result<()> {
        if self.written >= self.max_bytes {
            self.rotate()?;
        }
        let bytes = format!("{line}\n");
        self.file.write_all(bytes.as_bytes())?;
        self.written += bytes.len() as u128;
        Ok(())
    }

    /// Renames the full file with the time and starts a new one, keeping
    /// the newest `kept` renamed ones.
    fn rotate(&mut self) -> io::Result<()> {
        let stamp = chrono::Utc::now().format("%Y-%m-%d_%H-%M-%S");
        let mut renamed = self
            .folder
            .join(format!("{LOG_FILE_STEM}_{stamp}"))
            .with_extension(LOG_EXTENSION);
        // Two rotations in one second keep both.
        let mut next = 1;
        while renamed.exists() {
            renamed = self
                .folder
                .join(format!("{LOG_FILE_STEM}_{stamp}_{next}"))
                .with_extension(LOG_EXTENSION);
            next += 1;
        }
        fs::rename(Self::path(&self.folder), renamed)?;
        self.file = Self::current(&self.folder)?;
        self.written = 0;
        let mut old: Vec<PathBuf> = fs::read_dir(&self.folder)?
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| {
                        name.starts_with(&format!("{LOG_FILE_STEM}_"))
                            && name.ends_with(&format!(".{LOG_EXTENSION}"))
                    })
            })
            .collect();
        // Their names sort by the time they hold.
        old.sort();
        let gone = old.len().saturating_sub(self.kept);
        for path in &old[..gone] {
            fs::remove_file(path)?;
        }
        Ok(())
    }
}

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
    fn log_rotates_keeping_newest() {
        let dir = crate::test_support::scratch("logs-rotate");
        let folder = dir.join("logs");
        let mut log = Rotating::open(&folder, 10, 2).unwrap();
        for line in ["first line", "second line", "third line", "fourth line"] {
            log.write_line(line).unwrap();
        }
        let mut names: Vec<String> = fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names.len(), 3, "{names:?}");
        assert!(names.contains(&format!("{LOG_FILE_STEM}.log")));
        assert_eq!(
            fs::read_to_string(Rotating::path(&folder)).unwrap(),
            "fourth line\n"
        );
        // The joined log holds the kept ones.
        let to = dir.join("log.txt");
        save_logs(&folder, &to).unwrap();
        let joined = fs::read_to_string(&to).unwrap();
        assert!(!joined.contains("first line"), "{joined}");
        for kept in ["second line", "third line", "fourth line"] {
            assert!(joined.contains(kept), "{joined}");
        }
    }

    #[test]
    fn log_line_as_plugin() {
        let home = dirs::home_dir().unwrap();
        let path = home.join("games");
        let line = line_of(
            &Record::builder()
                .target("vaultime_lib::phone")
                .args(format_args!("opened {}", path.display()))
                .build(),
        );
        assert!(line.starts_with("[vaultime_lib::phone] opened ~"), "{line}");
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
