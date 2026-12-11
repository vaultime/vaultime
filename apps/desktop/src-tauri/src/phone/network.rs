// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The network plugin of the Android app, whose Kotlin side says whether
//! Vaultime may reach devices at home and asks the player for it. Android
//! 17 lets a connection there only time out without it.

use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::json;
use tauri::plugin::{PluginHandle, TauriPlugin};
use tauri::{AppHandle, Manager, State, Wry};

use crate::cloud::home::{OnLink, at_home};
use crate::commands::on_blocking_pool;
use crate::error::{Result, VaultimeError};
#[cfg(target_os = "android")]
use crate::pairing::net::HomeNet;

/// The Kotlin side of the plugin.
pub(crate) struct Network(PluginHandle<Wry>);

pub(crate) fn plugin() -> TauriPlugin<Wry> {
    tauri::plugin::Builder::new("network")
        .setup(|app, api| {
            #[cfg(target_os = "android")]
            app.manage(Network(
                api.register_android_plugin("org.vaultime.app", "NetworkPlugin")?,
            ));
            #[cfg(not(target_os = "android"))]
            let _ = (app, api);
            Ok(())
        })
        .build()
}

impl Network {
    /// Runs `command`, which answers whether devices at home may be reached.
    fn granted(&self, command: &str) -> Result<bool> {
        #[derive(Deserialize)]
        struct Granted {
            granted: bool,
        }
        self.0
            .run_mobile_plugin::<Granted>(command, json!({}))
            .map(|answer| answer.granted)
            .map_err(|error| {
                VaultimeError::Cloud(format!("the phone did not answer {command}: {error}"))
            })
    }
}

/// Whether Vaultime may reach devices at home now, as a sync with a paired
/// computer does, or why the phone did not say.
#[cfg(target_os = "android")]
pub(crate) fn home_allowed<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Result<bool> {
    app.try_state::<Network>()
        .ok_or_else(|| VaultimeError::Cloud("this device has no network plugin".into()))?
        .granted("localNetwork")
}

/// The phone's networks at home as Android tells them: its addresses on
/// Wi-Fi or Ethernet, never on mobile data or through a VPN. Android tells
/// no router without the location permission, which Vaultime never asks
/// for, so a phone knows a network by its range alone.
#[cfg(target_os = "android")]
pub(crate) fn home_networks<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Vec<HomeNet> {
    #[derive(Deserialize)]
    struct Found {
        networks: Vec<Address>,
    }
    #[derive(Deserialize)]
    struct Address {
        address: std::net::Ipv4Addr,
        prefix: u8,
    }
    let Some(network) = app.try_state::<Network>() else {
        return Vec::new();
    };
    match network
        .0
        .run_mobile_plugin::<Found>("homeNetworks", json!({}))
    {
        Ok(found) => found
            .networks
            .into_iter()
            .filter_map(|found| HomeNet::at_home(found.address, found.prefix, None))
            .collect(),
        Err(error) => {
            log::warn!("the phone did not tell its networks: {error}");
            Vec::new()
        }
    }
}

/// Whether Vaultime may reach the server at `address` without asking.
#[tauri::command]
pub async fn may_reach_server(app: AppHandle, address: String) -> Result<bool> {
    reach(app, address, "localNetwork").await
}

/// Asks the player for the network at home when the server at `address`
/// stands there and Android still lets Vaultime ask. Says whether Vaultime
/// may reach it now.
#[tauri::command]
pub async fn allow_server(app: AppHandle, address: String) -> Result<bool> {
    reach(app, address, "allowLocalNetwork").await
}

/// Runs `command` when the server at `address` stands in the network at
/// home, on the blocking pool, as the name of the server is looked up and
/// Android may wait for the player's answer.
async fn reach(app: AppHandle, address: String, command: &'static str) -> Result<bool> {
    on_blocking_pool(move || {
        if !at_home(&address, &on_link(&app)) {
            return Ok(true);
        }
        granted_by(&app, command)
    })
    .await
}

/// The prefixes the phone reaches directly on Wi-Fi or Ethernet, as
/// Android tells them without a permission, see `OnLink`. None where it
/// does not say, so only the ranges at home count then.
fn on_link(app: &AppHandle) -> Vec<OnLink> {
    #[derive(Deserialize)]
    struct Found {
        prefixes: Vec<Prefix>,
    }
    #[derive(Deserialize)]
    struct Prefix {
        address: String,
        prefix: u8,
    }
    let Some(network) = app.try_state::<Network>() else {
        return Vec::new();
    };
    match network.0.run_mobile_plugin::<Found>("onLink", json!({})) {
        Ok(found) => found
            .prefixes
            .iter()
            .filter_map(|found| OnLink::new(&found.address, found.prefix))
            .collect(),
        Err(error) => {
            log::warn!("the phone did not tell the prefixes it reaches directly: {error}");
            Vec::new()
        }
    }
}

/// Whether Vaultime may reach devices at home now, for a phone paired with
/// a computer there.
#[tauri::command]
pub async fn may_reach_home(app: AppHandle) -> Result<bool> {
    on_blocking_pool(move || granted_by(&app, "localNetwork")).await
}

/// Asks the player for the network at home where Android still lets
/// Vaultime ask. Says whether Vaultime may reach devices there now.
#[tauri::command]
pub async fn allow_home(app: AppHandle) -> Result<bool> {
    on_blocking_pool(move || granted_by(&app, "allowLocalNetwork")).await
}

/// Runs `command` of the plugin, which answers whether devices at home may be reached.
fn granted_by(app: &AppHandle, command: &str) -> Result<bool> {
    app.try_state::<Network>()
        .ok_or_else(|| VaultimeError::Cloud("this device has no network plugin".into()))?
        .granted(command)
}

/// Opens Vaultime's page in Android's settings.
#[tauri::command(async)]
pub fn open_app_settings(network: State<'_, Network>) -> Result<()> {
    network
        .0
        .run_mobile_plugin::<IgnoredAny>("openAppSettings", json!({}))
        .map_err(|error| {
            VaultimeError::Cloud(format!("Android's settings did not open: {error}"))
        })?;
    Ok(())
}
