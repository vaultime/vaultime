// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Builds the main window again once its webview is gone for good, as when
//! `WebView2`'s main process fails and takes the webview along, which no
//! reload brings back, see `webview_process`. Only `WebView2` runs the
//! webview in a main process apart from Vaultime, so only Windows needs it.
//!
//! The window comes back as it stood, where it was, at its size and
//! maximized when it was: in the tray, minimized, or shown once its page
//! painted, behind the window in use and without the focus, so it never
//! takes a game's place in front. A window the player opened or put away
//! meanwhile comes back so, and a new window whose `WebView2` fails before
//! it came back goes again the same way. Vaultime keeps running and
//! tracking while it has no window, though a close that quits still quits,
//! and a build that fails while the window showed tries once more after
//! `WINDOW_REBUILD_RETRY_MS`, else at the next show. Rebuilds count with
//! the page's reloads, so a `WebView2` that keeps failing builds the window
//! again only at the next show once they reached `PAGE_RELOADS_MAX` within
//! `PAGE_RELOAD_SPAN_SECS`.

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use log::{error, info, warn};
use tauri::{AppHandle, Manager, Runtime, Webview, WebviewWindow, WebviewWindowBuilder};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetClassNameW, GetForegroundWindow, GetShellWindow, GetWindowLongW,
    GetWindowPlacement, HWND_TOP, SW_HIDE, SW_SHOWMAXIMIZED, SW_SHOWMINIMIZED, SW_SHOWMINNOACTIVE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPlacement, SetWindowPos,
    ShowWindow, WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED, WS_EX_TOPMOST,
};

use crate::constants::WINDOW_REBUILD_RETRY_MS;
use crate::window_paint::{self, Way};
use crate::{tray, webview_process, window_cloak, window_look, window_size};

/// How the main window comes back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Back {
    /// Out of sight, in the tray.
    Away,
    /// Minimized in the taskbar.
    Minimized,
    /// Shown where it stood once its page painted, behind the window in use
    /// and without the focus.
    InPlace,
    /// Shown in front with the focus once its page painted, as the player
    /// opened it.
    Front,
}

impl Back {
    /// How a window comes back that is `visible` and `minimized`, while a
    /// show of it may wait for its page the `waiting` way.
    fn of(waiting: Option<Way>, visible: bool, minimized: bool) -> Back {
        match waiting {
            Some(Way::Front) => Back::Front,
            Some(Way::Away) => Back::Away,
            None if !visible => Back::Away,
            None if minimized => Back::Minimized,
            Some(Way::InPlace) | None => Back::InPlace,
        }
    }
}

/// Where the window stood and how large, as Windows keeps the place of a
/// window, so a window built again takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    /// The frame of the window neither minimized nor maximized, in the
    /// coordinates of the work area: left, top, right and bottom.
    normal: [i32; 4],
    /// Where the window goes once maximized.
    maximized_at: [i32; 2],
    /// Whether it was maximized, also when minimized from there.
    maximized: bool,
}

impl Place {
    /// The place `placement` reads.
    fn of(placement: &WINDOWPLACEMENT) -> Place {
        let frame = placement.rcNormalPosition;
        let show = placement.showCmd;
        let restores_maximized = placement.flags & WPF_RESTORETOMAXIMIZED != 0;
        Place {
            normal: [frame.left, frame.top, frame.right, frame.bottom],
            maximized_at: [placement.ptMaxPosition.x, placement.ptMaxPosition.y],
            maximized: show == SW_SHOWMAXIMIZED.cast_unsigned()
                || (show == SW_SHOWMINIMIZED.cast_unsigned() && restores_maximized),
        }
    }

    /// The placement that puts a hidden window at this place, still hidden.
    /// Maximizing it is up to `put_place`.
    fn placement(self) -> WINDOWPLACEMENT {
        let [left, top, right, bottom] = self.normal;
        let [x, y] = self.maximized_at;
        WINDOWPLACEMENT {
            length: u32::try_from(size_of::<WINDOWPLACEMENT>()).unwrap_or_default(),
            showCmd: SW_HIDE.cast_unsigned(),
            ptMaxPosition: POINT { x, y },
            rcNormalPosition: RECT {
                left,
                top,
                right,
                bottom,
            },
            ..WINDOWPLACEMENT::default()
        }
    }
}

