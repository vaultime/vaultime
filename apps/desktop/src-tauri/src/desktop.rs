// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop app on top of the core: the tracker, discovery, the tray,
//! the window and the login item. On Linux a start for the Steam Deck's
//! Game Mode runs without any of them and without Tauri, see `game_mode`.
//! The tracker's state sits behind the lock every tick holds, so any thread
//! closes the running sessions at a quit. The menu bar is Tauri's own with
//! Settings added to the app menu, see `app_menu`.

use std::sync::Arc;

use log::info;
use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use tauri::{Manager, WindowEvent};

use crate::backup::after_play::{AfterPlay, CloudHand, Hands};
use crate::boot;
use crate::constants::AFTER_PLAY_EVENT;
use crate::core_lock::Beside;
use crate::recovery::{self, Stop};
use crate::tracking::engine::TrackingEngine;
use crate::tracking::live::LiveSessions;
use crate::updates::moved_by_macos;
#[cfg(windows)]
use crate::window_rebuild;
use crate::{discovery, tray, webview_process, window_look, window_paint, window_size};

const DIALOG_TITLE: &str = "Vaultime";
const RESTORE: &str = "Restore the backup";
const QUIT: &str = "Quit";
/// What a second start in front says.
#[cfg(not(target_os = "macos"))]
const RUNS_ALREADY: &str = "Vaultime runs already. Its window opens from its icon in the tray.";
#[cfg(target_os = "macos")]
const RUNS_ALREADY: &str = "Vaultime runs already. Its window opens from its icon in the menu bar.";
/// What a start in front says once the Vaultime that quits still holds the
/// data folder after the wait for it.
const STILL_QUITTING: &str = "Vaultime is still finishing its quit, which closes its sessions and backs up. Start Vaultime again in a moment.";

/// What a start does before Tauri starts, for the app with `identifier`:
/// on Linux a start from the `AppImage`'s mount runs its copy in its place,
/// see `appimage`, then catches the signals to quit, as a Mac does, see
/// `catch_quit_signals`, a start for Game Mode runs there until it ends, as
/// Tauri would open the display, whose end at the end of Game Mode would
/// end the process before its quit, and a desktop start waits for a
/// Vaultime of Game Mode to end, see `game_mode::still_runs`, then takes
/// the lock on the data folder, see `hold_data_folder`.
pub(crate) fn before_tauri(
    #[cfg_attr(
        not(target_os = "linux"),
        expect(unused_variables, reason = "only Linux starts in Game Mode")
    )]
    identifier: &str,
) {
    #[cfg(target_os = "linux")]
    {
        // First, as it replaces the process, Game Mode's too.
        crate::appimage::run_from_copy(identifier);
        // Right after, Game Mode's too, as every wait from here on may meet
        // a logout.
        catch_quit_signals();
        if crate::game_mode::asked() {
            crate::game_mode::run(identifier);
        }
        // The single instance plugin would hand this start to it.
        if let Some(pid) = crate::game_mode::still_runs(identifier, tray::started_minimized()) {
            let wait = crate::constants::GAME_MODE_HANDOVER_WAIT_SECS;
            let end = crate::game_mode::how_to_end(pid);
            let message = format!(
                "Vaultime still runs for Game Mode and did not end within {wait} seconds. End it with {end}, then start Vaultime again."
            );
            fatal(&message);
        }
        // The single instance plugin hands a start to a desktop Vaultime,
        // which shows its window, but fails on the name of a Vaultime of
        // Game Mode, so any other start takes the lock first.
        let owner = crate::game_mode::name_owner(identifier);
        let hands_over = || {
            owner
                .as_ref()
                .is_some_and(crate::game_mode::NameOwner::desktop)
        };
        if hands_over() {
            crate::appimage::copy_works();
        } else if let Some(app_dir) = dirs::data_dir().map(|folder| folder.join(identifier)) {
            hold_data_folder(&app_dir, hands_over);
        }
    }
    #[cfg(target_os = "macos")]
    catch_quit_signals();
}

/// `context` with windows that are created without the focus. With it, the
/// webview takes the focus as it is made, which makes the hidden window the
/// active one, so what the player types at login goes to a window nobody
/// sees. A show asks for the focus once the window is on screen. The other
/// systems give no hidden window the focus.
#[cfg(windows)]
pub(crate) fn without_focus(mut context: tauri::Context) -> tauri::Context {
    unfocus(context.config_mut());
    context
}

#[cfg(windows)]
fn unfocus(config: &mut tauri::Config) {
    for window in &mut config.app.windows {
        window.focus = false;
    }
}

