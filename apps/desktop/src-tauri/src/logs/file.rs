// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The logger of a process without the log plugin, a phone or Game Mode:
//! one for the whole process, set up once, which writes the files the
//! plugin writes and the lines of the device, see `Style`. A write that
//! fails says so on the standard error and never panics.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once, PoisonError};

use log::{Log, Metadata, Record};

use super::LEVEL;
use crate::constants::{LOG_FILE_STEM, LOG_FILES_KEPT, LOG_MAX_FILE_BYTES};

/// The extension of the log files, as the log plugin names them.
pub(super) const LOG_EXTENSION: &str = "log";

/// How the lines of a log read and where else each goes.
#[derive(Debug, Clone, Copy)]
pub enum Style {
    /// As the log plugin writes on a phone, `[target] message`, also to
    /// logcat on Android, which adds the time and the level.
    #[cfg(any(mobile, test))]
    Phone,
    /// As a desktop writes, see `desktop_line`, also to the standard error,
    /// which the system's journal keeps.
    #[cfg(desktop)]
    Desktop,
}

impl Style {
    /// Writes `record` where this style logs besides the files, and returns
    /// its line for them.
    fn echo(self, record: &Record<'_>) -> String {
        match self {
            #[cfg(any(mobile, test))]
            Self::Phone => {
                let line = phone_line(record);
                #[cfg(target_os = "android")]
                android_logger::log(
                    &Record::builder()
                        .level(record.level())
                        .target(record.target())
                        .module_path(record.module_path())
                        .args(format_args!("{line}"))
                        .build(),
                );
                line
            }
            #[cfg(desktop)]
            Self::Desktop => {
                let line = super::desktop_line(record.target(), record.level(), record.args());
                crate::boot::to_stderr(&line);
                line
            }
        }
    }
}

/// Sets the process's logger up once, writing into `folder` in `style`. On
/// a phone the window's start or a pass in the background comes first, and
/// the log plugin is built without one. A process takes only one logger, so
/// later calls change nothing, and a logger set before, as in tests, stays.
pub fn attach(folder: &Path, style: Style) {
    static ATTACHED: Once = Once::new();
    ATTACHED.call_once(|| {
        if log::set_boxed_logger(Box::new(FileLog::open(folder, style))).is_ok() {
            log::set_max_level(LEVEL);
        }
    });
}

/// Writes each line in its style, into the rotated files where they opened.
struct FileLog {
    style: Style,
    file: Mutex<Option<Rotating>>,
}

impl FileLog {
    fn open(folder: &Path, style: Style) -> Self {
        let file = match Rotating::open(folder, LOG_MAX_FILE_BYTES, LOG_FILES_KEPT) {
            Ok(file) => Some(file),
            Err(error) => {
                crate::boot::to_stderr(&format!("the log file did not open: {error}"));
                None
            }
        };
        Self {
            style,
            file: Mutex::new(file),
        }
    }
}

impl Log for FileLog {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= LEVEL
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = self.style.echo(record);
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(file) = file.as_mut()
            && let Err(error) = file.write_line(&line)
        {
            crate::boot::to_stderr(&format!("the log file failed: {error}"));
        }
    }

    // Each line goes to the file whole, nothing waits in a buffer.
    fn flush(&self) {}
}

/// The line of `record` as the log plugin writes it on a phone.
#[cfg(any(mobile, test))]
fn phone_line(record: &Record<'_>) -> String {
    let message = record.args().to_string();
    format!(
        "[{}] {}",
        record.target(),
        crate::paths::without_home(&message)
    )
}

