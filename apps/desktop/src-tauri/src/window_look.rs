// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The window around the page in the look the player picked. The logo in the
//! tray takes the accent of the page in its frame and hands, as the logo in
//! the app does, while the menu bar of a Mac shows the mark in one color, as
//! a template that macOS colors like the bar. The window's own icon, which
//! the taskbar and the shortcuts show, stays the bundled logo, as no desktop
//! lets a program recolor its shortcuts and launchers alike. On Windows the
//! title bar follows dark or light mode, and Windows 11 gives it the window
//! tone and the window border the accent. On a Mac the title bar lies
//! see-through over the window, and its buttons follow the mode. Linux
//! leaves the title bar to the desktop. Everywhere the window and its
//! webview take the window tone, which shows wherever the page has not
//! drawn yet, so the window is never white before its first frame.

use std::sync::{Arc, Mutex, PoisonError};

use log::warn;
use resvg::{tiny_skia, usvg};
use serde::{Deserialize, Serialize};
use tauri::image::Image;
use tauri::{AppHandle, Manager, Runtime};

use crate::color::rgb;
use crate::commands::on_blocking_pool_unwaited;
use crate::constants::{MENU_BAR_ICON_PX, WINDOW_ICON_PX, WINDOW_LOOK_SETTING};
use crate::db::connection::Database;
use crate::db::repo::settings;
use crate::error::VaultimeError;

/// The logo as `scripts/build-brand.py` writes it for the icons, on a
/// graphite tile with a light pivot in a gap of the tile and a placeholder
/// color for the accent.
const ICON_SVG: &str = include_str!("../../../../assets/vaultime-icon-accent.svg");
/// The color of the frame and hands in that file, which the accent replaces.
const ACCENT_PLACEHOLDER: &str = "#9D7CFF";
/// The mark alone in one color, as `scripts/build-brand.py` writes it for the
/// menu bar of a Mac.
const MENU_BAR_SVG: &str = include_str!("../../../../assets/vaultime-menu-bar.svg");

/// Dark or light mode of the title bar, or the system's.
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    allow(dead_code, reason = "only Windows and macOS set the mode")
)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub enum WindowTheme {
    Dark,
    Light,
    #[default]
    System,
}

/// Colors of the window around the page, each as `#rrggbb`, and its mode.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct WindowLook {
    /// Accent of the logo. The logo has its own dark tile, so this is the
    /// accent of dark mode in either mode.
    pub icon_accent: String,
    /// The window tone around the page, for the title bar and for the
    /// window and the webview under the page.
    pub title_bar: String,
    /// The title, in the text color of the page.
    pub title_text: String,
    /// The window border, in the accent of the page.
    pub border: String,
    /// The mode of the title bar. Looks stored before it had one follow the
    /// system.
    #[serde(default)]
    #[cfg_attr(
        not(any(windows, target_os = "macos")),
        allow(dead_code, reason = "only Windows and macOS set the mode")
    )]
    pub theme: WindowTheme,
}

impl WindowLook {
    fn colors(&self) -> [&str; 4] {
        [
            &self.icon_accent,
            &self.title_bar,
            &self.title_text,
            &self.border,
        ]
    }
}

/// What the window should show: the look of the page, and the look of Home
/// for the next start.
#[derive(Default)]
struct Wanted {
    look: Option<WindowLook>,
    home: Option<WindowLook>,
}

impl Wanted {
    /// Takes both looks, true when either changed.
    fn take(&mut self, look: WindowLook, home: WindowLook) -> bool {
        if self.look.as_ref() == Some(&look) && self.home.as_ref() == Some(&home) {
            return false;
        }
        self.look = Some(look);
        self.home = Some(home);
        true
    }
}

/// What the window shows. Held while it is redrawn, so redraws never overlap.
#[derive(Default)]
struct Drawn {
    look: Option<WindowLook>,
    /// The accent of the tray icon, none for the bundled logo.
    icon: Option<String>,
}

/// The look the window should show and the one it shows.
pub struct WindowLookState {
    wanted: Mutex<Wanted>,
    drawn: Mutex<Drawn>,
}

impl WindowLookState {
    /// Starts with the look of the last run, so the window has it before the
    /// page loads.
    pub fn load(db: &Database) -> Self {
        let look = settings::get_setting(db, WINDOW_LOOK_SETTING)
            .ok()
            .flatten()
            .and_then(|stored| serde_json::from_str::<WindowLook>(&stored).ok())
            .filter(|look| look.colors().into_iter().all(|color| rgb(color).is_some()));
        Self {
            wanted: Mutex::new(Wanted {
                home: look.clone(),
                look,
            }),
            drawn: Mutex::new(Drawn::default()),
        }
    }