/// The app with the plugins and window events of the desktop, logging
/// with `log` from right after the single instance check.
pub(crate) fn builder(log: tauri::plugin::TauriPlugin<tauri::Wry>) -> tauri::Builder<tauri::Wry> {
    let builder = tauri::Builder::default();
    #[cfg(target_os = "macos")]
    let builder = builder
        .menu(app_menu::build)
        .on_menu_event(app_menu::on_event)
        .on_web_content_process_terminate(webview_process::on_web_process_ended);
    builder
        // Must be registered first. A second instance would track every game twice.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            // A login item that starts a second time stays out of sight, as
            // the first start does.
            if args.iter().any(|arg| arg == tray::MINIMIZED_ARG) {
                info!(
                    "a second start of Vaultime came with {}, so the window stays as it is",
                    tray::MINIMIZED_ARG
                );
            } else {
                tray::show_main_window(app, tray::ShowCause::SecondStart);
            }
        }))
        .plugin(log)
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(
            tauri_plugin_autostart::Builder::new()
                .arg(tray::MINIMIZED_ARG)
                .build(),
        )
        .setup(setup)
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            match event {
                WindowEvent::CloseRequested { api, .. }
                    if tray::close_to_tray(window.app_handle()) =>
                {
                    api.prevent_close();
                    tray::put_main_window_away(window.app_handle());
                }
                // Closing the window quits, also while it is built again.
                #[cfg(windows)]
                WindowEvent::CloseRequested { .. } => {
                    window_rebuild::note_quit(window.app_handle());
                }
                WindowEvent::Resized(_) => window_size::on_main_resized(window.app_handle()),
                #[cfg(windows)]
                WindowEvent::Destroyed => window_rebuild::on_destroyed(window.app_handle()),
                WindowEvent::Focused(true) => crate::credentials::on_front(window.app_handle()),
                _ => {}
            }
        })
}

/// The menu bar of a Mac, which the desktops elsewhere do without.
#[cfg_attr(
    not(target_os = "macos"),
    allow(dead_code, reason = "only a Mac shows the menu bar of an app")
)]
mod app_menu {
    use tauri::menu::{Menu, MenuEvent, MenuItem, MenuItemKind, PredefinedMenuItem};
    use tauri::{AppHandle, Emitter, Runtime};

    use crate::constants::OPEN_SETTINGS_EVENT;
    use crate::tray;

    /// Id of Settings in the menu.
    const SETTINGS: &str = "settings";
    /// Where Settings goes in the menu of the app: under About and its line,
    /// where Macs keep it.
    const SETTINGS_POSITION: usize = 2;

    /// Tauri's own menu bar, with Settings in the menu of the app.
    pub fn build<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<Menu<R>> {
        let menu = Menu::default(app)?;
        if let Some(MenuItemKind::Submenu(app_menu)) = menu.items()?.into_iter().next() {
            let settings =
                MenuItem::with_id(app, SETTINGS, "Settings…", true, Some("CmdOrCtrl+,"))?;
            let line = PredefinedMenuItem::separator(app)?;
            app_menu.insert_items(&[&settings, &line], SETTINGS_POSITION)?;
        }
        Ok(menu)
    }

    /// Shows the window at Settings once Settings was picked.
    pub fn on_event<R: Runtime>(app: &AppHandle<R>, event: MenuEvent) {
        if event.id().as_ref() != SETTINGS {
            return;
        }
        tray::show_main_window(app, tray::ShowCause::MacMenu);
        if let Err(error) = app.emit(OPEN_SETTINGS_EVENT, ()) {
            log::warn!("could not open Settings: {error}");
        }
    }
}

