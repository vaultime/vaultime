// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Shows the main window once its page painted. While the window waits in
//! the tray its webview is hidden too, so the page draws and polls nothing,
//! and a webview made visible again shows its ground until the page drew a
//! new frame. `WebView2` draws the page of a visible webview also while its
//! window is still hidden, so a show makes the webview visible first, waits
//! for the page to say it painted, at most `WINDOW_PAINT_WAIT_MS`, and only
//! then shows the window. `WebKit`, on macOS and Linux, draws nothing while
//! its window is hidden, so there the window shows at once, in the window
//! tone of the page, see `window_look`. A page that paints only once the
//! wait ran out still says so, and the log keeps how long it took. A window
//! built again on Windows waits for its page too, and then shows where the
//! old one stood, see `window_rebuild`. A window that starts in the tray
//! on Windows, as at login, keeps its webview awake until the page painted
//! its first frame, at most `START_PAINT_WAIT_SECS`, before it rests, so no
//! later show waits for that frame, which a busy login may hold up for a
//! minute.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use log::{Level, info, log, warn};
#[cfg(windows)]
use tauri::Emitter;
use tauri::{AppHandle, Manager, Runtime};

use crate::constants::WINDOW_PAINT_WAIT_MS;
#[cfg(windows)]
use crate::constants::{START_PAINT_WAIT_SECS, WINDOW_WAIT_EVENT};

/// Whether the webview draws its page while its window is hidden, see the
/// module's doc. Same as `PAINTS_HIDDEN` in `lib/platform.ts`.
const PAINTS_WHILE_HIDDEN: bool = cfg!(windows);

/// What a show of the main window does once it woke the webview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Next {
    /// Shows the window now.
    Show,
    /// Waits for the page to paint for this show, at most
    /// `WINDOW_PAINT_WAIT_MS`.
    Wait(u64),
    /// Leaves the window to a show that waits already.
    Waits,
}

/// How a show that waited for the page shows the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Way {
    /// In front with the focus, as the player asked for it.
    Front,
    /// Where it stood, behind the window in use and without the focus, as a
    /// window built again comes back, see `window_rebuild`.
    #[cfg(windows)]
    InPlace,
    /// Not at all: the window stays out of sight and its webview rests once
    /// the page painted its first frame, as at a start in the tray.
    #[cfg(windows)]
    Away,
}

impl Way {
    /// Whether the window shows once the page painted.
    fn shows(self) -> bool {
        match self {
            Way::Front => true,
            #[cfg(windows)]
            Way::InPlace => true,
            #[cfg(windows)]
            Way::Away => false,
        }
    }
}

/// A show that waits for the page, or whose wait ran out before the page
/// said it painted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Waiting {
    show: u64,
    since: Instant,
    way: Way,
    /// Whether the wait ran out, so the window showed without the page.
    ran_out: bool,
}

/// The show the page answers once it painted, and whether the window
/// stays out of sight for it, so the page holds itself out of sight while
/// it paints its first frame there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct WindowWait {
    pub show: u64,
    pub away: bool,
}

/// What the page's answer that it painted for a show does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Painted {
    /// The window shows now the way the show asked, after it waited this
    /// long.
    Shows(Duration, Way),
    /// The window showed already, as the wait ran out, and the page painted
    /// this long after the show was asked.
    Late(Duration),
}

/// Whether the window shows and which show waits for the page.
#[derive(Debug, Default)]
struct Gate {
    /// Counts the shows that waited for the page, so the answer or the end
    /// of the wait of an earlier one does nothing.
    shows: u64,
    /// The show that waits for the page, also once its wait ran out, until
    /// the page answered or the window went out of sight.
    waiting: Option<Waiting>,
    /// Whether the window shows, so another show only brings it to the
    /// front. A window in the taskbar counts, as its webview stays visible.
    shown: bool,
}

impl Gate {
    /// Takes a show: at once for a window that shows or a webview that draws
    /// nothing while hidden, else after the page painted.
    fn show(&mut self, paints_while_hidden: bool, now: Instant) -> Next {
        // A page awake out of sight for its first frame holds itself out of
        // sight, so a show waits anew and the page is asked again, see
        // `next_show`. The start's wait then ends to nothing.
        #[cfg(windows)]
        if self.rests_awake() {
            return Next::Wait(self.wait(now, Way::Front));
        }
        if self.waits() {
            if let Some(waiting) = &mut self.waiting {
                // The player asked for it, so it comes in front.
                waiting.way = Way::Front;
            }
            return Next::Waits;
        }
        if self.shown || !paints_while_hidden {
            self.shown = true;
            return Next::Show;
        }
        Next::Wait(self.wait(now, Way::Front))
    }

