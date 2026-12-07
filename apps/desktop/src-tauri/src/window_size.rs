// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Fixed window sizes, like a game client, or a free window.
//!
//! A preset locks the window: it cannot be resized or maximized. Windows then
//! also leaves out Snap and the maximize on a title bar double click. On Linux
//! the window also gets its size as smallest and largest size, as tao makes it
//! resizable again on the first configure, and a window manager that gets the
//! same size for both cannot resize or maximize it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use log::warn;
use serde::Serialize;
use tauri::{AppHandle, LogicalSize, Manager, PhysicalPosition, Runtime, WebviewWindow};

use crate::constants::{
    DEFAULT_WINDOW_PRESET, FREE_WINDOW, WINDOW_FULL_SCREEN_EXIT_WAIT, WINDOW_MIN_HEIGHT_PX,
    WINDOW_MIN_WIDTH_PX, WINDOW_PRESETS, WINDOW_SIZE_SETTING, WINDOW_TITLE_BAR_MIN_LINUX_PX,
    WINDOW_TITLE_BAR_MIN_PX, WINDOW_WAYLAND_PANEL_PX,
};
use crate::db::connection::Database;
use crate::db::repo::settings;

/// A width and height in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Extent {
    pub width: f64,
    pub height: f64,
}

impl Extent {
    /// Within a pixel of each other, as sizes round at fractional scales.
    fn matches(self, other: Extent) -> bool {
        (self.width - other.width).abs() < 1.0 && (self.height - other.height).abs() < 1.0
    }
}

/// The room a window has on its monitor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Screen {
    /// The monitor without taskbars and panels.
    pub area: Extent,
    /// The title bar and borders around the page.
    pub frame: Extent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowPreset {
    pub name: &'static str,
    pub width: u32,
    pub height: u32,
}

impl WindowPreset {
    fn extent(self) -> Extent {
        Extent {
            width: f64::from(self.width),
            height: f64::from(self.height),
        }
    }
}

/// Every preset, smallest first.
pub fn presets() -> impl Iterator<Item = WindowPreset> {
    WINDOW_PRESETS
        .iter()
        .map(|&(name, width, height)| WindowPreset {
            name,
            width,
            height,
        })
}

fn preset(name: &str) -> Option<WindowPreset> {
    presets().find(|preset| preset.name == name)
}

/// Whether the page may ask for this window size.
pub fn is_choice(value: &str) -> bool {
    value == FREE_WINDOW || preset(value).is_some()
}

/// The saved choice, or `fallback` when nothing valid was saved.
pub fn parse_choice(saved: Option<&str>, fallback: &'static str) -> &'static str {
    match saved {
        Some(FREE_WINDOW) => FREE_WINDOW,
        Some(name) => preset(name).map_or(fallback, |preset| preset.name),
        None => fallback,
    }
}

/// Window managers that tile, as they name themselves in the desktop
/// variables or to X11. They place and size every window, so a locked
/// preset only gets in their way.
const TILING_WINDOW_MANAGERS: &[&str] = &[
    "sway",
    "hyprland",
    "i3",
    "bspwm",
    "awesome",
    "dwm",
    "xmonad",
    "qtile",
    "herbstluftwm",
    "river",
    "niri",
    "leftwm",
    "spectrwm",
];

/// The window size a PC starts with: a free window under a tiling window
/// manager, the standard preset everywhere else.
pub fn default_choice() -> &'static str {
    static DEFAULT: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    DEFAULT.get_or_init(|| {
        let names = desktop_names();
        if tiling(&names) {
            log::info!(
                "a tiling window manager ({}) gets a free window",
                names.join(", ")
            );
            FREE_WINDOW
        } else {
            DEFAULT_WINDOW_PRESET
        }
    })
}

/// Whether one of the desktop's names is a tiling window manager. Names come
/// as "sway:wlroots" or as a session file's path, in any case.
fn tiling(names: &[String]) -> bool {
    names
        .iter()
        .flat_map(|name| name.split([':', '/', ';']))
        .any(|part| TILING_WINDOW_MANAGERS.contains(&part.trim().to_ascii_lowercase().as_str()))
}