/// Opens the core, starts tracking and creates the tray.
fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    // First, as a background app shows no window and no message.
    #[cfg(target_os = "macos")]
    if tray::started_minimized() {
        become_regular_app();
    }
    #[cfg(target_os = "linux")]
    crate::appimage::log_start();
    let app_dir = app.path().app_data_dir().unwrap_or_else(|error| {
        fatal(&format!("Vaultime could not find its data folder. {error}"))
    });
    // Before a wait of the start, which a busy login draws out.
    #[cfg(windows)]
    crate::window_cloak::cloak_main(app.handle());
    // Before anything shows. On Linux it is mostly held already, see
    // `before_tauri`. The single instance plugin let this start through,
    // which it hands to a running Vaultime, so one that holds the lock
    // quits and marked it, see `quit` and `RunEvent::Exit` in `lib.rs`.
    hold_data_folder(&app_dir, || false);
    let core = boot::boot(app_dir, ask_to_restore).unwrap_or_else(|stop| match stop {
        Stop::Declined => {
            // Quit at the question to restore, which says nothing of its copy.
            #[cfg(target_os = "linux")]
            crate::appimage::copy_works();
            std::process::exit(1)
        }
        Stop::Fatal(message) => fatal(&message),
    });
    if let Some(note) = &core.restored {
        tell(note);
    }
    let database = Arc::clone(&core.database);
    // A plugin of the Steam Deck starts the Vaultime this names in Game
    // Mode. Development builds leave it alone.
    #[cfg(target_os = "linux")]
    if !cfg!(debug_assertions) {
        crate::game_mode::write_launch(&core.context.app_dir);
    }
    manage_window_state(app, &database);

    let live = Arc::new(LiveSessions::default());
    let after_play = after_play(app.handle(), &core);
    app.manage(Arc::clone(&after_play));
    // Managed as it starts, so a quit from then on closes what it tracks.
    let start_tracking = || {
        app.manage(TrackingEngine::start(
            Arc::clone(&database),
            Arc::clone(&live),
            after_play,
            discovery::auto::look_again(),
        ));
    };
    // The core is up, so a signal from here on quits as the tray's Quit
    // does, and one while the tracker starts waits until the quit reaches
    // it.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let handle = app.handle().clone();
        crate::platform::quit_signals::quit_with(start_tracking, move || quit(&handle));
    }
    #[cfg(windows)]
    start_tracking();
    #[cfg(target_os = "macos")]
    {
        keep_out_of_app_nap();
        crate::platform::activity::watch_front_app();
    }
    // Once tracking runs, so the player's answer holds up nothing.
    #[cfg(windows)]
    tell_left_update_failure(&core.context);
    // The window shows at the end of the setup unless the login item started
    // Vaultime, so the first backup goes where the player picked.
    let shown_by = shown_by(&core.context);
    if shown_by.is_some() {
        crate::backup::guarded::note_window_shown();
    }
    boot::start_automatic_backups(Arc::clone(&database), core.assets(), core.context.clone());
    boot::start_key_retries(app.handle().clone(), Arc::clone(&database));
    boot::start_backfills(app.handle().clone(), Arc::clone(&database), core.assets());

    app.manage(discovery::auto::FoundGames::default());
    discovery::auto::start(app.handle().clone(), Arc::clone(&database), core.assets());

    // Earlier versions colored the shortcuts, and the launcher on Linux, in
    // the accent. Development builds never touched them.
    if !cfg!(debug_assertions) {
        #[cfg(windows)]
        crate::shortcut_icon::restore(core.appearance_dir.clone());
        #[cfg(target_os = "linux")]
        crate::launcher_icon::restore();
    }

    let first_start = core.first_start;
    core.manage(app.handle());
    let pairing = Arc::clone(&app.state::<Arc<crate::pairing::device::Local>>());
    crate::pairing::listener::ensure(&pairing);
    crate::pairing::device::start_guest_syncs(pairing);
    app.manage(live);
    #[cfg(target_os = "linux")]
    {
        let ending = Arc::new(SessionEnd(app.handle().clone()));
        crate::platform::session_end::watch(&app.config().identifier, Arc::clone(&ending) as _);
        crate::platform::session_end::watch_shutdown(ending);
    }

    // New installs start with the system, so the first game of the day counts.
    // Later starts point a login item at this executable, so it never keeps
    // starting an older copy. Development builds leave the login items alone.
    if !cfg!(debug_assertions) {
        if first_start {
            enable_autostart(app.handle());
        } else {
            refresh_autostart(app.handle());
        }
    }

    // The window starts hidden and a login item leaves it out of sight.
    // Opening Vaultime again shows the window of this instance.
    app.manage(tray::create(app.handle()));
    prepare_main_window(app.handle());
    match shown_by.or_else(tray::asked_meanwhile) {
        Some(cause) => tray::show_main_window(app.handle(), cause),
        None => tray::start_minimized(app.handle()),
    }
    boot::start_upkeep(app.handle().clone(), database);
    crate::main_thread::watch(app.handle());
    // Up, so a crash after, as at the quit, says nothing of its copy.
    #[cfg(target_os = "linux")]
    crate::appimage::copy_works();

    Ok(())
}

/// What shows the window once this start is set up, none for one from the
/// login item, which leaves it out of sight. An update the player asked for
/// restarts with the login item's argument too, but shows it.
fn shown_by(context: &crate::AppContext) -> Option<tray::ShowCause> {
    if crate::update_install::restarted(&context.app_dir, &context.app_version) {
        Some(tray::ShowCause::Update)
    } else if tray::started_minimized() {
        None
    } else {
        Some(tray::ShowCause::Start)
    }
}

