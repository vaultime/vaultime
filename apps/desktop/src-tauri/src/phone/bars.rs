// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The system bars and the window of the Android app. The strips under the
//! bars take the window tone of the page, as the title bar does on a
//! desktop, with icons in the shade that stands out on it, and the window
//! stays out of screenshots while it shows a secret.

use log::warn;
use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::json;
use tauri::plugin::{PluginHandle, TauriPlugin};
use tauri::{AppHandle, Manager, Wry};

use crate::color::{light_text_on, rgb};
use crate::commands::on_blocking_pool;
use crate::error::{Result, VaultimeError};

/// The Kotlin side of the plugin.
pub(crate) struct Bars(PluginHandle<Wry>);

pub(crate) fn plugin() -> TauriPlugin<Wry> {
    tauri::plugin::Builder::new("bars")
        .setup(|app, api| {
            #[cfg(target_os = "android")]
            app.manage(Bars(
                api.register_android_plugin("org.vaultime.app", "BarsPlugin")?,
            ));
            #[cfg(not(target_os = "android"))]
            let _ = (app, api);
            Ok(())
        })
        .build()
}

/// What the bars take of the look the page sends for the window.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageLook {
    /// The window tone around the page, as `#rrggbb`.
    title_bar: String,
}

/// Colors the strips under the bars with the window tone of the page. The
/// page sends the look it sends a desktop for its title bar. Says whether
/// the bars took it.
#[tauri::command]
pub async fn set_window_look(app: AppHandle, look: PageLook) -> Result<bool> {
    on_blocking_pool(move || {
        let bars = app.state::<Bars>();
        let tone = rgb(&look.title_bar).ok_or_else(|| {
            VaultimeError::Invalid("window colors must be given as #rrggbb".into())
        })?;
        let painted = bars.0.run_mobile_plugin::<IgnoredAny>(
            "paint",
            json!({ "color": look.title_bar, "lightIcons": light_text_on(tone) }),
        );
        if let Err(error) = &painted {
            warn!("failed to color the bars: {error}");
        }
        Ok(painted.is_ok())
    })
    .await
}

/// Keeps the window out of screenshots, recordings, shared screens and the
/// picture of the recent apps while it shows something secret, like the
/// recovery key. Says whether it is kept out of them now.
#[tauri::command]
pub async fn protect_window(app: AppHandle, protected: bool) -> Result<bool> {
    on_blocking_pool(move || {
        let bars = app.state::<Bars>();
        bars.0
            .run_mobile_plugin::<IgnoredAny>("secure", json!({ "secure": protected }))
            .map_err(|error| {
                VaultimeError::Invalid(format!("the window could not be protected: {error}"))
            })?;
        Ok(protected)
    })
    .await
}