/// What a rebuild brings back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Comeback {
    back: Back,
    /// Where the old window stood, none when it was gone before it could
    /// be read, so the window takes its default place.
    place: Option<Place>,
}

/// What a window shown in place goes behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Behind {
    /// Right behind the window in use.
    InUse,
    /// The top of the windows that do not stay on top, which Windows itself
    /// keeps behind the window in use of another app, as for any window
    /// that goes there without the focus.
    Top,
}

impl Behind {
    /// What a window goes behind while `front` is in use: the top when no
    /// window is in use, when it stays `on_top`, which would take the
    /// window along, and when it is the `desktop`, which shows behind every
    /// window.
    fn of(front: bool, on_top: bool, desktop: bool) -> Behind {
        if front && !on_top && !desktop {
            Behind::InUse
        } else {
            Behind::Top
        }
    }
}

/// A step of a rebuild that runs on a thread of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Job {
    /// The old window goes.
    Destroy,
    /// The new window is built.
    Build,
}

/// What a show or a put-away of the player does with a rebuild.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// No rebuild runs or waits, so it goes as ever.
    Free,
    /// The rebuild takes it on.
    Taken,
    /// It takes on a rebuild that waited, with this job.
    Starts(Job),
}

/// Where a rebuild of the main window stands.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// No rebuild runs.
    #[default]
    Done,
    /// The old window goes, to come back as the comeback says.
    Going(Comeback),
    /// The new window is being built, `retried` once one build failed.
    Building { comeback: Comeback, retried: bool },
    /// The window did not come back, so the next show takes the rebuild on.
    Missing(Comeback),
}

impl Stage {
    /// Whether a failure of `WebView2`'s main process, `window` while one
    /// is there, starts a rebuild: never while the old window goes, whose
    /// failure started it, nor before the new one was built.
    fn takes_failure(&self, window: bool) -> bool {
        match self {
            Stage::Going(_) => false,
            Stage::Building { .. } => window,
            Stage::Done | Stage::Missing(_) => true,
        }
    }

    /// Starts a rebuild of a window that stood as `comeback` says, `window`
    /// while it is still there. A new window that failed before it came
    /// back goes as the old one would have come back. The job it starts,
    /// none for a failure it does not take, see `takes_failure`.
    fn start(&mut self, comeback: Comeback, window: bool) -> Option<Job> {
        match *self {
            Stage::Building {
                comeback: waited, ..
            } if window => Some(self.go(waited, true)),
            Stage::Going(_) | Stage::Building { .. } => None,
            Stage::Done | Stage::Missing(_) => Some(self.go(comeback, window)),
        }
    }

    fn go(&mut self, comeback: Comeback, window: bool) -> Job {
        if window {
            *self = Stage::Going(comeback);
            Job::Destroy
        } else {
            *self = Stage::Building {
                comeback,
                retried: false,
            };
            Job::Build
        }
    }

    /// The player opened the window, `Back::Front`, or put it away,
    /// `Back::Away`, `window` while one is there. A window that did not
    /// come back goes on once the player opens it.
    fn ask(&mut self, back: Back, window: bool) -> Asked {
        match self {
            Stage::Done => Asked::Free,
            Stage::Going(comeback) | Stage::Building { comeback, .. } => {
                comeback.back = back;
                Asked::Taken
            }
            Stage::Missing(comeback) => {
                comeback.back = back;
                let comeback = *comeback;
                if back == Back::Front {
                    Asked::Starts(self.go(comeback, window))
                } else {
                    Asked::Taken
                }
            }
        }
    }

    /// The old window went. True when the new one is built now.
    fn destroyed(&mut self) -> bool {
        let Stage::Going(comeback) = *self else {
            return false;
        };
        *self = Stage::Building {
            comeback,
            retried: false,
        };
        true
    }

    /// The new window is there. How it comes back, none when no rebuild
    /// waits for it any more.
    fn built(&mut self) -> Option<Comeback> {
        let Stage::Building { comeback, .. } = *self else {
            return None;
        };
        *self = Stage::Done;
        Some(comeback)
    }

    /// Building the window failed. True when it tries once more, as the
    /// window showed and the player would find none.
    fn failed(&mut self) -> bool {
        match *self {
            Stage::Building {
                comeback,
                retried: false,
            } if comeback.back != Back::Away => {
                *self = Stage::Building {
                    comeback,
                    retried: true,
                };
                true
            }
            Stage::Building { comeback, .. } => {
                *self = Stage::Missing(comeback);
                false
            }
            Stage::Done | Stage::Going(_) | Stage::Missing(_) => false,
        }
    }

