// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The window, the tray and the login item of the desktop app. These
//! commands run on the command lane, see `command_lane`, and one that
//! changes the window, or reads it as a change left it, does that on the
//! main thread and waits for it there (`run_waiting`).

use std::sync::Arc;

use tauri::{AppHandle, Manager, State};

use super::on_blocking_pool;
use crate::constants::WINDOW_SIZE_SETTING;
use crate::db::connection::Database;
use crate::db::repo::settings;
use crate::error::VaultimeError;
use crate::main_thread::run_waiting;
use crate::window_paint::{PaintGate, WindowWait};
use crate::window_size::{self, SavedSize, WindowSizeState};

/// Where closing the window leaves Vaultime: in the tray, or out of sight
/// until it starts again where no tray shows.
#[tauri::command]
pub fn tray_status(tray: State<'_, crate::tray::TrayState>) -> crate::tray::TrayStatus {
    tray.status()
}

/// Whether Vaultime starts when the player logs in, as the system has it.
#[tauri::command]
pub async fn login_item(app: AppHandle) -> Result<crate::desktop::LoginItem, VaultimeError> {
    on_blocking_pool(move || Ok(crate::desktop::login_item(&app))).await
}

/// Opens System Settings at the login items, where only the player lets
/// Vaultime start again. On the main thread, as Apple does not say that it
/// may run on another.
#[cfg(target_os = "macos")]
#[tauri::command]
pub fn open_login_items(app: AppHandle) -> Result<(), VaultimeError> {
    run_waiting(&app, || {
        // SAFETY: takes nothing and only opens System Settings.
        unsafe { objc2_service_management::SMAppService::openSystemSettingsLoginItems() };
        Ok(())
    })
}

fn main_window(app: &AppHandle) -> Result<tauri::WebviewWindow, VaultimeError> {
    app.get_webview_window("main")
        .ok_or_else(|| VaultimeError::Invalid("the Vaultime window is not open".into()))
}

/// Keeps the window out of screenshots, recordings and shared screens while
/// it shows something secret, like the code a phone joins the account with.
/// Says whether the window is kept out of them now, as the system has it
/// once the change was made. Waits for the main thread to protect it, as
/// the page shows the secret once this answers.
#[tauri::command]
pub fn protect_window(app: AppHandle, protected: bool) -> Result<bool, VaultimeError> {
    let handle = app.clone();
    run_waiting(&app, move || {
        let window = main_window(&handle)?;
        window.set_content_protected(protected).map_err(|error| {
            VaultimeError::Invalid(format!("the window could not be protected: {error}"))
        })?;
        Ok(kept_out_of_capture(&window))
    })
}

/// Whether Windows keeps the window out of capture now, read back, as tao
/// sets it without looking whether Windows took it. Windows 10 before
/// version 2004 shows such a window black in a capture (`WDA_MONITOR`),
/// which keeps it out too. Runs on the window's thread.
#[cfg(windows)]
fn kept_out_of_capture(window: &tauri::WebviewWindow) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_MONITOR,
    };

    let Ok(hwnd) = window.hwnd() else {
        return false;
    };
    let mut affinity = 0;
    // SAFETY: a live window of Vaultime's own, and a value it only writes.
    let read = unsafe { GetWindowDisplayAffinity(hwnd.0, &raw mut affinity) };
    read != 0 && matches!(affinity, WDA_EXCLUDEFROMCAPTURE | WDA_MONITOR)
}

/// Linux desktops keep no window out of capture, and the screen capture of
/// macOS 15 and later passes over the protection.
#[cfg(not(windows))]
fn kept_out_of_capture(_window: &tauri::WebviewWindow) -> bool {
    false
}

/// The show of the window that waits for the page to paint, which the page
/// answers with `window_painted` once it did, see `window_paint`. The main
/// thread takes a show before it wakes the webview, so a page that asks
/// once it woke finds it.
#[tauri::command]
pub fn window_show_waiting(gate: State<'_, PaintGate>) -> Option<WindowWait> {
    gate.waiting()
}

/// The page painted for `show`, so the window shows if that show still
/// waits for it. Waits for the main thread, which runs the shows.
#[tauri::command]
pub fn window_painted(app: AppHandle, show: u64) -> Result<(), VaultimeError> {
    let handle = app.clone();
    run_waiting(&app, move || {
        crate::window_paint::painted(&handle, show);
        Ok(())
    })
}

/// The window size picked on this PC and which presets fit its screen, read
/// on the main thread, which makes every change of the window.
#[tauri::command]
pub fn get_window_size(
    app: AppHandle,
    saved: State<'_, SavedSize>,
) -> Result<WindowSizeState, VaultimeError> {
    let choice = saved.choice();
    let handle = app.clone();
    run_waiting(&app, move || {
        Ok(window_size::state(&main_window(&handle)?, choice))
    })
}

/// Saves a window size for this PC and gives the window that size right
/// away, on the main thread, where nothing comes between what `apply` reads
/// of the window and what it changes, and waits for it, so the answer comes
/// once the window took it.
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
    let handle = app.clone();
    run_waiting(&app, move || {
        Ok(window_size::apply(&main_window(&handle)?, &choice, false))
    })
}