/// Holds what the main window and its page need while Vaultime runs: its
/// look, its shows, its page's reloads, its rebuild, its size and what
/// closing it does.
fn manage_window_state(app: &tauri::App, database: &crate::db::connection::Database) {
    app.manage(window_look::WindowLookState::load(database));
    app.manage(window_paint::PaintGate::default());
    app.manage(webview_process::PageReloads::default());
    #[cfg(windows)]
    app.manage(window_rebuild::WindowRebuild::default());
    app.manage(window_size::SavedSize::load(database));
    app.manage(tray::CloseToTray::load(database));
}

/// Readies the main window before it first shows, at start: the look of
/// the page, the watch on its page's processes, and the default size in the
/// middle of the screen, taken while it is still hidden, so it never shows
/// at another one. `window_rebuild` readies a window built again the same
/// way.
fn prepare_main_window<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    window_look::paint_new_window(app);
    webview_process::watch_main(app);
    window_size::fit_main_window(app, true);
}

/// What hands this PC's play over once a session ended, see `after_play`.
fn after_play(app: &tauri::AppHandle, core: &boot::Core) -> Arc<AfterPlay> {
    let (cloud, guest) = (app.clone(), app.clone());
    let (database, assets, context) = (
        Arc::clone(&core.database),
        core.assets(),
        core.context.clone(),
    );
    AfterPlay::new(Hands {
        cloud: CloudHand::Pages(Box::new(move || {
            if let Err(error) = tauri::Emitter::emit(&cloud, AFTER_PLAY_EVENT, ()) {
                log::warn!("could not ask the pages for the cloud check after play: {error}");
            }
        })),
        guest: Box::new(move || {
            // The setup makes it right after the tracker starts.
            let Some(local) = guest.try_state::<Arc<crate::pairing::device::Local>>() else {
                return;
            };
            if let Err(error) = crate::pairing::device::sync_all(&local) {
                log::warn!("could not sync with the paired devices after play: {error}");
            }
        }),
        folder: Box::new(move || {
            match crate::backup::auto::hand_over_after_play(&database, &assets, &context) {
                Ok(handed) => handed,
                Err(error) => {
                    log::warn!("could not hand play over to the sync folder: {error}");
                    false
                }
            }
        }),
    })
}

/// Launches a start from the login item as a background app, which macOS
/// never activates. tao activates the app as it launches, which takes the
/// focus and the menu bar whenever no other app is active, even when it
/// may not ignore the others.
#[cfg(target_os = "macos")]
pub(crate) fn launch_out_of_sight(mut app: tauri::App) -> tauri::App {
    if tray::started_minimized() {
        app.set_activation_policy(tauri::ActivationPolicy::Prohibited);
    }
    app
}

/// Turns a launch in the background into a regular app, with its icon in
/// the Dock, which stays behind the app in front until the player opens it.
#[cfg(target_os = "macos")]
fn become_regular_app() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};

    let regular = MainThreadMarker::new().is_some_and(|main_thread| {
        NSApplication::sharedApplication(main_thread)
            .setActivationPolicy(NSApplicationActivationPolicy::Regular)
    });
    if !regular {
        log::warn!("macOS kept Vaultime a background app, without its Dock icon");
    }
}

/// Keeps macOS from putting Vaultime into App Nap, as it would while the
/// window waits in the menu bar and a game is in front. A napping app's
/// timers fire late, and the tracker counts no stretch whose ticks lie too
/// far apart. The Mac still sleeps when it is idle.
#[cfg(target_os = "macos")]
fn keep_out_of_app_nap() {
    use objc2::rc::autoreleasepool;
    use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};

    autoreleasepool(|_| {
        let activity = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
            // Work the player asked for, which keeps App Nap away but lets the Mac sleep.
            NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
            &NSString::from_str("Counting play time"),
        );
        // Held until Vaultime quits, which ends the activity.
        std::mem::forget(activity);
    });
    info!("kept out of App Nap while Vaultime runs");
}

