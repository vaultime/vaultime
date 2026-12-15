// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The run for Game Mode, without Tauri. Tauri opens the display through
//! GTK, and when gamescope's display goes at the end of Game Mode, Xlib or
//! GDK end the process at once, before the quit closes the sessions and
//! backs up. So Game Mode opens no window system: it boots the core and
//! starts the tracker, discovery, the backups, pairing and the upkeep as
//! the desktop's setup does, with no pages to tell, and quits as the tray's
//! Quit does once a signal asks or gamescope's display stops answering. A
//! shutdown waits for the running sessions to close, as on the desktop.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock, Weak, mpsc};

use log::{info, warn};

use super::Refusal;
use crate::AppContext;
use crate::assets::AssetManager;
use crate::backup::after_play::{AfterPlay, CloudHand, Hands};
use crate::boot::{self, Core, Nobody};
use crate::db::connection::Database;
use crate::pairing::device::Local;
use crate::platform::gamescope;
use crate::recovery::Stop;
use crate::tracking::engine::TrackingEngine;
use crate::tracking::live::LiveSessions;

/// Why a run for Game Mode quits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Quit {
    /// A signal asked, as at a switch of modes or a shutdown.
    Signal,
    /// gamescope's display stopped answering, as at the end of Game Mode.
    DisplayGone,
}

/// Boots the core on the data folder `app_dir` and runs for Game Mode on
/// gamescope's display `display` until it quits. Returns the exit code.
pub(super) fn run(app_dir: PathBuf, display: &str) -> i32 {
    match boot::boot(app_dir, |_, _| false) {
        Ok(core) => run_core(core, display),
        // Game Mode asks no player, so only Desktop Mode offers the restore.
        Err(Stop::Declined) => Refusal::NeedsRestore.say(),
        Err(Stop::Fatal(message)) => {
            // An error it says, which says nothing of its copy.
            crate::appimage::copy_works();
            log::error!("{message}");
            crate::boot::to_stderr(&format!("vaultime: {message}"));
            Refusal::Failed.code()
        }
    }
}

/// Runs for Game Mode on `core` and gamescope's display `display` until a
/// signal asks to quit or the display stops answering, then closes the
/// running sessions and backs up as the tray's Quit does. Returns the exit
/// code.
fn run_core(core: Core, display: &str) -> i32 {
    if let Some(note) = &core.restored {
        info!("{note}");
    }
    let (quit, quits) = mpsc::channel();
    // The core is up, so a signal from here on quits as the tray's Quit
    // does, once all below started. Its start caught them, see
    // `desktop::catch_quit_signals`.
    let signalled = quit.clone();
    crate::platform::quit_signals::quit_with(
        || (),
        move || {
            let _ = signalled.send(Quit::Signal);
        },
    );
    if let Err(error) = gamescope::watch(display, move || {
        let _ = quit.send(Quit::DisplayGone);
    }) {
        log::error!("could not watch gamescope's display: {error}");
        return Refusal::NoGamescope.say();
    }

    let database = Arc::clone(&core.database);
    let local = Local::without_pages(Arc::clone(&database), core.assets(), core.context.clone());
    let live = Arc::new(LiveSessions::default());
    // Tracking does without it where it does not serve.
    if let Err(error) = super::socket::serve(Arc::clone(&database), Arc::clone(&live)) {
        warn!("the status for a plugin's panel is not served: {error}");
    }
    let engine = Arc::new(TrackingEngine::start(
        Arc::clone(&database),
        Arc::clone(&live),
        after_play(&core, &local),
        crate::discovery::auto::look_again(),
    ));
    // A shutdown from Game Mode stops the account's services with SIGTERM,
    // which the mount of an AppImage does not outlive, so logind holds it
    // until the sessions are closed.
    crate::platform::session_end::watch_shutdown(Arc::new(Hold(Arc::clone(&engine))));
    boot::start_automatic_backups(Arc::clone(&database), core.assets(), core.context.clone());
    boot::start_key_retries(Nobody, Arc::clone(&database));
    boot::start_backfills(Nobody, Arc::clone(&database), core.assets());
    crate::discovery::auto::start_alone(Arc::clone(&database), core.assets());
    crate::pairing::listener::ensure(&local);
    crate::pairing::device::start_guest_syncs(local);
    boot::start_upkeep(Nobody, Arc::clone(&database));
    info!("runs for Game Mode on {display}");
    // Up, so a crash after, as at the quit, says nothing of its copy.
    crate::appimage::copy_works();

    // Both watchers keep their sender while they run.
    let why = quits.recv().ok();
    info!("quits for Game Mode, as {why:?}");
    // So a start meanwhile waits for this quit, see `core_lock`.
    crate::core_lock::mark_quit();
    engine.shutdown();
    if let Err(error) =
        crate::backup::auto::back_up_on_quit(&database, &core.assets(), &core.context)
    {
        warn!("automatic backup on quit failed: {error}");
    }
    0
}

