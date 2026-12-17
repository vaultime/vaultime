// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tray icon, so tracking keeps running while the window is closed.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use chrono::{DateTime, TimeDelta, Utc};
use log::{debug, info, warn};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, Runtime, Webview, WebviewWindow};

use crate::constants::{
    CLOSE_TO_TRAY_SETTING, LIBRARY_CHANGED_EVENT, SHOW_FOUND_GAMES_EVENT, TRAY_MIN_PLAYED_MS,
    TRAY_RECENT_DAYS, TRAY_STATUS_INTERVAL,
};
use crate::db::connection::Database;
use crate::db::repo::settings;
use crate::discovery::auto::{self, FoundGames};
use crate::error::Result;
use crate::status::{self, RunningGame};
use crate::tracking::live::LiveSessions;
use crate::window_look::{draw_icon, draw_menu_bar_icon};
use crate::window_paint;

/// Passed by the login item, so Vaultime starts in the tray.
pub const MINIMIZED_ARG: &str = "--minimized";

/// What asked the main window to show, which the log names, so a window
/// that opens by itself says what opened it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShowCause {
    /// A left click on the tray icon.
    TrayClick,
    /// Open Vaultime in the tray menu.
    TrayOpen,
    /// The line of the games found in the tray menu.
    TrayFound,
    /// A start of Vaultime while it runs, which hands over to this one.
    SecondStart,
    /// This start, which came without `MINIMIZED_ARG`.
    Start,
    /// This start, which an update the player asked for restarted.
    Update,
    /// Settings in the menu bar of a Mac.
    #[cfg_attr(
        not(target_os = "macos"),
        allow(dead_code, reason = "only a Mac shows the menu bar of an app")
    )]
    MacMenu,
    /// The Dock icon of a Mac, or opening Vaultime there while it runs.
    #[cfg_attr(
        not(target_os = "macos"),
        allow(dead_code, reason = "only a Mac asks an app to reopen")
    )]
    MacReopen,
    /// The window built again after `WebView2` failed, see
    /// `window_rebuild`.
    #[cfg_attr(
        not(windows),
        allow(dead_code, reason = "only WebView2 takes the window along")
    )]
    Rebuilt,
}

impl std::fmt::Display for ShowCause {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ShowCause::TrayClick => f.write_str("a click on the tray icon"),
            ShowCause::TrayOpen => f.write_str("Open Vaultime in the tray menu"),
            ShowCause::TrayFound => f.write_str("the games found in the tray menu"),
            ShowCause::SecondStart => f.write_str("a second start of Vaultime"),
            ShowCause::Start => write!(f, "this start, without {MINIMIZED_ARG}"),
            ShowCause::Update => f.write_str("the update that restarted Vaultime"),
            ShowCause::MacMenu => f.write_str("Settings in the menu bar"),
            ShowCause::MacReopen => f.write_str("the Dock or opening Vaultime again"),
            ShowCause::Rebuilt => f.write_str("the window built again"),
        }
    }
}

/// Notes in the log what asked the main window to show.
fn note_show(cause: ShowCause) {
    info!("the window is asked to show by {cause}");
}

/// Whether this start came from the login item, out of sight.
pub fn started_minimized() -> bool {
    std::env::args().any(|arg| arg == MINIMIZED_ARG)
}

const TRAY_ID: &str = "main";
const TOOLTIP: &str = "Vaultime";
/// The menu line that counts the games found.
const FOUND_ID: &str = "found";
/// Whether the icon sits in the menu bar of a Mac, which shows the mark in
/// one color like the system's own glyphs and opens the menu on a left
/// click. Elsewhere a left click opens the window and a right click the menu.
const MENU_BAR: bool = cfg!(target_os = "macos");
/// Whether a window in full screen leaves it before it hides, as a Mac
/// gives it a Space of its own, which hiding it would leave empty and black.
const LEAVE_FULL_SCREEN_TO_HIDE: bool = cfg!(target_os = "macos");

/// How often the main window was brought back since Vaultime started, so a
/// step that waits can tell whether it came back meanwhile.
static SHOWS: AtomicU64 = AtomicU64::new(0);

/// What shows the window of a start from the login item after all: a start
/// of the player that came while this one still got ready.
pub fn asked_meanwhile() -> Option<ShowCause> {
    (SHOWS.load(Ordering::Relaxed) > 0).then_some(ShowCause::SecondStart)
}

