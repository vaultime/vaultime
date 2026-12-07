// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The window, the tray and the login item of the desktop app.

use std::sync::Arc;

use tauri::{AppHandle, Manager, State};

use crate::constants::WINDOW_SIZE_SETTING;
use crate::db::connection::Database;
use crate::db::repo::settings;
use crate::error::VaultimeError;
use crate::window_size::{self, SavedSize, WindowSizeState};

/// Where closing the window leaves Vaultime: in the tray, minimized on a
/// desktop that shows no tray icons, or quit without a tray.
#[tauri::command]
pub fn tray_status(tray: State<'_, crate::tray::TrayState>) -> crate::tray::TrayStatus {
    tray.status()
}

/// Whether Vaultime starts when the player logs in, as the system has it.
#[tauri::command(async)]
pub fn login_item(app: AppHandle) -> crate::desktop::LoginItem {
    crate::desktop::login_item(&app)
}

/// Opens System Settings at the login items, where only the player lets
/// Vaultime start again.
#[cfg(target_os = "macos")]
#[tauri::command]
pub fn open_login_items() {
    // SAFETY: takes nothing and only opens System Settings.
    unsafe { objc2_service_management::SMAppService::openSystemSettingsLoginItems() };
}

fn main_window(app: &AppHandle) -> Result<tauri::WebviewWindow, VaultimeError> {
    app.get_webview_window("main")
        .ok_or_else(|| VaultimeError::Invalid("the Vaultime window is not open".into()))
}

/// Keeps the window out of screenshots, recordings and shared screens while
/// it shows something secret, like the code a phone joins the account with.
/// Linux desktops have no such protection.
#[tauri::command]
pub fn protect_window(app: AppHandle, protected: bool) -> Result<(), VaultimeError> {
    main_window(&app)?
        .set_content_protected(protected)
        .map_err(|error| {
            VaultimeError::Invalid(format!("the window could not be protected: {error}"))
        })
}

/// The window size picked on this PC and which presets fit its screen.
#[tauri::command]
pub fn get_window_size(
    app: AppHandle,
    saved: State<'_, SavedSize>,
) -> Result<WindowSizeState, VaultimeError> {
    Ok(window_size::state(&main_window(&app)?, saved.choice()))
}

/// Saves a window size for this PC and gives the window that size right away.
#[tauri::command]
pub fn set_window_size(
    app: AppHandle,
    db: State<'_, Arc<Database>>,
    saved: State<'_, SavedSize>,
    choice: String,
) -> Result<WindowSizeState, VaultimeError> {
    if !window_size::is_choice(&choice) {
        return Err(VaultimeError::Invalid(format!(
            "{choice} is not a window size"
        )));
    }
    settings::set_setting(&db, WINDOW_SIZE_SETTING, &choice)?;
    saved.keep(&choice);
    Ok(window_size::apply(&main_window(&app)?, &choice, false))
}
