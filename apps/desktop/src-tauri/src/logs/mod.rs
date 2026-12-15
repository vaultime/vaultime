// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Vaultime's log. A desktop logs through the log plugin, to the console
//! and to rotated files in the app's log folder. A phone and Game Mode log
//! through one logger of the process, see `file`, which writes the files
//! the plugin writes, by their name, size and number: a phone, as work in
//! the background may run in the process before the window and the plugin
//! would set a second logger, and Game Mode, which runs without Tauri, with
//! the desktop's lines. A phone saves its files joined into one, see
//! `joined`. Every line writes the home folder as `~`.
//!
//! Every desktop builds the plugin, only a phone and Linux the logger, and
//! only a phone joins its files, so each part sits in a module of its own
//! with its platforms.

#[cfg(any(mobile, target_os = "linux", test))]
mod file;
#[cfg(any(mobile, test))]
mod joined;

#[cfg(any(mobile, target_os = "linux", test))]
pub use file::{Style, attach};
#[cfg(any(mobile, test))]
pub use joined::save_logs;

use log::LevelFilter;

/// The level every log keeps from.
const LEVEL: LevelFilter = LevelFilter::Info;

/// Logs to the console and to rotated files in the app's log folder, each
/// line as `desktop_line` writes it.
#[cfg(desktop)]
pub(crate) fn plugin<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
    use tauri_plugin_log::{RotationStrategy, Target, TargetKind};

    use crate::constants::{LOG_FILE_STEM, LOG_FILES_KEPT, LOG_MAX_FILE_BYTES};

    tauri_plugin_log::Builder::new()
        .format(|out, message, record| {
            out.finish(format_args!(
                "{}",
                desktop_line(record.target(), record.level(), message)
            ));
        })
        .level(LEVEL)
        .targets([
            Target::new(TargetKind::Stdout),
            Target::new(TargetKind::LogDir {
                file_name: Some(LOG_FILE_STEM.into()),
            }),
        ])
        .max_file_size(LOG_MAX_FILE_BYTES)
        .rotation_strategy(RotationStrategy::KeepSome(LOG_FILES_KEPT))
        .build()
}

/// The page's log through the logger of the process, which `attach` sets
/// up once, as work in the background may run in the process before the
/// window and the plugin would set a second one.
#[cfg(mobile)]
pub(crate) fn plugin<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
    tauri_plugin_log::Builder::new().skip_logger().build()
}

/// A line as a desktop writes it, `[date][time][target][LEVEL] message`
/// by the time in UTC, as the log plugin writes it but with the home folder
/// written as `~`.
#[cfg(desktop)]
fn desktop_line(target: &str, level: log::Level, message: &std::fmt::Arguments<'_>) -> String {
    let message = message.to_string();
    format!(
        "{}[{target}][{level}] {}",
        chrono::Utc::now().format("[%Y-%m-%d][%H:%M:%S]"),
        crate::paths::without_home(&message)
    )
}