    /// Takes the show of a hidden window built again that stood
    /// `minimized`: at once when minimized, as no page shows then, else once
    /// the page painted, which `WebView2` does in a hidden window.
    #[cfg(windows)]
    fn place(&mut self, minimized: bool, now: Instant) -> Next {
        if self.waits() {
            return Next::Waits;
        }
        if minimized {
            self.shown = true;
            return Next::Show;
        }
        Next::Wait(self.wait(now, Way::InPlace))
    }

    /// Takes a window out of sight, whose page has not painted yet: it
    /// waits for the page's first frame before its webview rests.
    #[cfg(windows)]
    fn rest(&mut self, now: Instant) -> u64 {
        self.wait(now, Way::Away)
    }

    /// Starts a wait for the page that ends in a show the `way` says.
    fn wait(&mut self, now: Instant, way: Way) -> u64 {
        self.shows += 1;
        self.waiting = Some(Waiting {
            show: self.shows,
            since: now,
            way,
            ran_out: false,
        });
        self.shows
    }

    /// Whether a show waits for the page, whose wait has not run out.
    fn waits(&self) -> bool {
        self.waiting.is_some_and(|waiting| !waiting.ran_out)
    }

    /// Whether the page is awake out of sight for its first frame.
    #[cfg(windows)]
    fn rests_awake(&self) -> bool {
        self.waiting
            .is_some_and(|waiting| !waiting.ran_out && waiting.way == Way::Away)
    }

    /// The show the page answers once it painted.
    fn unanswered(&self) -> Option<WindowWait> {
        self.waiting.map(|waiting| WindowWait {
            show: waiting.show,
            away: !waiting.way.shows(),
        })
    }

    /// The window and its webview went out of sight, and a show that waits
    /// leaves it there.
    fn hidden(&mut self) {
        self.shown = false;
        self.waiting = None;
    }

    /// The page painted for `show`: the window shows now, or showed
    /// already as the wait ran out. None when the window went out of sight
    /// since.
    fn painted(&mut self, show: u64, now: Instant) -> Option<Painted> {
        let waiting = self.waiting.filter(|waiting| waiting.show == show)?;
        self.waiting = None;
        let after = now.saturating_duration_since(waiting.since);
        if waiting.ran_out {
            return Some(Painted::Late(after));
        }
        self.shown = waiting.way.shows();
        Some(Painted::Shows(after, waiting.way))
    }

    /// The wait of `show` ran out. The way the window shows without the
    /// page, which may still answer when it painted, none when it no longer
    /// waited.
    fn ran_out(&mut self, show: u64) -> Option<Way> {
        let waiting = self
            .waiting
            .as_mut()
            .filter(|waiting| waiting.show == show && !waiting.ran_out)?;
        waiting.ran_out = true;
        self.shown = waiting.way.shows();
        Some(waiting.way)
    }
}

/// The main window's shows, held while Vaultime runs.
#[derive(Debug, Default)]
pub struct PaintGate(Mutex<Gate>);

impl PaintGate {
    fn gate(&self) -> MutexGuard<'_, Gate> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The show the page answers once it painted, also after its wait ran
    /// out, so a late paint goes into the log.
    pub fn waiting(&self) -> Option<WindowWait> {
        self.gate().unanswered()
    }
}

/// Runs the steps of a show in their order: takes the show, wakes the
/// webview, so its page paints for that show, then shows the window at once
/// or waits for the page.
pub(crate) fn in_show_order(
    take: impl FnOnce() -> Next,
    wake: impl FnOnce(),
    wait: impl FnOnce(u64),
    show: impl FnOnce(),
) {
    // Before the webview wakes, so the page finds the show it paints for.
    let next = take();
    wake();
    match next {
        Next::Show => show(),
        Next::Wait(waiting) => wait(waiting),
        Next::Waits => {}
    }
}

/// Takes a show of the main window. Without the gate, before the setup
/// made it, the window shows at once.
pub(crate) fn next_show<R: Runtime>(app: &AppHandle<R>) -> Next {
    let Some(gate) = app.try_state::<PaintGate>() else {
        return Next::Show;
    };
    let mut gate = gate.gate();
    #[cfg(windows)]
    let woke = gate.rests_awake();
    let next = gate.show(PAINTS_WHILE_HIDDEN, Instant::now());
    drop(gate);
    // A page awake out of sight sees no change as the webview wakes, so it
    // is told to ask for the show it paints for now.
    #[cfg(windows)]
    if woke && let Err(error) = app.emit(WINDOW_WAIT_EVENT, ()) {
        warn!("could not ask the page to paint for the show: {error}");
    }
    next
}

