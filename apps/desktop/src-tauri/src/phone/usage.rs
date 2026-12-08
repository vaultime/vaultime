// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The usage plugin of the Android app, whose Kotlin side reads usage
//! access, the usage history, the apps and their icons, and the commands
//! that read play from it.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::plugin::{PluginHandle, TauriPlugin};
use tauri::{Manager, State, Wry};

use crate::AppContext;
use crate::assets::AssetManager;
use crate::constants::{
    APP_ICON_DRAW_PX, APP_ICONS_DIR, USAGE_CLOCK_LOG_FILE, USAGE_CLOCK_LOG_POLL_MS,
    USAGE_CLOCK_LOG_WAIT_MS, USAGE_JOURNAL_DIR,
};
use crate::db::connection::Database;
use crate::db::models::Game;
use crate::db::repo::devices;
use crate::error::{Result, VaultimeError};
use crate::tracking::usage::games::PhoneApp;
use crate::tracking::usage::{
    self, ClockLog, PhoneClock, RawUsageEvent, UsageRead, games, journal,
};

/// The Kotlin side of the plugin.
pub(crate) struct Usage(PluginHandle<Wry>);

pub(crate) fn plugin() -> TauriPlugin<Wry> {
    tauri::plugin::Builder::new("usage")
        .setup(|app, api| {
            #[cfg(target_os = "android")]
            app.manage(Usage(
                api.register_android_plugin("org.vaultime.app", "UsagePlugin")?,
            ));
            #[cfg(not(target_os = "android"))]
            let _ = (app, api);
            Ok(())
        })
        .build()
}

impl Usage {
    fn run<T: DeserializeOwned>(&self, command: &str, payload: impl Serialize) -> Result<T> {
        self.0.run_mobile_plugin(command, payload).map_err(|error| {
            VaultimeError::Tracking(format!("the phone did not answer {command}: {error}"))
        })
    }

    pub(crate) fn access(&self) -> Result<bool> {
        #[derive(Deserialize)]
        struct Access {
            granted: bool,
        }
        Ok(self.run::<Access>("access", json!({}))?.granted)
    }

    /// The id of this phone that every install of Vaultime on it shares,
    /// None where Android gives the app none.
    fn phone_id(&self) -> Result<Option<String>> {
        #[derive(Deserialize)]
        struct AppId {
            id: Option<String>,
        }
        Ok(self
            .run::<AppId>("appId", json!({}))?
            .id
            .as_deref()
            .and_then(usage::phone_id))
    }

    /// The phone's clock, None on a phone that keeps no count of its starts.
    fn clock(&self) -> Result<Option<PhoneClock>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Clocks {
            boot: Option<i64>,
            wall_ms: i64,
            since_boot_ms: i64,
        }
        let clocks = self.run::<Clocks>("clock", json!({}))?;
        Ok(clocks
            .boot
            .map(|boot| PhoneClock::new(boot, clocks.wall_ms, clocks.since_boot_ms)))
    }

    /// Has the phone note its clock in the clock log, where the log lacks it.
    fn note_clock(&self) -> Result<()> {
        self.run::<IgnoredAny>("noteClock", json!({}))?;
        Ok(())
    }

    fn events(&self, from_ms: i64, to_ms: i64, packages: &[String]) -> Result<Vec<RawUsageEvent>> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Range<'a> {
            from_ms: i64,
            to_ms: i64,
            packages: &'a [String],
        }
        #[derive(Deserialize)]
        struct Events {
            events: Vec<RawUsageEvent>,
        }
        let range = Range {
            from_ms,
            to_ms,
            packages,
        };
        Ok(self.run::<Events>("events", range)?.events)
    }

    fn icon(&self, package: &str) -> Result<Vec<u8>> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Icon<'a> {
            package_name: &'a str,
            size_px: u32,
        }
        #[derive(Deserialize)]
        struct Png {
            png: String,
        }
        let icon = Icon {
            package_name: package,
            size_px: APP_ICON_DRAW_PX,
        };
        let png = self.run::<Png>("icon", icon)?.png;
        STANDARD.decode(png).map_err(|error| {
            VaultimeError::Asset(format!("the icon of {package} does not read: {error}"))
        })
    }
}

/// The phone's clock log at `path` once it holds `clock`, the phone's clock
/// now. A set of the clock reaches the log a moment after Android told the
/// phone, so a read right after it waits up to `USAGE_CLOCK_LOG_WAIT_MS`,
/// then has the phone note the clock itself, at a moment the log cannot
/// tell, so that a later restart still finds where the clock stood.
fn clock_log(usage: &Usage, path: &Path, clock: Option<PhoneClock>) -> ClockLog {
    let mut log = ClockLog::read(path);
    let Some(clock) = clock else {
        return log;
    };
    let waited = Instant::now();
    while !log.holds(clock) {
        if waited.elapsed() >= Duration::from_millis(USAGE_CLOCK_LOG_WAIT_MS) {
            log::warn!("the clock log lacks the phone's clock, which the phone notes now");
            if let Err(error) = usage.note_clock() {
                log::warn!("{error}");
            }
            return ClockLog::read(path);
        }
        std::thread::sleep(Duration::from_millis(USAGE_CLOCK_LOG_POLL_MS));
        log = ClockLog::read(path);
    }
    log
}

/// Held through a read, so one that starts while another runs, like the
/// read at start and the page's first, reads after it from where it
/// stopped, instead of finding its start gone and reporting nothing held.
static READING: Mutex<()> = Mutex::new(());