/// What the desktop calls itself: its variables, the sockets some tiling
/// window managers leave for their programs, and the X11 window manager's
/// name, as i3 started without a login manager sets no variable.
#[cfg(target_os = "linux")]
fn desktop_names() -> Vec<String> {
    let mut names: Vec<String> = [
        "XDG_CURRENT_DESKTOP",
        "XDG_SESSION_DESKTOP",
        "DESKTOP_SESSION",
    ]
    .iter()
    .filter_map(|key| std::env::var(key).ok())
    .collect();
    for (socket, name) in [
        ("SWAYSOCK", "sway"),
        ("HYPRLAND_INSTANCE_SIGNATURE", "hyprland"),
        ("I3SOCK", "i3"),
        ("NIRI_SOCKET", "niri"),
    ] {
        if std::env::var_os(socket).is_some() {
            names.push(name.to_owned());
        }
    }
    names.extend(x11_window_manager());
    names
}

#[cfg(not(target_os = "linux"))]
fn desktop_names() -> Vec<String> {
    Vec::new()
}

/// The name the X11 window manager gives on its check window.
#[cfg(target_os = "linux")]
fn x11_window_manager() -> Option<String> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};

    std::env::var_os("DISPLAY")?;
    let (connection, screen) = x11rb::connect(None).ok()?;
    let root = connection.setup().roots.get(screen)?.root;
    let atom = |name: &[u8]| {
        let atom = connection.intern_atom(true, name).ok()?.reply().ok()?.atom;
        (atom != x11rb::NONE).then_some(atom)
    };
    let check = connection
        .get_property(
            false,
            root,
            atom(b"_NET_SUPPORTING_WM_CHECK")?,
            AtomEnum::WINDOW,
            0,
            1,
        )
        .ok()?
        .reply()
        .ok()?
        .value32()?
        .next()?;
    let name = connection
        .get_property(
            false,
            check,
            atom(b"_NET_WM_NAME")?,
            atom(b"UTF8_STRING")?,
            0,
            crate::constants::WINDOW_MANAGER_NAME_MAX_WORDS,
        )
        .ok()?
        .reply()
        .ok()?;
    String::from_utf8(name.value).ok()
}

/// Whether a window with this page and the frame around it fits the screen.
pub fn fits(preset: WindowPreset, screen: Screen) -> bool {
    let page = preset.extent();
    page.width + screen.frame.width <= screen.area.width
        && page.height + screen.frame.height <= screen.area.height
}

/// The preset the window takes for `choice`: the choice when it fits the
/// screen, otherwise the largest smaller one that does. `None` is a free
/// window, also when no preset fits. Without a screen to measure, the
/// choice is taken as it is.
pub fn fitting_preset(choice: &str, screen: Option<Screen>) -> Option<WindowPreset> {
    let chosen = preset(choice)?;
    let Some(screen) = screen else {
        return Some(chosen);
    };
    presets()
        .filter(|preset| preset.width <= chosen.width && fits(*preset, screen))
        .last()
}

/// A free window page of `wanted` size, made smaller where it would not fit
/// the screen, but never below the smallest free window.
pub fn free_page(wanted: Extent, screen: Screen) -> Extent {
    let room = Extent {
        width: screen.area.width - screen.frame.width,
        height: screen.area.height - screen.frame.height,
    };
    Extent {
        width: wanted.width.min(room.width).max(WINDOW_MIN_WIDTH_PX),
        height: wanted.height.min(room.height).max(WINDOW_MIN_HEIGHT_PX),
    }
}

/// The room a work area leaves for a window. On Wayland the work area is the
/// whole monitor, as there is no way to ask for panels, so room for one is
/// left when the two match.
pub fn usable_area(work_area: Extent, monitor: Extent, linux: bool) -> Extent {
    if linux && work_area.matches(monitor) {
        Extent {
            width: work_area.width,
            height: work_area.height - WINDOW_WAYLAND_PANEL_PX,
        }
    } else {
        work_area
    }
}