/// Takes the show of a main window built again where the old one stood,
/// see `window_rebuild`.
#[cfg(windows)]
pub(crate) fn next_place<R: Runtime>(app: &AppHandle<R>, minimized: bool) -> Next {
    app.try_state::<PaintGate>().map_or(Next::Show, |gate| {
        gate.gate().place(minimized, Instant::now())
    })
}

/// The way a show of the main window that waits for its page shows it,
/// none while none waits.
#[cfg(windows)]
pub(crate) fn waiting_way<R: Runtime>(app: &AppHandle<R>) -> Option<Way> {
    app.try_state::<PaintGate>().and_then(|gate| {
        gate.gate()
            .waiting
            .filter(|waiting| !waiting.ran_out)
            .map(|waiting| waiting.way)
    })
}

/// Takes a main window out of sight whose page has not painted yet, see
/// `Gate::rest`. None before the setup made the gate.
#[cfg(windows)]
pub(crate) fn next_rest<R: Runtime>(app: &AppHandle<R>) -> Option<u64> {
    app.try_state::<PaintGate>()
        .map(|gate| gate.gate().rest(Instant::now()))
}

/// Notes that the main window went out of sight.
pub(crate) fn note_hidden<R: Runtime>(app: &AppHandle<R>) {
    if let Some(gate) = app.try_state::<PaintGate>() {
        gate.gate().hidden();
    }
}

/// Shows the window once `WINDOW_PAINT_WAIT_MS` ran out and `show` still
/// waits for the page, with a line in the log that says so.
pub(crate) fn wait_for_paint<R: Runtime>(app: &AppHandle<R>, show: u64) {
    go_on_after(app, show, Duration::from_millis(WINDOW_PAINT_WAIT_MS));
}

/// Lets the webview rest once `START_PAINT_WAIT_SECS` ran out and `show`
/// still waits for the page's first frame, with a line in the log that
/// says so.
#[cfg(windows)]
pub(crate) fn wait_for_first_paint<R: Runtime>(app: &AppHandle<R>, show: u64) {
    go_on_after(app, show, Duration::from_secs(START_PAINT_WAIT_SECS));
}

/// Goes on without the page once `wait` ran out and `show` still waits for
/// it.
fn go_on_after<R: Runtime>(app: &AppHandle<R>, show: u64, wait: Duration) {
    let app = app.clone();
    after_wait(
        |job| {
            std::thread::Builder::new()
                .name("vaultime-window-paint".into())
                .spawn(job)
                .map(drop)
        },
        wait,
        move |timed| stop_waiting(&app, show, timed),
    );
}

/// Ends the wait of `show` on the main thread and shows the window when it
/// still waited for the page. `timed` when the wait ran its time.
fn stop_waiting<R: Runtime>(app: &AppHandle<R>, show: u64, timed: bool) {
    let handle = app.clone();
    let went_on = app.run_on_main_thread(move || {
        let way = handle
            .try_state::<PaintGate>()
            .and_then(|gate| gate.gate().ran_out(show));
        if let Some(way) = way {
            if timed {
                note_ran_out(show, way);
            }
            crate::tray::show_after_wait(&handle, way);
        }
    });
    if let Err(error) = went_on {
        warn!("the window could not show after waiting for the page: {error}");
    }
}

/// How the log notes that the wait of `show` ran out and that the page
/// painted later. The run's first show loads the page, which a slow PC
/// takes its time for, so only a later show warns.
fn late_level(show: u64) -> Level {
    if show == 1 { Level::Info } else { Level::Warn }
}

/// Notes that the page did not say it painted within the wait of `show`,
/// which ends the `way` it says.
fn note_ran_out(show: u64, way: Way) {
    #[cfg(windows)]
    if way == Way::Away {
        warn!(
            "the page did not paint its first frame within {START_PAINT_WAIT_SECS} s, so its webview rests in the tray without it"
        );
        return;
    }
    let _ = way;
    log!(
        late_level(show),
        "the page did not say it painted within {WINDOW_PAINT_WAIT_MS} ms, so the window shows without waiting for it"
    );
}

/// Runs `end` once `wait` passed, on a thread `spawn` starts, or at once
/// when no thread starts, so no show waits for its page without an end.
/// `end` learns whether the wait ran its time.
fn after_wait<E>(
    spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<()>,
    wait: Duration,
    end: E,
) where
    E: FnOnce(bool) + Clone + Send + 'static,
{
    let timed = end.clone();
    let started = spawn(Box::new(move || {
        std::thread::sleep(wait);
        timed(true);
    }));
    if let Err(error) = started {
        warn!("could not time the wait for the page, so the window shows at once: {error}");
        end(false);
    }
}