/// Whether this system can show a tray icon at all.
pub struct TrayState {
    pub available: bool,
    /// Whether the desktop shows the icon. GNOME without an `AppIndicator`
    /// extension runs it unseen.
    pub shown: bool,
}

/// Where closing the window leaves Vaultime, for the settings page.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub enum TrayStatus {
    /// In the tray.
    Shown,
    /// Out of sight until Vaultime starts again, as the desktop shows no
    /// tray icons.
    Hidden,
    /// Out of sight until Vaultime starts again, as this system has no tray.
    None,
}

impl TrayState {
    /// Asks a desktop that showed no icons at the start again, as its panel
    /// may come up later than Vaultime at a login.
    pub fn status(&self) -> TrayStatus {
        self.status_where(self.shown || desktop_shows_tray())
    }

    fn status_where(&self, shown: bool) -> TrayStatus {
        match (self.available, shown) {
            (false, _) => TrayStatus::None,
            (true, false) => TrayStatus::Hidden,
            (true, true) => TrayStatus::Shown,
        }
    }
}

/// Creates the tray icon when the system supports one.
pub fn create<R: Runtime>(app: &AppHandle<R>) -> TrayState {
    let missing = TrayState {
        available: false,
        shown: false,
    };
    if !system_supports_tray() {
        warn!("no tray on this system, install libayatana-appindicator3 for one");
        return missing;
    }
    match build(app) {
        Ok(items) => {
            let shown = desktop_shows_tray();
            if shown {
                info!("tray icon created");
            } else {
                warn!(
                    "tray icon created, but this desktop shows none, so closing hides the window"
                );
            }
            start_status_updates(app.clone(), items);
            TrayState {
                available: true,
                shown,
            }
        }
        Err(error) => {
            warn!("failed to create the tray icon: {error}");
            missing
        }
    }
}

/// The status lines of the tray menu and their menu items, with the line
/// that counts the games found and the rule under it, which are in the menu
/// only while games wait for the window.
struct StatusItems<R: Runtime> {
    menu: Menu<R>,
    found: MenuItem<R>,
    found_rule: PredefinedMenuItem<R>,
    playing: MenuItem<R>,
    today: MenuItem<R>,
    recent: MenuItem<R>,
}

impl<R: Runtime> StatusItems<R> {
    /// Takes the menu from the line of the games found it shows, `shown`,
    /// to `line`: puts the line at its top with the rule under it, changes
    /// its text, or takes both away.
    fn show_found(&self, shown: Option<&str>, line: Option<&str>) -> tauri::Result<()> {
        match (shown, line) {
            (None, Some(text)) => {
                self.found.set_text(text)?;
                self.menu.insert_items(&[&self.found, &self.found_rule], 0)
            }
            (Some(before), Some(text)) if before != text => self.found.set_text(text),
            (Some(_), None) => {
                self.menu.remove(&self.found)?;
                self.menu.remove(&self.found_rule)
            }
            _ => Ok(()),
        }
    }
}

/// What the status lines of the tray menu say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StatusLines {
    playing: String,
    today: String,
    recent: String,
}

impl Default for StatusLines {
    fn default() -> Self {
        describe_status(&[], 0, 0)
    }
}

/// Builds the tray icon and returns the status lines of its menu.
fn build<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<StatusItems<R>> {
    let lines = StatusLines::default();
    let found = MenuItem::with_id(app, FOUND_ID, "", true, None::<&str>)?;
    let found_rule = PredefinedMenuItem::separator(app)?;
    let playing = MenuItem::with_id(app, "playing", &lines.playing, false, None::<&str>)?;
    let today = MenuItem::with_id(app, "today", &lines.today, false, None::<&str>)?;
    let recent = MenuItem::with_id(app, "recent", &lines.recent, false, None::<&str>)?;
    let open = MenuItem::with_id(app, "open", "Open Vaultime", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Vaultime", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&playing, &today, &recent, &separator, &open, &quit])?;

    let mut tray = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip(TOOLTIP)
        .menu(&menu)
        .show_menu_on_left_click(MENU_BAR)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_main_window(app, ShowCause::TrayOpen),
            FOUND_ID => {
                show_main_window(app, ShowCause::TrayFound);
                // A window in front already tells the page nothing as it
                // shows, so the core does.
                if let Err(error) = app.emit(SHOW_FOUND_GAMES_EVENT, ()) {
                    warn!("could not show the games found: {error}");
                }
            }
            "quit" => crate::desktop::quit_apart(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if !MENU_BAR
                && let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
            {
                show_main_window(tray.app_handle(), ShowCause::TrayClick);
            }
        });
    if MENU_BAR && let Some(icon) = draw_menu_bar_icon() {
        tray = tray.icon_templated(icon);
    } else if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(StatusItems {
        menu,
        found,
        found_rule,
        playing,
        today,
        recent,
    })
}