/// The least title bar to count with when the system reports less, as
/// before the window was first shown. GNOME's header bar is taller.
pub fn title_bar_allowance(linux: bool) -> f64 {
    if linux {
        WINDOW_TITLE_BAR_MIN_LINUX_PX
    } else {
        WINDOW_TITLE_BAR_MIN_PX
    }
}

/// A preset for Settings.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct WindowPresetView {
    pub name: &'static str,
    pub width: u32,
    pub height: u32,
    /// Whether the window fits the screen it is on at this size.
    pub fits: bool,
}

/// The window size choice and what the window does with it.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct WindowSizeState {
    /// The saved choice, a preset name or `free`.
    pub choice: &'static str,
    /// What the window uses. A smaller preset or `free` when the chosen
    /// preset does not fit this screen.
    pub applied: &'static str,
    pub presets: Vec<WindowPresetView>,
}

pub fn build_state(choice: &str, screen: Option<Screen>) -> WindowSizeState {
    let choice = parse_choice(Some(choice), default_choice());
    WindowSizeState {
        choice,
        applied: fitting_preset(choice, screen).map_or(FREE_WINDOW, |preset| preset.name),
        presets: presets()
            .map(|preset| WindowPresetView {
                name: preset.name,
                width: preset.width,
                height: preset.height,
                fits: screen.is_none_or(|screen| fits(preset, screen)),
            })
            .collect(),
    }
}

/// The choice saved on this PC, held so the main thread sizes the window
/// without waiting for the database, which an upkeep or a restore may hold
/// for seconds.
pub struct SavedSize(Mutex<&'static str>);

impl SavedSize {
    pub fn load(db: &Database) -> Self {
        Self(Mutex::new(saved_choice(db)))
    }

    pub fn choice(&self) -> &'static str {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Holds `choice` once it is saved.
    pub fn keep(&self, choice: &str) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) =
            parse_choice(Some(choice), default_choice());
    }
}

/// The choice saved on this PC.
fn saved_choice(db: &Database) -> &'static str {
    let saved = settings::get_setting(db, WINDOW_SIZE_SETTING)
        .inspect_err(|error| warn!("failed to read the window size: {error}"))
        .ok()
        .flatten();
    parse_choice(saved.as_deref(), default_choice())
}

/// Where a window is and what surrounds it.
struct Placement {
    screen: Screen,
    /// Top left corner of the work area, in physical pixels.
    origin: PhysicalPosition<i32>,
    /// The frame as the system reports it, for centering.
    frame: Extent,
    /// The page as it is now.
    page: Extent,
    scale: f64,
    /// Whether a monitor shows the window. Without one it is placed against
    /// the main monitor.
    on_screen: bool,
}

/// Whether a window that no monitor shows goes to the middle of the main
/// one. A Mac leaves a hidden window where a display that left had it.
/// Windows moves windows off such a display itself, and Wayland finds no
/// monitor for a hidden window and places windows itself.
const RECENTER_OFF_SCREEN: bool = cfg!(target_os = "macos");

/// Whether the window goes to the middle of the main monitor, as no monitor
/// shows it, where `RECENTER_OFF_SCREEN` asks for it.
fn off_screen(placement: Option<&Placement>) -> bool {
    RECENTER_OFF_SCREEN && placement.is_some_and(|placement| !placement.on_screen)
}

