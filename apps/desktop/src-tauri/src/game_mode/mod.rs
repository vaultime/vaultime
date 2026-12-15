// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! A start for the Steam Deck's Game Mode, where gamescope runs the screen
//! and no desktop starts Vaultime: `--game-mode` runs the tracker, the
//! ledger, discovery, backups, the sync folder and pairing without Tauri,
//! so without the window, the tray, the updater, the login item or a
//! dialog, see `runner`. A plugin of the Deck's own starts it, and its exit
//! code says why it did not run: no data folder yet, a database that needs
//! a restore, no session bus, which keeps a second Vaultime out, another
//! Vaultime running, or a `DISPLAY` that is not gamescope's. A refused
//! start writes its reason to the standard error, which the system's
//! journal keeps. It ends as a quit from the tray ends at a signal and once
//! gamescope's display stops answering, as at the end of Game Mode. The
//! plugin's panel reads its status from a socket, see `socket`. A start
//! in Desktop Mode waits for the Vaultime of Game Mode to end, see
//! `handover`, and names its own program for the plugin, see `launch`.

mod handover;
mod launch;
mod logfile;
mod runner;
mod socket;

use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use zbus::fdo::{RequestNameFlags, RequestNameReply};

use crate::constants::{
    DATABASE_FILE, GAME_MODE_ARG, GAME_MODE_EXIT_ALREADY_RUNNING, GAME_MODE_EXIT_FAILED,
    GAME_MODE_EXIT_NEEDS_RESTORE, GAME_MODE_EXIT_NO_DATA_FOLDER, GAME_MODE_EXIT_NO_GAMESCOPE,
    GAME_MODE_EXIT_NO_SESSION_BUS, GAME_MODE_HANDOVER_WAIT_SECS,
};
use crate::platform::gamescope;

/// What the single instance plugin adds to the app's identifier for the
/// name a running Vaultime owns on the session bus.
const SINGLE_INSTANCE_SUFFIX: &str = ".SingleInstance";

/// Why a Game Mode start does not run, each with its exit code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    NoDataFolder,
    NeedsRestore,
    NoSessionBus,
    AlreadyRunning,
    NoGamescope,
    /// Any other reason, which the log names.
    Failed,
}

impl Refusal {
    pub(crate) fn code(self) -> i32 {
        match self {
            Self::NoDataFolder => GAME_MODE_EXIT_NO_DATA_FOLDER,
            Self::NeedsRestore => GAME_MODE_EXIT_NEEDS_RESTORE,
            Self::NoSessionBus => GAME_MODE_EXIT_NO_SESSION_BUS,
            Self::AlreadyRunning => GAME_MODE_EXIT_ALREADY_RUNNING,
            Self::NoGamescope => GAME_MODE_EXIT_NO_GAMESCOPE,
            Self::Failed => GAME_MODE_EXIT_FAILED,
        }
    }

    fn reason(self) -> &'static str {
        match self {
            Self::NoDataFolder => {
                "Vaultime has no data folder yet. Open it once in Desktop Mode first."
            }
            Self::NeedsRestore => {
                "Vaultime's database does not open. Open Vaultime in Desktop Mode, which offers to restore a backup."
            }
            Self::NoSessionBus => {
                "No session bus answers, which keeps a second Vaultime out. Start Vaultime with DBUS_SESSION_BUS_ADDRESS and XDG_RUNTIME_DIR of the account."
            }
            Self::AlreadyRunning => "Another Vaultime runs for this account.",
            Self::NoGamescope => {
                "DISPLAY names no display gamescope keeps its focus on. Start Vaultime with the DISPLAY of gamescope's first Xwayland."
            }
            Self::Failed => "Vaultime could not start. Its log says why.",
        }
    }

    /// Says why, to the log and the standard error, and returns the exit
    /// code of this refusal.
    pub(crate) fn say(self) -> i32 {
        log::error!("{}", self.reason());
        crate::boot::to_stderr(&format!("vaultime: {}", self.reason()));
        self.code()
    }

    /// Ends the process with the exit code of this refusal, saying why.
    pub(crate) fn exit(self) -> ! {
        std::process::exit(self.say());
    }
}

/// What the session bus said to the name a running Vaultime owns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bus {
    /// No session bus answered.
    Missing,
    /// Another process owns the name.
    Taken,
    /// This process owns it now.
    Owned,
}

/// Whether this start asks for Game Mode.
pub(crate) fn asked() -> bool {
    std::env::args().any(|arg| arg == GAME_MODE_ARG)
}

/// The name a running Vaultime of the app with `identifier` owns on the
/// session bus.
fn bus_name(identifier: &str) -> String {
    format!("{identifier}{SINGLE_INSTANCE_SUFFIX}")
}

/// Names this Vaultime's program in the data folder `app_dir` for a plugin
/// that starts it in Game Mode, see `launch`.
pub(crate) fn write_launch(app_dir: &Path) {
    if let Err(error) = launch::write(app_dir) {
        log::warn!("a plugin of Game Mode does not find this Vaultime: {error}");
    }
}