    fn wanted(&self) -> std::sync::MutexGuard<'_, Wanted> {
        self.wanted.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Brings the tray icon and the title bar to what is wanted now. Only what
/// changed is drawn, and two redraws never overlap, so the last one always
/// leaves the latest look behind. Never call it on the main
/// thread while another thread may redraw: setting the tray icon waits for
/// the main thread.
pub fn redraw<R: Runtime>(app: &AppHandle<R>) {
    let Some(state) = app.try_state::<WindowLookState>() else {
        return;
    };
    let mut drawn = state.drawn.lock().unwrap_or_else(PoisonError::into_inner);
    let look = state.wanted().look.clone();
    if let Some(look) = &look
        && drawn.look.as_ref() != Some(look)
    {
        paint_ground(app, look);
        paint_title_bar(app, look);
        drawn.look = Some(look.clone());
    }
    // The bundled logo shows until the page has told the accent, at start.
    let accent = look.map(|look| look.icon_accent);
    if accent.is_none() || drawn.icon != accent {
        crate::tray::show_icon(app, accent.as_deref());
        drawn.icon = accent;
    }
}

/// Draws the tray icon anew, as one added again shows the bundled logo.
/// Like `redraw`, never on the main thread.
#[cfg(windows)]
pub fn redraw_icon<R: Runtime>(app: &AppHandle<R>) {
    if let Some(state) = app.try_state::<WindowLookState>() {
        state
            .drawn
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .icon = None;
    }
    redraw(app);
}

/// The logo in an accent.
pub fn draw_icon(accent: &str) -> Option<Image<'static>> {
    // Only a plain color goes into the SVG.
    rgb(accent)?;
    let rgba = draw_svg(
        &ICON_SVG.replace(ACCENT_PLACEHOLDER, accent),
        WINDOW_ICON_PX,
    )?;
    Some(Image::new_owned(rgba, WINDOW_ICON_PX, WINDOW_ICON_PX))
}

/// The mark for the menu bar of a Mac, which only its alpha draws.
pub fn draw_menu_bar_icon() -> Option<Image<'static>> {
    let rgba = draw_svg(MENU_BAR_SVG, MENU_BAR_ICON_PX)?;
    Some(Image::new_owned(rgba, MENU_BAR_ICON_PX, MENU_BAR_ICON_PX))
}

/// A square SVG as RGBA, `size` pixels square.
fn draw_svg(svg: &str, size: u32) -> Option<Vec<u8>> {
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default(), &usvg::Resolvers::default())
        .inspect_err(|error| warn!("failed to read the logo: {error}"))
        .ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(size, size)?;
    let scale = f64::from(size) / f64::from(tree.size().width());
    let scale = scale as f32;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Some(pixmap.take_demultiplied())
}

/// Paints the main window and its webview in the window tone of the page.
/// The webview shows it until the page draws its first frame, as after a
/// start or a reload, and the window shows it under the see-through title
/// bar of a Mac and wherever a resize runs ahead of the page. Until the core
/// knows a look, both keep the tone of the default look from the config.
fn paint_ground<R: Runtime>(app: &AppHandle<R>, look: &WindowLook) {
    let (Some(window), Some(color)) = (app.get_webview_window("main"), ground_color(look)) else {
        return;
    };
    if let Err(error) = window.set_background_color(Some(color)) {
        warn!("failed to paint the window in the page's ground: {error}");
    }
}

/// The color the window and its webview take, the window tone of the page,
/// opaque.
fn ground_color(look: &WindowLook) -> Option<tauri::window::Color> {
    let [red, green, blue] = rgb(&look.title_bar)?;
    Some(tauri::window::Color(red, green, blue, u8::MAX))
}

/// Paints the title bar and the border of the main window. Windows and macOS
/// let an app pick their mode, and Windows 11 their colors. Linux is left
/// alone: tao has no way back to the desktop's mode once one is set, it
/// writes GTK's dark preference off, and System mode then shows light on a
/// dark desktop.
fn paint_title_bar<R: Runtime>(app: &AppHandle<R>, look: &WindowLook) {
    #[cfg(any(windows, target_os = "macos"))]
    if let Some(window) = app.get_webview_window("main") {
        if let Err(error) = window.set_theme(theme_of(look.theme)) {
            warn!("failed to set the title bar mode: {error}");
        }
        #[cfg(windows)]
        paint_windows_title_bar(&window, look);
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = (app, look);
}

/// The mode a window takes, none for the system's.
#[cfg(any(windows, target_os = "macos"))]
fn theme_of(theme: WindowTheme) -> Option<tauri::Theme> {
    match theme {
        WindowTheme::Dark => Some(tauri::Theme::Dark),
        WindowTheme::Light => Some(tauri::Theme::Light),
        WindowTheme::System => None,
    }
}

#[cfg(windows)]
fn paint_windows_title_bar<R: Runtime>(window: &tauri::WebviewWindow<R>, look: &WindowLook) {
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DwmSetWindowAttribute,
    };
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    for (attribute, color) in [
        (DWMWA_CAPTION_COLOR, &look.title_bar),
        (DWMWA_TEXT_COLOR, &look.title_text),
        (DWMWA_BORDER_COLOR, &look.border),
    ] {
        let Some([red, green, blue]) = rgb(color) else {
            continue;
        };
        let colorref = u32::from(red) | (u32::from(green) << 8) | (u32::from(blue) << 16);
        // Windows 10 refuses these attributes and keeps its own title bar.
        // SAFETY: the handle belongs to a live window and the value is a
        // COLORREF of the size passed.
        unsafe {
            DwmSetWindowAttribute(
                hwnd.0,
                attribute.cast_unsigned(),
                (&raw const colorref).cast(),
                u32::try_from(size_of_val(&colorref)).unwrap_or_default(),
            );
        }
    }
}