fn placement<R: Runtime>(window: &WebviewWindow<R>) -> Option<Placement> {
    let current = window.current_monitor().ok().flatten();
    let on_screen = current.is_some();
    let monitor = current.or_else(|| window.primary_monitor().ok().flatten())?;
    let scale = monitor.scale_factor();
    let work_area = monitor.work_area();
    let area: LogicalSize<f64> = work_area.size.to_logical(scale);
    let whole: LogicalSize<f64> = monitor.size().to_logical(scale);
    let linux = cfg!(target_os = "linux");
    let area = usable_area(
        Extent {
            width: area.width,
            height: area.height,
        },
        Extent {
            width: whole.width,
            height: whole.height,
        },
        linux,
    );
    let page: LogicalSize<f64> = window.inner_size().ok()?.to_logical(scale);
    let outer: LogicalSize<f64> = window.outer_size().ok()?.to_logical(scale);
    let frame = Extent {
        width: (outer.width - page.width).max(0.0),
        height: (outer.height - page.height).max(0.0),
    };
    // Windows counts its invisible resize borders as frame, at the bottom as
    // wide as on each side. Before the window is first shown, systems may
    // report no frame at all.
    let hidden_bottom = if cfg!(windows) {
        frame.width / 2.0
    } else {
        0.0
    };
    Some(Placement {
        screen: Screen {
            area,
            frame: Extent {
                width: frame.width,
                height: (frame.height - hidden_bottom).max(title_bar_allowance(linux)),
            },
        },
        origin: work_area.position,
        frame,
        page: Extent {
            width: page.width,
            height: page.height,
        },
        scale,
        on_screen,
    })
}

/// Set when the window has to be fitted once more after its next resize: on
/// Linux after it left the maximized state, as Wayland ends the app on size
/// changes sent while that is under way, and when no monitor could be found
/// yet, as for a hidden window on Wayland.
static FIT_AFTER_RESIZE: AtomicBool = AtomicBool::new(false);

/// Fits the main window again when a fit waited for this resize.
pub fn on_main_resized<R: Runtime>(app: &AppHandle<R>) {
    if FIT_AFTER_RESIZE.swap(false, Ordering::SeqCst) {
        fit_main_window(app, false);
    }
}

/// What the window and its screen allow for `choice`, without changing anything.
pub fn state<R: Runtime>(window: &WebviewWindow<R>, choice: &str) -> WindowSizeState {
    build_state(choice, placement(window).map(|placement| placement.screen))
}

/// Gives the window the size of `choice`, or of the largest preset that fits
/// its screen. `opening` is for the hidden window at start: it then gets its
/// size and goes to the middle of the screen. Later calls leave a window
/// where it is unless its size changes or, see `off_screen`, no monitor
/// shows it.
pub fn apply<R: Runtime>(
    window: &WebviewWindow<R>,
    choice: &str,
    opening: bool,
) -> WindowSizeState {
    let placement = placement(window);
    let linux = cfg!(target_os = "linux");
    // Once, so a monitor that never shows up cannot start a loop of fits.
    if linux && opening && placement.is_none() {
        FIT_AFTER_RESIZE.store(true, Ordering::SeqCst);
    }
    let screen = placement.as_ref().map(|placement| placement.screen);
    let page = placement.as_ref().map(|placement| placement.page);
    let was_resizable = window.is_resizable().unwrap_or(true);
    let target = fitting_preset(choice, screen);
    let locked = target.is_some();
    let state = build_state(choice, screen);

    // A window in full screen, as the green button of a Mac makes it, takes
    // no size and no frame, and a locked one there turns black. Free keeps
    // it, and a preset leaves full screen and takes its size after that.
    if window.is_fullscreen().unwrap_or(false) {
        if locked {
            report(window.set_fullscreen(false), "leave full screen");
            fit_after_full_screen(window.app_handle().clone());
        }
        return state;
    }

    if locked && window.is_maximized().unwrap_or(false) {
        report(window.unmaximize(), "leave the maximized window");
        // Locked and sized once the window manager has let go of it.
        if linux {
            FIT_AFTER_RESIZE.store(true, Ordering::SeqCst);
            return state;
        }
    }
    // The style first: Windows keeps the outer size when it changes, so the
    // page size is set after it.
    report(window.set_maximizable(!locked), "change maximizing");
    report(window.set_resizable(!locked), "change resizing");
    if !locked && window.is_maximized().unwrap_or(false) {
        return state;
    }

    let size = if let Some(preset) = target {
        preset.extent()
    } else {
        let default_page = preset(DEFAULT_WINDOW_PRESET).map(WindowPreset::extent);
        let Some(wanted) = (if opening { default_page } else { page }) else {
            return state;
        };
        screen.map_or(wanted, |screen| free_page(wanted, screen))
    };
    let changed = opening || page.is_none_or(|page| !page.matches(size));
    if linux {
        // Limits first, so the size below is never outside them.
        report(
            window.set_min_size(None::<LogicalSize<f64>>),
            "free the smallest size",
        );
        report(
            window.set_max_size(None::<LogicalSize<f64>>),
            "free the largest size",
        );
    }
    if changed || was_resizable == locked {
        report(
            window.set_size(LogicalSize::new(size.width, size.height)),
            "resize the window",
        );
    }
    if linux {
        let (smallest, largest) = if locked {
            (size, Some(size))
        } else {
            (
                Extent {
                    width: WINDOW_MIN_WIDTH_PX,
                    height: WINDOW_MIN_HEIGHT_PX,
                },
                None,
            )
        };
        report(
            window.set_min_size(Some(LogicalSize::new(smallest.width, smallest.height))),
            "set the smallest size",
        );
        report(
            window.set_max_size(largest.map(|size| LogicalSize::new(size.width, size.height))),
            "set the largest size",
        );
    }
    if changed || off_screen(placement.as_ref()) {
        center(window, placement.as_ref(), size);
    }
    state
}

