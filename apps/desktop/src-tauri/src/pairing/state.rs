// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the pairing of one app holds while it runs: the code it has open,
//! the answers its listener gave, the turns of its syncs as a guest and as
//! a host, the places of the connections it serves and the socket of a code
//! just opened. The app builds one with its `Local`, and each test its own,
//! so no test waits for a turn or a code, spends a ticket or takes a place
//! of another.

use std::net::{IpAddr, TcpListener};
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, Mutex};
#[cfg(test)]
use std::{net::SocketAddrV4, sync::PoisonError, sync::mpsc};

use super::joins::Joins;
use super::pair::Codes;
use super::tickets::Tickets;
use super::turns::Turns;
use super::wire::Key;

#[derive(Default)]
pub struct Pairing {
    /// The code this device has open as a host, and how it is going.
    pub codes: Codes,
    /// The answers the listener gave, which let one sync in each.
    pub(super) tickets: Tickets,
    /// The hosts this device syncs with now, by id.
    pub(super) with_hosts: Arc<Turns<String>>,
    /// The guests syncing here now, by key.
    pub(super) of_guests: Arc<Turns<Key>>,
    /// The sender of each connection in its handshake.
    pub(super) handshakes: Arc<Mutex<Vec<IpAddr>>>,
    /// The syncs this host serves now.
    pub(super) syncs: Arc<AtomicUsize>,
    /// The socket of a code just opened, until the listener takes it over.
    pub(super) code: Mutex<Option<TcpListener>>,
    /// Whether the listener runs.
    pub(super) listening: AtomicBool,
    /// The joins of this device as a guest.
    pub joins: Joins,
    /// Where a test hears of the steps this pairing reaches.
    #[cfg(test)]
    steps: Mutex<Option<mpsc::Sender<Step>>>,
    /// Where the listener takes connections now, and every place it took
    /// any, for a test to check that it held a port and let go of it
    /// without binding the port.
    #[cfg(test)]
    bound: Mutex<(Vec<SocketAddrV4>, Vec<SocketAddrV4>)>,
}

/// A step a test holds a device back at, which it waits for the device to
/// reach before it checks what the device does there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    /// A guest reads its database before it dials.
    ReadsBeforeDial,
    /// A host asks for the turn of a guest's sync.
    AsksForTurn,
    /// A host got the turn of a guest's sync.
    TookTurn,
}

impl Pairing {
    /// Tells a test that watches that this pairing reached `step`.
    #[cfg_attr(
        not(test),
        expect(clippy::unused_self, reason = "a test hook, empty in the app")
    )]
    pub(super) fn reached(&self, step: Step) {
        #[cfg(test)]
        if let Some(sent) = self
            .steps
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            let _ = sent.send(step);
        }
        #[cfg(not(test))]
        let _ = step;
    }

    /// The steps this pairing reaches from now on.
    #[cfg(test)]
    pub(super) fn watch(&self) -> mpsc::Receiver<Step> {
        let (sent, steps) = mpsc::channel();
        *self.steps.lock().unwrap_or_else(PoisonError::into_inner) = Some(sent);
        steps
    }

    /// Notes where the listener takes connections now.
    #[cfg(test)]
    pub(super) fn note_bound(&self, at: impl IntoIterator<Item = SocketAddrV4>) {
        let mut bound = self.bound.lock().unwrap_or_else(PoisonError::into_inner);
        bound.0 = at.into_iter().collect();
        let new: Vec<SocketAddrV4> = bound
            .0
            .iter()
            .filter(|at| !bound.1.contains(at))
            .copied()
            .collect();
        bound.1.extend(new);
    }

    /// Whether the listener takes connections at `at` now.
    #[cfg(test)]
    pub(super) fn binds(&self, at: SocketAddrV4) -> bool {
        self.bound
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .0
            .contains(&at)
    }

    /// Whether the listener took connections at `at` at some point, also
    /// for less time than a test's check takes to come by.
    #[cfg(test)]
    pub(super) fn held(&self, at: SocketAddrV4) -> bool {
        self.bound
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .1
            .contains(&at)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn pairings_keep_their_turns_apart() {
        let (one, other) = (Pairing::default(), Pairing::default());
        let _syncing = one.with_hosts.take("host".into(), Duration::ZERO);
        assert!(
            other
                .with_hosts
                .take("host".into(), Duration::ZERO)
                .is_some()
        );
        assert!(one.with_hosts.take("host".into(), Duration::ZERO).is_none());
    }
}
