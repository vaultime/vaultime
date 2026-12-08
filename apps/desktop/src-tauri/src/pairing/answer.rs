// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the host answers of the probes its paired guests send (`find`). A
//! probe that passes its tag is answered only from home, once by its nonce,
//! a pairing at one address once in `PAIRING_FIND_REPEAT_MS`, at most
//! `PAIRING_FIND_ANSWERS` times in `PAIRING_FIND_WINDOW_SECS` and only from
//! an address of the host's in a network at home, which its answer names.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::{Duration, Instant};

use super::find::{Answered, FindKey, MESSAGE_BYTES, Message, Nonce};
use crate::constants::{PAIRING_FIND_ANSWERS, PAIRING_FIND_REPEAT_MS, PAIRING_FIND_WINDOW_SECS};

/// Whether a device at `address` may be one at home: private, link-local
/// or this one itself, never one on the internet.
pub(super) fn from_home(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => {
            address.is_private() || address.is_link_local() || address.is_loopback()
        }
        IpAddr::V6(_) => false,
    }
}

/// What a probe that passed its tag gets.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Reply {
    /// The answer, and what it told the guest of `key`.
    Answer {
        key: FindKey,
        answered: Answered,
        message: Message,
    },
    /// Nothing, as the host would answer from no address of its at home, as
    /// when its address just changed.
    Moved,
}

/// What the host answered lately.
#[derive(Default)]
pub(super) struct Answers {
    /// When the answers counted now began, and how many there were.
    counted: Option<(Instant, u32)>,
    /// The nonces of the probes that passed their tag, with their epoch, so a
    /// probe heard again, as one an onlooker sends again, gets no second
    /// answer. Only paired devices make such probes, and a nonce goes once
    /// the host no longer hears in its epoch.
    seen: HashMap<Nonce, u64>,
    /// The pairings answered in the last `PAIRING_FIND_REPEAT_MS`, at which
    /// address and when.
    lately: Vec<(FindKey, IpAddr, Instant)>,
}

