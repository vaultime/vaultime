// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tauri IPC command handlers.
//!
//! On a desktop every command starts on the command lane, a thread of its own
//! that takes them in the order they reach the core, see `command_lane`.
//! Small writes, and reads that touch no database, disk or lock, are not
//! async, so the lane runs them one at a time in the order they reach the
//! core, and a change sent once another answered wins over it. Every other
//! command is async and does its work on the blocking pool, see
//! `on_blocking_pool`: reads of the database or the disk, larger writes, as
//! those that build the slices of a game's whole history again, cloud
//! transfers, pairings and syncs with paired devices, the network checks of
//! a phone and every step that reads a key as the player asked, which may
//! have the OS credential store ask them. So none waits on a worker of the
//! async runtime, which every async command answers on, none holds up the
//! commands after it, not even while another thread holds the database, and
//! one that panics answers with an error. A read of the store that never
//! asks runs where its command runs.

use std::sync::{Condvar, Mutex, PoisonError};
#[cfg(any(desktop, test))]
use std::time::{Duration, Instant};

#[cfg(desktop)]
use crate::constants::COMMAND_BEGIN_WAIT_MS;
use crate::error::VaultimeError;

pub mod account;
pub mod app;
pub mod backups;
pub mod cloud;
pub mod discovery;
pub mod games;
pub mod link;
pub mod pairing;
pub mod pcs;
pub mod playtime;
pub mod sessions;
pub mod sync_folder;
#[cfg(desktop)]
pub mod window;

/// What answers a command whose work stopped on a panic, which the panic
/// hook logs with its thread.
const STOPPED: &str = "the command stopped on an error, see Vaultime's log";

/// What answers a command whose work would start once a quit waited for
/// the work that ran.
const QUITS: &str = "the command did not run, as Vaultime quits";

/// The work of the commands that runs on the blocking pool, which a quit
/// waits for beside the command lane, see `command_lane::wait_at_quit`.
pub(crate) struct InFlight {
    state: Mutex<Flight>,
    /// Woken as the last work ends.
    ended: Condvar,
}

#[derive(Default)]
struct Flight {
    running: usize,
    /// Set once a quit waited, so no work starts beside its last steps.
    closed: bool,
}

/// One work's place among those that run, until it drops.
pub(crate) struct Turn<'a>(&'a InFlight);

impl InFlight {
    const fn new() -> Self {
        Self {
            state: Mutex::new(Flight {
                running: 0,
                closed: false,
            }),
            ended: Condvar::new(),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, Flight> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A place for work that starts now, none once a quit closed them.
    fn enter(&self) -> Option<Turn<'_>> {
        let mut state = self.state();
        if state.closed {
            return None;
        }
        state.running += 1;
        Some(Turn(self))
    }

    /// Waits until no work runs, at most `wait`, and lets none start from
    /// then on. Work may still start for `settle`, within `wait`, as a
    /// command handed over right before counts only once a worker begins
    /// it. False when the wait ran out.
    #[cfg(any(desktop, test))]
    fn close(&self, wait: Duration, settle: Duration) -> bool {
        let from = Instant::now();
        let mut state = self.state();
        loop {
            let until = if state.running > 0 {
                wait
            } else {
                settle.min(wait)
            };
            let left = until.saturating_sub(from.elapsed());
            if left.is_zero() {
                break;
            }
            state = self
                .ended
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        state.closed = true;
        state.running == 0
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let mut state = self.0.state();
        state.running -= 1;
        if state.running == 0 {
            self.0.ended.notify_all();
        }
    }
}

/// The work of this run's commands on the blocking pool.
static IN_FLIGHT: InFlight = InFlight::new();

/// Waits at a quit until the work of the commands on the blocking pool that
/// a quit waits for ended, that of commands whose future Tauri started but
/// no worker began yet too, at most `wait`, and refuses any that would
/// start from then on. False when the wait ran out.
#[cfg(desktop)]
pub(crate) fn wait_at_quit(wait: Duration) -> bool {
    IN_FLIGHT.close(wait, Duration::from_millis(COMMAND_BEGIN_WAIT_MS))
}

/// Runs the work of a command on the blocking pool, where a panic answers
/// it with an error, and a quit waits for it, see `wait_at_quit`. A command
/// marked async runs on a worker of the async runtime, which every other
/// async command answers on, so its work waits on the database, the disk,
/// the network, the player or the OS credential store here instead, and
/// reqwest's blocking client must not run there at all: debug builds panic.
pub(crate) async fn on_blocking_pool<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, VaultimeError> + Send + 'static,
) -> Result<T, VaultimeError> {
    counted(&IN_FLIGHT, work).await
}

/// `on_blocking_pool` with the work counted in `flight`.
async fn counted<T: Send + 'static>(
    flight: &'static InFlight,
    work: impl FnOnce() -> Result<T, VaultimeError> + Send + 'static,
) -> Result<T, VaultimeError> {
    let turn = flight
        .enter()
        .ok_or_else(|| VaultimeError::Invalid(QUITS.into()))?;
    run_blocking(move || {
        let _turn = turn;
        work()
    })
    .await
}

