// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Syncs that take turns: one at a time for each device, and one asked for
//! while another runs waits for it instead of being turned away.

use std::collections::HashSet;
use std::hash::Hash;
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The devices whose turn it is now.
pub(super) struct Turns<K> {
    taken: Mutex<Option<HashSet<K>>>,
    freed: Condvar,
}

impl<K: Eq + Hash + Clone> Turns<K> {
    pub(super) const fn new() -> Self {
        Self {
            taken: Mutex::new(None),
            freed: Condvar::new(),
        }
    }

    /// The turn of `key` once the one before it ended, waiting at most
    /// `wait`, none when it did not end in that time.
    pub(super) fn take(&'static self, key: K, wait: Duration) -> Option<Turn<K>> {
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
        Some(Turn { turns: self, key })
    }
}

/// A device's turn, which ends when it drops.
pub(super) struct Turn<K: Eq + Hash + Clone + 'static> {
    turns: &'static Turns<K>,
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
    fn a_turn_waits_for_the_one_before_it_and_gives_up_after_its_wait() {
        static TURNS: Turns<u8> = Turns::new();
        let first = TURNS.take(1, Duration::ZERO).expect("nobody holds it");
        // Another device has its own turn.
        assert!(TURNS.take(2, Duration::ZERO).is_some());
        assert!(TURNS.take(1, SOON).is_none());

        let started = Instant::now();
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(SOON);
                drop(first);
            });
            assert!(TURNS.take(1, Duration::from_secs(10)).is_some());
        });
        assert!(started.elapsed() >= SOON);
    }
}