const NOTHING_RUNNING: &str = "No game running";
/// What a running game the player hid shows as. The pages say the same.
const HIDDEN_GAME: &str = "a hidden game";
const NOTHING_TODAY: &str = "Nothing played today";

/// Keeps the status lines of the tray menu current. They change at most once
/// a minute, so the menu is only touched when their text does. A session that
/// starts or ends reloads the library of the page, which polls only while it
/// is seen, so the window and its icons follow the game played. The line and
/// the tooltip that count the games found follow at once when a look found
/// games or the window showed them.
fn start_status_updates<R: Runtime>(app: AppHandle<R>, items: StatusItems<R>) {
    let db = Arc::clone(&app.state::<Arc<Database>>());
    let live = Arc::clone(&app.state::<Arc<LiveSessions>>());
    let spawned = std::thread::Builder::new()
        .name("vaultime-tray".into())
        .spawn(move || {
            let found = app.state::<FoundGames>();
            let mut shown = StatusLines::default();
            let mut found_shown: Option<String> = None;
            let mut running: Option<Vec<String>> = None;
            loop {
                match auto::waiting_count(&db, &found) {
                    Ok(waiting) => {
                        let counted = found_line(waiting);
                        if counted != found_shown {
                            if let Err(error) =
                                items.show_found(found_shown.as_deref(), counted.as_deref())
                            {
                                warn!("the tray menu does not count the games found: {error}");
                            }
                            if let Some(tray) = app.tray_by_id(TRAY_ID) {
                                let _ = tray.set_tooltip(Some(tooltip(counted.as_deref())));
                            }
                            found_shown = counted;
                        }
                    }
                    Err(error) => debug!("games found not counted for the tray: {error}"),
                }
                #[cfg(windows)]
                keep_icon(&app, &tooltip(found_shown.as_deref()));
                // A takeover makes this PC another one while Vaultime runs.
                let lines = crate::integrity::ledger::this_device()
                    .and_then(|device_id| status_lines(&db, &live, &device_id, Utc::now()));
                match lines {
                    Ok((lines, now_running)) => {
                        if lines != shown {
                            let _ = items.playing.set_text(&lines.playing);
                            let _ = items.today.set_text(&lines.today);
                            let _ = items.recent.set_text(&lines.recent);
                            shown = lines;
                        }
                        if running
                            .as_ref()
                            .is_some_and(|before| *before != now_running)
                        {
                            let _ = app.emit(LIBRARY_CHANGED_EVENT, ());
                        }
                        running = Some(now_running);
                    }
                    Err(error) => debug!("tray status not updated: {error}"),
                }
                found.wait_for_change(TRAY_STATUS_INTERVAL);
            }
        });
    if let Err(error) = spawned {
        warn!("could not start the tray status: {error}");
    }
}

/// Adds the tray icon again where the taskbar does not have it. A taskbar
/// busy with a login may refuse a new icon, and the tray library then waits
/// for the notice that a new taskbar came, which went out long before. So
/// the library gets that notice here.
#[cfg(windows)]
fn keep_icon<R: Runtime>(app: &AppHandle<R>, tooltip: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{RegisterWindowMessageW, SendMessageW};

    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    // Where the place does not read, the tooltip tells, as Windows changes
    // only an icon the taskbar has.
    let is_there = || {
        tray.rect().is_ok_and(|place| place.is_some()) || tray.set_tooltip(Some(tooltip)).is_ok()
    };
    if is_there() {
        return;
    }
    let told = tray.with_inner_tray_icon(|icon| {
        // SAFETY: a message name that ends in a zero, sent to the live
        // window of the tray icon on the thread that owns it.
        unsafe {
            let created = RegisterWindowMessageW(windows_sys::w!("TaskbarCreated"));
            SendMessageW(icon.window_handle(), created, 0, 0);
        }
    });
    if told.is_ok() && is_there() {
        warn!("the taskbar had no tray icon of Vaultime, so it was added again");
        crate::window_look::redraw_icon(app);
    }
}