/// Quits from the thread that got the notice, as the tray's Quit or a
/// signal: runs the steps of a quit there, see `wind_down`, then hands the
/// quit to the event loop, whose `RunEvent::Exit` in `lib.rs` backs up, see
/// `before_end`. A process that ends before that loop gets there, as when
/// the display goes at a logout on Linux, still leaves its sessions closed
/// and the page's changes stored. The setup hands the tracker to the app as it
/// starts it, before a signal reaches this, see `setup`, and before the
/// tray, whose Quit comes here. An update's installer that began to quit
/// on Windows ends the process itself once it started, so a quit meanwhile
/// leaves the end to it, see `update_install::quit_ends`.
pub(crate) fn quit<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    wind_down(app, || {
        if crate::update_install::quit_ends() {
            app.exit(0);
        } else {
            info!("the installer of an update ends Vaultime, so the quit leaves the end to it");
        }
    });
}

/// The tray's Quit, which comes on the window's thread: quits on a thread
/// of its own, as a signal does, so the window and the tray answer while
/// the quit waits for the page's commands and the tracker.
pub(crate) fn quit_apart<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    apart(|| {
        let app = app.clone();
        move || quit(&app)
    });
}

/// Runs what `quit` makes on a thread of its own, or on this one where no
/// thread starts.
fn apart<Q: FnOnce() + Send + 'static>(quit: impl Fn() -> Q) {
    let started = std::thread::Builder::new()
        .name("vaultime-quit".into())
        .spawn(quit());
    if let Err(error) = started {
        log::warn!("no thread of its own started for the quit, so it runs here: {error}");
        quit()();
    }
}

/// The steps of a quit with the backup on quit last, for a process that
/// ends right after: at `RunEvent::Exit` in `lib.rs`, where a notice to
/// quit left only the backup, see `quit`, while the window's last close and
/// a restart come there first, see `update_install::at_exit`, and on
/// Windows before an update's installer ends the process, see
/// `update_install`.
pub(crate) fn before_end<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    wind_down(app, || boot::back_up_on_quit(app));
}

/// The steps every quit takes, on the thread it runs on: marks the quit and
/// lets go of the single instance name first, so the window takes no more
/// changes and its page stays gone once its process ends, see
/// `main_thread::note_quit`, and a start from then on waits for the lock
/// this quit holds, see `core_lock`, instead of being handed to this
/// Vaultime as it ends or taking it for one that runs, and
/// closes the running sessions, as Windows at a shutdown and a logout on
/// Linux give a quit only seconds. Then it waits for the commands the page
/// sent before, see `command_lane::wait_at_quit`, a pairing this device
/// asked for ended, as it would wait for the other PC's player, and runs
/// `end`. Each step does its part once, as a second `destroy` finds no name,
/// `shutdown` finds nothing more to close and the lane is waited for once,
/// so a quit after another one only adds its `end`.
fn wind_down<R: tauri::Runtime>(app: &tauri::AppHandle<R>, end: impl FnOnce()) {
    in_quit_order(
        || {
            crate::main_thread::note_quit();
            crate::core_lock::mark_quit();
        },
        || tauri_plugin_single_instance::destroy(app),
        || {
            if let Some(engine) = app.try_state::<TrackingEngine>() {
                engine.shutdown();
            }
        },
        || {
            if let Some(local) = app.try_state::<Arc<crate::pairing::device::Local>>() {
                local.pairing.joins.cancel_running();
            }
            crate::command_lane::wait_at_quit(app);
        },
        end,
    );
}

/// Runs the steps of `wind_down` in their order.
fn in_quit_order(
    mark: impl FnOnce(),
    let_go: impl FnOnce(),
    close: impl FnOnce(),
    wait: impl FnOnce(),
    end: impl FnOnce(),
) {
    mark();
    let_go();
    close();
    wait();
    end();
}

/// What the notices of the login session's end and of a shutdown do on a
/// Linux desktop, see `platform::session_end`.
#[cfg(target_os = "linux")]
struct SessionEnd(tauri::AppHandle);

#[cfg(target_os = "linux")]
impl crate::platform::session_end::Ending for SessionEnd {
    fn checkpoint(&self) {
        if let Some(engine) = self.0.try_state::<TrackingEngine>() {
            engine.checkpoint();
        }
    }

    fn close(&self) {
        if let Some(engine) = self.0.try_state::<TrackingEngine>() {
            engine.close_sessions();
        }
    }

    fn quit(&self) {
        quit(&self.0);
    }
}

#[cfg(target_os = "linux")]
impl crate::platform::session_end::Shutdown for SessionEnd {
    fn close(&self) {
        if let Some(engine) = self.0.try_state::<TrackingEngine>() {
            engine.close_sessions();
        }
    }

    fn go_on(&self) {
        if let Some(engine) = self.0.try_state::<TrackingEngine>() {
            engine.go_on();
        }
    }
}

