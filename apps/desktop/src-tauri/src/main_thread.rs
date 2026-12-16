// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The window's thread on a desktop, which runs the window and the tray, so
//! while something holds it the window shows what it last drew and answers
//! nothing. The core's commands run on a thread of their own, see
//! `command_lane`, and one whose answer says that the window changed makes
//! the change here and waits for it (`run_waiting`), until a quit began,
//! which may wait here for those commands (`note_quit`). A watch notes in the
//! log when the thread was held up: a thread of its own runs a probe there
//! every `MAIN_THREAD_PROBE_SECS` and notes one that ran past
//! `MAIN_THREAD_STALL_WARN_MS`, with how long and from when, and one that
//! has not run by then says so while it waits. Time the PC slept never
//! counts.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use log::warn;
use tauri::Runtime;

use crate::constants::{
    MAIN_THREAD_PROBE_SECS, MAIN_THREAD_QUIT_LOOK_MS, MAIN_THREAD_STALL_WARN_MS,
};
use crate::error::VaultimeError;
use crate::platform::clock;

/// A reading of the clocks a hold is measured by, here and on the command
/// lane.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Reading {
    at: Instant,
    /// The time the PC was awake since it started, none where the system
    /// does not tell it.
    awake_ms: Option<i64>,
}

impl Reading {
    pub(crate) fn now() -> Self {
        Self {
            at: Instant::now(),
            awake_ms: clock::since_boot_ms()
                .zip(clock::asleep_ms())
                .map(|(since_boot, asleep)| since_boot - asleep),
        }
    }

    /// The milliseconds from this reading to `later` the PC was awake: by
    /// the clocks that leave sleep out where both readings have them, else
    /// by the monotonic clock.
    pub(crate) fn until(&self, later: &Reading) -> u64 {
        match (self.awake_ms, later.awake_ms) {
            (Some(before), Some(after)) => u64::try_from(after - before).unwrap_or(0),
            _ => u64::try_from(later.at.saturating_duration_since(self.at).as_millis())
                .unwrap_or(u64::MAX),
        }
    }
}

/// `took_ms` when it ran past `limit_ms`, which the log notes.
pub(crate) fn past(took_ms: u64, limit_ms: u64) -> Option<u64> {
    (took_ms > limit_ms).then_some(took_ms)
}

/// Starts the watch on the window's thread, which ends with Vaultime.
pub fn watch<R: Runtime>(app: &tauri::AppHandle<R>) {
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("vaultime-main-thread".into())
        .spawn(move || while probe(&app) {});
    if let Err(error) = spawned {
        warn!("the window's thread goes unwatched: {error}");
    }
}

/// Waits `MAIN_THREAD_PROBE_SECS`, runs a probe on the window's thread,
/// waits for it, so one runs at a time, and notes one that ran late. False
/// once Vaultime ends, as its thread then runs nothing more.
fn probe<R: Runtime>(app: &tauri::AppHandle<R>) -> bool {
    std::thread::sleep(Duration::from_secs(MAIN_THREAD_PROBE_SECS));
    let (reply, answer) = std::sync::mpsc::sync_channel(1);
    let since = chrono::Utc::now();
    let posted = Reading::now();
    let asked = app.run_on_main_thread(move || {
        let _ = reply.send(Reading::now());
    });
    if asked.is_err() {
        return false;
    }
    let mut said = false;
    let ran = loop {
        match answer.recv_timeout(Duration::from_millis(MAIN_THREAD_STALL_WARN_MS)) {
            Ok(ran) => break ran,
            Err(RecvTimeoutError::Disconnected) => return false,
            // Said while it lasts, so a hold that never ends is in the log
            // too, and once only, as the probe waits on.
            Err(RecvTimeoutError::Timeout) => {
                if !said && past(posted.until(&Reading::now()), MAIN_THREAD_STALL_WARN_MS).is_some()
                {
                    said = true;
                    warn!(
                        "the window's thread is held up since {} UTC, so the window and the tray answer nothing",
                        since.format("%H:%M:%S")
                    );
                }
            }
        }
    };
    if let Some(held) = past(posted.until(&ran), MAIN_THREAD_STALL_WARN_MS) {
        warn!(
            "the window's thread was held up for {held} ms from {} UTC, so the window and the tray did not answer meanwhile",
            since.format("%H:%M:%S")
        );
    }
    true
}