/// What a shutdown does to the tracking of Game Mode, see
/// `session_end::watch_shutdown`.
struct Hold(Arc<TrackingEngine>);

impl crate::platform::session_end::Shutdown for Hold {
    fn close(&self) {
        self.0.close_sessions();
    }

    fn go_on(&self) {
        self.0.go_on();
    }
}

/// What hands this PC's play over once a session ended, see `after_play`,
/// as on the desktop but for the cloud check, which the core runs here, as
/// no pages run, see `CloudHand::Core`.
fn after_play(core: &Core, local: &Arc<Local>) -> Arc<AfterPlay> {
    let (database, assets, context) = (
        Arc::clone(&core.database),
        core.assets(),
        core.context.clone(),
    );
    // The cloud check reports to the hand-over it belongs to.
    let owner: Arc<OnceLock<Weak<AfterPlay>>> = Arc::default();
    let cloud = {
        let (owner, database, assets, context) = (
            Arc::clone(&owner),
            Arc::clone(&database),
            core.assets(),
            core.context.clone(),
        );
        CloudHand::Core(Box::new(move || {
            let after_play = owner.get().and_then(Weak::upgrade);
            check_cloud(&database, &assets, &context, after_play.as_deref());
        }))
    };
    let local = Arc::clone(local);
    let after_play = AfterPlay::new(Hands {
        cloud,
        guest: Box::new(move || {
            if let Err(error) = crate::pairing::device::sync_all(&local) {
                warn!("could not sync with the paired devices after play: {error}");
            }
        }),
        folder: Box::new(move || {
            match crate::backup::auto::hand_over_after_play(&database, &assets, &context) {
                Ok(handed) => handed,
                Err(error) => {
                    warn!("could not hand play over to the sync folder: {error}");
                    false
                }
            }
        }),
    });
    let _ = owner.set(Arc::downgrade(&after_play));
    after_play
}

/// The cloud check after play where no pages run: with automatic cloud
/// backups on, it finishes a step of the account that finishes by itself,
/// as the pages do first, since a waiting step keeps every request out,
/// then uploads the automatic cloud backup when it is due, as the pages'
/// check does, see `commands::cloud::back_up_if_due`.
fn check_cloud(
    database: &Database,
    assets: &AssetManager,
    context: &AppContext,
    after_play: Option<&AfterPlay>,
) {
    in_order(
        crate::credentials::cloud_backup_on(database),
        || match crate::commands::account::finish_quietly(database) {
            Ok(Some(step)) => info!("finished the account's step {step:?} before the upload"),
            Ok(None) => {}
            Err(error) => warn!("the account's step did not finish: {error}"),
        },
        || match crate::commands::cloud::back_up_if_due(database, assets, context, after_play) {
            Ok(Some(_)) => info!("automatic cloud backup uploaded after play"),
            Ok(None) => {}
            Err(error) => warn!("the cloud backup after play did not go: {error}"),
        },
    );
}

