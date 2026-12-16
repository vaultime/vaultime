// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Brings the page back when the process that runs it ends, which left the
//! window blank until Vaultime started again. The webview runs the page in
//! a process of its own, which may crash, run out of memory or be ended.
//! Each failure goes into the log once with its kind and reason, and a
//! reload shows nothing by itself: a window in the tray stays there. A page
//! that keeps failing never loads again in a loop: after `PAGE_RELOADS_MAX`
//! reloads within `PAGE_RELOAD_SPAN_SECS` the next one waits until the
//! window opens, which the log says once. Once Vaultime quits, a page whose
//! process ended stays gone, as a logout on Linux ends that process along
//! with Vaultime.
//!
//! On Windows `WebView2` reports each process that failed. A page whose own
//! process ended loads again in a new one. `WebView2` reports a process
//! that stops answering the player's input, at times only once, and a
//! system busy for a moment answers again soon, so the page is asked to run
//! a script then and loads again only when it has not run it
//! `PAGE_UNRESPONSIVE_RELOAD_SECS` after that report. The GPU process and
//! helper processes `WebView2` starts again by itself, and the page holds
//! no frames of other processes, so their failures are only noted. The main
//! process takes the webview along when it fails, which no reload brings
//! back, so once `WebView2` reports it gone the window is built again, see
//! `window_rebuild`, which counts with the reloads, see `may_rebuild`. On
//! Linux `WebKitGTK` reports a web process that ended, and the page loads
//! again, and so it does on a Mac, where Tauri hands on `WebKit`'s report,
//! see `on_web_process_ended`.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use log::{info, warn};
use tauri::{AppHandle, Manager, Runtime, Webview};

#[cfg(windows)]
use crate::constants::PAGE_UNRESPONSIVE_RELOAD_SECS;
use crate::constants::{PAGE_RELOAD_SPAN_SECS, PAGE_RELOADS_MAX};
use crate::main_thread::quitting;

/// Watches the main window's webview for a process of its page that fails.
pub fn watch_main<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window("main") {
        watch(window.as_ref());
    }
}

/// How the page loaded again lately, held while Vaultime runs.
#[derive(Debug, Default)]
pub struct PageReloads(Mutex<Reloads>);

impl PageReloads {
    fn reloads(&self) -> MutexGuard<'_, Reloads> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The page's reloads after failures and, on Windows, the reports of its
/// process that stopped answering.
#[derive(Debug, Default)]
struct Reloads {
    /// When the page loaded again within the last `PAGE_RELOAD_SPAN_SECS`,
    /// oldest first.
    recent: VecDeque<Instant>,
    /// Whether the next reload waits until the window opens.
    held: bool,
    /// When `WebView2` first reported the page's process unresponsive,
    /// while no answer of the page came since.
    #[cfg(windows)]
    unanswered: Option<Instant>,
}

/// Whether a page that failed loads again now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reload {
    /// It loads again now.
    Now,
    /// It waits until the window opens, for the `first` time since it
    /// loaded again.
    Held { first: bool },
    /// It stays gone, as Vaultime quits.
    Never,
}

impl Reload {
    /// What a failure asks for that `ask` answers unless Vaultime is
    /// `quitting`, which counts no reload.
    fn unless(quitting: bool, ask: impl FnOnce() -> Reload) -> Reload {
        if quitting { Reload::Never } else { ask() }
    }
}

/// What a report of the page's process that stopped answering asks for.
#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unanswered {
    /// The first since the page last answered, so a wait for its answer
    /// starts.
    First,
    /// A wait for the page's answer runs already.
    Still,
}

impl Reloads {
    /// A failure at `now` asks the page to load again.
    fn ask(&mut self, now: Instant) -> Reload {
        #[cfg(windows)]
        {
            self.unanswered = None;
        }
        if self.held {
            return Reload::Held { first: false };
        }
        let span = Duration::from_secs(PAGE_RELOAD_SPAN_SECS);
        while self
            .recent
            .front()
            .is_some_and(|at| now.saturating_duration_since(*at) >= span)
        {
            self.recent.pop_front();
        }
        if self.recent.len() >= PAGE_RELOADS_MAX {
            self.held = true;
            return Reload::Held { first: true };
        }
        self.recent.push_back(now);
        Reload::Now
    }

