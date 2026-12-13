// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Syncs that take turns: one at a time for each device, and one asked for
//! while another runs waits for it instead of being turned away.

use std::collections::HashSet;
use std::hash::Hash;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The devices whose turn it is now.
pub(super) struct Turns<K> {
    taken: Mutex<Option<HashSet<K>>>,
    freed: Condvar,
}

impl<K> Default for Turns<K> {
    fn default() -> Self {
        Self {
            taken: Mutex::new(None),
            freed: Condvar::new(),
        }
    }
}

impl<K: Eq + Hash + Clone> Turns<K> {
    /// The turn of `key` once the one before it ended, waiting at most
    /// `wait`, none when it did not end in that time.
    pub(super) fn take(self: &Arc<Self>, key: K, wait: Duration) -> Option<Turn<K>> {
        let deadline = Instant::now() + wait;
        let mut taken = self.taken.lock().unwrap_or_else(PoisonError::into_inner);
        while taken.get_or_insert_with(HashSet::new).contains(&key) {
            let left = deadline
                .checked_duration_since(Instant::now())
                .filter(|left| !left.is_zero())?;
            taken = self
                .freed
                .wait_timeout(taken, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        taken.get_or_insert_with(HashSet::new).insert(key.clone());
        Some(Turn {
            turns: Arc::clone(self),
            key,
        })
    }
}

/// A device's turn, which ends when it drops.
pub(super) struct Turn<K: Eq + Hash + Clone> {
    turns: Arc<Turns<K>>,
    key: K,
}

impl<K: Eq + Hash + Clone> Drop for Turn<K> {
    fn drop(&mut self) {
        if let Some(taken) = self
            .turns
            .taken
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
        {
            taken.remove(&self.key);
        }
        self.turns.freed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    const SOON: Duration = Duration::from_millis(50);

    #[test]
    fn turn_waits_then_gives_up() {
        // It waits for the turn before it of the same device, up to its wait.
        let turns: Arc<Turns<u8>> = Arc::default();
        let first = turns.take(1, Duration::ZERO).expect("nobody holds it");
        // Another device has its own turn.
        assert!(turns.take(2, Duration::ZERO).is_some());
        assert!(turns.take(1, SOON).is_none());

        let started = Instant::now();
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(SOON);
                drop(first);
            });
            assert!(turns.take(1, Duration::from_secs(10)).is_some());
        });
        assert!(started.elapsed() >= SOON);
    }
}
