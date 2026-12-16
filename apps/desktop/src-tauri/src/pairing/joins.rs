// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The joins of this device as a guest, one at a time, each named by the
//! attempt of the page that asked for it. Cancel names its attempt too, so
//! a cancel that comes before its join began ends that join at once, and
//! one for an attempt that ended never stops the next. A join of another
//! page, one the window built anew left, ends as cancelled when the new
//! page joins.

use std::collections::VecDeque;
use std::net::{Shutdown, TcpStream};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::wire;
use crate::constants::{PAIRING_ATTEMPT_ID_MAX_BYTES, PAIRING_CANCELLED_ATTEMPTS};
use crate::error::{Result, VaultimeError};

/// What a device says when the player cancelled the pairing.
pub const CANCELLED: &str = "You cancelled the pairing.";

/// What a device says that pairs already.
const PAIRS_ALREADY: &str = concat!(
    "This ",
    device!(),
    " pairs already. Wait for it or cancel it first."
);

#[derive(Default)]
pub struct Joins(Mutex<State>);

#[derive(Default)]
struct State {
    /// The join that runs, until it ends.
    running: Option<Joining>,
    /// Attempts cancelled before their join began, oldest first, whose
    /// join ends at once when it comes.
    cancelled: VecDeque<String>,
}

/// The join that runs on this device, until it accepted the computer.
struct Joining {
    attempt: String,
    /// A copy of the connection, which Cancel shuts.
    stream: Option<TcpStream>,
    cancelled: bool,
    accepted: bool,
}

/// The page `attempt` comes from, its id up to the last dash, as a page
/// names its attempts by a token of its own and a count.
fn page_of(attempt: &str) -> &str {
    attempt.rsplit_once('-').map_or(attempt, |(page, _)| page)
}

impl Joining {
    /// Ends the join while it has not accepted the computer. False when it
    /// accepted already, so it pairs as the computer let it.
    fn cancel(&mut self) -> bool {
        if self.accepted {
            return false;
        }
        self.cancelled = true;
        if let Some(stream) = &self.stream {
            let _ = stream.shutdown(Shutdown::Both);
        }
        true
    }
}

/// `attempt` when it names an attempt as the pages make them.
pub fn attempt_id(attempt: String) -> Result<String> {
    let fits = !attempt.is_empty()
        && attempt.len() <= PAIRING_ATTEMPT_ID_MAX_BYTES
        && attempt
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
    if fits {
        Ok(attempt)
    } else {
        Err(VaultimeError::Invalid("That is no pairing attempt.".into()))
    }
}

impl Joins {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs the join of `attempt` from its start to its end, one at a time,
    /// and frees its place after. One whose attempt was cancelled ends at
    /// once, and one of another page that runs is cancelled first.
    pub fn run<T>(&self, attempt: &str, work: impl FnOnce() -> Result<T>) -> Result<T> {
        {
            let mut state = self.state();
            if let Some(at) = state.cancelled.iter().position(|id| id == attempt) {
                state.cancelled.remove(at);
                return Err(VaultimeError::Invalid(CANCELLED.into()));
            }
            if let Some(join) = state.running.as_mut().filter(|join| !join.cancelled) {
                // The page that began it is gone, as when the window built
                // its page anew, so no Cancel comes for it.
                let left = page_of(&join.attempt) != page_of(attempt);
                if !left || !join.cancel() {
                    return Err(VaultimeError::Invalid(PAIRS_ALREADY.into()));
                }
            }
            state.running = Some(Joining {
                attempt: attempt.to_owned(),
                stream: None,
                cancelled: false,
                accepted: false,
            });
        }
        let result = work();
        let mut state = self.state();
        if state
            .running
            .as_ref()
            .is_some_and(|join| join.attempt == attempt)
        {
            state.running = None;
        }
        result
    }

    /// Ends the join of `attempt` while it has not accepted the computer,
    /// also one that has not begun yet. False when it accepted already, so
    /// it pairs as the computer let it.
    pub fn cancel(&self, attempt: &str) -> bool {
        let mut state = self.state();
        if let Some(join) = state
            .running
            .as_mut()
            .filter(|join| join.attempt == attempt)
        {
            return join.cancel();
        }
        if !state.cancelled.iter().any(|id| id == attempt) {
            if state.cancelled.len() >= PAIRING_CANCELLED_ATTEMPTS {
                state.cancelled.pop_front();
            }
            state.cancelled.push_back(attempt.to_owned());
        }
        true
    }

    /// Ends the join that runs while it has not accepted the computer, as
    /// Vaultime quits, which would wait for the computer's player.
    #[cfg(any(desktop, test))]
    pub fn cancel_running(&self) {
        if let Some(join) = &mut self.state().running {
            join.cancel();
        }
    }

