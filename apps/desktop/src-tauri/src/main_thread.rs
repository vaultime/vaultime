// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Notes in the log when the window's thread was held up. That thread runs
//! the window, the tray and the commands of the page that are not async,
//! so while something holds it the window shows what it last drew and
//! answers nothing. A thread of its own runs a probe there every
//! `MAIN_THREAD_PROBE_SECS` and notes one that ran past
//! `MAIN_THREAD_STALL_WARN_MS`, with how long and from when, and one that
//! has not run by then says so while it waits. Each command that held the
//! thread past `MAIN_THREAD_COMMAND_WARN_MS` goes into the log by its name
//! and time, never with its arguments or answer, which can hold keys and
//! notes. Time the PC slept never counts. Only a desktop runs those
//! commands on the window's thread, so the phone has no watch.

use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use log::warn;
use tauri::Runtime;
use tauri::ipc::Invoke;

use crate::constants::{
    MAIN_THREAD_COMMAND_WARN_MS, MAIN_THREAD_PROBE_SECS, MAIN_THREAD_STALL_WARN_MS,
};
use crate::platform::clock;

/// A reading of the clocks a hold is measured by.
#[derive(Debug, Clone, Copy)]
struct Reading {
    at: Instant,
    /// The time the PC was awake since it started, none where the system
    /// does not tell it.
    awake_ms: Option<i64>,
}

impl Reading {
    fn now() -> Self {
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
    fn until(&self, later: &Reading) -> u64 {
        match (self.awake_ms, later.awake_ms) {
            (Some(before), Some(after)) => u64::try_from(after - before).unwrap_or(0),
            _ => u64::try_from(later.at.saturating_duration_since(self.at).as_millis())
                .unwrap_or(u64::MAX),
        }
    }
}

/// `took_ms` when it ran past `limit_ms`, which the log notes.
fn past(took_ms: u64, limit_ms: u64) -> Option<u64> {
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

/// Times each command of the page that `handler` runs and notes one that
/// held the window's thread past `MAIN_THREAD_COMMAND_WARN_MS`, by its name
/// and time only. An async command returns from the handler at once, so
/// only those that run on the window's thread show.
pub fn timed<R: Runtime>(
    handler: impl Fn(Invoke<R>) -> bool + Send + Sync + 'static,
) -> impl Fn(Invoke<R>) -> bool + Send + Sync + 'static {
    move |invoke| {
        let command = invoke.message.command().to_owned();
        let start = Reading::now();
        let known = handler(invoke);
        if let Some(took) = past(start.until(&Reading::now()), MAIN_THREAD_COMMAND_WARN_MS) {
            warn!("the command {command} held the window's thread for {took} ms");
        }
        known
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
    fn notes_only_past_limit() {
        assert_eq!(past(2_001, 2_000), Some(2_001));
        assert_eq!(past(2_000, 2_000), None);
        assert_eq!(past(0, 500), None);
    }
}