    /// The window opens at `now`. True when the page waited for that, so
    /// it loads again now, which starts a new span.
    fn shown(&mut self, now: Instant) -> bool {
        if !self.held {
            return false;
        }
        self.held = false;
        self.recent.clear();
        self.recent.push_back(now);
        true
    }

    /// `WebView2` reported the page's process unresponsive at `now`.
    #[cfg(windows)]
    fn unanswered(&mut self, now: Instant) -> Unanswered {
        if self.unanswered.is_some() {
            return Unanswered::Still;
        }
        self.unanswered = Some(now);
        Unanswered::First
    }

    /// The page answered the wait that started at `since`, which ends it.
    #[cfg(windows)]
    fn answered(&mut self, since: Instant) {
        if self.unanswered == Some(since) {
            self.unanswered = None;
        }
    }

    /// The wait that started at `since` ran its time. True when no answer
    /// came, so the page loads again.
    #[cfg(windows)]
    fn lasted(&mut self, since: Instant) -> bool {
        let lasted = self.unanswered == Some(since);
        if lasted {
            self.unanswered = None;
        }
        lasted
    }
}

/// Whether the page of `app` loads again after a failure now.
fn ask<R: Runtime>(app: &AppHandle<R>) -> Reload {
    Reload::unless(quitting(), || {
        app.try_state::<PageReloads>()
            .map_or(Reload::Now, |reloads| reloads.reloads().ask(Instant::now()))
    })
}

/// Loads the page of `webview` again after the failure `what`, unless it
/// loaded again too often lately or Vaultime quits, see the module's doc.
fn reload_after<R: Runtime>(webview: &Webview<R>, what: &str) {
    match ask(webview.app_handle()) {
        Reload::Now => {
            warn!("{what}, so the page loads again");
            reload_later(webview.clone());
        }
        Reload::Held { first: true } => warn!(
            "{what}, and the page loaded again {PAGE_RELOADS_MAX} times within {} minutes, so it loads again once the window opens",
            PAGE_RELOAD_SPAN_SECS / 60
        ),
        Reload::Held { first: false } => {
            info!("{what}, the page loads again once the window opens");
        }
        // Without the reason, as WebKit calls an end by the logout a crash.
        Reload::Never => info!("the page's process ended while Vaultime quits"),
    }
}

/// Loads the page again from a thread of its own, so the reload never runs
/// inside the webview's own report of the failure. Without a thread the
/// page loads again once the window opens.
fn reload_later<R: Runtime>(webview: Webview<R>) {
    let app = webview.app_handle().clone();
    let spawned = std::thread::Builder::new()
        .name("vaultime-page-reload".into())
        .spawn(move || {
            if let Err(error) = webview.reload() {
                warn!("the page could not load again: {error}");
            }
        });
    if let Err(error) = spawned {
        warn!("the page could not load again, it does once the window opens: {error}");
        if let Some(reloads) = app.try_state::<PageReloads>() {
            reloads.reloads().held = true;
        }
    }
}

/// The window opens: loads its page again when a failure left it waiting
/// for that, see the module's doc.
pub fn reload_if_held<R: Runtime>(app: &AppHandle<R>) {
    if let (true, Some(window)) = (window_opened(app), app.get_webview_window("main")) {
        info!("the window opens, so the page that failed loads again");
        let webview: &Webview<R> = window.as_ref();
        if let Err(error) = webview.reload() {
            warn!("the page could not load again: {error}");
        }
    }
}

/// The window opens, which ends a wait for that, see `Reloads::shown`.
/// True when a failure waited.
pub fn window_opened<R: Runtime>(app: &AppHandle<R>) -> bool {
    app.try_state::<PageReloads>()
        .is_some_and(|reloads| reloads.reloads().shown(Instant::now()))
}