    /// A step did not start or failed, so the next show takes the rebuild
    /// on from there.
    fn stopped(&mut self) {
        if let Stage::Going(comeback) | Stage::Building { comeback, .. } = *self {
            *self = Stage::Missing(comeback);
        }
    }

    /// A rebuild of a window that stood as `comeback` says waits for the
    /// next show, as the page failed too often lately, and so does a new
    /// window that failed before it came back. One whose old window goes
    /// goes on.
    fn hold(&mut self, comeback: Comeback) {
        match *self {
            Stage::Done | Stage::Missing(_) => *self = Stage::Missing(comeback),
            Stage::Building {
                comeback: waited, ..
            } => *self = Stage::Missing(waited),
            Stage::Going(_) => {}
        }
    }

    /// The player closed the window to quit.
    fn quit(&mut self) {
        *self = Stage::Done;
    }

    /// Whether the rebuild keeps Vaultime running as its last window goes
    /// with `code`: while the window goes to come back, but never for a
    /// quit asked for by code.
    fn holds_exit(self, code: Option<i32>) -> bool {
        matches!(self, Stage::Going(_) | Stage::Building { .. }) && code.is_none()
    }
}

/// Where a rebuild of the main window stands, held while Vaultime runs.
#[derive(Debug, Default)]
pub struct WindowRebuild(Mutex<Stage>);

/// Runs `change` on the stage of the rebuild, none before the setup made
/// it.
fn with_stage<R: Runtime, T>(
    app: &AppHandle<R>,
    change: impl FnOnce(&mut Stage) -> T,
) -> Option<T> {
    app.try_state::<WindowRebuild>()
        .map(|rebuild| change(&mut rebuild.0.lock().unwrap_or_else(PoisonError::into_inner)))
}

/// Starts building the main window again, unless that runs already. Runs
/// on the main thread, in `WebView2`'s report.
pub fn start<R: Runtime>(app: &AppHandle<R>) {
    let window = app.get_webview_window("main");
    // Counts with the reloads only when it builds the window again.
    if !with_stage(app, |stage| stage.takes_failure(window.is_some())).unwrap_or(false) {
        return;
    }
    let comeback = Comeback {
        back: Back::of(
            window_paint::waiting_way(app),
            window
                .as_ref()
                .is_some_and(|window| window.is_visible().unwrap_or(false)),
            window
                .as_ref()
                .is_some_and(|window| window.is_minimized().unwrap_or(false)),
        ),
        place: window.as_ref().and_then(read_place),
    };
    if !webview_process::may_rebuild(app) {
        with_stage(app, |stage| stage.hold(comeback));
        return;
    }
    let job = with_stage(app, |stage| stage.start(comeback, window.is_some())).flatten();
    if let Some(job) = job {
        // A show that waits for the page of the old window ends nothing.
        window_paint::note_hidden(app);
        run(app, job);
    }
}

/// The main window went: builds it again when a rebuild took it away.
pub fn on_destroyed<R: Runtime>(app: &AppHandle<R>) {
    if with_stage(app, Stage::destroyed).unwrap_or(false) {
        run(app, Job::Build);
    }
}

/// The player opened the main window. True when a rebuild takes that on,
/// so the window shows once back, and none that is gone shows now.
pub fn shows_when_back<R: Runtime>(app: &AppHandle<R>) -> bool {
    let window = app.get_webview_window("main").is_some();
    match with_stage(app, |stage| stage.ask(Back::Front, window)) {
        None | Some(Asked::Free) => false,
        Some(Asked::Taken) => true,
        Some(Asked::Starts(job)) => {
            // As `reload_if_held` does for a page that waited.
            webview_process::window_opened(app);
            run(app, job);
            true
        }
    }
}

/// The player put the main window away, so it comes back in the tray.
pub fn note_away<R: Runtime>(app: &AppHandle<R>) {
    let window = app.get_webview_window("main").is_some();
    with_stage(app, |stage| stage.ask(Back::Away, window));
}

/// The player closed the main window to quit, which no rebuild holds up.
pub fn note_quit<R: Runtime>(app: &AppHandle<R>) {
    with_stage(app, Stage::quit);
}