/// The page painted for `show`: shows the window when that show still
/// waits for it, and notes a page that painted only after the window
/// showed without it.
pub(crate) fn painted<R: Runtime>(app: &AppHandle<R>, show: u64) {
    let painted = app
        .try_state::<PaintGate>()
        .and_then(|gate| gate.gate().painted(show, Instant::now()));
    match painted {
        Some(Painted::Shows(waited, way)) => {
            if way.shows() {
                info!(
                    "the page painted {} ms after the window was asked to show",
                    waited.as_millis()
                );
            } else {
                info!(
                    "the page painted its first frame out of sight in {} ms, so its webview rests in the tray",
                    waited.as_millis()
                );
            }
            crate::tray::show_after_wait(app, way);
        }
        Some(Painted::Late(after)) => log!(
            late_level(show),
            "the page painted {} ms after the window was asked to show, after the window showed without it",
            after.as_millis()
        ),
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::sync::{Arc, Mutex};

    use super::*;

    #[test]
    fn hidden_window_waits_for_page() {
        let mut gate = Gate::default();
        let now = Instant::now();
        assert_eq!(gate.show(true, now), Next::Wait(1));
        // A second click while it waits starts no second wait.
        assert_eq!(gate.show(true, now), Next::Waits);
        assert_eq!(
            gate.painted(1, now + Duration::from_millis(8)),
            Some(Painted::Shows(Duration::from_millis(8), Way::Front))
        );
        // Shown now, so a click only brings it to the front.
        assert_eq!(gate.show(true, now), Next::Show);
        gate.hidden();
        assert_eq!(gate.show(true, now), Next::Wait(2));
    }

    #[test]
    fn stale_answers_show_nothing() {
        let mut gate = Gate::default();
        let now = Instant::now();
        assert_eq!(gate.show(true, now), Next::Wait(1));
        gate.hidden();
        assert_eq!(gate.painted(1, now), None);
        assert_eq!(gate.ran_out(1), None);
        assert_eq!(gate.show(true, now), Next::Wait(2));
        // The page painted for the show before it, as it hid and came back.
        assert_eq!(gate.painted(1, now), None);
        assert_eq!(
            gate.painted(2, now),
            Some(Painted::Shows(Duration::ZERO, Way::Front))
        );
        // Once it showed, its own wait runs out to nothing.
        assert_eq!(gate.ran_out(2), None);
    }

    #[test]
    fn wait_runs_out_to_show() {
        let mut gate = Gate::default();
        let now = Instant::now();
        assert_eq!(gate.show(true, now), Next::Wait(1));
        assert_eq!(gate.ran_out(1), Some(Way::Front));
        assert_eq!(gate.ran_out(1), None);
        // Shown, so a click only brings it to the front.
        assert_eq!(gate.show(true, now), Next::Show);
    }

    #[test]
    fn late_paint_keeps_its_time() {
        let mut gate = Gate::default();
        let now = Instant::now();
        assert_eq!(gate.show(true, now), Next::Wait(1));
        assert_eq!(gate.ran_out(1), Some(Way::Front));
        // The page still answers the show it painted for.
        assert_eq!(gate.unanswered().map(|wait| wait.show), Some(1));
        let late = now + Duration::from_millis(4_200);
        assert_eq!(
            gate.painted(1, late),
            Some(Painted::Late(Duration::from_millis(4_200)))
        );
        assert_eq!(gate.unanswered(), None);
        assert_eq!(gate.painted(1, late), None);
        // Out of sight before it painted, so nothing is late.
        gate.hidden();
        assert_eq!(gate.show(true, now), Next::Wait(2));
        assert_eq!(gate.ran_out(2), Some(Way::Front));
        gate.hidden();
        assert_eq!(gate.painted(2, late), None);
    }

    #[test]
    fn first_show_slow_without_warning() {
        assert_eq!(late_level(1), Level::Info);
        assert_eq!(late_level(2), Level::Warn);
    }

    #[test]
    fn webkit_shows_at_once() {
        // WebKit draws nothing in a hidden window, so nothing would come.
        let mut gate = Gate::default();
        assert_eq!(gate.show(false, Instant::now()), Next::Show);
        assert_eq!(gate.waiting, None);
    }

    #[cfg(windows)]
    #[test]
    fn placed_window_waits_for_page() {
        let mut gate = Gate::default();
        let now = Instant::now();
        assert_eq!(gate.place(false, now), Next::Wait(1));
        assert_eq!(
            gate.painted(1, now),
            Some(Painted::Shows(Duration::ZERO, Way::InPlace))
        );
        // Shown, so a click only brings it to the front.
        assert_eq!(gate.show(true, now), Next::Show);
        // Minimized, it shows no page to wait for.
        gate.hidden();
        assert_eq!(gate.place(true, now), Next::Show);
        assert_eq!(gate.waiting, None);
    }

    #[cfg(windows)]
    #[test]
    fn click_brings_placed_window_front() {
        let mut gate = Gate::default();
        let now = Instant::now();
        assert_eq!(gate.place(false, now), Next::Wait(1));
        assert_eq!(gate.show(true, now), Next::Waits);
        assert_eq!(gate.ran_out(1), Some(Way::Front));
    }

    #[cfg(windows)]
    #[test]
    fn start_paints_then_rests() {
        let mut gate = Gate::default();
        let now = Instant::now();
        assert_eq!(gate.rest(now), 1);
        // The page paints for the start, out of sight.
        assert_eq!(
            gate.unanswered(),
            Some(WindowWait {
                show: 1,
                away: true
            })
        );
        assert_eq!(
            gate.painted(1, now + Duration::from_millis(900)),
            Some(Painted::Shows(Duration::from_millis(900), Way::Away))
        );
        // Still out of sight, so a click waits for the page again.
        assert!(!gate.shown);
        assert_eq!(gate.show(true, now), Next::Wait(2));
    }

    #[cfg(windows)]
    #[test]
    fn show_before_first_paint_waits() {
        let mut gate = Gate::default();
        let start = Instant::now();
        assert_eq!(gate.rest(start), 1);
        assert!(gate.rests_awake());
        // The player opens it ten seconds after the start, a show of its own.
        let click = start + Duration::from_secs(10);
        assert_eq!(gate.show(true, click), Next::Wait(2));
        assert!(!gate.rests_awake());
        assert_eq!(gate.unanswered().map(|wait| wait.away), Some(false));
        assert_eq!(gate.show(true, click), Next::Waits);
        // The start's paint and its wait end to nothing.
        assert_eq!(gate.painted(1, click), None);
        assert_eq!(gate.ran_out(1), None);
        assert_eq!(
            gate.painted(2, click + Duration::from_millis(40)),
            Some(Painted::Shows(Duration::from_millis(40), Way::Front))
        );
        assert!(gate.shown);
    }

    #[cfg(windows)]
    #[test]
    fn start_paint_runs_out() {
        let mut gate = Gate::default();
        let now = Instant::now();
        assert_eq!(gate.rest(now), 1);
        assert_eq!(gate.ran_out(1), Some(Way::Away));
        assert!(!gate.shown);
        // The webview rests then, and a click waits for the page.
        gate.hidden();
        assert_eq!(gate.show(true, now), Next::Wait(2));
    }

    #[test]
    fn show_wakes_page_first() {
        let steps = RefCell::new(Vec::new());
        let run = |next| {
            steps.borrow_mut().clear();
            in_show_order(
                || {
                    steps.borrow_mut().push("take".to_string());
                    next
                },
                || steps.borrow_mut().push("wake".to_string()),
                |show| steps.borrow_mut().push(format!("wait {show}")),
                || steps.borrow_mut().push("show".to_string()),
            );
            steps.borrow().clone()
        };
        // The page asks which show it paints for as it wakes.
        assert_eq!(run(Next::Wait(3)), ["take", "wake", "wait 3"]);
        assert_eq!(run(Next::Show), ["take", "wake", "show"]);
        assert_eq!(run(Next::Waits), ["take", "wake"]);
    }

    #[test]
    fn wait_ends_on_its_thread() {
        let ended = Arc::new(Mutex::new(Vec::new()));
        let job = RefCell::new(None);
        let seen = Arc::clone(&ended);
        after_wait(
            |run| {
                *job.borrow_mut() = Some(run);
                Ok(())
            },
            Duration::ZERO,
            move |timed| seen.lock().unwrap().push(timed),
        );
        assert!(ended.lock().unwrap().is_empty());
        job.take().unwrap()();
        assert_eq!(*ended.lock().unwrap(), [true]);
    }

    #[test]
    fn wait_without_thread_shows_now() {
        let ended = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&ended);
        after_wait(
            |_| Err(std::io::Error::other("no thread")),
            Duration::from_secs(60),
            move |timed| seen.lock().unwrap().push(timed),
        );
        assert_eq!(*ended.lock().unwrap(), [false]);
    }
}