/// The status lines and the ids of the sessions running on this PC, sorted.
pub(crate) fn status_lines(
    db: &Database,
    live: &LiveSessions,
    device_id: &str,
    now: DateTime<Utc>,
) -> Result<(StatusLines, Vec<String>)> {
    let status = status::read(db, live, device_id, now)?;
    Ok((
        describe_status(
            &status.running,
            status.played_today_ms,
            status.played_recent_ms,
        ),
        status.running_ids(),
    ))
}

/// "Playing Elden Ring, 1h 24m", "2h 40m played today" and "17h 06m in the
/// past 7 days", from the running sessions and the play of today and the
/// recent days as the journal and Home count it. A game the player hid
/// shows by no title, as on the page.
fn describe_status(
    running: &[RunningGame],
    played_today_ms: i64,
    played_recent_ms: i64,
) -> StatusLines {
    // Two linked installs of one game running at once show as one game.
    let mut shown: Vec<&RunningGame> = Vec::new();
    for span in running {
        if !shown.iter().any(|other| other.game_id == span.game_id) {
            shown.push(span);
        }
    }
    let hidden = shown.iter().filter(|span| span.hidden).count();
    let mut names: Vec<String> = shown
        .iter()
        .filter(|span| !span.hidden)
        .map(|span| span.title.clone())
        .collect();
    match hidden {
        0 => {}
        1 => names.push(HIDDEN_GAME.into()),
        _ => names.push(format!("{hidden} hidden games")),
    }
    let playing = match names.as_slice() {
        [] => NOTHING_RUNNING.to_string(),
        [only] if shown.len() == 1 => {
            format!(
                "Playing {only}, {}",
                format_hours_minutes(shown[0].runtime_ms)
            )
        }
        [only] => format!("Playing {only}"),
        [first @ .., last] => format!("Playing {} and {last}", first.join(", ")),
    };
    let today = if played_today_ms < TRAY_MIN_PLAYED_MS {
        NOTHING_TODAY.to_string()
    } else {
        format!("{} played today", format_hours_minutes(played_today_ms))
    };
    let recent = if played_recent_ms < TRAY_MIN_PLAYED_MS {
        format!("Nothing played in the past {TRAY_RECENT_DAYS} days")
    } else {
        format!(
            "{} in the past {TRAY_RECENT_DAYS} days",
            format_hours_minutes(played_recent_ms)
        )
    };
    StatusLines {
        playing,
        today,
        recent,
    }
}

/// "2 new games found" while games wait for the window, none once it showed
/// them.
fn found_line(waiting: usize) -> Option<String> {
    match waiting {
        0 => None,
        1 => Some("1 new game found".into()),
        _ => Some(format!("{waiting} new games found")),
    }
}

/// "Vaultime, 2 new games found" while the menu has the line of the games
/// found. `AppIndicator` shows no tooltip, so on Linux only the menu tells.
fn tooltip(found: Option<&str>) -> String {
    found.map_or_else(|| TOOLTIP.to_owned(), |line| format!("{TOOLTIP}, {line}"))
}

/// "1h 24m" or "40m". Same as `formatHoursMinutes` in `lib/time.ts`.
fn format_hours_minutes(ms: i64) -> String {
    let time = TimeDelta::milliseconds(ms.max(0));
    if time < TimeDelta::hours(1) {
        return format!("{}m", time.num_minutes());
    }
    let minutes = (time - TimeDelta::hours(time.num_hours())).num_minutes();
    format!("{}h {minutes:02}m", time.num_hours())
}