/// Puts a window with a page of `size` in the middle of its work area. On
/// Wayland the compositor places windows and this does nothing.
fn center<R: Runtime>(window: &WebviewWindow<R>, placement: Option<&Placement>, size: Extent) {
    let Some(placement) = placement else {
        return;
    };
    let room = placement.screen.area;
    let outer = Extent {
        width: size.width + placement.frame.width,
        height: size.height + placement.frame.height,
    };
    // Never above the top of the work area, so the title bar stays in reach.
    let offset =
        |room: f64, outer: f64| (((room - outer) / 2.0).max(0.0) * placement.scale).round();
    let position = PhysicalPosition::new(
        placement.origin.x + offset(room.width, outer.width) as i32,
        placement.origin.y + offset(room.height, outer.height) as i32,
    );
    report(window.set_position(position), "center the window");
}

fn report(result: tauri::Result<()>, action: &str) {
    if let Err(error) = result {
        warn!("failed to {action}: {error}");
    }
}

/// Fits the main window once it left full screen.
fn fit_after_full_screen<R: Runtime>(app: AppHandle<R>) {
    after_full_screen(app, |app| fit_main_window(app, false));
}

/// Runs `then` on the main thread once the main window left full screen,
/// which a Mac animates and reports as left before the animation ends.
pub fn after_full_screen<R: Runtime>(
    app: AppHandle<R>,
    then: impl FnOnce(&AppHandle<R>) + Send + 'static,
) {
    let spawned = std::thread::Builder::new()
        .name("vaultime-full-screen".into())
        .spawn(move || {
            std::thread::sleep(WINDOW_FULL_SCREEN_EXIT_WAIT);
            let handle = app.clone();
            report(
                app.run_on_main_thread(move || then(&handle)),
                "change the window after full screen",
            );
        });
    if let Err(error) = spawned {
        warn!("could not wait for the window to leave full screen: {error}");
    }
}