/// Whether the window is built again now after `WebView2`'s main process
/// failed, which counts with the page's reloads, or waits until it opens,
/// see the module's doc. Never once Vaultime quits.
#[cfg(windows)]
pub fn may_rebuild<R: Runtime>(app: &AppHandle<R>) -> bool {
    match ask(app) {
        Reload::Now => true,
        Reload::Held { first: true } => {
            warn!(
                "the page came back {PAGE_RELOADS_MAX} times within {} minutes, so the window is built again once it opens",
                PAGE_RELOAD_SPAN_SECS / 60
            );
            false
        }
        Reload::Held { first: false } => {
            info!("the window is built again once it opens");
            false
        }
        Reload::Never => {
            info!("the window stays gone, as Vaultime quits");
            false
        }
    }
}

/// `WebKit`'s web process of `webview` ended on a Mac, which Tauri hands
/// on through `on_web_content_process_terminate`: the page loads again, as
/// on Linux.
#[cfg(target_os = "macos")]
pub fn on_web_process_ended<R: Runtime>(webview: &Webview<R>) {
    reload_after(webview, "WebKit's web process of the page ended");
}

#[cfg(windows)]
use self::webview2::watch;

#[cfg(windows)]
mod webview2 {
    use std::time::{Duration, Instant};

    use log::{debug, info, warn};
    use tauri::{Manager, Runtime, Webview};
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_BROWSER_PROCESS_EXIT_KIND, COREWEBVIEW2_BROWSER_PROCESS_EXIT_KIND_FAILED,
        COREWEBVIEW2_PROCESS_FAILED_KIND, COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_PPAPI_BROKER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_PPAPI_PLUGIN_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE,
        COREWEBVIEW2_PROCESS_FAILED_KIND_SANDBOX_HELPER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_UNKNOWN_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_UTILITY_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_REASON, COREWEBVIEW2_PROCESS_FAILED_REASON_CRASHED,
        COREWEBVIEW2_PROCESS_FAILED_REASON_LAUNCH_FAILED,
        COREWEBVIEW2_PROCESS_FAILED_REASON_OUT_OF_MEMORY,
        COREWEBVIEW2_PROCESS_FAILED_REASON_PROFILE_DELETED,
        COREWEBVIEW2_PROCESS_FAILED_REASON_TERMINATED,
        COREWEBVIEW2_PROCESS_FAILED_REASON_UNEXPECTED,
        COREWEBVIEW2_PROCESS_FAILED_REASON_UNRESPONSIVE, ICoreWebView2Environment5,
        ICoreWebView2ProcessFailedEventArgs, ICoreWebView2ProcessFailedEventArgs2,
    };
    use webview2_com::{
        BrowserProcessExitedEventHandler, ExecuteScriptCompletedHandler, ProcessFailedEventHandler,
    };
    // The windows-core that webview2-com builds on, which casts its interfaces.
    use windows_core::{HSTRING, Interface};

    use super::{PAGE_UNRESPONSIVE_RELOAD_SECS, PageReloads, Unanswered};

    /// What a process that failed asks of Vaultime.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum Recovery {
        /// The page's own process ended, so the page loads again in a new
        /// one.
        Reload,
        /// The page's own process stopped answering, so the page loads
        /// again once that lasts, see `wait_for_answer`.
        Wait,
        /// `WebView2` starts the process again by itself, or the page holds
        /// nothing it ran, so the failure is only noted.
        Note,
    }

    /// What the failure of a process of `kind` asks for. The main process
    /// takes the webview along, which only a webview made anew brings back,
    /// once the environment reported it gone, see `on_browser_exit`.
    pub(super) fn recovery(kind: COREWEBVIEW2_PROCESS_FAILED_KIND) -> Recovery {
        match kind {
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => Recovery::Reload,
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => Recovery::Wait,
            _ => Recovery::Note,
        }
    }

    /// Builds the window again through `rebuild` once the main process
    /// exited the way `kind` says and took the webview along: a main
    /// process that failed. One that ended as its webviews closed, as at a
    /// quit, took nothing that still shows, and an exit not read builds
    /// nothing. The environment reports it once the process and its helpers
    /// let go of the data folder, so a webview made then starts a main
    /// process anew.
    pub(super) fn on_browser_exit(
        kind: Option<COREWEBVIEW2_BROWSER_PROCESS_EXIT_KIND>,
        rebuild: impl FnOnce(),
    ) {
        if kind == Some(COREWEBVIEW2_BROWSER_PROCESS_EXIT_KIND_FAILED) {
            warn!(
                "WebView2's main process failed and took the page along, so the window is built again"
            );
            rebuild();
        }
    }

    /// The process of `kind` and what became of it, for the log.
    pub(super) fn kind_name(kind: COREWEBVIEW2_PROCESS_FAILED_KIND) -> String {
        match kind {
            COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => "main process exited".into(),
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => "page process exited".into(),
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => {
                "page process stopped answering".into()
            }
            COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED => {
                "process of a frame exited".into()
            }
            COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED => "GPU process exited".into(),
            COREWEBVIEW2_PROCESS_FAILED_KIND_UTILITY_PROCESS_EXITED => {
                "utility process exited".into()
            }
            COREWEBVIEW2_PROCESS_FAILED_KIND_SANDBOX_HELPER_PROCESS_EXITED => {
                "sandbox helper process exited".into()
            }
            COREWEBVIEW2_PROCESS_FAILED_KIND_PPAPI_BROKER_PROCESS_EXITED
            | COREWEBVIEW2_PROCESS_FAILED_KIND_PPAPI_PLUGIN_PROCESS_EXITED => {
                "plugin process exited".into()
            }
            COREWEBVIEW2_PROCESS_FAILED_KIND_UNKNOWN_PROCESS_EXITED => "process exited".into(),
            other => format!("process of kind {} exited", other.0),
        }
    }

    /// Why the process failed, for the log.
    pub(super) fn reason_name(reason: COREWEBVIEW2_PROCESS_FAILED_REASON) -> String {
        match reason {
            COREWEBVIEW2_PROCESS_FAILED_REASON_UNEXPECTED => "unexpected".into(),
            COREWEBVIEW2_PROCESS_FAILED_REASON_UNRESPONSIVE => "unresponsive".into(),
            COREWEBVIEW2_PROCESS_FAILED_REASON_TERMINATED => "terminated".into(),
            COREWEBVIEW2_PROCESS_FAILED_REASON_CRASHED => "crashed".into(),
            COREWEBVIEW2_PROCESS_FAILED_REASON_LAUNCH_FAILED => "launch failed".into(),
            COREWEBVIEW2_PROCESS_FAILED_REASON_OUT_OF_MEMORY => "out of memory".into(),
            COREWEBVIEW2_PROCESS_FAILED_REASON_PROFILE_DELETED => "profile deleted".into(),
            other => format!("reason {}", other.0),
        }
    }

    /// Watches `webview` for a process of its page that fails, see the
    /// module's doc.
    pub(in crate::webview_process) fn watch<R: Runtime>(webview: &Webview<R>) {
        let reloads = webview.clone();
        let app = webview.app_handle().clone();
        let watched = webview.with_webview(move |platform| {
            let handler = ProcessFailedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    on_failure(&reloads, &args);
                }
                Ok(())
            }));
            // Held for the life of the webview, so never taken back.
            let mut token = 0;
            // SAFETY: the controller is this webview's own, used on its thread.
            let added = unsafe {
                platform
                    .controller()
                    .CoreWebView2()
                    .and_then(|core| core.add_ProcessFailed(&handler, &raw mut token))
            };
            if let Err(error) = added {
                warn!("a page whose process fails would stay blank: {error}");
            }
            let exited = BrowserProcessExitedEventHandler::create(Box::new(move |_, args| {
                let kind = args.and_then(|args| {
                    let mut kind = COREWEBVIEW2_BROWSER_PROCESS_EXIT_KIND::default();
                    // SAFETY: an out value of the type the call writes.
                    unsafe { args.BrowserProcessExitKind(&raw mut kind) }
                        .ok()
                        .map(|()| kind)
                });
                on_browser_exit(kind, || crate::window_rebuild::start(&app));
                Ok(())
            }));
            let mut token = 0;
            // SAFETY: the environment is this webview's own, used on its thread.
            let added = unsafe {
                platform
                    .environment()
                    .cast::<ICoreWebView2Environment5>()
                    .and_then(|environment| {
                        environment.add_BrowserProcessExited(&exited, &raw mut token)
                    })
            };
            if let Err(error) = added {
                warn!("a window whose WebView2 fails would stay blank: {error}");
            }
        });
        if let Err(error) = watched {
            warn!("a page whose process fails would stay blank: {error}");
        }
    }

    /// Notes the failure `args` reports and does what its kind asks.
    fn on_failure<R: Runtime>(webview: &Webview<R>, args: &ICoreWebView2ProcessFailedEventArgs) {
        let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
        // SAFETY: an out value of the type the call writes.
        if let Err(error) = unsafe { args.ProcessFailedKind(&raw mut kind) } {
            warn!("WebView2 reported a process that failed, but not which: {error}");
            return;
        }
        let why = args
            .cast::<ICoreWebView2ProcessFailedEventArgs2>()
            .map_or_else(
                |_| "no reason given".to_owned(),
                |args| {
                    let mut reason = COREWEBVIEW2_PROCESS_FAILED_REASON::default();
                    let mut code = 0;
                    // SAFETY: out values of the types the calls write.
                    let read = unsafe {
                        args.Reason(&raw mut reason)
                            .and_then(|()| args.ExitCode(&raw mut code))
                    };
                    match read {
                        Ok(()) => format!("{}, exit code {code}", reason_name(reason)),
                        Err(_) => "no reason given".to_owned(),
                    }
                },
            );
        let failure = format!("WebView2's {} ({why})", kind_name(kind));
        match recovery(kind) {
            Recovery::Reload => super::reload_after(webview, &failure),
            Recovery::Wait => {
                let now = Instant::now();
                let wait = webview
                    .app_handle()
                    .try_state::<PageReloads>()
                    .map_or(Unanswered::First, |reloads| {
                        reloads.reloads().unanswered(now)
                    });
                match wait {
                    Unanswered::First => {
                        warn!(
                            "{failure}, the page loads again if that lasts {PAGE_UNRESPONSIVE_RELOAD_SECS} s"
                        );
                        wait_for_answer(webview, now, failure);
                    }
                    Unanswered::Still => debug!("{failure}"),
                }
            }
            Recovery::Note => info!("{failure}"),
        }
    }

    /// Asks the page of `webview` to run a script, whose answer ends the
    /// wait that started at `since`, and loads the page again when none came
    /// `PAGE_UNRESPONSIVE_RELOAD_SECS` later, as `WebView2` may report a
    /// page that stays stuck only once. A page that cannot be asked loads
    /// again then, and without a thread to wait on the next report waits
    /// anew.
    fn wait_for_answer<R: Runtime>(webview: &Webview<R>, since: Instant, failure: String) {
        let app = webview.app_handle().clone();
        let asked = webview.with_webview(move |platform| {
            let answered = ExecuteScriptCompletedHandler::create(Box::new(move |done, _| {
                if done.is_ok()
                    && let Some(reloads) = app.try_state::<PageReloads>()
                {
                    reloads.reloads().answered(since);
                }
                Ok(())
            }));
            let script = HSTRING::from("0");
            // SAFETY: the controller is this webview's own, used on its thread.
            let sent = unsafe {
                platform
                    .controller()
                    .CoreWebView2()
                    .and_then(|core| core.ExecuteScript(&script, &answered))
            };
            if let Err(error) = sent {
                warn!("could not ask the page that does not answer for an answer: {error}");
            }
        });
        if let Err(error) = asked {
            warn!("could not ask the page that does not answer for an answer: {error}");
        }
        let waiting = webview.clone();
        let spawned = std::thread::Builder::new()
            .name("vaultime-page-answer".into())
            .spawn(move || {
                std::thread::sleep(Duration::from_secs(PAGE_UNRESPONSIVE_RELOAD_SECS));
                let lasted = waiting
                    .app_handle()
                    .try_state::<PageReloads>()
                    .is_some_and(|reloads| reloads.reloads().lasted(since));
                if lasted {
                    super::reload_after(
                        &waiting,
                        &format!("{failure} for {PAGE_UNRESPONSIVE_RELOAD_SECS} s"),
                    );
                }
            });
        if let Err(error) = spawned {
            warn!("the page that does not answer waits for the next report: {error}");
            if let Some(reloads) = webview.app_handle().try_state::<PageReloads>() {
                reloads.reloads().answered(since);
            }
        }
    }
}