/// The process of a Vaultime of Game Mode that still runs at a desktop
/// start of the app with `identifier` after the wait for it to end, see
/// `handover`. A start `from_login_item` waits until it ended, as it may
/// show no message.
pub(crate) fn still_runs(identifier: &str, from_login_item: bool) -> Option<u32> {
    let wait = (!from_login_item).then(|| Duration::from_secs(GAME_MODE_HANDOVER_WAIT_SECS));
    handover::wait(&bus_name(identifier), wait)
}

/// How the player ends the Vaultime of Game Mode with process `pid`, see
/// `handover::how_to_end`.
pub(crate) fn how_to_end(pid: u32) -> String {
    handover::how_to_end(pid)
}

/// Runs for Game Mode, for the app with `identifier`, once it may, see
/// `runner`, and ends the process with the exit code: that of the refusal
/// when it may not, see `decide`. It owns the name of a running Vaultime on
/// the session bus for as long as it runs. Nothing in this run asks the
/// credential store to unlock, as no player is in front to answer.
pub(crate) fn run(identifier: &str) -> ! {
    crate::secure_storage::never_ask();
    let data_folder = dirs::data_dir().map(|folder| folder.join(identifier));
    let decided = decide(
        data_folder.as_deref().is_some_and(has_database),
        || gamescope::session_display().is_some(),
        || own_bus_name(&bus_name(identifier)),
    );
    if let Err(refusal) = decided {
        refusal.exit();
    }
    let (Some(folder), Some(display)) = (data_folder, gamescope::session_display()) else {
        Refusal::Failed.exit();
    };
    logfile::start(&folder);
    let code = runner::run(folder, display);
    log::logger().flush();
    std::process::exit(code);
}

/// Whether the data folder at `folder` holds Vaultime's database, which
/// only a start in Desktop Mode makes, with the onboarding, the login item
/// and the place of the first backup.
fn has_database(folder: &Path) -> bool {
    folder.join(DATABASE_FILE).is_file()
}

/// Whether a start runs, by whether its data folder holds a `database`,
/// then whether `DISPLAY` is gamescope's, then what the session bus says to
/// its name, each asked only once the one before passed.
fn decide(
    database: bool,
    gamescope: impl FnOnce() -> bool,
    bus: impl FnOnce() -> Bus,
) -> Result<(), Refusal> {
    if !database {
        return Err(Refusal::NoDataFolder);
    }
    if !gamescope() {
        return Err(Refusal::NoGamescope);
    }
    match bus() {
        Bus::Missing => Err(Refusal::NoSessionBus),
        Bus::Taken => Err(Refusal::AlreadyRunning),
        Bus::Owned => Ok(()),
    }
}

/// The connection that owns the name of a running Vaultime.
static BUS: OnceLock<zbus::blocking::Connection> = OnceLock::new();

/// Asks the session bus for `name`, kept while this process runs, so no
/// other Vaultime starts for the account meanwhile. A desktop start finds it
/// taken as by the single instance plugin's own.
fn own_bus_name(name: &str) -> Bus {
    let Ok(connection) = zbus::blocking::Connection::session() else {
        return Bus::Missing;
    };
    match connection.request_name_with_flags(name, RequestNameFlags::DoNotQueue.into()) {
        Ok(RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner) => {
            let _ = BUS.set(connection);
            Bus::Owned
        }
        Ok(RequestNameReply::Exists | RequestNameReply::InQueue) => Bus::Taken,
        // A bus that does not answer keeps no second Vaultime out either.
        Err(error) => {
            crate::boot::to_stderr(&format!(
                "vaultime: the session bus did not answer: {error}"
            ));
            Bus::Missing
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn never<T>() -> T {
        panic!("asked after a check that failed")
    }

    #[test]
    fn each_check_has_code() {
        assert_eq!(
            decide(false, never, never),
            Err(Refusal::NoDataFolder),
            "no data folder yet"
        );
        assert_eq!(decide(true, || false, never), Err(Refusal::NoGamescope));
        assert_eq!(
            decide(true, || true, || Bus::Missing),
            Err(Refusal::NoSessionBus)
        );
        assert_eq!(
            decide(true, || true, || Bus::Taken),
            Err(Refusal::AlreadyRunning)
        );
        assert_eq!(decide(true, || true, || Bus::Owned), Ok(()));
    }

    #[test]
    fn exit_codes_differ() {
        let refusals = [
            Refusal::NoDataFolder,
            Refusal::NeedsRestore,
            Refusal::NoSessionBus,
            Refusal::AlreadyRunning,
            Refusal::NoGamescope,
            Refusal::Failed,
        ];
        let mut codes: Vec<i32> = refusals.iter().map(|refusal| refusal.code()).collect();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), refusals.len());
        assert!(!codes.contains(&0), "0 is a run that ended as asked");
    }

    #[test]
    fn data_folder_needs_database() {
        let folder = crate::test_support::scratch("game-mode-data");
        assert!(!has_database(&folder));
        std::fs::create_dir_all(&*folder).unwrap();
        assert!(!has_database(&folder), "an empty folder");
        std::fs::write(folder.join(DATABASE_FILE), b"").unwrap();
        assert!(has_database(&folder));
    }

    #[test]
    fn bus_name_is_plugins() {
        // The single instance plugin's name of a running Vaultime.
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
        let identifier = config["identifier"].as_str().unwrap();
        assert_eq!(bus_name(identifier), "com.vaultime.app.SingleInstance");
    }
}