/// Puts the look the window should show on a main window that shows none
/// yet, before it shows: the look of the last run at start, and the page's
/// on a window built again, see `window_rebuild`. Puts the tray icon in
/// place at start too.
pub fn paint_new_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(state) = app.try_state::<WindowLookState>() {
        state
            .drawn
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .look = None;
    }
    redraw(app);
}

/// Takes the colors and mode of the page for the tray icon and the title
/// bar, and those of Home for the next start, which opens Home. Runs off the
/// main thread, so drawing the icon never holds up the window.
#[tauri::command]
pub async fn set_window_look(
    app: AppHandle,
    look: WindowLook,
    home: WindowLook,
) -> Result<bool, VaultimeError> {
    on_blocking_pool_unwaited(move || {
        let db = app.state::<Arc<Database>>();
        let state = app.state::<WindowLookState>();
        if look
            .colors()
            .into_iter()
            .chain(home.colors())
            .any(|color| rgb(color).is_none())
        {
            return Err(VaultimeError::Invalid(
                "window colors must be given as #rrggbb".into(),
            ));
        }
        if !state.wanted().take(look, home.clone()) {
            return Ok(false);
        }
        redraw(&app);
        let stored = serde_json::to_string(&home).map_err(|error| {
            VaultimeError::Invalid(format!("failed to store the window colors: {error}"))
        })?;
        settings::set_setting(&db, WINDOW_LOOK_SETTING, &stored)?;
        Ok(true)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pixel of the icon at a point of the 1024 wide logo file.
    fn pixel(icon: &Image<'_>, x: usize, y: usize) -> [u8; 4] {
        let size = WINDOW_ICON_PX as usize;
        let (x, y) = (x * size / 1024, y * size / 1024);
        let start = (y * size + x) * 4;
        icon.rgba()[start..start + 4].try_into().unwrap()
    }

    #[test]
    fn colors_icon_keeps_pivot_light() {
        // The frame and the hands take the accent, a gap rings the pivot.
        let icon = draw_icon("#f08a2c").unwrap();
        assert_eq!(
            (icon.width(), icon.height()),
            (WINDOW_ICON_PX, WINDOW_ICON_PX)
        );
        // The pivot sits at 512, 520 of the logo file, and the gap around it
        // shows the tile where the hand to one o'clock would run.
        assert_eq!(pixel(&icon, 512, 520), [0xf1, 0xf2, 0xf2, 0xff]);
        assert_eq!(pixel(&icon, 547, 459), [0x17, 0x18, 0x1a, 0xff]);
        assert_eq!(pixel(&icon, 590, 385), [0xf0, 0x8a, 0x2c, 0xff]);
        let rgba = icon.rgba();
        let accent_pixels = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| **pixel == [0xf0, 0x8a, 0x2c, 0xff])
            .count();
        assert!(accent_pixels > rgba.len() / 4 / 20, "{accent_pixels}");
    }

    #[test]
    fn mac_window_matches_desktop_window() {
        // Only the title bar is see-through on a Mac.
        // A platform file replaces the whole list of windows, so the Mac's
        // keeps the rest of the window the same.
        let window = |config: &str| {
            let config: serde_json::Value = serde_json::from_str(config).unwrap();
            config["app"]["windows"][0].clone()
        };
        let mut mac = window(include_str!("../tauri.macos.conf.json"));
        let fields = mac.as_object_mut().unwrap();
        assert_eq!(fields.remove("titleBarStyle"), Some("Transparent".into()));
        assert_eq!(fields.remove("hiddenTitle"), Some(true.into()));
        assert_eq!(mac, window(include_str!("../tauri.conf.json")));
    }

    #[test]
    fn draws_plain_menu_bar_mark() {
        // The mark takes one color and keeps room around it.
        let icon = draw_menu_bar_icon().unwrap();
        let size = MENU_BAR_ICON_PX as usize;
        assert_eq!(
            (icon.width(), icon.height()),
            (MENU_BAR_ICON_PX, MENU_BAR_ICON_PX)
        );
        let pixels = icon.rgba().as_chunks::<4>().0;
        // A template keeps only its alpha, so every pixel is black.
        assert!(pixels.iter().all(|pixel| pixel[..3] == [0, 0, 0]));
        let drawn = |x: usize, y: usize| pixels[y * size + x][3] > 0;
        // The corners stay clear, as the frame takes 16 of the 22 points.
        assert!(!drawn(1, 1) && !drawn(size - 2, size - 2));
        // The frame's left side and the pivot, inside it.
        let middle = size / 2;
        assert!((0..middle / 2).any(|x| drawn(x, middle)));
        assert!(drawn(middle, middle));
    }

    #[test]
    fn ground_takes_window_tone() {
        let look = WindowLook {
            icon_accent: "#f08a2c".into(),
            title_bar: "#140f0b".into(),
            title_text: "#f3ece6".into(),
            border: "#f08a2c".into(),
            theme: WindowTheme::Light,
        };
        assert_eq!(
            ground_color(&look),
            Some(tauri::window::Color(0x14, 0x0f, 0x0b, u8::MAX))
        );
        let broken = WindowLook {
            title_bar: "graphite".into(),
            ..look
        };
        assert_eq!(ground_color(&broken), None);
    }

    #[test]
    fn refuses_anything_but_a_color() {
        assert!(draw_icon("#f08a2c\"/><script/>").is_none());
        assert!(draw_icon("orange").is_none());
    }

    #[test]
    fn keeps_last_run_look() {
        let db = Database::open_in_memory().unwrap();
        assert!(WindowLookState::load(&db).wanted().look.is_none());

        let look = WindowLook {
            icon_accent: "#f08a2c".into(),
            title_bar: "#140f0b".into(),
            title_text: "#f3ece6".into(),
            border: "#f08a2c".into(),
            theme: WindowTheme::Dark,
        };
        settings::set_setting(
            &db,
            WINDOW_LOOK_SETTING,
            &serde_json::to_string(&look).unwrap(),
        )
        .unwrap();
        let state = WindowLookState::load(&db);
        assert_eq!(state.wanted().look.as_ref(), Some(&look));
        assert_eq!(state.wanted().home.as_ref(), Some(&look));

        settings::set_setting(&db, WINDOW_LOOK_SETTING, r#"{"iconAccent":"red"}"#).unwrap();
        assert!(WindowLookState::load(&db).wanted().look.is_none());
    }

    #[test]
    fn takes_page_and_home_apart() {
        let page = WindowLook {
            icon_accent: "#f08a2c".into(),
            title_bar: "#140f0b".into(),
            title_text: "#f3ece6".into(),
            border: "#f08a2c".into(),
            theme: WindowTheme::Dark,
        };
        let home = WindowLook {
            icon_accent: "#4c99f8".into(),
            border: "#4c99f8".into(),
            ..page.clone()
        };
        let mut wanted = Wanted::default();
        assert!(wanted.take(page.clone(), home.clone()));
        assert!(!wanted.take(page.clone(), home.clone()));
        // Browsing to another game changes the page, Home and the next start stay.
        let other = WindowLook {
            icon_accent: "#2fbf71".into(),
            border: "#2fbf71".into(),
            ..page.clone()
        };
        assert!(wanted.take(other.clone(), home.clone()));
        assert_eq!(wanted.look.as_ref(), Some(&other));
        assert_eq!(wanted.home.as_ref(), Some(&home));
    }

    #[test]
    fn reads_mode_and_older_looks() {
        // A look stored without a mode reads as the system's.
        let colors = r##""iconAccent":"#f08a2c","titleBar":"#140f0b","titleText":"#f3ece6","border":"#f08a2c""##;
        let read = |json: String| serde_json::from_str::<WindowLook>(&json);
        assert_eq!(
            read(format!("{{{colors}}}")).unwrap().theme,
            WindowTheme::System
        );
        for (name, theme) in [
            ("dark", WindowTheme::Dark),
            ("light", WindowTheme::Light),
            ("system", WindowTheme::System),
        ] {
            let json = format!(r#"{{{colors},"theme":"{name}"}}"#);
            assert_eq!(read(json).unwrap().theme, theme);
        }
        assert!(read(format!(r#"{{{colors},"theme":"blue"}}"#)).is_err());
        let written = serde_json::to_value(read(format!("{{{colors}}}")).unwrap()).unwrap();
        assert_eq!(written["theme"], "system");
    }
}