/// Brings the main window back from the tray or the taskbar, as `cause`
/// asked: wakes its webview, so the page paints, and shows the window once
/// it did, see `window_paint`. A page that failed too often loads again
/// now, see `webview_process`.
pub fn show_main_window<R: Runtime>(app: &AppHandle<R>, cause: ShowCause) {
    note_show(cause);
    SHOWS.fetch_add(1, Ordering::Relaxed);
    crate::backup::guarded::note_window_shown();
    // macOS shows no window of a hidden app, and Cmd+H hides Vaultime, as
    // does Hide Others in any other app.
    #[cfg(target_os = "macos")]
    let _ = app.show();
    // A window built again shows once back, and the one that goes never.
    #[cfg(windows)]
    if crate::window_rebuild::shows_when_back(app) {
        return;
    }
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    window_paint::in_show_order(
        || window_paint::next_show(app),
        || {
            wake(&window);
            crate::webview_process::reload_if_held(app);
        },
        |show| window_paint::wait_for_paint(app, show),
        || bring_main_window_to_front(app),
    );
}

/// Shows a main window built again where the old one stood: `minimized`
/// when that was, else once its page painted, behind the window in use and
/// without the focus, see `window_rebuild`.
#[cfg(windows)]
pub(crate) fn show_where_it_stood<R: Runtime>(app: &AppHandle<R>, minimized: bool) {
    note_show(ShowCause::Rebuilt);
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    window_paint::in_show_order(
        || window_paint::next_place(app, minimized),
        || wake(&window),
        |show| window_paint::wait_for_paint(app, show),
        || crate::window_rebuild::show_in_place(app, minimized),
    );
}

/// Wakes the webview of the main window, so its page paints.
fn wake<R: Runtime>(window: &WebviewWindow<R>) {
    let webview: &Webview<R> = window.as_ref();
    set_webview_memory(webview, false);
    let _ = webview.show();
}

/// Shows the main window the `way` a show that waited for its page asked,
/// or lets its webview rest out of sight.
pub(crate) fn show_after_wait<R: Runtime>(app: &AppHandle<R>, way: window_paint::Way) {
    match way {
        window_paint::Way::Front => bring_main_window_to_front(app),
        #[cfg(windows)]
        window_paint::Way::InPlace => crate::window_rebuild::show_in_place(app, false),
        #[cfg(windows)]
        window_paint::Way::Away => hide_main_window(app),
    }
}

/// Shows the main window in front, once its page painted.
fn bring_main_window_to_front<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window("main") {
        #[cfg(windows)]
        crate::window_cloak::show(&window);
        #[cfg(not(windows))]
        let _ = window.show();
        let _ = window.unminimize();
        // The screen may have changed while the window was away.
        crate::window_size::fit_main_window(app, false);
        let _ = window.set_focus();
    }
}

/// Puts the logo in `accent` on the tray, or the bundled logo until the page
/// has told the core its accent. The mark in the menu bar of a Mac keeps the
/// color of the bar.
pub fn show_icon<R: Runtime>(app: &AppHandle<R>, accent: Option<&str>) {
    if MENU_BAR {
        return;
    }
    let icon = accent
        .and_then(draw_icon)
        .or_else(|| app.default_window_icon().cloned());
    if let (Some(icon), Some(tray)) = (icon, app.tray_by_id(TRAY_ID)) {
        let _ = tray.set_icon(Some(icon));
    }
}

/// Hides the main window into the tray. Hiding the window alone leaves the
/// page running as if it were seen, so the webview is hidden too. It then
/// stops drawing and the page pauses its timers.
pub fn hide_main_window<R: Runtime>(app: &AppHandle<R>) {
    window_paint::note_hidden(app);
    if let Some(window) = app.get_webview_window("main") {
        #[cfg(windows)]
        crate::window_cloak::hide(&window);
        #[cfg(not(windows))]
        let _ = window.hide();
        let webview: &Webview<R> = window.as_ref();
        let _ = webview.hide();
        set_webview_memory(webview, true);
    }
}

/// Lets the webview give back the memory it can spare while the window sits in
/// the tray, and take what it needs again before it shows. The page keeps
/// running, so its hourly checks still do.
#[cfg(windows)]
fn set_webview_memory<R: Runtime>(webview: &Webview<R>, low: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
        ICoreWebView2_19,
    };
    // The windows-core that webview2-com builds on, which casts its interfaces.
    use windows_core::Interface;

    let level = if low {
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
    } else {
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
    };
    let _ = webview.with_webview(move |platform| {
        // SAFETY: the controller is this webview's own, used on its thread.
        let set = unsafe {
            platform
                .controller()
                .CoreWebView2()
                .and_then(|core| core.cast::<ICoreWebView2_19>())
                .and_then(|core| core.SetMemoryUsageTargetLevel(level))
        };
        // A runtime older than the setting keeps its memory as it was.
        if let Err(error) = set {
            debug!("webview memory target not set: {error}");
        }
    });
}