/// Catches the signals that ask Vaultime to end, as Linux sends at a logout
/// or a shutdown, see `platform::quit_signals`. One that comes before the core
/// is up, as while a start waits for another Vaultime or boots, ends it as
/// an end it decides before the core opens, which says nothing of the copy
/// of the `AppImage` it runs from, see `appimage::copy_works`, as nothing
/// runs yet that a quit would close. Once the setup handed them the quit,
/// they quit as the tray's Quit does, so the running sessions close.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn catch_quit_signals() {
    let caught = crate::platform::quit_signals::watch(|signal| {
        #[cfg(target_os = "linux")]
        crate::appimage::copy_works();
        let note = format!("signal {signal} asks Vaultime to quit before it runs, so it ends");
        info!("{note}");
        crate::boot::to_stderr(&format!("vaultime: {note}"));
    });
    // No logger runs yet, and the setup logs it once one does.
    if let Err(error) = caught {
        crate::boot::to_stderr(&format!(
            "vaultime: a logout or a shutdown would leave the running sessions to recover: {error}"
        ));
    }
}

/// Holds the lock on the data folder `app_dir` while Vaultime runs, see
/// `core_lock`, which keeps a second Vaultime out where the single instance
/// plugin does not, as without a session bus, and waits for one that
/// quits. A second start ends: in front it says that Vaultime runs
/// already, or still quits after the wait, from the login item silently,
/// but where it `hands_over` to a desktop Vaultime that took the plugin's
/// name meanwhile, which the plugin then hands the start to. Before Tauri
/// no logger runs, so its end goes to the standard error too.
fn hold_data_folder(app_dir: &std::path::Path, hands_over: impl Fn() -> bool) {
    let held = crate::core_lock::hold(app_dir, &hands_over);
    // Ends, or hands over, by a decision before the core opens.
    #[cfg(target_os = "linux")]
    if held.is_err() {
        crate::appimage::copy_works();
    }
    match held {
        Ok(()) => {}
        Err(Beside::Runs) if hands_over() => {}
        Err(beside @ (Beside::Runs | Beside::Quits)) => {
            let (note, message) = ends_beside(&beside);
            info!("{note}");
            crate::boot::to_stderr(&format!("vaultime: {note}"));
            if !tray::started_minimized() {
                tell(message);
            }
            std::process::exit(0);
        }
        Err(Beside::Failed(error)) => {
            let message = format!(
                "Vaultime could not lock its data folder at {}. {error}",
                app_dir.display()
            );
            fatal(&message);
        }
    }
}

/// What a start that ends beside the Vaultime that holds its data folder
/// logs and says in front, by whether that one still quits after the wait
/// or runs.
fn ends_beside(beside: &Beside) -> (&'static str, &'static str) {
    if matches!(beside, Beside::Quits) {
        (
            "another Vaultime still quits on this data folder after the wait, so this one ends",
            STILL_QUITTING,
        )
    } else {
        (
            "another Vaultime runs on this data folder, so this one ends",
            RUNS_ALREADY,
        )
    }
}

/// Says why Vaultime cannot start and quits. Nothing runs yet at this point,
/// so quitting leaves nothing half done. The standard error hears it too,
/// as no logger runs before Tauri builds.
pub(crate) fn fatal(message: &str) -> ! {
    log::error!("{message}");
    crate::boot::to_stderr(&format!("vaultime: {message}"));
    // An error it shows, which says nothing of its copy.
    #[cfg(target_os = "linux")]
    crate::appimage::copy_works();
    MessageDialog::new()
        .set_level(MessageLevel::Error)
        .set_title(DIALOG_TITLE)
        .set_description(message)
        .set_buttons(MessageButtons::Ok)
        .show();
    std::process::exit(1);
}

fn tell(note: &str) {
    MessageDialog::new()
        .set_level(MessageLevel::Info)
        .set_title(DIALOG_TITLE)
        .set_description(note)
        .set_buttons(MessageButtons::Ok)
        .show();
}

/// Says why the installer of an update did not start after the run before
/// quit for it, see `update_install::left_failure`, on a thread of its own.
/// Only Windows quits before an installer.
#[cfg(windows)]
fn tell_left_update_failure(context: &crate::AppContext) {
    let Some(message) = crate::update_install::left_failure(&context.app_dir, &context.app_version)
    else {
        return;
    };
    let shown = std::thread::Builder::new()
        .name("vaultime-update-note".into())
        .spawn(move || tell_failure(&message));
    if let Err(error) = shown {
        log::warn!("could not say why the update did not install: {error}");
    }
}

