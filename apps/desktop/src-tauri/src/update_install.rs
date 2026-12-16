// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Installs the update the player asked for in the core, so Vaultime quits
//! as at every quit before the new version takes its place. The updater
//! checks what it always checks: a release for this target with a newer
//! version, the signature of the download and that the signature names
//! that version (`requireSignedVersion`). A check or download that goes
//! `UPDATE_STALL_TIMEOUT` without a byte fails. On Windows the updater
//! starts the installer and ends the process at once, which no
//! `RunEvent::Exit` follows, so its hook right before (`on_before_exit`)
//! runs the steps of a quit with the backup on quit
//! (`desktop::before_end`), then clears what Tauri clears at an exit, as
//! the updater's own hook did, which hides the window. An installer that
//! does not start after that leaves a Vaultime that tracks nothing more, so
//! it starts again at once in the version it has and leaves why in the
//! data folder (`UPDATE_FAILURE_FILE`), which that start shows
//! (`left_failure`). On macOS and Linux the updater replaces the app in
//! place, and Vaultime starts it through a restart, whose `RunEvent::Exit`
//! quits as ever. Either way the new version gets the arguments of the start
//! before it, so one from the login item would stay in the tray: the install
//! notes the version it restarts into (`UPDATE_RESTART_FILE`), whose start
//! shows the window (`restarted`).
//!
//! The command is async, so it leaves the command lane as it starts, and
//! the install runs on the blocking pool: the quit waits for the lane,
//! which an install on it would wait for itself, the window's thread stays
//! free for what the quit on Windows and the install on macOS post there,
//! and no worker of the async runtime waits through the quit. A program a
//! package manager brings takes no install, see `updates::managed_by`, and
//! one install runs at a time, also once one installed and waits for its
//! restart, so no second installer starts.

use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_updater::{Error as UpdaterError, UpdaterExt};

use crate::AppContext;
use crate::constants::{
    UPDATE_FAILURE_FILE, UPDATE_NOTE_MAX_BYTES, UPDATE_RESTART_FILE, UPDATE_STALL_TIMEOUT,
    WEBSITE_URL,
};
use crate::error::VaultimeError;

/// How an install goes, as the page shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "step", rename_all = "snake_case")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub enum UpdateStep {
    /// The download got this far, in whole percent, none where the server
    /// names no size.
    Downloading { percent: Option<u8> },
    /// The download is in and its signature holds, so the install runs,
    /// after which Vaultime starts the new version.
    Installing,
}

/// Set while an install runs.
static INSTALLING: AtomicBool = AtomicBool::new(false);

/// A way the process ends that runs the steps of a quit first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ender {
    /// A notice to quit or the window's last close, which the event loop's
    /// exit ends.
    Quit,
    /// The installer of an update on Windows, which the updater starts and
    /// then ends the process, see `before_installer`.
    Installer,
}

/// The way that ends the process, the first that began. Either would cut
/// the other short: an exit of the event loop before the installer starts
/// leaves it unstarted, and an installer that starts while a quit backs up
/// replaces Vaultime under it.
struct Ending(Mutex<Option<Ender>>);

impl Ending {
    /// Whether `ender` ends the process, as the first that asked.
    fn take(&self, ender: Ender) -> bool {
        let mut taken = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *taken.get_or_insert(ender) == ender
    }

    /// Runs the `steps` before the end of `ender` where it ends the
    /// process, else `hold`s it, as it would cut the other short.
    fn run(&self, ender: Ender, steps: impl FnOnce(), hold: impl FnOnce()) {
        if self.take(ender) {
            steps();
        } else {
            hold();
        }
    }
}

static ENDING: Ending = Ending(Mutex::new(None));

/// Whether a notice to quit may end the process through the event loop, as
/// no installer of an update began to end it, which ends it itself once it
/// started.
pub(crate) fn quit_ends() -> bool {
    ENDING.take(Ender::Quit)
}