/// Reads the usage history since the last read, from the journal and from
/// Android, into sessions. Without usage access Android hands over nothing,
/// so nothing moves until the player gives it.
pub(crate) fn read_now(usage: &Usage, db: &Database, context: &AppContext) -> Result<UsageRead> {
    let _reading = READING.lock().unwrap_or_else(PoisonError::into_inner);
    let packages = games::packages(db)?;
    let journal_dir = context.app_dir.join(USAGE_JOURNAL_DIR);
    journal::leave_packages(&journal_dir, &packages);
    if packages.is_empty() || !usage.access()? {
        return Ok(UsageRead {
            sessions: 0,
            read_until_ms: usage::read_until(db)?,
            waiting: Vec::new(),
            clock_guess: usage::clock_guess(db)?,
        });
    }
    // Without it the read still counts, its play only does not meet the
    // play an earlier install on this phone read.
    match usage.phone_id() {
        Ok(Some(phone_id)) => devices::note_phone_id(db, &context.device_id, &phone_id)?,
        Ok(None) => log::warn!("Android gives Vaultime no id of this phone"),
        Err(error) => log::warn!("{error}"),
    }
    let now_ms = chrono::Utc::now().timestamp_millis();
    // Without the clock the read still counts, it only follows no clock set
    // since the last one.
    let clock = usage
        .clock()
        .inspect_err(|error| log::warn!("{error}"))
        .ok()
        .flatten();
    let log = clock_log(usage, &context.app_dir.join(USAGE_CLOCK_LOG_FILE), clock);
    let start = usage::read_start(db, clock, &log, now_ms)?;
    let from_ms = start.fetch_from_ms();
    let live = usage.events(from_ms, now_ms, start.packages())?;
    let events = journal::read_before(&journal_dir, (from_ms, now_ms), live, |copied_in| {
        start.known_moved_since(copied_in)
    });
    // The phone's tracker, whose pins wait while its key does.
    let read = crate::integrity::ledger::recording(|| {
        usage::read(db, &context.device_id, start, clock, &events, now_ms)
    })?;
    if let Some(read_until_ms) = read.read_until_ms {
        journal::prune(&journal_dir, usage::reread_from(read_until_ms));
    }
    Ok(read)
}

/// Whether the player gave Vaultime usage access.
#[tauri::command(async)]
pub fn usage_access(usage: State<'_, Usage>) -> Result<bool> {
    usage.access()
}

/// Opens the page of Android's settings where usage access is given.
#[tauri::command(async)]
pub fn open_usage_access(usage: State<'_, Usage>) -> Result<()> {
    usage.run::<IgnoredAny>("openAccessSettings", json!({}))?;
    Ok(())
}

/// Opens App info of Vaultime, where Android lets the player allow usage
/// access for an app installed from a file.
#[tauri::command(async)]
pub fn open_app_info(usage: State<'_, Usage>) -> Result<()> {
    usage.run::<IgnoredAny>("openAppInfo", json!({}))?;
    Ok(())
}

/// Whether Android pauses Vaultime once it stays unopened for months, which
/// stops the daily copy of the usage history.
#[tauri::command(async)]
pub fn pauses_when_unused(usage: State<'_, Usage>) -> Result<bool> {
    #[derive(Deserialize)]
    struct Pauses {
        pauses: bool,
    }
    Ok(usage.run::<Pauses>("pausesWhenUnused", json!({}))?.pauses)
}

/// Opens the switch in Android's settings that lets it pause Vaultime.
#[tauri::command(async)]
pub fn open_pause_settings(usage: State<'_, Usage>) -> Result<()> {
    usage.run::<IgnoredAny>("openPauseSettings", json!({}))?;
    Ok(())
}

/// Reads play from the usage history since the last read.
#[tauri::command(async)]
pub fn read_usage(
    usage: State<'_, Usage>,
    db: State<'_, Arc<Database>>,
    context: State<'_, AppContext>,
) -> Result<UsageRead> {
    read_now(&usage, &db, &context)
}

/// Takes away the line about play whose times a read guessed while it still
/// names `shown`, and says what it names after.
#[tauri::command(async)]
pub fn hide_clock_guess(
    db: State<'_, Arc<Database>>,
    shown: usage::ClockGuess,
) -> Result<Option<usage::ClockGuess>> {
    usage::hide_clock_guess(&db, shown)
}

/// The apps of the phone to pick games from, games first.
#[tauri::command(async)]
pub fn list_phone_apps(
    usage: State<'_, Usage>,
    db: State<'_, Arc<Database>>,
) -> Result<Vec<PhoneApp>> {
    #[derive(Deserialize)]
    struct Apps {
        apps: Vec<PhoneApp>,
    }
    games::offer(&db, usage.run::<Apps>("apps", json!({}))?.apps)
}

/// An app the player picked as a game.
#[derive(Debug, Deserialize)]
pub struct PickedApp {
    package: String,
    label: String,
}

/// Adds the apps the player picked as games, each with its icon as cover.
#[tauri::command(async)]
pub fn add_phone_games(
    usage: State<'_, Usage>,
    db: State<'_, Arc<Database>>,
    assets: State<'_, AssetManager>,
    context: State<'_, AppContext>,
    apps: Vec<PickedApp>,
) -> Result<Vec<Game>> {
    let icons_dir = context.app_dir.join(APP_ICONS_DIR);
    apps.iter()
        .map(|app| {
            let png = usage
                .icon(&app.package)
                .inspect_err(|error| log::warn!("{error}"))
                .ok();
            games::add(
                &db,
                &assets,
                &icons_dir,
                &app.package,
                &app.label,
                png.as_deref(),
            )
        })
        .collect()
}