/// Says what failed of something the player asked for, as an update whose
/// installer did not start.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "only Windows quits before an installer")
)]
fn tell_failure(message: &str) {
    MessageDialog::new()
        .set_level(MessageLevel::Warning)
        .set_title(DIALOG_TITLE)
        .set_description(message)
        .set_buttons(MessageButtons::Ok)
        .show();
}

/// Asks whether to start from `backup`. True when the player agreed.
fn ask_to_restore(reason: &str, backup: &std::path::Path) -> bool {
    let answer = MessageDialog::new()
        .set_level(MessageLevel::Warning)
        .set_title(DIALOG_TITLE)
        .set_description(recovery::restore_question(reason, backup))
        .set_buttons(MessageButtons::OkCancelCustom(RESTORE.into(), QUIT.into()))
        .show();
    // Linux answers Ok for the first of two custom buttons.
    match answer {
        MessageDialogResult::Ok => true,
        MessageDialogResult::Custom(label) => label == RESTORE,
        _ => false,
    }
}

fn enable_autostart(app: &tauri::AppHandle) {
    use tauri_plugin_autostart::ManagerExt;

    match app.autolaunch().enable() {
        Ok(()) => info!("new install, starts with the system from now on"),
        Err(error) => log::warn!("could not turn on starting with the system: {error}"),
    }
}

/// The login item stores the path of the executable that enabled it, which an
/// install to another folder leaves pointing at the old one. A copy macOS
/// moved to start it leaves the item to the last copy that ran from where
/// it lies, as the moved one is gone after a restart.
fn refresh_autostart(app: &tauri::AppHandle) {
    use tauri_plugin_autostart::ManagerExt;

    let autolaunch = app.autolaunch();
    if !autolaunch.is_enabled().unwrap_or(false) || turned_off_by_desktop(app) {
        return;
    }
    if std::env::current_exe().is_ok_and(|exe| moved_by_macos(&exe)) {
        info!("runs from a copy macOS moved, the login item stays as it is");
        return;
    }
    if let Err(error) = autolaunch.enable() {
        log::warn!("could not update the login item: {error}");
    }
}

/// Whether Vaultime starts when the player logs in, as the settings page
/// shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub enum LoginItem {
    /// It starts.
    On,
    /// It does not, which the switch changes.
    Off,
    /// macOS keeps it from starting, as the player turned it off in System
    /// Settings, where only they can turn it on again.
    Blocked,
    /// This copy runs from where macOS moved it to start it, which a login
    /// item cannot start, as macOS removes it after a restart.
    Moved,
}

/// The login item as the system has it: off where the desktop turned it
/// off, which the switch undoes on Linux by writing the item anew and only
/// System Settings undoes on a Mac. A copy macOS moved can start none.
pub(crate) fn login_item(app: &tauri::AppHandle) -> LoginItem {
    use tauri_plugin_autostart::ManagerExt;

    if std::env::current_exe().is_ok_and(|exe| moved_by_macos(&exe)) {
        LoginItem::Moved
    } else if !app.autolaunch().is_enabled().unwrap_or(false) {
        LoginItem::Off
    } else if !turned_off_by_desktop(app) {
        LoginItem::On
    } else if cfg!(target_os = "macos") {
        LoginItem::Blocked
    } else {
        LoginItem::Off
    }
}

/// Whether the desktop turned the login item off inside its file, which a
/// rewrite would undo. On Linux the item counts as on while its file exists.
#[cfg(target_os = "linux")]
fn turned_off_by_desktop(app: &tauri::AppHandle) -> bool {
    let Some(home) = dirs::home_dir() else {
        return false;
    };
    let entry = home
        .join(".config")
        .join("autostart")
        .join(format!("{}.desktop", app.package_info().name));
    std::fs::read_to_string(entry).is_ok_and(|entry| desktop_entry_off(&entry))
}

/// Whether the player turned the login item off in System Settings, which
/// keeps its file in place and only stops macOS from starting it.
#[cfg(target_os = "macos")]
fn turned_off_by_desktop(app: &tauri::AppHandle) -> bool {
    use objc2::rc::autoreleasepool;
    use objc2_foundation::NSURL;
    use objc2_service_management::{SMAppService, SMAppServiceStatus};

    let Some(home) = dirs::home_dir() else {
        return false;
    };
    // Where the autostart plugin writes the login item.
    let item = home
        .join("Library")
        .join("LaunchAgents")
        .join(format!("{}.plist", app.package_info().name));
    autoreleasepool(|_| {
        let Some(url) = NSURL::from_file_path(&item) else {
            return false;
        };
        // SAFETY: a file URL, which the call only reads.
        let status = unsafe { SMAppService::statusForLegacyURL(&url) };
        status == SMAppServiceStatus::RequiresApproval
    })
}