#[cfg(not(windows))]
fn set_webview_memory<R: Runtime>(_webview: &Webview<R>, _low: bool) {}

/// Starts Vaultime out of sight for a login item, as `put_main_window_away`
/// puts it, once its page painted, see `rest_after_first_paint`.
pub fn start_minimized<R: Runtime>(app: &AppHandle<R>) {
    info!("the window stays out of sight, as this start came with {MINIMIZED_ARG}");
    rest_after_first_paint(app);
}

/// Keeps a new main window out of sight. On Windows its webview stays awake
/// until the page painted its first frame, at most `START_PAINT_WAIT_SECS`,
/// so the first show never waits for that frame, and then rests as
/// `hide_main_window` leaves it, see `window_paint`. `WebKit` paints nothing
/// in a hidden window, so elsewhere it rests at once.
pub(crate) fn rest_after_first_paint<R: Runtime>(app: &AppHandle<R>) {
    #[cfg(windows)]
    if let (Some(window), Some(show)) =
        (app.get_webview_window("main"), window_paint::next_rest(app))
    {
        // After the wait is taken, so the page finds the show it paints for.
        wake(&window);
        window_paint::wait_for_first_paint(app, show);
        return;
    }
    hide_main_window(app);
}

/// Puts the window away on close: into the tray, or out of sight where no
/// tray shows, as tiling window managers like Sway, i3 and Hyprland leave a
/// minimized window where it is. Starting Vaultime again shows it, as its
/// single instance takes over the second start.
pub fn put_main_window_away<R: Runtime>(app: &AppHandle<R>) {
    // A window built again meanwhile comes back in the tray.
    #[cfg(windows)]
    crate::window_rebuild::note_away(app);
    if !hide_after_full_screen(app) {
        hide_main_window(app);
    }
}

/// Takes the main window out of full screen and hides it once it is out,
/// where `LEAVE_FULL_SCREEN_TO_HIDE` asks for it, unless the player brought
/// it back meanwhile. False when the window is in no full screen, so it
/// hides at once.
fn hide_after_full_screen<R: Runtime>(app: &AppHandle<R>) -> bool {
    if !LEAVE_FULL_SCREEN_TO_HIDE {
        return false;
    }
    let Some(window) = app.get_webview_window("main") else {
        return false;
    };
    if !window.is_fullscreen().unwrap_or(false) {
        return false;
    }
    if let Err(error) = window.set_fullscreen(false) {
        warn!("could not leave full screen to hide the window: {error}");
        return false;
    }
    let shows = SHOWS.load(Ordering::Relaxed);
    crate::window_size::after_full_screen(app.clone(), move |app| {
        // A click in the Dock may bring it back, or the green button take it
        // into full screen again, while it leaves.
        let back = SHOWS.load(Ordering::Relaxed) != shows
            || app
                .get_webview_window("main")
                .is_some_and(|window| window.is_fullscreen().unwrap_or(false));
        if !back {
            hide_main_window(app);
        }
    });
    true
}

/// Whether the player lets closing the window keep Vaultime running, held
/// so the close button never waits for the database.
pub struct CloseToTray(AtomicBool);

impl CloseToTray {
    pub fn load(db: &Database) -> Self {
        let saved = settings::get_setting(db, CLOSE_TO_TRAY_SETTING)
            .ok()
            .flatten();
        Self(AtomicBool::new(closes_to_tray(saved.as_deref())))
    }
}

fn closes_to_tray(saved: Option<&str>) -> bool {
    saved.is_none_or(|value| value != "false")
}

/// Holds a setting the page saved that the tray reads.
pub fn setting_saved<R: Runtime>(app: &AppHandle<R>, key: &str, value: &str) {
    if let (CLOSE_TO_TRAY_SETTING, Some(held)) = (key, app.try_state::<CloseToTray>()) {
        held.0.store(closes_to_tray(Some(value)), Ordering::Relaxed);
    }
}