#[cfg(target_os = "linux")]
use self::webkit::watch;

#[cfg(target_os = "linux")]
mod webkit {
    use log::warn;
    use tauri::{Runtime, Webview};
    use webkit2gtk::{WebProcessTerminationReason, WebViewExt};

    /// Why `WebKitGTK`'s web process ended, for the log.
    pub(super) fn reason_name(reason: WebProcessTerminationReason) -> &'static str {
        match reason {
            WebProcessTerminationReason::Crashed => "crashed",
            WebProcessTerminationReason::ExceededMemoryLimit => "out of memory",
            WebProcessTerminationReason::TerminatedByApi => "ended on request",
            _ => "for an unknown reason",
        }
    }

    /// Watches `webview` for a web process of its page that ends.
    pub(in crate::webview_process) fn watch<R: Runtime>(webview: &Webview<R>) {
        let reloads = webview.clone();
        let watched = webview.with_webview(move |platform| {
            platform
                .inner()
                .connect_web_process_terminated(move |_, reason| {
                    super::reload_after(
                        &reloads,
                        &format!(
                            "WebKit's web process of the page ended ({})",
                            reason_name(reason)
                        ),
                    );
                });
        });
        if let Err(error) = watched {
            warn!("a page whose process ends would stay blank: {error}");
        }
    }
}