/// The log file, `LOG_FILE_STEM` in its folder, renamed with the time
/// before a line takes it past `max_bytes`, of which the newest `kept`
/// stay beside it, as the log plugin names, rotates and keeps them.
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
        Ok(Self {
            folder: folder.to_owned(),
            file,
            written,
            max_bytes,
            kept,
        })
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

    /// Writes `line`, into a new file where it would take this one past
    /// `max_bytes`, as in a file an earlier run filled. A line longer than
    /// that goes whole into an empty file. Where an old file that should go
    /// stays, the line is still written and the error says so.
    fn write_line(&mut self, line: &str) -> io::Result<()> {
        let bytes = format!("{line}\n");
        let length = bytes.len() as u128;
        let mut pruned = Ok(());
        if self.written > 0 && self.written + length > self.max_bytes {
            self.rotate()?;
            pruned = self.prune().map_err(|error| {
                io::Error::new(error.kind(), format!("an old one was not removed: {error}"))
            });
        }
        self.file.write_all(bytes.as_bytes())?;
        self.written += length;
        pruned
    }

    /// Renames the full file with the time and starts a new one.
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
        // Gone where a rotation whose new file did not open renamed it.
        match fs::rename(Self::path(&self.folder), renamed) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        self.file = Self::current(&self.folder)?;
        self.written = 0;
        Ok(())
    }

    /// Removes the renamed files but the newest `kept`.
    fn prune(&self) -> io::Result<()> {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The names of the files in `folder`, sorted.
    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn log_rotates_keeping_newest() {
        let dir = crate::test_support::scratch("logs-rotate");
        let folder = dir.join("logs");
        let mut log = Rotating::open(&folder, 10, 2).unwrap();
        for line in ["first line", "second line", "third line", "fourth line"] {
            log.write_line(line).unwrap();
        }
        let names = names(&folder);
        assert_eq!(names.len(), 3, "{names:?}");
        assert!(names.contains(&format!("{LOG_FILE_STEM}.log")));
        assert_eq!(
            fs::read_to_string(Rotating::path(&folder)).unwrap(),
            "fourth line\n"
        );
        // The joined log holds the kept ones.
        let to = dir.join("log.txt");
        super::super::save_logs(&folder, &to).unwrap();
        let joined = fs::read_to_string(&to).unwrap();
        assert!(!joined.contains("first line"), "{joined}");
        for kept in ["second line", "third line", "fourth line"] {
            assert!(joined.contains(kept), "{joined}");
        }
    }

    #[test]
    fn rotates_before_passing_size() {
        let dir = crate::test_support::scratch("logs-size");
        let folder = dir.join("logs");
        fs::create_dir_all(&folder).unwrap();
        // A full file of an earlier run.
        fs::write(Rotating::path(&folder), "0123456789\n").unwrap();
        let mut log = Rotating::open(&folder, 11, 3).unwrap();
        log.write_line("next run").unwrap();
        assert_eq!(names(&folder).len(), 2);
        assert_eq!(
            fs::read_to_string(Rotating::path(&folder)).unwrap(),
            "next run\n"
        );
        // One more fits, as it takes the file to its size and no further.
        log.write_line("o").unwrap();
        assert_eq!(names(&folder).len(), 2);
        // A longer line goes into a new file whole, and the next after it.
        log.write_line("a line past the size").unwrap();
        assert_eq!(names(&folder).len(), 3);
        log.write_line("x").unwrap();
        assert_eq!(names(&folder).len(), 4);
        assert_eq!(fs::read_to_string(Rotating::path(&folder)).unwrap(), "x\n");
    }

    #[test]
    fn rotates_after_file_gone() {
        let dir = crate::test_support::scratch("logs-gone");
        let folder = dir.join("logs");
        let mut log = Rotating::open(&folder, 10, 2).unwrap();
        log.write_line("first line").unwrap();
        // As after a rotation whose new file did not open.
        fs::rename(Rotating::path(&folder), dir.join("moved.log")).unwrap();
        log.write_line("second line").unwrap();
        assert_eq!(
            fs::read_to_string(Rotating::path(&folder)).unwrap(),
            "second line\n"
        );
    }

    #[test]
    fn prune_failure_keeps_line() {
        let dir = crate::test_support::scratch("logs-prune");
        let folder = dir.join("logs");
        // The oldest name, which no file removal takes.
        fs::create_dir_all(folder.join(format!("{LOG_FILE_STEM}_0000-01-01_00-00-00.log")))
            .unwrap();
        let mut log = Rotating::open(&folder, 10, 1).unwrap();
        log.write_line("first line").unwrap();
        let failed = log.write_line("second line").unwrap_err();
        assert!(failed.to_string().contains("not removed"), "{failed}");
        assert_eq!(
            fs::read_to_string(Rotating::path(&folder)).unwrap(),
            "second line\n"
        );
    }

    #[test]
    fn phone_line_as_plugin() {
        let home = dirs::home_dir().unwrap();
        let path = home.join("games");
        let line = phone_line(
            &Record::builder()
                .target("vaultime_lib::phone")
                .args(format_args!("opened {}", path.display()))
                .build(),
        );
        assert!(line.starts_with("[vaultime_lib::phone] opened ~"), "{line}");
    }

    #[cfg(desktop)]
    #[test]
    fn writes_desktop_lines() {
        let folder = crate::test_support::scratch("logs-desktop");
        let log = FileLog::open(&folder, Style::Desktop);
        let home = dirs::home_dir().unwrap();
        log.log(
            &Record::builder()
                .args(format_args!("runs for Game Mode in {}", home.display()))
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
        let written = fs::read_to_string(folder.join("Vaultime.log")).unwrap();
        assert_eq!(written.lines().count(), 1, "{written}");
        // `[2026-12-15][19:04:05]`, then the target and the level.
        let (stamp, rest) = written.split_at("[2026-12-15][19:04:05]".len());
        assert!(
            chrono::NaiveDateTime::parse_from_str(stamp, "[%Y-%m-%d][%H:%M:%S]").is_ok(),
            "{written}"
        );
        assert_eq!(
            rest,
            "[vaultime::game_mode][INFO] runs for Game Mode in ~\n"
        );
    }

    #[test]
    fn log_without_file_goes_on() {
        let dir = crate::test_support::scratch("logs-blocked");
        fs::create_dir_all(&dir).unwrap();
        // A file where the folder should be.
        let folder = dir.join("logs");
        fs::write(&folder, "").unwrap();
        let log = FileLog::open(&folder, Style::Phone);
        assert!(log.file.lock().unwrap().is_none());
        log.log(
            &Record::builder()
                .args(format_args!("lost"))
                .level(log::Level::Warn)
                .build(),
        );
    }
}