/// Whether Vaultime keeps running as its last window goes with `code`.
pub fn keeps_running<R: Runtime>(app: &AppHandle<R>, code: Option<i32>) -> bool {
    with_stage(app, |stage| stage.holds_exit(code)).unwrap_or(false)
}

/// Runs `job` on a thread of its own: the old window never goes inside a
/// report of its own webview, and the new one is never built on the main
/// thread, which `WebView2` waits for while it makes the webview. Without a
/// thread the next show takes the rebuild on.
fn run<R: Runtime>(app: &AppHandle<R>, job: Job) {
    let worker = app.clone();
    let started = std::thread::Builder::new()
        .name("vaultime-window-rebuild".into())
        .spawn(move || match job {
            Job::Destroy => destroy(&worker),
            Job::Build => build(&worker),
        });
    if let Err(error) = started {
        error!("the window could not be built again, the next time it opens tries again: {error}");
        with_stage(app, Stage::stopped);
    }
}

/// Takes the old window away, whose going builds the new one, see
/// `on_destroyed`.
fn destroy<R: Runtime>(app: &AppHandle<R>) {
    // Gone already, as the player closed it to quit.
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    if let Err(error) = window.destroy() {
        warn!(
            "the window whose webview is gone could not close, the next time it opens tries again: {error}"
        );
        with_stage(app, Stage::stopped);
    }
}

/// Builds the main window from the config, hidden and without the focus,
/// and readies it, see `ready`. A build that fails while the window showed
/// tries once more after `WINDOW_REBUILD_RETRY_MS`.
fn build<R: Runtime>(app: &AppHandle<R>) {
    loop {
        let error = match build_window(app) {
            Ok(window) => return ready(app, window),
            Err(error) => error,
        };
        if !with_stage(app, Stage::failed).unwrap_or(false) {
            error!(
                "the window could not be built again, the next time it opens tries again: {error}"
            );
            return;
        }
        warn!(
            "the window could not be built again, it tries once more in {WINDOW_REBUILD_RETRY_MS} ms: {error}"
        );
        std::thread::sleep(Duration::from_millis(WINDOW_REBUILD_RETRY_MS));
    }
}

fn build_window<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<WebviewWindow<R>> {
    let config = app
        .config()
        .app
        .windows
        .iter()
        .find(|window| window.label == "main")
        .ok_or(tauri::Error::WindowNotFound)?;
    WebviewWindowBuilder::from_config(app, config)?
        .visible(false)
        .focused(false)
        .build()
}

/// Readies the new `window`: watches its page's processes, hides its
/// webview, paints the page's look on it, then brings it back on the main
/// thread, see `finish`.
fn ready<R: Runtime>(app: &AppHandle<R>, window: WebviewWindow<R>) {
    window_cloak::cloak_main(app);
    // At once, so no failure of its `WebView2` goes unseen before it came
    // back, see `Stage::start`.
    webview_process::watch_main(app);
    // Out of sight until a show wakes it, so its page asks for the show it
    // paints for only once `finish` took that show.
    let webview: &Webview<R> = window.as_ref();
    let _ = webview.hide();
    // Off the main thread, as drawing the tray icon waits for it, see
    // `window_look::redraw`.
    window_look::paint_new_window(app);
    let handle = app.clone();
    if let Err(error) = app.run_on_main_thread(move || finish(&handle, &window)) {
        error!("the window built again could not show: {error}");
        with_stage(app, Stage::stopped);
    }
}

/// Brings the window `built` back as the old one stood, at its place and
/// size. Runs on the main thread, so no show of the player comes between.
fn finish<R: Runtime>(app: &AppHandle<R>, built: &WebviewWindow<R>) {
    // One that failed before it came back went for another one.
    if !is_main(app, built) {
        return;
    }
    let Some(comeback) = with_stage(app, Stage::built).flatten() else {
        return;
    };
    info!("the window was built again");
    if let Some(place) = comeback.place {
        put_place(built, place);
    }
    // While still hidden, so it never shows at another size, and where the
    // old one stood when Windows kept that.
    window_size::fit_main_window(app, comeback.place.is_none());
    // A new page, which has painted nothing yet.
    window_paint::note_hidden(app);
    match comeback.back {
        Back::Away => tray::rest_after_first_paint(app),
        Back::Minimized => tray::show_where_it_stood(app, true),
        Back::InPlace => tray::show_where_it_stood(app, false),
        Back::Front => tray::show_main_window(app, tray::ShowCause::Rebuilt),
    }
}