/// Windows reports a login item turned off in its settings through the
/// plugin's own check.
#[cfg(windows)]
fn turned_off_by_desktop(_app: &tauri::AppHandle) -> bool {
    false
}

/// Whether a desktop entry is switched off: with `Hidden`, as XFCE and KDE
/// do, or with a desktop's own `X-...-Autostart-enabled`, as GNOME,
/// Cinnamon and MATE do.
#[cfg(any(target_os = "linux", test))]
fn desktop_entry_off(entry: &str) -> bool {
    entry.lines().any(|line| {
        let Some((key, value)) = line.split_once('=') else {
            return false;
        };
        let (key, value) = (key.trim(), value.trim());
        (key == "Hidden" && value.eq_ignore_ascii_case("true"))
            || (key.starts_with("X-")
                && key.ends_with("-Autostart-enabled")
                && value.eq_ignore_ascii_case("false"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn hidden_window_takes_no_focus() {
        let mut config: tauri::Config =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        unfocus(&mut config);
        let windows = &config.app.windows;
        assert!(!windows.is_empty());
        assert!(
            windows
                .iter()
                .all(|window| !window.focus && !window.visible)
        );
    }

    #[test]
    fn quit_closes_before_wait() {
        // The wait may outlast the seconds a shutdown of Windows leaves.
        let steps = std::cell::RefCell::new(Vec::new());
        in_quit_order(
            || steps.borrow_mut().push("mark"),
            || steps.borrow_mut().push("let go"),
            || steps.borrow_mut().push("close"),
            || steps.borrow_mut().push("wait"),
            || steps.borrow_mut().push("end"),
        );
        assert_eq!(
            steps.into_inner(),
            ["mark", "let go", "close", "wait", "end"]
        );
    }

    #[test]
    fn tray_quit_runs_apart() {
        let (ran, on) = std::sync::mpsc::channel();
        apart(|| {
            let ran = ran.clone();
            move || {
                let thread = std::thread::current();
                let _ = ran.send(thread.name().map(str::to_owned));
            }
        });
        let name = on.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert_eq!(name.as_deref(), Some("vaultime-quit"));
    }

    #[test]
    fn says_why_start_ends() {
        let (quits, said) = ends_beside(&Beside::Quits);
        assert_eq!(said, STILL_QUITTING);
        assert!(quits.contains("still quits"), "{quits}");
        assert!(said.contains("still finishing its quit") && said.contains("again"));
        let (runs, said) = ends_beside(&Beside::Runs);
        assert_eq!(said, RUNS_ALREADY);
        assert!(runs.contains("runs"), "{runs}");
    }

    #[test]
    fn spots_login_item_turned_off() {
        // The desktop turned the autostart entry off.
        let entry = "[Desktop Entry]\nType=Application\nName=Vaultime\nExec=/usr/bin/vaultime --minimized\n";
        assert!(!desktop_entry_off(entry));
        for off in [
            "Hidden=true",
            "X-GNOME-Autostart-enabled=false",
            "X-MATE-Autostart-enabled = False",
        ] {
            assert!(desktop_entry_off(&format!("{entry}{off}\n")), "{off}");
        }
        assert!(!desktop_entry_off(&format!(
            "{entry}X-GNOME-Autostart-enabled=true\nHidden=false\n"
        )));
    }

    /// Tailwind 4 needs the `WebKit` of Safari 16.4, which macOS 13.3 is the
    /// first to bring along, and the platforms page names the same macOS.
    #[test]
    fn macos_minimum_draws_pages() {
        // The lowest macOS whose WebKit draws the pages, as the docs name it.
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let minimum = config["bundle"]["macOS"]["minimumSystemVersion"]
            .as_str()
            .unwrap();
        let version: Vec<u32> = minimum
            .split('.')
            .map(|part| part.parse().unwrap())
            .collect();
        assert!(version >= vec![13, 3], "{minimum}");
        let platforms = include_str!("../../../../docs/site/docs/platforms.md");
        assert!(
            platforms.contains(&format!("macOS {minimum} or later")),
            "{minimum}"
        );
    }

    /// Runs on the Mac runner of CI, where macOS has to know the call and
    /// hand back the activity, as objc2 stops at a nil one. Its types come
    /// from Foundation's headers through the bindings, as wry turns off
    /// objc2's checks of messages for the whole build.
    #[cfg(target_os = "macos")]
    #[test]
    fn keeps_out_of_app_nap() {
        keep_out_of_app_nap();
    }
}
