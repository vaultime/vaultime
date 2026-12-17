// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Keeps the main window off the screen on Windows until Vaultime shows it.
//! Once `WebView2` loads a page in a window that never showed, Windows draws
//! that window all the same and still says it is hidden. It stands there
//! white, without a button in the taskbar, and neither its close button nor
//! a hide takes it away. Windows draws a cloaked window nowhere, whatever
//! loads in it, and its page still paints. So the window is cloaked as soon
//! as it is made, until its first show. From then on a hide takes it off the
//! screen for good, also when its page loads again.
//!
//! The window library keeps what it last did to the window and skips a step
//! it takes for done, so `show` and `hide` ask Windows how the window stands
//! and bring the library along first.

use log::warn;
use tauri::{AppHandle, Manager, Runtime, WebviewWindow};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute};
use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};
use windows_sys::core::BOOL;

/// Cloaks a main window just made, before its page loads.
pub fn cloak_main<R: Runtime>(app: &AppHandle<R>) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    match window.hwnd() {
        Ok(hwnd) => cloak(hwnd.0, true),
        Err(error) => warn!("the new window has no handle to keep it off the screen: {error}"),
    }
}

/// Shows `window`, also one another program hid, as tools that put any
/// window into the tray do, which the library takes for shown still.
pub fn show<R: Runtime>(window: &WebviewWindow<R>) {
    if !window.is_visible().unwrap_or(true) {
        let _ = window.hide();
    }
    let _ = window.show();
    if let Ok(hwnd) = window.hwnd() {
        uncloak(hwnd.0);
    }
}

/// Hides `window`, also one the library takes for hidden already. One that
/// Explorer minimized, as Win+D does without telling the library, is noted
/// as minimized first, or it would lose its size and place.
pub fn hide<R: Runtime>(window: &WebviewWindow<R>) {
    if window.is_minimized().unwrap_or(false) {
        let _ = window.minimize();
    }
    let _ = window.hide();
    if window.is_visible().unwrap_or(false)
        && let Ok(hwnd) = window.hwnd()
    {
        // SAFETY: a live window of Vaultime's own.
        unsafe { ShowWindow(hwnd.0, SW_HIDE) };
    }
}

/// Takes the cloak off the window `hwnd` once it shows. Before that Windows
/// would draw it white for a moment.
pub(crate) fn uncloak(hwnd: HWND) {
    cloak(hwnd, false);
}

/// Puts the cloak on the window `hwnd` or takes it off.
fn cloak(hwnd: HWND, on: bool) {
    let value = BOOL::from(on);
    // SAFETY: a window of Vaultime's own, and a value of the size passed.
    let answer = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_CLOAK.cast_unsigned(),
            (&raw const value).cast(),
            u32::try_from(size_of_val(&value)).unwrap_or_default(),
        )
    };
    if answer < 0 {
        let to = if on { "off" } else { "on" };
        warn!("Windows did not take the window {to} the screen: {answer:#010x}");
    }
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, IsWindowVisible, SW_SHOWNOACTIVATE, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_POPUP,
    };

    use super::*;

    /// Whether Windows keeps the window `hwnd` off the screen.
    fn cloaked(hwnd: HWND) -> bool {
        let mut by = 0_u32;
        // SAFETY: a live window of this thread and a value of the size asked.
        let answer = unsafe {
            DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED.cast_unsigned(), (&raw mut by).cast(), 4)
        };
        assert!(answer >= 0);
        by != 0
    }

    #[test]
    fn cloak_outlasts_a_show() {
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let null = std::ptr::null_mut();
        // SAFETY: a class Windows has, with no parent, menu or data, and no
        // size, so the test shows nothing.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class.as_ptr(),
                std::ptr::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null,
                null,
                null,
                std::ptr::null(),
            )
        };
        assert!(!hwnd.is_null() && !cloaked(hwnd));
        cloak(hwnd, true);
        // SAFETY: a live window of this thread.
        let shown = unsafe {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            IsWindowVisible(hwnd) != 0
        };
        assert!(shown && cloaked(hwnd));
        uncloak(hwnd);
        assert!(!cloaked(hwnd));
        // SAFETY: as above.
        unsafe { DestroyWindow(hwnd) };
    }
}