/// Whether `window` is the main window still, not one that went since.
fn is_main<R: Runtime>(app: &AppHandle<R>, window: &WebviewWindow<R>) -> bool {
    let main = app
        .get_webview_window("main")
        .and_then(|main| main.hwnd().ok());
    main.is_some() && window.hwnd().ok() == main
}

/// Where `window` stands, none when Windows does not say.
fn read_place<R: Runtime>(window: &WebviewWindow<R>) -> Option<Place> {
    let hwnd = window.hwnd().ok()?;
    let mut placement = WINDOWPLACEMENT {
        length: u32::try_from(size_of::<WINDOWPLACEMENT>()).ok()?,
        ..WINDOWPLACEMENT::default()
    };
    // SAFETY: a live window of Vaultime's own, and a struct that says its
    // size.
    let read = unsafe { GetWindowPlacement(hwnd.0, &raw mut placement) };
    (read != 0).then(|| Place::of(&placement))
}

/// Puts the hidden `window` at `place`, still hidden.
fn put_place<R: Runtime>(window: &WebviewWindow<R>, place: Place) {
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    let placement = place.placement();
    // SAFETY: a live window of Vaultime's own, and a placement that says
    // its size.
    if unsafe { SetWindowPlacement(hwnd.0, &raw const placement) } == 0 {
        warn!(
            "the window built again could not go where it stood: {}",
            std::io::Error::last_os_error()
        );
    }
    // Hidden, so Tauri only marks it maximized and it takes no focus.
    if place.maximized {
        let _ = window.maximize();
    }
}

/// Shows the main window where it stands, `minimized` or else behind the
/// window in use, maximized when `put_place` made it so, without the focus
/// and never in front. Runs on the main thread, where each step on the
/// window runs at once and in this order.
pub(crate) fn show_in_place<R: Runtime>(app: &AppHandle<R>, minimized: bool) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let Ok(hwnd) = window.hwnd() else {
        warn!("the window built again could not show where it stood, so it waits in the tray");
        tray::hide_main_window(app);
        return;
    };
    let hwnd = hwnd.0;
    // Tauri's own show takes the focus, so Windows shows the window, first
    // minimized, and Tauri's show then finds it shown. A window minimized
    // from maximized comes back maximized without the focus, where Tauri's
    // later maximize finds it so. Any move to the front meanwhile lands at
    // the bottom.
    let _ = window.set_always_on_bottom(true);
    // SAFETY: a live window of Vaultime's own, on the thread that owns it.
    unsafe { ShowWindow(hwnd, SW_SHOWMINNOACTIVE) };
    let _ = window.minimize();
    let _ = window.show();
    if !minimized {
        // SAFETY: as above.
        unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
        let _ = window.unminimize();
    }
    window_cloak::uncloak(hwnd);
    let _ = window.set_always_on_bottom(false);
    if minimized {
        return;
    }
    // SAFETY: reads which window is in use.
    let front = unsafe { GetForegroundWindow() };
    if front == hwnd {
        return;
    }
    // Right behind the window in use, where the old one stood unless it was
    // in front.
    let behind = Behind::of(!front.is_null(), stays_on_top(front), is_desktop(front));
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
    // SAFETY: a live window of Vaultime's own, moved in the order of
    // windows only.
    let placed =
        behind == Behind::InUse && unsafe { SetWindowPos(hwnd, front, 0, 0, 0, 0, flags) } != 0;
    if !placed {
        // Windows refuses an order after a window of an app that runs as
        // administrator, as some games do.
        // SAFETY: as above.
        unsafe { SetWindowPos(hwnd, HWND_TOP, 0, 0, 0, 0, flags) };
    }
}

/// Whether the window `front` stays on top of the others.
fn stays_on_top(front: HWND) -> bool {
    // SAFETY: reads the style of a window, none when it is gone.
    let style = unsafe { GetWindowLongW(front, GWL_EXSTYLE) };
    style.cast_unsigned() & WS_EX_TOPMOST != 0
}