/// Runs `finish` and then `upload` where cloud backups are `on`.
fn in_order(on: bool, finish: impl FnOnce(), upload: impl FnOnce()) {
    if on {
        finish();
        upload();
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::DirBuilderExt;
    use std::path::Path;
    use std::process::Command;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::db::models::CreateGame;

    /// The data folder a copy of this test runs for Game Mode on.
    const CHILD_DATA: &str = "VAULTIME_GAME_MODE_TEST_DATA";
    /// How long the test waits for the copy's tracker and for its quit.
    const WAIT: Duration = Duration::from_secs(60);
    /// How often it looks meanwhile.
    const POLL: Duration = Duration::from_millis(200);

    /// The copy: boots a data folder, plays a game, runs for Game Mode on
    /// `DISPLAY` and ends with the run's exit code.
    fn run_copy(app_dir: PathBuf) -> ! {
        // Its log shows in the test's output.
        crate::logs::attach(
            &app_dir.join(crate::constants::LOG_FOLDER),
            crate::logs::Style::Desktop,
        );
        let core = boot::boot(app_dir, |_, _| false).unwrap();
        // Threads but the test's act as the PC the tests share.
        crate::db::repo::devices::ensure_device(&core.database, "test-pc", "linux", "0.0.0")
            .unwrap();
        let mut game = Command::new("sleep").arg("600").spawn().unwrap();
        let program = std::fs::read_link(format!("/proc/{}/exe", game.id())).unwrap();
        crate::db::repo::games::create_game(
            &core.database,
            &CreateGame {
                title: "Sleep".into(),
                executable_path: Some(program.display().to_string()),
                install_folder: None,
                launcher_source: None,
            },
        )
        .unwrap();
        let exit_code = run_core(core, &std::env::var("DISPLAY").unwrap());
        let _ = game.kill();
        let _ = game.wait();
        std::process::exit(exit_code);
    }

    /// The sessions of the database at `path`: whether each ended, closed
    /// cleanly, and its trust.
    fn sessions(path: &Path) -> Vec<(bool, bool, String)> {
        let Ok(connection) =
            rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        else {
            return Vec::new();
        };
        let Ok(mut rows) = connection.prepare(
            "SELECT ended_at_wall IS NOT NULL, closed_cleanly, integrity_status FROM sessions",
        ) else {
            return Vec::new();
        };
        rows.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .map_or_default(|rows| rows.filter_map(Result::ok).collect())
    }

    #[test]
    fn finishes_step_before_upload() {
        let done = std::cell::RefCell::new(Vec::new());
        in_order(
            true,
            || done.borrow_mut().push("finish"),
            || done.borrow_mut().push("upload"),
        );
        assert_eq!(*done.borrow(), ["finish", "upload"]);
        in_order(false, || panic!("off"), || panic!("off"));
    }

    /// Waits up to `WAIT` for `done`.
    fn wait_for(mut done: impl FnMut() -> bool) -> bool {
        let start = Instant::now();
        while start.elapsed() < WAIT {
            if done() {
                return true;
            }
            std::thread::sleep(POLL);
        }
        false
    }

    #[test]
    #[ignore = "needs Xvfb"]
    fn quits_when_display_ends() {
        if let Ok(app_dir) = std::env::var(CHILD_DATA) {
            run_copy(PathBuf::from(app_dir));
        }
        let mut xvfb = crate::test_support::Xvfb::start();
        let data = crate::test_support::scratch("game-mode-run");
        // Nothing of the account's own: no launcher's games, no socket in
        // its runtime folder.
        let home = data.join("home");
        let runtime = data.join("run");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&runtime)
            .unwrap();
        let name = format!("{}::quits_when_display_ends", module_path!());
        let name = name.split_once("::").unwrap().1;
        let mut copy = Command::new(std::env::current_exe().unwrap())
            .args([
                name,
                "--exact",
                "--nocapture",
                "--ignored",
                "--test-threads=1",
            ])
            .env(CHILD_DATA, &*data)
            .env("DISPLAY", &xvfb.display)
            .env("HOME", &home)
            .env("XDG_RUNTIME_DIR", &runtime)
            // No logind of the machine the test runs on.
            .env(
                "DBUS_SYSTEM_BUS_ADDRESS",
                format!("unix:path={}", data.join("no-bus").display()),
            )
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_CACHE_HOME")
            .env_remove("XDG_STATE_HOME")
            .spawn()
            .unwrap();
        let database = data.join(crate::constants::DATABASE_FILE);
        let played = wait_for(|| sessions(&database).iter().any(|(ended, ..)| !ended));
        // gamescope's display ends, as at the end of Game Mode.
        xvfb.end();
        let ended = wait_for(|| copy.try_wait().unwrap().is_some());
        if !ended {
            let _ = copy.kill();
        }
        let status = copy.wait().unwrap();
        assert!(played, "the copy's tracker opened a session");
        assert!(ended, "the copy quit");
        assert_eq!(status.code(), Some(0));
        let closed = sessions(&database);
        assert!(!closed.is_empty());
        for (ended, cleanly, trust) in closed {
            assert!(ended && cleanly, "closed by the quit");
            assert_eq!(trust, crate::integrity::STATUS_LOCAL);
        }
    }
}