/// `on_blocking_pool` for work a quit does not wait for: a request that
/// only reads what a server holds, which may wait for it until its timeout,
/// or a change that waits for the window's thread, which a quit on that
/// thread holds.
pub(crate) async fn on_blocking_pool_unwaited<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, VaultimeError> + Send + 'static,
) -> Result<T, VaultimeError> {
    run_blocking(work).await
}

async fn run_blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, VaultimeError> + Send + 'static,
) -> Result<T, VaultimeError> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|_| VaultimeError::Invalid(STOPPED.into()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How long a test waits for work before it fails.
    const TEST_WAIT: Duration = Duration::from_secs(10);

    /// Whether `answer` is the pool's error that says `message`.
    fn said(answer: Result<(), VaultimeError>, message: &str) -> bool {
        matches!(answer, Err(VaultimeError::Invalid(said)) if said == message)
    }

    /// A count of work of its own, as the one of the run is shared.
    fn flight() -> &'static InFlight {
        Box::leak(Box::new(InFlight::new()))
    }

    /// Every command of the core in the sources: the attribute that makes
    /// it one and the line that names it, read without whitespace.
    fn commands() -> Vec<(String, String)> {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        let mut folders = vec![src];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                    continue;
                }
                let Ok(code) = std::fs::read_to_string(&path) else {
                    continue;
                };
                let mut attribute = None;
                for line in code.lines().map(str::trim) {
                    if line.starts_with(concat!("#[tauri::", "command")) {
                        attribute = Some(line.replace(' ', ""));
                    } else if let Some(made) = &attribute
                        && line.starts_with("pub")
                    {
                        found.push((made.clone(), line.to_owned()));
                        attribute = None;
                    }
                }
            }
        }
        found
    }

    #[test]
    fn no_command_blocks_workers() {
        // A command marked async whose function is not runs on a worker of
        // the async runtime, where its waits take the worker from the other
        // async commands and a panic leaves the page without an answer.
        let commands = commands();
        assert!(commands.len() > 100, "{}", commands.len());
        let marked = concat!("#[tauri::", "command(async)]");
        for (made, line) in &commands {
            assert_ne!(made, marked, "{line}");
        }
    }

    #[test]
    fn small_writes_take_lane() {
        // So two of them never swap, and a quit waits for each.
        let commands = commands();
        for name in [
            "set_game_favorite",
            "ignore_program",
            "allow_program",
            "keep_added_games",
            "remember_offered_games",
            "start_away_timer",
            "clear_away_timer",
            "rename_this_pc",
            "record_saved_backup",
        ] {
            let named = format!("pub fn {name}(");
            let found: Vec<_> = commands
                .iter()
                .filter(|(_, line)| line.starts_with(&named))
                .collect();
            assert_eq!(found.len(), 1, "{name}");
            assert_eq!(found[0].0, concat!("#[tauri::", "command]"), "{name}");
        }
    }

    #[test]
    fn history_writes_leave_lane() {
        // They build the slices of a game's whole history again, which
        // would hold every later command for seconds.
        let commands = commands();
        for name in ["link_game", "set_game_steps_aside", "link_added_game"] {
            let named = format!("pub async fn {name}(");
            assert!(
                commands.iter().any(|(_, line)| line.starts_with(&named)),
                "{name}"
            );
        }
    }

    #[test]
    fn quit_waits_for_work() {
        let flight = flight();
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (started, on) = std::sync::mpsc::channel();
        let doing = std::sync::Arc::clone(&done);
        let work = std::thread::spawn(move || {
            tauri::async_runtime::block_on(counted(flight, move || {
                let _ = started.send(());
                std::thread::sleep(Duration::from_millis(30));
                doing.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            }))
        });
        on.recv_timeout(TEST_WAIT).unwrap();
        assert!(flight.close(TEST_WAIT, Duration::ZERO));
        assert!(done.load(std::sync::atomic::Ordering::SeqCst));
        // None starts beside the quit's last steps.
        let refused = tauri::async_runtime::block_on(counted(flight, || Ok(())));
        assert!(said(refused, QUITS));
        work.join().unwrap().unwrap();
    }

    #[test]
    fn quit_gives_up_after_wait() {
        let flight = flight();
        let turn = flight.enter().unwrap();
        assert!(!flight.close(Duration::from_millis(20), TEST_WAIT));
        assert!(flight.enter().is_none());
        drop(turn);
    }

    #[test]
    fn quit_waits_for_handed_over() {
        // The lane handed the command over, and no worker began it before
        // the quit came to the pool.
        let flight = flight();
        let (quits, on) = std::sync::mpsc::channel();
        let quit = std::thread::spawn(move || {
            let _ = quits.send(());
            let through = flight.close(TEST_WAIT, Duration::from_millis(500));
            (through, Instant::now())
        });
        on.recv_timeout(TEST_WAIT).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        let ended = tauri::async_runtime::block_on(counted(flight, || Ok(Instant::now())));
        let (through, closed) = quit.join().unwrap();
        assert!(through && closed >= ended.unwrap());
        assert!(flight.enter().is_none());
    }

    #[test]
    fn panic_answers_with_error() {
        let flight = flight();
        let answer = tauri::async_runtime::block_on(counted(flight, || -> Result<(), _> {
            panic!("the work breaks")
        }));
        assert!(said(answer, STOPPED));
        // Its place goes with it, so a quit does not wait for it.
        assert!(flight.close(Duration::ZERO, Duration::ZERO));
    }
}
