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