/// Set once a quit began, see `note_quit`.
static QUITTING: AtomicBool = AtomicBool::new(false);

/// Notes that a quit began, which may wait on the window's thread for the
/// command lane, see `command_lane::wait_at_quit`. From then on
/// `run_waiting` answers at once, and a task it posted before changes
/// nothing, so neither waits for the other, and a page whose process ends
/// stays gone, see `webview_process`.
pub(crate) fn note_quit() {
    QUITTING.store(true, Ordering::SeqCst);
}

/// Whether a quit began, see `note_quit`.
pub(crate) fn quitting() -> bool {
    QUITTING.load(Ordering::SeqCst)
}

/// What a command that would change the window says once Vaultime quits.
fn quits() -> VaultimeError {
    VaultimeError::Invalid("Vaultime quits, so its window changes no more".into())
}

/// Runs `job` on the window's thread and waits for its answer, for a
/// command whose answer says that a change of the window took effect, as
/// Tauri only posts a change of the window asked for on another thread.
/// Only the window's thread bounds the wait, and a quit, see `note_quit`.
/// Called from the command lane, never on the window's thread, where the
/// task would have to wait for the call that waits for it to end, as
/// posted tasks do. That tauri-runtime-wry runs one posted there at once
/// is a detail of its own. Never called while holding what that thread may
/// wait for, like the database's connection, which a quit there takes.
pub(crate) fn run_waiting<R: Runtime, T: Send + 'static>(
    app: &tauri::AppHandle<R>,
    job: impl FnOnce() -> Result<T, VaultimeError> + Send + 'static,
) -> Result<T, VaultimeError> {
    if quitting() {
        return Err(quits());
    }
    let (reply, answer) = std::sync::mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        if !quitting() {
            let _ = reply.send(job());
        }
    })
    .map_err(|_| quits())?;
    wait_for(&answer, quitting)
}

/// Waits for the answer of a task on the window's thread, and gives up once
/// `quitting` says that a quit began, which may wait on that thread.
fn wait_for<T>(
    answer: &Receiver<Result<T, VaultimeError>>,
    quitting: impl Fn() -> bool,
) -> Result<T, VaultimeError> {
    loop {
        match answer.recv_timeout(Duration::from_millis(MAIN_THREAD_QUIT_LOOK_MS)) {
            Ok(answered) => return answered,
            Err(RecvTimeoutError::Timeout) if !quitting() => {}
            // A task the thread drops unrun drops the reply too.
            Err(_) => return Err(quits()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn sleep_never_counts() {
        let start = Instant::now();
        let before = Reading {
            at: start,
            awake_ms: Some(10_000),
        };
        // Ninety seconds passed, of which the PC was awake for two and a half.
        let after = Reading {
            at: start + Duration::from_secs(90),
            awake_ms: Some(12_500),
        };
        assert_eq!(before.until(&after), 2_500);
        // Without the clocks that leave sleep out, the monotonic one counts.
        let unknown = Reading {
            awake_ms: None,
            ..after
        };
        assert_eq!(before.until(&unknown), 90_000);
        // A clock that went back counts nothing.
        assert_eq!(after.until(&before), 0);
    }

    #[test]
    fn quit_ends_wait_for_window() {
        // The window's thread never answers, as a quit waits there.
        let (_reply, answer) = std::sync::mpsc::sync_channel::<Result<(), VaultimeError>>(1);
        assert!(wait_for(&answer, || true).is_err());
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        reply.send(Ok(7)).unwrap();
        assert_eq!(wait_for(&answer, || false).unwrap(), 7);
        // A task dropped unrun ends the wait too.
        let (reply, answer) = std::sync::mpsc::sync_channel::<Result<(), VaultimeError>>(1);
        drop(reply);
        assert!(wait_for(&answer, || false).is_err());
    }

    #[test]
    fn notes_only_past_limit() {
        assert_eq!(past(2_001, 2_000), Some(2_001));
        assert_eq!(past(2_000, 2_000), None);
        assert_eq!(past(0, 500), None);
    }
}