/// Sizes the main window for the choice saved on this PC.
pub fn fit_main_window<R: Runtime>(app: &AppHandle<R>, opening: bool) {
    let (Some(window), Some(saved)) =
        (app.get_webview_window("main"), app.try_state::<SavedSize>())
    else {
        return;
    };
    apply(&window, saved.choice(), opening);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_room_for_a_panel_when_wayland_reports_the_whole_monitor() {
        let monitor = extent(1920.0, 1080.0);
        let wayland = usable_area(monitor, monitor, true);
        assert!((wayland.height - (1080.0 - WINDOW_WAYLAND_PANEL_PX)).abs() < f64::EPSILON);
        // A work area that already leaves out a panel stays as it is.
        let x11 = extent(1920.0, 1040.0);
        assert_eq!(usable_area(x11, monitor, true), x11);
        assert_eq!(usable_area(monitor, monitor, false), monitor);
        assert!(title_bar_allowance(true) > title_bar_allowance(false));
    }

    fn extent(width: f64, height: f64) -> Extent {
        Extent { width, height }
    }

    /// A monitor at the given logical size with a 48 pixel taskbar and the
    /// frame of Windows 11.
    fn screen(width: f64, height: f64) -> Screen {
        Screen {
            area: extent(width, height - 48.0),
            frame: extent(16.0, 32.0),
        }
    }

    fn fitting(choice: &str, screen: Screen) -> Option<&'static str> {
        fitting_preset(choice, Some(screen)).map(|preset| preset.name)
    }

    #[test]
    fn a_window_no_monitor_shows_goes_to_the_middle_on_a_mac() {
        let placed = |on_screen| Placement {
            screen: screen(1920.0, 1080.0),
            origin: PhysicalPosition::new(0, 0),
            frame: extent(0.0, 28.0),
            page: extent(1280.0, 800.0),
            scale: 2.0,
            on_screen,
        };
        assert_eq!(off_screen(Some(&placed(false))), cfg!(target_os = "macos"));
        assert!(!off_screen(Some(&placed(true))));
        assert!(!off_screen(None));
    }

    #[test]
    fn tiling_window_managers_are_known_by_any_of_their_names() {
        let names = |list: &[&str]| {
            list.iter()
                .map(|name| (*name).to_owned())
                .collect::<Vec<_>>()
        };
        assert!(tiling(&names(&["sway:wlroots"])));
        assert!(tiling(&names(&["", "Hyprland"])));
        assert!(tiling(&names(&["/usr/share/xsessions/i3"])));
        assert!(tiling(&names(&["GNOME", "i3"])));
        assert!(!tiling(&names(&[
            "ubuntu:GNOME",
            "KDE",
            "XFCE",
            "Mutter",
            "KWin"
        ])));
        assert!(!tiling(&names(&["i3-like"])));
        assert!(!tiling(&[]));
    }

    // Shows what the desktop it runs under is taken for:
    // cargo test -- --ignored report_desktop --nocapture
    #[test]
    #[ignore = "reads the desktop it runs under"]
    fn report_desktop() {
        let names = desktop_names();
        println!("desktop names {names:?}, tiling {}", tiling(&names));
    }

    #[test]
    fn presets_go_from_small_to_large_in_one_shape() {
        let all: Vec<_> = presets().collect();
        assert!(all.windows(2).all(|pair| pair[0].width < pair[1].width));
        for preset in &all {
            assert_eq!(preset.width * 10, preset.height * 16, "{}", preset.name);
            assert!(f64::from(preset.width) >= WINDOW_MIN_WIDTH_PX);
            assert!(f64::from(preset.height) >= WINDOW_MIN_HEIGHT_PX);
        }
        assert!(preset(DEFAULT_WINDOW_PRESET).is_some());
        assert!(preset(FREE_WINDOW).is_none());
    }

    #[test]
    fn the_window_is_created_at_the_smallest_preset() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let window = &config["app"]["windows"][0];
        let smallest = presets().next().unwrap();
        assert_eq!(window["width"], smallest.width);
        assert_eq!(window["height"], smallest.height);
        assert_eq!(window["minWidth"].as_f64(), Some(WINDOW_MIN_WIDTH_PX));
        assert_eq!(window["minHeight"].as_f64(), Some(WINDOW_MIN_HEIGHT_PX));
    }

    #[test]
    fn unknown_choices_fall_back_to_the_default() {
        assert_eq!(
            parse_choice(None, DEFAULT_WINDOW_PRESET),
            DEFAULT_WINDOW_PRESET
        );
        assert_eq!(
            parse_choice(Some("huge"), DEFAULT_WINDOW_PRESET),
            DEFAULT_WINDOW_PRESET
        );
        assert_eq!(
            parse_choice(Some(""), DEFAULT_WINDOW_PRESET),
            DEFAULT_WINDOW_PRESET
        );
        assert_eq!(
            parse_choice(Some(FREE_WINDOW), DEFAULT_WINDOW_PRESET),
            FREE_WINDOW
        );
        assert_eq!(parse_choice(Some("large"), DEFAULT_WINDOW_PRESET), "large");
        // Under a tiling window manager nothing saved means a free window.
        assert_eq!(parse_choice(None, FREE_WINDOW), FREE_WINDOW);
        assert_eq!(parse_choice(Some("large"), FREE_WINDOW), "large");
        assert!(is_choice("compact") && is_choice(FREE_WINDOW));
        assert!(!is_choice("Compact") && !is_choice("1280x800"));
    }

    #[test]
    fn a_preset_that_fits_is_kept() {
        assert_eq!(
            fitting("standard", screen(1920.0, 1080.0)),
            Some("standard")
        );
        assert_eq!(fitting("large", screen(1920.0, 1080.0)), Some("large"));
        assert_eq!(
            fitting("extra_large", screen(2560.0, 1440.0)),
            Some("extra_large")
        );
    }

    #[test]
    fn a_preset_that_does_not_fit_steps_down() {
        // 1920 by 1080 at 125 %.
        assert_eq!(fitting("standard", screen(1536.0, 864.0)), Some("compact"));
        assert_eq!(
            fitting("extra_large", screen(1920.0, 1080.0)),
            Some("large")
        );
        // 1366 by 768 at 100 %.
        assert_eq!(fitting("large", screen(1366.0, 768.0)), Some("compact"));
    }

    #[test]
    fn a_window_that_fits_exactly_still_fits() {
        // 1920 by 1080 at 150 %, 720 minus the taskbar leaves 672, the
        // compact page with its frame.
        let tight = screen(1280.0, 720.0);
        assert_eq!(fitting("compact", tight), Some("compact"));
        let lower = Screen {
            area: extent(tight.area.width, tight.area.height - 1.0),
            ..tight
        };
        assert_eq!(fitting("compact", lower), None);
    }

    #[test]
    fn without_a_fitting_preset_the_window_is_free() {
        assert_eq!(fitting("standard", screen(1024.0, 600.0)), None);
        assert_eq!(fitting(FREE_WINDOW, screen(2560.0, 1440.0)), None);
    }

    #[test]
    fn without_a_screen_the_choice_stands() {
        assert_eq!(
            fitting_preset("extra_large", None).map(|preset| preset.name),
            Some("extra_large")
        );
        assert_eq!(fitting_preset(FREE_WINDOW, None), None);
    }

    #[test]
    fn a_free_window_shrinks_to_the_screen_but_not_below_its_minimum() {
        assert_eq!(
            free_page(extent(1280.0, 800.0), screen(1920.0, 1080.0)),
            extent(1280.0, 800.0)
        );
        assert_eq!(
            free_page(extent(1280.0, 800.0), screen(1280.0, 720.0)),
            extent(1264.0, 640.0)
        );
        assert_eq!(
            free_page(extent(1280.0, 800.0), screen(800.0, 600.0)),
            extent(WINDOW_MIN_WIDTH_PX, WINDOW_MIN_HEIGHT_PX)
        );
    }

    #[test]
    fn the_state_names_presets_that_do_not_fit() {
        let state = build_state("large", Some(screen(1536.0, 864.0)));
        assert_eq!(state.choice, "large");
        assert_eq!(state.applied, "compact");
        let fitting: Vec<_> = state.presets.iter().map(|preset| preset.fits).collect();
        assert_eq!(fitting, [true, false, false, false]);

        let unknown = build_state("tiny", None);
        assert_eq!(unknown.choice, default_choice());
        assert_eq!(unknown.applied, default_choice());
        assert!(unknown.presets.iter().all(|preset| preset.fits));
    }
}
