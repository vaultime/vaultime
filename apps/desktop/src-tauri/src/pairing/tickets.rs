// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The answers the host gave lately, each the ticket of one sync: the
//! connection whose guest opens it with the answer's gate (`find`) at the
//! address and port the answer named, within `PAIRING_ANSWERED_SECS`. The
//! host checks the gate before it reads anything else, its key included,
//! and takes connections at an address only while a ticket there is good
//! or a code names it. The limits on answers keep the tickets few.

use std::net::{SocketAddr, SocketAddrV4};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use super::find::{Answered, FindKey, Gate, gate_nonce};
use super::wire::Key;

/// An answer the host gave, and to whom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub key: FindKey,
    /// The static key of the guest it answered, the only one whose
    /// handshake goes on.
    pub guest: Key,
    pub answered: Answered,
    until: Instant,
}

/// The tickets no connection took yet.
pub struct Tickets(Mutex<Vec<Ticket>>);

/// The tickets of this host.
pub static TICKETS: Tickets = Tickets::new();

impl Tickets {
    const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    /// The tickets still good at `now`.
    fn live(&self, now: Instant) -> MutexGuard<'_, Vec<Ticket>> {
        let mut tickets = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        tickets.retain(|ticket| now < ticket.until);
        tickets
    }

    /// Notes that the host answered the guest `guest` of the pairing `key`
    /// with `answered`, which lets that guest in until `until`.
    pub fn give(&self, key: FindKey, guest: Key, answered: Answered, until: Instant) {
        self.live(Instant::now()).push(Ticket {
            key,
            guest,
            answered,
            until,
        });
    }

    /// Where the tickets still good at `now` let a guest in.
    pub fn pending(&self, now: Instant) -> Vec<SocketAddrV4> {
        self.live(now)
            .iter()
            .map(|ticket| ticket.answered.at)
            .collect()
    }

    /// Takes the ticket `gate` opens for a connection that came to `to` at
    /// `now`, so no other connection gets in with it. A gate with the
    /// nonce of a ticket but a wrong tag leaves the ticket, so someone who
    /// heard the answer cannot spend it before its guest.
    pub fn take(&self, gate: &Gate, to: SocketAddr, now: Instant) -> Option<Ticket> {
        let nonce = gate_nonce(gate);
        let mut tickets = self.live(now);
        let place = tickets.iter().position(|ticket| {
            ticket.answered.answer == nonce
                && SocketAddr::V4(ticket.answered.at) == to
                && ticket.key.opens(&ticket.answered, gate)
        })?;
        Some(tickets.swap_remove(place))
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;
    use std::time::Duration;

    use super::*;
    use crate::constants::PAIRING_ANSWERED_SECS;

    const LIFE: Duration = Duration::from_secs(PAIRING_ANSWERED_SECS);

    const AT: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(192, 168, 1, 20), 51_234);
    const GUEST: Key = [2; 32];

    fn answered(nonce: u8) -> Answered {
        Answered {
            epoch: 1_965_000,
            probe: [0; 16],
            answer: [nonce; 16],
            at: AT,
        }
    }

    #[test]
    fn a_ticket_lets_one_connection_in_where_its_answer_said_and_only_for_a_while() {
        let tickets = Tickets::new();
        let key = FindKey::new(&[1; 32], &GUEST);
        let now = Instant::now();
        tickets.give(key, GUEST, answered(1), now + LIFE);
        assert_eq!(tickets.pending(now), [AT]);
        let gate = key.gate(&answered(1));
        let to = SocketAddr::V4(AT);
        // Elsewhere, with the gate of another pairing or another answer, or
        // a tag made up for the nonce someone heard, it lets nothing in.
        let elsewhere = SocketAddr::from((Ipv4Addr::new(192, 168, 1, 21), AT.port()));
        assert_eq!(tickets.take(&gate, elsewhere, now), None);
        let other = FindKey::new(&[1; 32], &[3; 32]);
        assert_eq!(tickets.take(&other.gate(&answered(1)), to, now), None);
        assert_eq!(tickets.take(&key.gate(&answered(2)), to, now), None);
        let mut made_up = gate;
        made_up[gate.len() - 1] ^= 1;
        assert_eq!(tickets.take(&made_up, to, now), None);
        // Its own gate lets its guest in once.
        let taken = tickets.take(&gate, to, now).unwrap();
        assert_eq!((taken.key, taken.guest), (key, GUEST));
        assert_eq!(tickets.take(&gate, to, now), None);
        assert!(tickets.pending(now).is_empty());
        // A ticket no connection took runs out.
        tickets.give(key, GUEST, answered(1), now + LIFE);
        assert_eq!(tickets.take(&gate, to, now + LIFE), None);
        assert!(tickets.pending(now).is_empty());
        let almost = (now + LIFE).checked_sub(Duration::from_millis(1)).unwrap();
        tickets.give(key, GUEST, answered(1), now + LIFE);
        assert!(tickets.take(&gate, to, almost).is_some());
    }
}