/// Whether closing the window should keep Vaultime running instead of
/// quitting, with or without a tray.
pub fn close_to_tray<R: Runtime>(app: &AppHandle<R>) -> bool {
    app.try_state::<CloseToTray>()
        .is_none_or(|held| held.0.load(Ordering::Relaxed))
}

/// Linux shows tray icons through `AppIndicator`, which is not installed
/// everywhere. Tauri panics without it, so check that it loads first.
#[cfg(target_os = "linux")]
fn system_supports_tray() -> bool {
    [
        "libayatana-appindicator3.so.1",
        "libappindicator3.so.1",
        "libayatana-appindicator3.so",
        "libappindicator3.so",
    ]
    .iter()
    // SAFETY: these libraries run no initialization code with preconditions.
    .any(|name| unsafe { libloading::Library::new(*name) }.is_ok())
}

#[cfg(not(target_os = "linux"))]
fn system_supports_tray() -> bool {
    true
}

/// The service a Linux desktop runs to show `AppIndicator` icons.
#[cfg(target_os = "linux")]
const NOTIFIER_WATCHER: &str = "org.kde.StatusNotifierWatcher";

/// Whether the desktop shows tray icons: through a status notifier watcher,
/// or an X tray that `AppIndicator` falls back to without one. GNOME has
/// neither unless an `AppIndicator` extension runs.
#[cfg(target_os = "linux")]
fn desktop_shows_tray() -> bool {
    notifier_watcher_running() || x_tray_running()
}

#[cfg(not(target_os = "linux"))]
fn desktop_shows_tray() -> bool {
    true
}

#[cfg(target_os = "linux")]
fn notifier_watcher_running() -> bool {
    let Ok(bus) = zbus::blocking::Connection::session() else {
        return false;
    };
    bus.call_method(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus"),
        "NameHasOwner",
        &NOTIFIER_WATCHER,
    )
    .ok()
    .and_then(|reply| reply.body().deserialize::<bool>().ok())
    .unwrap_or(false)
}

