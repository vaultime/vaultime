// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The network plugin of the Android app, whose Kotlin side says whether
//! Vaultime may reach devices at home and asks the player for it. Android
//! 17 lets a connection there only time out without it.

use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::json;
use tauri::plugin::{PluginHandle, TauriPlugin};
use tauri::{Manager, State, Wry};

use crate::cloud::home::at_home;
use crate::error::{Result, VaultimeError};

/// The Kotlin side of the plugin.
pub(crate) struct Network(PluginHandle<Wry>);

pub(crate) fn plugin() -> TauriPlugin<Wry> {
    tauri::plugin::Builder::new("network")
        .setup(|app, api| {
            #[cfg(target_os = "android")]
            app.manage(Network(
                api.register_android_plugin("com.vaultime.app", "NetworkPlugin")?,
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

/// Whether Vaultime may reach the server at `address` without asking.
#[tauri::command(async)]
pub fn may_reach_server(network: State<'_, Network>, address: String) -> Result<bool> {
    Ok(!at_home(&address) || network.granted("localNetwork")?)
}

/// Asks the player for the network at home when the server at `address`
/// stands there and Android still lets Vaultime ask. Says whether Vaultime
/// may reach it now.
#[tauri::command(async)]
pub fn allow_server(network: State<'_, Network>, address: String) -> Result<bool> {
    Ok(!at_home(&address) || network.granted("allowLocalNetwork")?)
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
