// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The third-party notices of the Android app. Its Gradle build writes them
//! into an asset with the Java and Kotlin libraries it packs, as the pages
//! are built into the core before Gradle runs, so the notices the pages
//! carry lack those.

use serde::Deserialize;
use serde_json::json;
use tauri::plugin::{PluginHandle, TauriPlugin};
use tauri::{AppHandle, Manager, Wry};

use crate::commands::on_blocking_pool;
use crate::error::{Result, VaultimeError};

/// The Kotlin side of the plugin.
pub(crate) struct Notices(PluginHandle<Wry>);

pub(crate) fn plugin() -> TauriPlugin<Wry> {
    tauri::plugin::Builder::new("notices")
        .setup(|app, api| {
            #[cfg(target_os = "android")]
            app.manage(Notices(
                api.register_android_plugin("org.vaultime.app", "NoticesPlugin")?,
            ));
            #[cfg(not(target_os = "android"))]
            let _ = (app, api);
            Ok(())
        })
        .build()
}

/// The notices the Android build wrote, for Settings, About.
#[tauri::command]
pub async fn android_notices(app: AppHandle) -> Result<String> {
    on_blocking_pool(move || {
        #[derive(Deserialize)]
        struct Read {
            text: String,
        }
        let notices = app.state::<Notices>();
        notices
            .0
            .run_mobile_plugin::<Read>("read", json!({}))
            .map(|read| read.text)
            .map_err(|error| {
                VaultimeError::NotFound(format!("the notices could not be read: {error}"))
            })
    })
    .await
}