/// Runs `steps` at the event loop's exit, which ends the process after
/// them, also where no notice to quit came before, as at the window's last
/// close or the end of a Windows session. Where the installer of an update
/// began to end the process, the exit waits for that end instead.
pub(crate) fn at_exit(steps: impl FnOnce()) {
    ENDING.run(Ender::Quit, steps, || {
        log::info!("the installer of an update ends Vaultime, so the exit waits for it");
        wait_for_end();
    });
}

/// Holds this thread until another one ends the process.
fn wait_for_end() -> ! {
    loop {
        std::thread::park();
    }
}

/// Holds a flag such as `INSTALLING` for one install, until it drops.
struct Turn(&'static AtomicBool);

impl Turn {
    /// The turn of `flag`, none while another install holds it.
    fn take(flag: &'static AtomicBool) -> Option<Self> {
        flag.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()
            .map(|_| Self(flag))
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// What the download tells the page: a step at each new whole percent.
#[derive(Default)]
struct Progress {
    done_bytes: u64,
    told: Option<UpdateStep>,
}

impl Progress {
    /// The step to tell once `chunk_bytes` more came of `total_bytes`, when
    /// it says more than the last one told.
    fn add(&mut self, chunk_bytes: usize, total_bytes: Option<u64>) -> Option<UpdateStep> {
        let chunk = u64::try_from(chunk_bytes).unwrap_or(u64::MAX);
        self.done_bytes = self.done_bytes.saturating_add(chunk);
        let done = self.done_bytes;
        // Rounded down, so it says 100 only once every byte came.
        let percent = total_bytes.filter(|total| *total > 0).map(|total| {
            u8::try_from(u128::from(done.min(total)) * 100 / u128::from(total)).unwrap_or(u8::MAX)
        });
        let step = UpdateStep::Downloading { percent };
        (self.told != Some(step)).then(|| {
            self.told = Some(step);
            step
        })
    }
}

/// How an install ended that came back to Vaultime.
#[derive(Debug)]
enum Settled {
    /// The new version is in place, which a restart starts.
    Installed,
    /// Nothing quit, so Vaultime goes on and the page says why.
    Failed(VaultimeError),
    /// The quit for the installer ran and the installer did not start, as
    /// the text says, so Vaultime starts again in the version it has.
    StartAgain(String),
}

/// How the install that ended with `installed` settles, by whether the
/// quit for its installer `began`. One that panicked counts as failed.
fn settle(installed: std::thread::Result<Result<(), UpdaterError>>, began: bool) -> Settled {
    let failure = match installed {
        Ok(Ok(())) => return Settled::Installed,
        Ok(Err(error)) => failed(error),
        Err(_) => {
            VaultimeError::Invalid("the install stopped on an error, see Vaultime's log".into())
        }
    };
    if began {
        Settled::StartAgain(failure.user_message())
    } else {
        Settled::Failed(failure)
    }
}

/// What the page says of an update that failed with `error`.
fn failed(error: UpdaterError) -> VaultimeError {
    let message = error.to_string();
    match error {
        UpdaterError::Reqwest(_) | UpdaterError::Network(_) | UpdaterError::ReleaseNotFound => {
            VaultimeError::Offline(message)
        }
        _ => VaultimeError::Invalid(message),
    }
}

/// Refuses an install over `program` where a package manager brings its
/// updates, or where macOS runs a copy it moved, as the page offers none
/// there either.
fn may_install(program: &Path) -> Result<(), VaultimeError> {
    match crate::updates::managed_by(program) {
        Some(manager) => Err(VaultimeError::Invalid(format!(
            "updates of this Vaultime come through {manager}"
        ))),
        None => Ok(()),
    }
}

/// Installs the newest version and starts it, telling `on_step` how it
/// goes. Answers the version it installs, which then starts, or none when
/// no newer one is out. On Windows the installer ends Vaultime, so no
/// answer comes.
pub async fn install<R: Runtime>(
    app: AppHandle<R>,
    on_step: Channel<UpdateStep>,
) -> Result<Option<String>, VaultimeError> {
    let program = std::env::current_exe().map_err(|error| {
        VaultimeError::Invalid(format!("could not find Vaultime's own program: {error}"))
    })?;
    may_install(&program)?;
    let Some(turn) = Turn::take(&INSTALLING) else {
        return Err(VaultimeError::Invalid("an update installs already".into()));
    };
    let began = Arc::new(AtomicBool::new(false));
    let updater = app
        .updater_builder()
        .on_before_exit(before_installer(app.clone(), Arc::clone(&began)))
        .configure_client(|client| client.read_timeout(UPDATE_STALL_TIMEOUT))
        .build()
        .map_err(failed)?;
    let Some(update) = updater.check().await.map_err(failed)? else {
        return Ok(None);
    };
    let version = update.version.clone();
    let mut progress = Progress::default();
    let bytes = update
        .download(
            |chunk_bytes, total_bytes| {
                if let Some(step) = progress.add(chunk_bytes, total_bytes) {
                    tell(&on_step, step);
                }
            },
            || {},
        )
        .await
        .map_err(failed)?;
    tell(&on_step, UpdateStep::Installing);
    if let Some(context) = app.try_state::<AppContext>() {
        note_restart(&context.app_dir, &version);
    }
    let (quitting, installing) = (app.clone(), version.clone());
    tauri::async_runtime::spawn_blocking(move || {
        let installed = catch_unwind(AssertUnwindSafe(|| update.install(&bytes)));
        match settle(installed, began.load(Ordering::SeqCst)) {
            Settled::Installed => Ok(()),
            Settled::Failed(error) => Err(error),
            Settled::StartAgain(why) => start_again(&quitting, &installing, &why),
        }
    })
    .await
    .map_err(|error| VaultimeError::Invalid(format!("the install stopped: {error}")))??;
    // Only macOS and Linux get here, as the installer on Windows ended the
    // process.
    log::info!("version {version} is installed, so Vaultime restarts");
    // Held until the process ends, as the old version runs on until then.
    std::mem::forget(turn);
    app.request_restart();
    Ok(Some(version))
}

/// Tells the page a step. A page that loaded again meanwhile hears none,
/// and the install goes on.
fn tell(on_step: &Channel<UpdateStep>, step: UpdateStep) {
    if let Err(error) = on_step.send(step) {
        log::debug!("the page did not hear how the update goes: {error}");
    }
}

/// What runs on Windows once the installer is unpacked, right before it
/// starts and the updater ends the process, see `in_installer_order`.
fn before_installer<R: Runtime>(
    app: AppHandle<R>,
    began: Arc<AtomicBool>,
) -> impl Fn() + Send + Sync + 'static {
    move || {
        let steps = || {
            log::info!("the installer of the update starts, so Vaultime quits first");
            in_installer_order(
                &began,
                || crate::desktop::before_end(&app),
                || app.cleanup_before_exit(),
            );
        };
        ENDING.run(Ender::Installer, steps, || {
            log::info!(
                "the update was ready to install as Vaultime quit, so the installer waits for the quit, which ends Vaultime, and the update installs at a later start"
            );
            // The updater starts the installer once this returns.
            wait_for_end();
        });
    }
}

/// Notes that the quit began first, so a quit that stops halfway still
/// counts, runs the steps of the quit, then clears what Tauri clears at an
/// exit.
fn in_installer_order(began: &AtomicBool, quit: impl FnOnce(), clear: impl FnOnce()) {
    began.store(true, Ordering::SeqCst);
    quit();
    clear();
}

/// Ends a Vaultime that quit for the installer of `version`, which did not
/// start, as `why` says: it tracks nothing more, so it starts again at once
/// in the version it has, which says why, see `left_failure`.
fn start_again<R: Runtime>(app: &AppHandle<R>, version: &str, why: &str) -> ! {
    log::error!(
        "the installer of version {version} did not start after Vaultime quit for it, so Vaultime starts again: {why}"
    );
    if let Some(context) = app.try_state::<AppContext>() {
        note_failure(&context.app_dir, version, why);
    }
    tauri::process::restart(&app.env())
}

/// Leaves in the data folder `app_dir` that the installer of `version` did
/// not start, as `why` says, for the next start, in at most
/// `UPDATE_NOTE_MAX_BYTES`.
fn note_failure(app_dir: &Path, version: &str, why: &str) {
    let why: String = why
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let mut note = format!("{version}\n{why}");
    let mut end = usize::try_from(UPDATE_NOTE_MAX_BYTES).unwrap_or(usize::MAX);
    if note.len() > end {
        while !note.is_char_boundary(end) {
            end -= 1;
        }
        note.truncate(end);
    }
    if let Err(error) = fs::write(app_dir.join(UPDATE_FAILURE_FILE), note) {
        log::warn!("the next start cannot say why the update did not install: {error}");
    }
}

/// Leaves in the data folder `app_dir` that the update the player asked for
/// restarts into `version`, for `restarted`.
fn note_restart(app_dir: &Path, version: &str) {
    if let Err(error) = fs::write(app_dir.join(UPDATE_RESTART_FILE), version) {
        log::warn!("the window may stay in the tray after the update: {error}");
    }
}

/// Whether this start, of version `current`, is the restart of an update the
/// player asked for, by the note in the data folder `app_dir`, which goes.
/// One that names another version is of an install that failed, so a later
/// start from the login item stays out of sight.
pub(crate) fn restarted(app_dir: &Path, current: &str) -> bool {
    take_note(&app_dir.join(UPDATE_RESTART_FILE)).is_some_and(|version| version == current)
}

/// Reads the note an update left at `path` and removes it, none when there
/// was none or when it cannot be removed, as it would count at every start.
/// One that does not read is empty.
fn take_note(path: &Path) -> Option<String> {
    let mut note = String::new();
    let read = File::open(path)
        .and_then(|file| file.take(UPDATE_NOTE_MAX_BYTES).read_to_string(&mut note));
    match read {
        Err(error) if error.kind() == ErrorKind::NotFound => return None,
        Err(error) => log::warn!("the note an update left did not read: {error}"),
        Ok(_) => {}
    }
    if let Err(error) = fs::remove_file(path) {
        log::warn!("the note an update left stays: {error}");
        return None;
    }
    Some(note)
}

/// What a start of version `current` says of an installer that did not
/// start after the run before quit for it, read from the data folder
/// `app_dir` and removed, none when there was none. A note that is damaged,
/// or that cannot be removed and would show at every start, says nothing.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "only Windows quits before an installer")
)]
pub(crate) fn left_failure(app_dir: &Path, current: &str) -> Option<String> {
    let note = take_note(&app_dir.join(UPDATE_FAILURE_FILE))?;
    let (version, why) = note.split_once('\n')?;
    let version = semver::Version::parse(version).ok()?;
    let why: String = why.chars().filter(|c| !c.is_control()).collect();
    let why = why.trim();
    (!why.is_empty()).then(|| {
        format!(
            "The installer of Vaultime {version} did not start: {why}\n\nVaultime closed its sessions for the update and started again in version {current}. Try the update again, or install the new version from {WEBSITE_URL}."
        )
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::constants::PACKAGE_MANAGER_FILE;

    #[test]
    fn tells_each_new_percent() {
        let mut progress = Progress::default();
        let told = |percent| {
            Some(UpdateStep::Downloading {
                percent: Some(percent),
            })
        };
        assert_eq!(progress.add(10, Some(1_000)), told(1));
        // Still 1 %, which the page heard already.
        assert_eq!(progress.add(5, Some(1_000)), None);
        assert_eq!(progress.add(980, Some(1_000)), told(99));
        // Rounded down, as 100 % waits for the last byte.
        assert_eq!(progress.add(4, Some(1_000)), None);
        assert_eq!(progress.add(1, Some(1_000)), told(100));
        // More than the server named stays at 100 %.
        assert_eq!(progress.add(50, Some(1_000)), None);
    }

    #[test]
    fn unknown_size_tells_once() {
        // The server names no size, or a size of none.
        let mut progress = Progress::default();
        let unknown = Some(UpdateStep::Downloading { percent: None });
        assert_eq!(progress.add(10, None), unknown);
        assert_eq!(progress.add(10, None), None);
        assert_eq!(Progress::default().add(10, Some(0)), unknown);
    }

    #[test]
    fn one_install_at_once() {
        static FLAG: AtomicBool = AtomicBool::new(false);
        let first = Turn::take(&FLAG).unwrap();
        assert!(Turn::take(&FLAG).is_none());
        drop(first);
        assert!(Turn::take(&FLAG).is_some());
    }

    #[test]
    fn first_ender_ends() {
        // A Quit while the installer quits leaves the end to it, and the
        // other way round.
        let ending = Ending(Mutex::new(None));
        assert!(ending.take(Ender::Installer));
        assert!(!ending.take(Ender::Quit));
        assert!(ending.take(Ender::Installer));
        let ending = Ending(Mutex::new(None));
        assert!(ending.take(Ender::Quit));
        assert!(ending.take(Ender::Quit));
        assert!(!ending.take(Ender::Installer));
    }

    #[test]
    fn exit_and_installer_exclude() {
        // The window's last close reaches the exit without a notice to quit.
        for (first, second) in [
            (Ender::Quit, Ender::Installer),
            (Ender::Installer, Ender::Quit),
        ] {
            let ending = Ending(Mutex::new(None));
            let did = std::cell::RefCell::new(Vec::new());
            for ender in [first, second, first] {
                ending.run(
                    ender,
                    || did.borrow_mut().push((ender, "steps")),
                    || did.borrow_mut().push((ender, "hold")),
                );
            }
            assert_eq!(
                did.into_inner(),
                [(first, "steps"), (second, "hold"), (first, "steps")]
            );
        }
    }

    #[test]
    fn loop_exit_claims_end() {
        // Read from the source, as an exit ends the process.
        let lib: String = include_str!("lib.rs").split_whitespace().collect();
        assert!(lib.contains(
            "ifletRunEvent::Exit=event{#[cfg(desktop)]update_install::at_exit(||desktop::before_end(app));"
        ));
    }

    #[test]
    fn notes_quit_before_steps() {
        let began = AtomicBool::new(false);
        let steps = std::cell::RefCell::new(Vec::new());
        in_installer_order(
            &began,
            || {
                assert!(began.load(Ordering::SeqCst));
                steps.borrow_mut().push("quit");
            },
            || steps.borrow_mut().push("clear"),
        );
        assert_eq!(steps.into_inner(), ["quit", "clear"]);
    }

    #[test]
    fn failure_after_quit_starts_again() {
        let refused = || Ok(Err(UpdaterError::InvalidUpdaterFormat));
        assert!(matches!(settle(Ok(Ok(())), false), Settled::Installed));
        // Before the quit Vaultime goes on and the page says why.
        assert!(matches!(
            settle(refused(), false),
            Settled::Failed(VaultimeError::Invalid(message)) if message == "invalid updater binary format"
        ));
        assert!(matches!(
            settle(refused(), true),
            Settled::StartAgain(why) if why == "Invalid updater binary format"
        ));
        // A quit that panicked halfway counts as begun too.
        let panicked = || Err(Box::new("the backup broke") as Box<dyn std::any::Any + Send>);
        assert!(matches!(settle(panicked(), true), Settled::StartAgain(_)));
        assert!(matches!(settle(panicked(), false), Settled::Failed(_)));
    }

    #[test]
    fn network_failure_reads_offline() {
        let offline = failed(UpdaterError::Network("status 503".into()));
        assert!(matches!(offline, VaultimeError::Offline(_)), "{offline:?}");
        assert!(matches!(
            failed(UpdaterError::ReleaseNotFound),
            VaultimeError::Offline(_)
        ));
    }

    #[test]
    fn restart_shows_window_once() {
        let dir = crate::test_support::scratch("update-restart-note");
        fs::create_dir_all(&*dir).unwrap();
        assert!(!restarted(&dir, "0.9.1"));
        note_restart(&dir, "0.9.1");
        assert!(restarted(&dir, "0.9.1"));
        assert!(!restarted(&dir, "0.9.1"));
        // The install failed, so the old version starts with the system.
        note_restart(&dir, "0.9.1");
        assert!(!restarted(&dir, "0.9.0"));
        assert!(!dir.join(UPDATE_RESTART_FILE).exists());
        // A damaged note goes too.
        fs::write(dir.join(UPDATE_RESTART_FILE), [0xff, 0xfe]).unwrap();
        assert!(!restarted(&dir, "0.9.1"));
        assert!(!dir.join(UPDATE_RESTART_FILE).exists());
    }

    #[test]
    fn next_start_says_failure() {
        let dir = crate::test_support::scratch("update-failure-note");
        fs::create_dir_all(&*dir).unwrap();
        note_failure(&dir, "0.9.0", "Access is denied.\r\n(os error 5)");
        let said = left_failure(&dir, "0.8.0").unwrap();
        assert!(
            said.starts_with(
                "The installer of Vaultime 0.9.0 did not start: Access is denied.  (os error 5)\n\n"
            ),
            "{said}"
        );
        assert!(said.contains("in version 0.8.0"), "{said}");
        // Said once, as the note goes.
        assert!(!dir.join(UPDATE_FAILURE_FILE).exists());
        assert_eq!(left_failure(&dir, "0.8.0"), None);
    }

    #[test]
    fn damaged_note_says_nothing() {
        let dir = crate::test_support::scratch("update-failure-damaged");
        fs::create_dir_all(&*dir).unwrap();
        let path = dir.join(UPDATE_FAILURE_FILE);
        for damaged in ["soon\nAccess is denied.", "0.9.0", "0.9.0\n\u{7}"] {
            fs::write(&path, damaged).unwrap();
            assert_eq!(left_failure(&dir, "0.8.0"), None, "{damaged:?}");
            assert!(!path.exists());
        }
    }

    #[test]
    fn long_reason_fits_note() {
        // The reason ends in a letter of two bytes across the cap.
        let dir = crate::test_support::scratch("update-failure-long");
        fs::create_dir_all(&*dir).unwrap();
        let cap = usize::try_from(UPDATE_NOTE_MAX_BYTES).unwrap();
        let why = format!("{}\u{e4}", "x".repeat(cap - "0.9.0\n".len() - 1));
        note_failure(&dir, "0.9.0", &why);
        let written = fs::metadata(dir.join(UPDATE_FAILURE_FILE)).unwrap().len();
        assert!(written <= UPDATE_NOTE_MAX_BYTES, "{written}");
        let said = left_failure(&dir, "0.8.0").unwrap();
        assert!(said.contains(&"x".repeat(cap - "0.9.0\n".len() - 1)));
        assert!(!said.contains('\u{e4}'));
    }

    #[test]
    fn package_manager_keeps_updates() {
        // A marker file in the install names the package manager.
        let prefix = crate::test_support::scratch("update-install-test");
        let program = prefix.join("bin").join("vaultime");
        assert!(may_install(&program).is_ok());
        let marker = prefix.join(PACKAGE_MANAGER_FILE);
        fs::create_dir_all(marker.parent().unwrap()).unwrap();
        fs::write(&marker, "the AUR\n").unwrap();
        let refused = may_install(&program).unwrap_err();
        assert_eq!(
            refused.user_message(),
            "Updates of this Vaultime come through the AUR"
        );
        fs::remove_dir_all(prefix).unwrap();
    }
}
