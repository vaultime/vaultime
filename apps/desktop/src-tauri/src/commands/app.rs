// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The app itself: its version, settings and what the tracker detects.

use std::path::Path;
use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, Manager, State};

use super::{on_blocking_pool, on_blocking_pool_unwaited};
use crate::AppContext;
use crate::constants::POLL_INTERVAL;
use crate::db::connection::Database;
use crate::db::models::Setting;
use crate::db::repo::settings;
use crate::error::VaultimeError;
use crate::platform::activity::{foreground_detection_strategy, idle_detection_strategy};
use crate::platform::controller;
use crate::tracking::engine::TrackingEngine;

#[tauri::command]
pub fn get_app_version(app_context: State<'_, AppContext>) -> Result<String, VaultimeError> {
    Ok(app_context.app_version.clone())
}

/// What brings Vaultime's updates when a distribution package installed it,
/// so the app leaves them alone, or when macOS runs a copy it moved, which
/// no update may change. A phone has no updater: the app store it came from
/// brings its updates, or a new download from the website.
#[tauri::command]
pub fn updates_managed_by() -> Option<String> {
    if cfg!(mobile) {
        return Some(crate::updates::phone_updates_from().into());
    }
    crate::updates::managed_by(&std::env::current_exe().ok()?)
}

/// The version the website offers when it is newer than this one, for a
/// build whose updates come from there. The page asks only while About is
/// open, so the website hears nothing from an app in the background.
#[tauri::command]
pub async fn newer_release(
    app_context: State<'_, AppContext>,
) -> Result<Option<String>, VaultimeError> {
    if !crate::updates::from_website() {
        return Ok(None);
    }
    let current = app_context.app_version.clone();
    on_blocking_pool_unwaited(move || crate::updates::newer_release(&current)).await
}

/// Downloads the newest version, installs it and starts it, telling the
/// page each step through `on_step`, see `update_install`. Answers the
/// version it installs, or none when no newer one is out. Async, unlike a
/// change the page sends, as the install's quit waits for the command lane,
/// which an install on it would wait for itself.
#[cfg(desktop)]
#[tauri::command]
pub async fn install_update(
    app: AppHandle,
    on_step: tauri::ipc::Channel<crate::update_install::UpdateStep>,
) -> Result<Option<String>, VaultimeError> {
    crate::update_install::install(app, on_step).await
}

/// Opens the folder of the app's logs in the file manager, for a report.
#[cfg(desktop)]
#[tauri::command]
pub async fn open_log_folder(app: AppHandle) -> Result<(), VaultimeError> {
    on_blocking_pool(move || {
        use tauri_plugin_opener::OpenerExt;

        let failed = |error: &dyn std::fmt::Display| {
            VaultimeError::Invalid(format!("could not open the log folder: {error}"))
        };
        let folder = app.path().app_log_dir().map_err(|error| failed(&error))?;
        // The log makes it on its first line, which may not be written yet.
        std::fs::create_dir_all(&folder).map_err(|error| failed(&error))?;
        app.opener()
            .open_path(folder.to_string_lossy(), None::<&str>)
            .map_err(|error| failed(&error))
    })
    .await
}

/// Saves the app's logs into one `.txt` file at `path`, for a report from a
/// phone, whose log folder stays inside the app. The path must be a file the
/// app staged for Android's picker, so the page writes nowhere else.
#[cfg(mobile)]
#[tauri::command]
pub async fn save_logs(app: AppHandle, path: String) -> Result<(), VaultimeError> {
    on_blocking_pool(move || {
        crate::phone::documents::staged_folder(&app, &path)?;
        let folder = app
            .path()
            .app_log_dir()
            .map_err(|error| VaultimeError::Invalid(format!("could not save the log: {error}")))?;
        crate::logs::save_logs(&folder, Path::new(&path))
    })
    .await
}

/// Whether this is a development build. It keeps its cloud sign-in apart
/// from the installed app's but shares its settings, so what its own
/// sign-in says must not decide a setting for both.
#[tauri::command]
pub fn is_development_build() -> bool {
    cfg!(debug_assertions)
}

/// The id of this PC, which a takeover changes while Vaultime runs.
#[tauri::command]
pub fn get_device_id() -> Result<String, VaultimeError> {
    crate::integrity::ledger::this_device()
}

#[tauri::command]
pub async fn list_settings(app: AppHandle) -> Result<Vec<Setting>, VaultimeError> {
    on_blocking_pool(move || {
        let db = app.state::<Arc<Database>>();
        settings::list_settings(&db)
    })
    .await
}

#[tauri::command]
pub fn set_setting(
    app: AppHandle,
    db: State<'_, Arc<Database>>,
    key: String,
    value: String,
) -> Result<bool, VaultimeError> {
    if !crate::db::roles::page_may_set(&key) {
        return Err(VaultimeError::Invalid(format!(
            "the setting {key} cannot be changed from the app"
        )));
    }
    settings::set_setting(&db, &key, &value)?;
    // Turned on, the look covers the programs that asked while it was off.
    if key == crate::constants::AUTO_DISCOVER_SETTING && value != "false" {
        crate::discovery::auto::look_again().ask();
    }
    #[cfg(desktop)]
    crate::tray::setting_saved(&app, &key, &value);
    #[cfg(mobile)]
    let _ = app;
    Ok(true)
}

#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct TrackingDiagnostics {
    pub platform: String,
    /// The processor family the app was built for, like `x86_64`.
    pub arch: String,
    pub running: bool,
    pub foreground_detection: String,
    pub idle_detection: String,
    pub controller_detection: String,
    pub controllers_connected: usize,
    pub poll_interval_seconds: u64,
}

#[tauri::command]
pub async fn get_tracking_diagnostics(
    app: AppHandle,
) -> Result<TrackingDiagnostics, VaultimeError> {
    on_blocking_pool(move || {
        let engine = app.state::<TrackingEngine>();
        Ok(TrackingDiagnostics {
            platform: std::env::consts::OS.into(),
            arch: std::env::consts::ARCH.into(),
            running: engine.is_running(),
            foreground_detection: foreground_detection_strategy().into(),
            idle_detection: idle_detection_strategy().into(),
            controller_detection: controller::detection_strategy().into(),
            controllers_connected: controller::connected_count(),
            poll_interval_seconds: POLL_INTERVAL.as_secs(),
        })
    })
    .await
}

/// Saves the year card, a PNG image as base64, to a `.png` file.
#[tauri::command]
pub async fn save_share_image(path: String, png_base64: String) -> Result<(), VaultimeError> {
    on_blocking_pool(move || crate::share::save_share_image(Path::new(&path), &png_base64)).await
}