    /// The join of `attempt` while it runs and was not cancelled.
    fn live<'a>(state: &'a mut State, attempt: &str) -> Result<&'a mut Joining> {
        state
            .running
            .as_mut()
            .filter(|join| join.attempt == attempt && !join.cancelled)
            .ok_or_else(|| VaultimeError::Invalid(CANCELLED.into()))
    }

    /// Keeps a copy of the connection of the join of `attempt`, unless it
    /// was cancelled.
    pub fn note_stream(&self, attempt: &str, stream: &wire::Timed) -> Result<()> {
        Self::live(&mut self.state(), attempt)?.stream = stream.try_clone().ok();
        Ok(())
    }

    /// Lets the join of `attempt` accept the computer, unless it was
    /// cancelled, after which Cancel no longer stops it.
    pub fn accept(&self, attempt: &str) -> Result<()> {
        Self::live(&mut self.state(), attempt)?.accepted = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cancelled<T: std::fmt::Debug>(result: Result<T>) -> bool {
        matches!(result, Err(VaultimeError::Invalid(said)) if said == CANCELLED)
    }

    #[test]
    fn cancel_before_join_ends_it() {
        let joins = Joins::default();
        assert!(joins.cancel("page-1"));
        let mut ran = false;
        assert!(cancelled(joins.run("page-1", || {
            ran = true;
            Ok(())
        })));
        assert!(!ran);
        // Spent, so the next attempt runs.
        assert!(joins.run("page-2", || Ok(())).is_ok());
    }

    #[test]
    fn cancel_ends_only_its_attempt() {
        let joins = Joins::default();
        let ran = joins.run("page-2", || {
            // A late cancel of an attempt that ended.
            assert!(joins.cancel("page-1"));
            joins.accept("page-2")
        });
        assert!(ran.is_ok());
    }

    #[test]
    fn cancel_after_accept_pairs() {
        let joins = Joins::default();
        let ran = joins.run("page-1", || {
            joins.accept("page-1")?;
            assert!(!joins.cancel("page-1"));
            Ok(())
        });
        assert!(ran.is_ok());
    }

    #[test]
    fn quit_ends_open_join() {
        let joins = Joins::default();
        let ran = joins.run("page-1", || {
            joins.cancel_running();
            joins.accept("page-1")
        });
        assert!(cancelled(ran));
        // One that accepted is written to its end.
        let ran = joins.run("page-2", || {
            joins.accept("page-2")?;
            joins.cancel_running();
            Joins::live(&mut joins.state(), "page-2").map(drop)
        });
        assert!(ran.is_ok());
        // None runs.
        joins.cancel_running();
    }

    #[test]
    fn cancelled_join_stops_and_frees() {
        let joins = Joins::default();
        let ran = joins.run("page-1", || {
            assert!(joins.cancel("page-1"));
            // The next attempt takes the place of the one ending.
            assert!(joins.run("page-2", || Ok(())).is_ok());
            joins.accept("page-1")
        });
        assert!(cancelled(ran));
    }

    #[test]
    fn second_join_waits_its_turn() {
        let joins = Joins::default();
        let ran = joins.run("page-1", || {
            let second = joins.run("page-2", || Ok(()));
            assert!(matches!(second, Err(VaultimeError::Invalid(said)) if said == PAIRS_ALREADY));
            // A PC calls itself a PC, a phone a device.
            assert!(PAIRS_ALREADY.starts_with(concat!("This ", device!(), " ")));
            Ok(())
        });
        assert!(ran.is_ok());
    }

    #[test]
    fn new_page_ends_old_join() {
        let joins = Joins::default();
        let ran = joins.run("old-1", || {
            // The window built its page anew while the join ran.
            assert!(joins.run("new-1", || Ok(())).is_ok());
            joins.accept("old-1")
        });
        assert!(cancelled(ran));
        // One that accepted pairs as the computer let it.
        let ran = joins.run("old-2", || {
            joins.accept("old-2")?;
            let second = joins.run("new-2", || Ok(()));
            assert!(matches!(second, Err(VaultimeError::Invalid(said)) if said == PAIRS_ALREADY));
            Ok(())
        });
        assert!(ran.is_ok());
    }

    #[test]
    fn keeps_newest_cancels() {
        let joins = Joins::default();
        for attempt in 0..=PAIRING_CANCELLED_ATTEMPTS {
            joins.cancel(&format!("page-{attempt}"));
        }
        assert!(joins.run("page-0", || Ok(())).is_ok());
        let last = format!("page-{PAIRING_CANCELLED_ATTEMPTS}");
        assert!(cancelled(joins.run(&last, || Ok(()))));
    }

    #[test]
    fn attempt_ids_checked() {
        assert!(attempt_id("3f9a0c-12".into()).is_ok());
        assert!(attempt_id(String::new()).is_err());
        assert!(attempt_id("page 1".into()).is_err());
        assert!(attempt_id("a".repeat(PAIRING_ATTEMPT_ID_MAX_BYTES + 1)).is_err());
    }
}