/// Whether `front` is the desktop, which shows behind every window.
fn is_desktop(front: HWND) -> bool {
    // Room for the desktop's class names, a longer one is cut and matches
    // none.
    let mut class = [0u16; 16];
    // SAFETY: reads the class of a window into a buffer of the size given.
    let length = unsafe {
        if front == GetShellWindow() {
            return true;
        }
        GetClassNameW(
            front,
            class.as_mut_ptr(),
            i32::try_from(class.len()).unwrap_or_default(),
        )
    };
    let class = String::from_utf16_lossy(&class[..usize::try_from(length).unwrap_or(0)]);
    class == "Progman" || class == "WorkerW"
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SHOW_WINDOW_CMD, SW_SHOWNORMAL};

    use super::*;

    const SHOWN: Comeback = Comeback {
        back: Back::InPlace,
        place: None,
    };
    const AWAY: Comeback = Comeback {
        back: Back::Away,
        place: None,
    };

    #[test]
    fn window_comes_back_as_it_stood() {
        assert_eq!(Back::of(None, false, false), Back::Away);
        // Windows counts a window in the taskbar as visible.
        assert_eq!(Back::of(None, true, true), Back::Minimized);
        assert_eq!(Back::of(None, true, false), Back::InPlace);
        // A show that waits for its page goes on once the window is back.
        assert_eq!(Back::of(Some(Way::Front), false, false), Back::Front);
        assert_eq!(Back::of(Some(Way::InPlace), false, false), Back::InPlace);
        // One out of sight whose page has not painted its first frame.
        assert_eq!(Back::of(Some(Way::Away), false, false), Back::Away);
    }

    #[test]
    fn place_keeps_maximized() {
        let placement = |show: SHOW_WINDOW_CMD, flags| WINDOWPLACEMENT {
            showCmd: show.cast_unsigned(),
            flags,
            ptMaxPosition: POINT { x: -8, y: -8 },
            rcNormalPosition: RECT {
                left: 10,
                top: 20,
                right: 1034,
                bottom: 660,
            },
            ..WINDOWPLACEMENT::default()
        };
        let normal = Place::of(&placement(SW_SHOWNORMAL, 0));
        assert_eq!(normal.normal, [10, 20, 1034, 660]);
        assert!(!normal.maximized);
        assert!(Place::of(&placement(SW_SHOWMAXIMIZED, 0)).maximized);
        // Minimized from maximized, it comes back maximized.
        assert!(Place::of(&placement(SW_SHOWMINIMIZED, WPF_RESTORETOMAXIMIZED)).maximized);
        assert!(!Place::of(&placement(SW_SHOWMINIMIZED, 0)).maximized);
        // The window built again takes the frame, still hidden.
        let put = normal.placement();
        assert_eq!(put.showCmd, SW_HIDE.cast_unsigned());
        assert_eq!(Place::of(&put).normal, normal.normal);
        assert_eq!(put.ptMaxPosition.x, -8);
    }

    #[test]
    fn shown_window_goes_behind_use() {
        assert_eq!(Behind::of(true, false, false), Behind::InUse);
        // Behind one on top it would stay on top too.
        assert_eq!(Behind::of(true, true, false), Behind::Top);
        // Behind the desktop it would be out of sight.
        assert_eq!(Behind::of(true, false, true), Behind::Top);
        assert_eq!(Behind::of(false, false, false), Behind::Top);
    }

    #[test]
    fn held_rebuild_waits_for_show() {
        let mut stage = Stage::default();
        stage.hold(SHOWN);
        assert_eq!(stage, Stage::Missing(SHOWN));
        assert!(!stage.holds_exit(None));
        // Putting it away keeps it waiting, opening it builds it.
        assert_eq!(stage.ask(Back::Away, true), Asked::Taken);
        assert_eq!(stage.ask(Back::Front, true), Asked::Starts(Job::Destroy));
        // A rebuild that runs goes on.
        let going = stage;
        stage.hold(AWAY);
        assert_eq!(stage, going);
    }

    #[test]
    fn failed_new_window_goes_again() {
        let mut stage = Stage::Building {
            comeback: SHOWN,
            retried: false,
        };
        // Not built yet, so no failure is its own.
        assert!(!stage.takes_failure(false));
        assert!(stage.takes_failure(true));
        assert_eq!(stage.start(AWAY, true), Some(Job::Destroy));
        assert_eq!(stage, Stage::Going(SHOWN));
        // The window that goes counts nothing more.
        assert!(!stage.takes_failure(true));
        assert_eq!(stage.start(AWAY, true), None);
    }

    #[test]
    fn held_new_window_waits_for_show() {
        let mut stage = Stage::Building {
            comeback: SHOWN,
            retried: false,
        };
        stage.hold(AWAY);
        assert_eq!(stage, Stage::Missing(SHOWN));
    }

    #[test]
    fn rebuild_destroys_then_builds() {
        let mut stage = Stage::default();
        assert_eq!(stage.start(SHOWN, true), Some(Job::Destroy));
        // One rebuild at a time, so one build in flight.
        assert_eq!(stage.start(AWAY, true), None);
        assert!(stage.destroyed());
        assert!(!stage.destroyed());
        assert_eq!(stage.start(AWAY, false), None);
        assert_eq!(stage.built(), Some(SHOWN));
        assert_eq!(stage, Stage::Done);
        // A window that goes without a rebuild comes back by nothing.
        assert!(!stage.destroyed());
        assert_eq!(stage.built(), None);
    }

    #[test]
    fn gone_window_builds_at_once() {
        let mut stage = Stage::default();
        assert_eq!(stage.start(SHOWN, false), Some(Job::Build));
        assert_eq!(stage.built(), Some(SHOWN));
    }

    #[test]
    fn click_while_gone_shows_window() {
        let mut stage = Stage::default();
        // A window in place opens as ever.
        assert_eq!(stage.ask(Back::Front, true), Asked::Free);
        assert_eq!(stage.start(AWAY, true), Some(Job::Destroy));
        // The old window shows nothing, and the new one comes in front.
        assert_eq!(stage.ask(Back::Front, true), Asked::Taken);
        stage.destroyed();
        assert_eq!(
            stage.built().map(|comeback| comeback.back),
            Some(Back::Front)
        );
        // Also once the build began.
        stage.start(AWAY, false);
        assert_eq!(stage.ask(Back::Front, false), Asked::Taken);
        assert_eq!(
            stage.built().map(|comeback| comeback.back),
            Some(Back::Front)
        );
    }

    #[test]
    fn put_away_while_gone_stays_away() {
        let mut stage = Stage::default();
        stage.start(SHOWN, true);
        assert_eq!(stage.ask(Back::Away, true), Asked::Taken);
        stage.destroyed();
        assert_eq!(
            stage.built().map(|comeback| comeback.back),
            Some(Back::Away)
        );
    }

    #[test]
    fn failed_build_tried_again() {
        let mut stage = Stage::default();
        stage.start(SHOWN, false);
        // A window that showed tries once more by itself.
        assert!(stage.failed());
        assert!(!stage.failed());
        assert_eq!(stage, Stage::Missing(SHOWN));
        assert!(!stage.holds_exit(None));
        // The next show builds it, or first takes a window still there away.
        let mut gone = stage;
        assert_eq!(gone.ask(Back::Front, false), Asked::Starts(Job::Build));
        assert_eq!(stage.ask(Back::Front, true), Asked::Starts(Job::Destroy));
    }

    #[test]
    fn away_window_waits_for_show() {
        let mut stage = Stage::default();
        stage.start(AWAY, false);
        assert!(!stage.failed());
        assert_eq!(stage, Stage::Missing(AWAY));
        // Putting it away starts nothing, opening it builds it.
        assert_eq!(stage.ask(Back::Away, false), Asked::Taken);
        assert_eq!(stage.ask(Back::Front, false), Asked::Starts(Job::Build));
    }

    #[test]
    fn lost_thread_leaves_next_show() {
        // No thread took the old window away.
        let mut stage = Stage::default();
        stage.start(SHOWN, true);
        stage.stopped();
        assert_eq!(stage, Stage::Missing(SHOWN));
        assert_eq!(stage.ask(Back::Front, true), Asked::Starts(Job::Destroy));
        // No thread built the window once the old one went.
        stage.destroyed();
        stage.stopped();
        assert_eq!(stage.ask(Back::Front, false), Asked::Starts(Job::Build));
        // A rebuild that ended stops nothing.
        stage.built();
        stage.stopped();
        assert_eq!(stage, Stage::Done);
    }

    #[test]
    fn rebuild_holds_only_its_exit() {
        let mut stage = Stage::default();
        assert!(!stage.holds_exit(None));
        stage.start(SHOWN, true);
        // The last window went to come back.
        assert!(stage.holds_exit(None));
        // The tray's Quit asks by code.
        assert!(!stage.holds_exit(Some(0)));
        stage.destroyed();
        assert!(stage.holds_exit(None));
        // Closing the window quits, also while it is built again.
        stage.quit();
        assert!(!stage.holds_exit(None));
        assert_eq!(stage.built(), None);
    }
}
