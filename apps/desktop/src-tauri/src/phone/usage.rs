// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The usage plugin of the Android app, whose Kotlin side reads usage
//! access, the usage history, the apps and their icons, the commands that
//! read play from it, and the phone as the window asks it.

use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::plugin::{PluginHandle, TauriPlugin};
use tauri::{AppHandle, Manager, State, Wry};

use super::side::{self, Clocks, PhoneSide};
use crate::AppContext;
use crate::assets::AssetManager;
use crate::cloud::home::OnLink;
use crate::constants::{APP_ICON_DRAW_PX, APP_ICONS_DIR};
use crate::db::connection::Database;
use crate::db::models::Game;
use crate::error::{Result, VaultimeError};
use crate::pairing::net::HomeNet;
use crate::tracking::usage::games::PhoneApp;
use crate::tracking::usage::{self, PhoneClock, RawUsageEvent, UsageRead, games};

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
        Ok(self.run::<Clocks>("clock", json!({}))?.clock())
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

/// The phone as the window asks it, through the usage and network plugins.
pub(crate) struct Plugins(pub(crate) AppHandle);

impl Plugins {
    fn usage(&self) -> Result<State<'_, Usage>> {
        self.0
            .try_state::<Usage>()
            .ok_or_else(|| VaultimeError::Tracking("this device has no usage plugin".into()))
    }
}

impl PhoneSide for Plugins {
    fn access(&self) -> Result<bool> {
        self.usage()?.access()
    }

    fn phone_id(&self) -> Result<Option<String>> {
        self.usage()?.phone_id()
    }

    fn clock(&self) -> Result<Option<PhoneClock>> {
        self.usage()?.clock()
    }

    fn note_clock(&self) -> Result<()> {
        self.usage()?.note_clock()
    }

    fn events(&self, from_ms: i64, to_ms: i64, packages: &[String]) -> Result<Vec<RawUsageEvent>> {
        self.usage()?.events(from_ms, to_ms, packages)
    }

    fn now_ms(&self) -> i64 {
        chrono::Utc::now().timestamp_millis()
    }

    fn home_allowed(&self) -> Result<bool> {
        super::network::home_allowed(&self.0)
    }

    fn home_networks(&self) -> Vec<HomeNet> {
        super::network::home_networks(&self.0)
    }

    fn on_link(&self) -> Vec<OnLink> {
        super::network::on_link(&self.0)
    }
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
    app: AppHandle,
    db: State<'_, Arc<Database>>,
    context: State<'_, AppContext>,
) -> Result<UsageRead> {
    side::read_now(&Plugins(app.clone()), &db, &context)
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