/// A Mac reports through the builder's hook, see `on_web_process_ended`.
#[cfg(target_os = "macos")]
fn watch<R: Runtime>(_webview: &Webview<R>) {}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{PAGE_RELOAD_SPAN_SECS, PAGE_RELOADS_MAX, Reload, Reloads};

    #[test]
    fn reloads_stop_at_cap() {
        let mut reloads = Reloads::default();
        let now = Instant::now();
        for _ in 0..PAGE_RELOADS_MAX {
            assert_eq!(reloads.ask(now), Reload::Now);
        }
        assert_eq!(reloads.ask(now), Reload::Held { first: true });
        // The log says it once.
        assert_eq!(reloads.ask(now), Reload::Held { first: false });
        // Opening the window loads the page again and starts a new span.
        assert!(reloads.shown(now));
        assert!(!reloads.shown(now));
        for _ in 1..PAGE_RELOADS_MAX {
            assert_eq!(reloads.ask(now), Reload::Now);
        }
        assert_eq!(reloads.ask(now), Reload::Held { first: true });
    }

    #[test]
    fn quit_loads_no_page() {
        let mut reloads = Reloads::default();
        let now = Instant::now();
        assert_eq!(Reload::unless(true, || reloads.ask(now)), Reload::Never);
        assert!(reloads.recent.is_empty());
        assert_eq!(Reload::unless(false, || reloads.ask(now)), Reload::Now);
    }

    #[test]
    fn old_reloads_leave_cap() {
        let mut reloads = Reloads::default();
        let start = Instant::now();
        let minutes = |count| start + Duration::from_secs(60 * count);
        for count in 0..PAGE_RELOADS_MAX {
            assert_eq!(reloads.ask(minutes(count as u64)), Reload::Now);
        }
        // The first reload left the span.
        let later = start + Duration::from_secs(PAGE_RELOAD_SPAN_SECS);
        assert_eq!(reloads.ask(later), Reload::Now);
        assert_eq!(reloads.ask(later), Reload::Held { first: true });
    }

    #[cfg(windows)]
    #[test]
    fn unanswered_page_reloads_late() {
        use super::Unanswered;

        let mut reloads = Reloads::default();
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        assert_eq!(reloads.unanswered(at(0)), Unanswered::First);
        assert_eq!(reloads.unanswered(at(15)), Unanswered::Still);
        // The page answered, so its wait loads nothing.
        reloads.answered(at(0));
        assert!(!reloads.lasted(at(0)));
        // A wait no answer ends loads the page again once.
        assert_eq!(reloads.unanswered(at(40)), Unanswered::First);
        assert!(reloads.lasted(at(40)));
        assert!(!reloads.lasted(at(40)));
        // A late answer to an older wait ends no newer one.
        assert_eq!(reloads.unanswered(at(80)), Unanswered::First);
        reloads.answered(at(40));
        assert_eq!(reloads.unanswered(at(90)), Unanswered::Still);
        // A page that loads again for another failure starts anew.
        assert_eq!(reloads.ask(at(95)), Reload::Now);
        assert!(!reloads.lasted(at(80)));
        assert_eq!(reloads.unanswered(at(100)), Unanswered::First);
    }

    #[cfg(windows)]
    #[test]
    fn reloads_for_page_process() {
        use super::webview2::{Recovery, kind_name, reason_name, recovery};
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            COREWEBVIEW2_PROCESS_FAILED_KIND,
            COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND_PPAPI_BROKER_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND_PPAPI_PLUGIN_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE,
            COREWEBVIEW2_PROCESS_FAILED_KIND_SANDBOX_HELPER_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND_UNKNOWN_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND_UTILITY_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_REASON, COREWEBVIEW2_PROCESS_FAILED_REASON_CRASHED,
        };

        assert_eq!(
            recovery(COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED),
            Recovery::Reload
        );
        // A page that stops answering may answer again, see `Reloads`.
        assert_eq!(
            recovery(COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE),
            Recovery::Wait
        );
        // WebView2 starts these again itself, and the page has no frames.
        for kind in [
            COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND_UTILITY_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND_SANDBOX_HELPER_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND_PPAPI_BROKER_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND_PPAPI_PLUGIN_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND_UNKNOWN_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND(99),
        ] {
            assert_eq!(recovery(kind), Recovery::Note, "{}", kind_name(kind));
        }
        // A reload cannot bring back a webview the main process took along.
        assert_eq!(
            recovery(COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED),
            Recovery::Note
        );
        assert_eq!(
            kind_name(COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE),
            "page process stopped answering"
        );
        assert_eq!(
            kind_name(COREWEBVIEW2_PROCESS_FAILED_KIND(99)),
            "process of kind 99 exited"
        );
        assert_eq!(
            reason_name(COREWEBVIEW2_PROCESS_FAILED_REASON_CRASHED),
            "crashed"
        );
        assert_eq!(
            reason_name(COREWEBVIEW2_PROCESS_FAILED_REASON(42)),
            "reason 42"
        );
    }

    #[cfg(windows)]
    #[test]
    fn rebuilds_after_main_process_failed() {
        use super::webview2::on_browser_exit;
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            COREWEBVIEW2_BROWSER_PROCESS_EXIT_KIND_FAILED,
            COREWEBVIEW2_BROWSER_PROCESS_EXIT_KIND_NORMAL,
        };

        let mut rebuilds = 0;
        on_browser_exit(Some(COREWEBVIEW2_BROWSER_PROCESS_EXIT_KIND_FAILED), || {
            rebuilds += 1;
        });
        assert_eq!(rebuilds, 1);
        // Its webviews closed, as at a quit.
        on_browser_exit(Some(COREWEBVIEW2_BROWSER_PROCESS_EXIT_KIND_NORMAL), || {
            rebuilds += 1;
        });
        // WebView2 did not say how it exited.
        on_browser_exit(None, || rebuilds += 1);
        assert_eq!(rebuilds, 1);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn names_why_web_process_ended() {
        use super::webkit::reason_name;
        use webkit2gtk::WebProcessTerminationReason;

        assert_eq!(reason_name(WebProcessTerminationReason::Crashed), "crashed");
        assert_eq!(
            reason_name(WebProcessTerminationReason::ExceededMemoryLimit),
            "out of memory"
        );
    }
}