#[cfg(target_os = "linux")]
fn x_tray_running() -> bool {
    use x11rb::protocol::xproto::ConnectionExt as _;

    let Ok((connection, screen)) = x11rb::connect(None) else {
        return false;
    };
    let selection = format!("_NET_SYSTEM_TRAY_S{screen}");
    connection
        .intern_atom(true, selection.as_bytes())
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .filter(|reply| reply.atom != x11rb::NONE)
        .and_then(|reply| connection.get_selection_owner(reply.atom).ok())
        .and_then(|cookie| cookie.reply().ok())
        .is_some_and(|reply| reply.owner != x11rb::NONE)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE_MS: i64 = 60_000;

    fn running(title: &str, minutes: i64) -> RunningGame {
        RunningGame {
            session_id: format!("{title}-{minutes}"),
            game_id: title.into(),
            title: title.into(),
            hidden: false,
            runtime_ms: minutes * MINUTE_MS,
            active_ms: minutes * MINUTE_MS,
            idle_ms: 0,
        }
    }

    fn hidden(title: &str, minutes: i64) -> RunningGame {
        RunningGame {
            hidden: true,
            ..running(title, minutes)
        }
    }

    #[test]
    fn names_game_day_and_week() {
        // The running game, today's play and the past 7 days.
        let lines = describe_status(
            &[running("Elden Ring", 84)],
            144 * MINUTE_MS,
            1026 * MINUTE_MS,
        );
        assert_eq!(lines.playing, "Playing Elden Ring, 1h 24m");
        assert_eq!(lines.today, "2h 24m played today");
        assert_eq!(lines.recent, "17h 06m in the past 7 days");
        let quiet = describe_status(&[], 0, 30 * MINUTE_MS);
        assert_eq!(quiet.playing, NOTHING_RUNNING);
        assert_eq!(quiet.today, NOTHING_TODAY);
        assert_eq!(quiet.recent, "30m in the past 7 days");
        assert_eq!(
            StatusLines::default().recent,
            "Nothing played in the past 7 days"
        );
    }

    #[test]
    fn lists_games_running_together() {
        let spans = [
            running("Elden Ring", 60),
            running("Balatro", 30),
            running("Celeste", 10),
        ];
        let lines = describe_status(&spans, 60 * MINUTE_MS, 60 * MINUTE_MS);
        assert_eq!(lines.playing, "Playing Elden Ring, Balatro and Celeste");
    }

    #[test]
    fn hidden_games_show_no_title() {
        let lines = describe_status(&[hidden("Secret", 84)], 0, 0);
        assert_eq!(lines.playing, "Playing a hidden game, 1h 24m");
        let spans = [
            running("Balatro", 30),
            hidden("Secret", 20),
            hidden("Other", 10),
        ];
        let lines = describe_status(&spans, 0, 0);
        assert_eq!(lines.playing, "Playing Balatro and 2 hidden games");
        let two = describe_status(&[hidden("Secret", 20), hidden("Other", 10)], 0, 0);
        assert_eq!(two.playing, "Playing 2 hidden games");
    }

    #[test]
    fn two_installs_show_once() {
        // Both installs are of one game.
        let spans = [running("Cyberpunk 2077", 60), running("Cyberpunk 2077", 30)];
        let lines = describe_status(&spans, 60 * MINUTE_MS, 60 * MINUTE_MS);
        assert_eq!(lines.playing, "Playing Cyberpunk 2077, 1h 00m");
    }

    #[test]
    fn closing_keeps_running_unless_refused() {
        // The player turned closing to the tray off.
        assert!(closes_to_tray(None));
        assert!(closes_to_tray(Some("true")));
        assert!(!closes_to_tray(Some("false")));
    }

    #[test]
    fn closing_follows_tray_icon() {
        let state = |available, shown| {
            TrayState {
                available,
                shown: false,
            }
            .status_where(shown)
        };
        assert_eq!(state(true, true), TrayStatus::Shown);
        assert_eq!(state(true, false), TrayStatus::Hidden);
        assert_eq!(state(false, false), TrayStatus::None);
        assert_eq!(state(false, true), TrayStatus::None);
    }

    #[test]
    fn names_what_opens_window() {
        let causes = [
            ShowCause::TrayClick,
            ShowCause::TrayOpen,
            ShowCause::TrayFound,
            ShowCause::SecondStart,
            ShowCause::Start,
            ShowCause::MacMenu,
            ShowCause::MacReopen,
            ShowCause::Rebuilt,
        ];
        let names: std::collections::HashSet<String> =
            causes.iter().map(ToString::to_string).collect();
        assert_eq!(names.len(), causes.len());
        assert_eq!(
            ShowCause::Start.to_string(),
            "this start, without --minimized"
        );
    }

    #[test]
    fn counts_games_found() {
        assert_eq!(found_line(0), None);
        assert_eq!(found_line(1).as_deref(), Some("1 new game found"));
        assert_eq!(found_line(2).as_deref(), Some("2 new games found"));
        assert_eq!(tooltip(None), "Vaultime");
        assert_eq!(
            tooltip(found_line(2).as_deref()),
            "Vaultime, 2 new games found"
        );
    }

    #[test]
    fn found_line_goes_once_answered() {
        let db = Database::open_in_memory().unwrap();
        let found = FoundGames::default();
        let line = || found_line(auto::waiting_count(&db, &found).unwrap());
        assert_eq!(line(), None);
        let find = crate::discovery::DiscoveredGame {
            title: "Tunic".into(),
            executable_path: "/lib/tunic/Tunic.exe".into(),
            install_folder: Some("/lib/tunic".into()),
            source: "epic".into(),
            source_id: None,
            already_added: false,
            same_game: None,
        };
        let added = auto::add(&db, vec![find], &std::collections::HashSet::new()).unwrap();
        assert_eq!(line().as_deref(), Some("1 new game found"));
        // Closing the dialog that showed it keeps it.
        auto::keep_added(&db, &found, &[added[0].id.clone()]).unwrap();
        assert_eq!(line(), None);
    }

    #[test]
    fn formats_like_the_app() {
        assert_eq!(format_hours_minutes(0), "0m");
        assert_eq!(format_hours_minutes(40 * MINUTE_MS + 59_999), "40m");
        assert_eq!(format_hours_minutes(60 * MINUTE_MS), "1h 00m");
        assert_eq!(format_hours_minutes(84 * MINUTE_MS), "1h 24m");
        assert_eq!(format_hours_minutes(-5), "0m");
    }
}