impl Answers {
    /// The reply to `data` from `source` at `now` on a port where `heard`
    /// come, none for anything but a new probe of one of them from home
    /// within the limits. `here` gives the address of this host's at home
    /// its answer would come from, and `listen_at` the port it takes
    /// connections on there.
    pub(super) fn reply(
        &mut self,
        heard: &[(FindKey, u64)],
        data: &[u8],
        source: SocketAddr,
        now: Instant,
        here: impl FnOnce(SocketAddr) -> Option<Ipv4Addr>,
        listen_at: impl FnOnce(Ipv4Addr) -> Option<u16>,
    ) -> Option<Reply> {
        if data.len() != MESSAGE_BYTES || !source.is_ipv4() || !from_home(source.ip()) {
            return None;
        }
        let (key, epoch, nonce) = heard.iter().find_map(|(key, epoch)| {
            key.read_probe(*epoch, data)
                .map(|nonce| (*key, *epoch, nonce))
        })?;
        // Noted before anything else, so no probe passes twice, not even
        // one held back for the limit or for a move.
        if self.seen.insert(nonce, epoch).is_some() {
            return None;
        }
        // One look sends to the host straight and by broadcast in rounds,
        // and takes one answer of the limit for each round.
        let repeat = Duration::from_millis(PAIRING_FIND_REPEAT_MS);
        self.lately
            .retain(|(_, _, answered)| now.duration_since(*answered) < repeat);
        if self
            .lately
            .iter()
            .any(|(answered, address, _)| *answered == key && *address == source.ip())
        {
            return None;
        }
        let window = Duration::from_secs(PAIRING_FIND_WINDOW_SECS);
        let (began, given) = self
            .counted
            .filter(|(began, _)| now.duration_since(*began) < window)
            .unwrap_or((now, 0));
        if given >= PAIRING_FIND_ANSWERS {
            return None;
        }
        let Some(address) = here(source) else {
            return Some(Reply::Moved);
        };
        let port = listen_at(address)?;
        let (answered, message) = key
            .answer(epoch, &nonce, SocketAddrV4::new(address, port))
            .ok()?;
        self.counted = Some((began, given + 1));
        self.lately.push((key, source.ip(), now));
        Some(Reply::Answer {
            key,
            answered,
            message,
        })
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::pairing::wire::KEY_BYTES;

    const EPOCH: u64 = 1_965_000;
    /// The port a test's host takes connections on.
    pub(in crate::pairing) const PORT: u16 = 51_234;

    /// The find key of a test's guest. Tests run side by side on loopback,
    /// so each one takes keys of its own, whose ports differ.
    pub(in crate::pairing) fn guest(byte: u8) -> FindKey {
        FindKey::new(&[1; KEY_BYTES], &[byte; KEY_BYTES])
    }

    fn at(address: &str) -> SocketAddr {
        address.parse().unwrap()
    }

    /// Replies of `answers` to a probe of `key` from `source` at `now`.
    fn reply(
        answers: &mut Answers,
        key: FindKey,
        source: SocketAddr,
        now: Instant,
    ) -> Option<Reply> {
        let (_, probe) = key.probe(EPOCH).unwrap();
        answers.reply(
            &[(key, EPOCH)],
            &probe,
            source,
            now,
            |_| Some(Ipv4Addr::LOCALHOST),
            |_| Some(PORT),
        )
    }

    #[test]
    fn a_host_answers_only_from_home_only_so_often_and_only_from_an_address_at_home() {
        let key = guest(2);
        let heard = [(key, EPOCH)];
        let mut answers = Answers::default();
        let now = Instant::now();
        let home = at("192.168.1.30:50000");
        for away in [
            "203.0.113.9:50000",
            "100.64.0.7:50000",
            "0.0.0.0:50000",
            "[fd00::1]:5",
        ] {
            assert_eq!(reply(&mut answers, key, at(away), now), None, "{away}");
        }
        let (_, probe) = key.probe(EPOCH).unwrap();
        let moved = answers.reply(&heard, &probe, home, now, |_| None, |_| Some(PORT));
        assert_eq!(moved, Some(Reply::Moved));
        for source in ["10.0.0.4:1", "169.254.3.4:1", "127.0.0.1:1"] {
            assert!(
                matches!(
                    reply(&mut answers, key, at(source), now),
                    Some(Reply::Answer { .. })
                ),
                "{source}"
            );
        }
        for device in 3..PAIRING_FIND_ANSWERS {
            let source = at(&format!("192.168.1.{}:50000", 40 + device));
            assert!(reply(&mut answers, key, source, now).is_some());
        }
        let window = Duration::from_secs(PAIRING_FIND_WINDOW_SECS);
        let almost = now + window.saturating_sub(Duration::from_millis(1));
        assert_eq!(reply(&mut answers, key, home, almost), None);
        assert!(reply(&mut answers, key, home, now + window).is_some());
    }

    #[test]
    fn a_probe_heard_again_gets_no_answer_however_late() {
        let key = guest(2);
        let heard = [(key, EPOCH)];
        let mut answers = Answers::default();
        let now = Instant::now();
        let home = at("192.168.1.30:50000");
        let (_, probe) = key.probe(EPOCH).unwrap();
        let answer = |answers: &mut Answers, at: Instant, here: Option<Ipv4Addr>| {
            answers.reply(&heard, &probe, home, at, |_| here, |_| Some(PORT))
        };
        // Held back once for a move, it never passes again.
        assert_eq!(answer(&mut answers, now, None), Some(Reply::Moved));
        // Long after one look's rounds, as an onlooker who caught it sends
        // it again.
        let later = now + Duration::from_secs(PAIRING_FIND_WINDOW_SECS * 2);
        assert_eq!(answer(&mut answers, later, Some(Ipv4Addr::LOCALHOST)), None);
        // A fresh probe of the guest then is answered.
        assert!(reply(&mut answers, key, home, later).is_some());
    }

    #[test]
    fn a_host_answers_one_round_of_a_look_once_and_the_next_round_again() {
        let (key, other) = (guest(2), guest(3));
        let mut answers = Answers::default();
        let now = Instant::now();
        let home = at("192.168.1.30:50000");
        assert!(reply(&mut answers, key, home, now).is_some());
        // The rest of the round, straight and by broadcast.
        for _ in 1..PAIRING_FIND_ANSWERS {
            assert_eq!(reply(&mut answers, key, home, now), None);
        }
        // Another pairing and another address are answered as before.
        assert!(reply(&mut answers, other, home, now).is_some());
        assert!(reply(&mut answers, key, at("192.168.1.31:50000"), now).is_some());
        let repeat = Duration::from_millis(PAIRING_FIND_REPEAT_MS);
        assert!(reply(&mut answers, key, home, now + repeat).is_some());
    }

    #[test]
    fn a_host_that_takes_no_connections_answers_nothing() {
        let key = guest(2);
        let (_, probe) = key.probe(EPOCH).unwrap();
        let mut answers = Answers::default();
        let reply = answers.reply(
            &[(key, EPOCH)],
            &probe,
            at("192.168.1.30:50000"),
            Instant::now(),
            |_| Some(Ipv4Addr::LOCALHOST),
            |_| None,
        );
        assert_eq!(reply, None);
    }
}
