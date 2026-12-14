// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The host's side of finding: it hears its paired guests on the ports of
//! their pairings (`find`) and answers each with where it takes the
//! connection. A datagram that fails its tag costs two HMACs, the mask of
//! its time and its tag, for each pairing and epoch heard on its port and
//! each address it may have gone to, and nothing else: no read of the
//! credential store, no answer and no line in the log. Only a probe sent to
//! one of the host's addresses at home or the broadcast of its network
//! passes, and only one sent at most `PAIRING_PROBE_SKEW_SECS` before the
//! host began to hear, as its nonces live only as long, so one recorded more
//! than that before a restart gets no second answer. A probe that passes is
//! answered only from home, once by its nonce, a pairing at one address once
//! in `PAIRING_FIND_REPEAT_MS`, at most `PAIRING_FIND_ANSWERS` times in
//! `PAIRING_FIND_WINDOW_SECS` and only from an address of the host's in a
//! network at home, which its answer names.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::{Duration, Instant, SystemTime};

use log::{info, warn};
use mio::net::UdpSocket;
use mio::{Interest, Registry, Token};

use super::find::{Answered, FindKey, MESSAGE_BYTES, Message, Nonce, around, second_at};
use crate::constants::{
    PAIRING_FIND_ANSWERS, PAIRING_FIND_DATAGRAMS, PAIRING_FIND_REPEAT_MS, PAIRING_FIND_WINDOW_SECS,
    PAIRING_PROBE_SKEW_SECS,
};

/// The most a UDP datagram holds, so no read of one fails for its length.
pub(super) const DATAGRAM_BYTES: usize = 65_535;
/// Windows' code for a datagram whose time to live ran out.
const WSAENETRESET: i32 = 10_052;

/// Whether a read failed for one datagram only. Windows reports at the next
/// read an ICMP message about a datagram sent before: a closed port, or one
/// whose time to live ran out.
pub(super) fn passing(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::Interrupted | io::ErrorKind::ConnectionReset
    ) || (cfg!(windows) && error.raw_os_error() == Some(WSAENETRESET))
}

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

/// The pairings and epochs whose probes come to each port, for the pairings
/// of `keys` around `epoch`. Pairings whose ports meet share one.
pub(super) fn plan(keys: &[FindKey], epoch: u64) -> BTreeMap<u16, Vec<(FindKey, u64)>> {
    let mut plan: BTreeMap<u16, Vec<(FindKey, u64)>> = BTreeMap::new();
    for key in keys {
        for epoch in around(epoch) {
            let heard = plan.entry(key.port(epoch)).or_default();
            if !heard.contains(&(*key, epoch)) {
                heard.push((*key, epoch));
            }
        }
    }
    plan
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
    /// The second of Unix time the host began to hear at, before which it
    /// answers no probe, as it noted no nonce of one.
    since: u64,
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
    /// The answers of a host that began to hear at the second `since`.
    pub(super) fn since(since: u64) -> Self {
        Self {
            since,
            ..Self::default()
        }
    }

    /// The reply to `data` from `source` at `now` on a port where `heard`
    /// come, none for anything but a new probe of one of them from home,
    /// sent to one of the addresses `to`, within the limits. `here` gives the
    /// address of this host's at home its answer would come from, and
    /// `listen_at` the port it takes connections on there.
    #[expect(
        clippy::too_many_arguments,
        reason = "each says one thing of the datagram"
    )]
    pub(super) fn reply(
        &mut self,
        heard: &[(FindKey, u64)],
        data: &[u8],
        source: SocketAddr,
        to: &[Ipv4Addr],
        now: Instant,
        here: impl FnOnce(SocketAddr) -> Option<Ipv4Addr>,
        listen_at: impl FnOnce(Ipv4Addr) -> Option<u16>,
    ) -> Option<Reply> {
        if data.len() != MESSAGE_BYTES || !source.is_ipv4() || !from_home(source.ip()) {
            return None;
        }
        let (key, epoch, nonce) = heard.iter().find_map(|(key, epoch)| {
            to.iter()
                .find_map(|to| key.read_probe(*epoch, *to, data))
                .filter(|(_, sent)| *sent >= self.since)
                .map(|(nonce, _)| (*key, *epoch, nonce))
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

/// A port the host hears on, and the pairings and epochs whose probes come
/// there.
struct Heard {
    socket: UdpSocket,
    pairs: Vec<(FindKey, u64)>,
}

/// Where the host hears the guests that look for it.
pub struct Answerer {
    /// All addresses in the app, as Linux hands a broadcast only to a socket
    /// bound to all, loopback in a test.
    bind_to: Ipv4Addr,
    keys: Vec<FindKey>,
    epoch: Option<u64>,
    sockets: BTreeMap<u16, Heard>,
    /// Ports it could not hear on in this epoch, tried again in the next.
    skipped: BTreeSet<u16>,
    answers: Answers,
    buffer: Vec<u8>,
}

/// How hearing at a socket went.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Hearing {
    /// What it told guests, by pairing.
    pub answered: Vec<(FindKey, Answered)>,
    /// Whether it held an answer back as no address of its is at home where
    /// the answer would come from, so the addresses should be read again.
    pub moved: bool,
    /// Whether datagrams still wait there, which the next pass reads.
    pub more: bool,
}

#[cfg(test)]
thread_local! {
    /// The sockets a test thread bound ahead for the ports its hosts hear
    /// on, which they take in place of binding, so no test that runs beside
    /// it takes one of those ports between.
    pub(super) static RESERVED: std::cell::RefCell<BTreeMap<u16, std::net::UdpSocket>> =
        const { std::cell::RefCell::new(BTreeMap::new()) };
}

fn open(bind_to: Ipv4Addr, port: u16, registry: &Registry) -> io::Result<UdpSocket> {
    #[cfg(test)]
    let reserved = RESERVED.with_borrow_mut(|reserved| reserved.remove(&port));
    #[cfg(not(test))]
    let reserved = None;
    let socket = reserved.map_or_else(|| std::net::UdpSocket::bind((bind_to, port)), Ok)?;
    socket.set_nonblocking(true)?;
    let mut socket = UdpSocket::from_std(socket);
    registry.register(&mut socket, Token(usize::from(port)), Interest::READABLE)?;
    Ok(socket)
}

/// The first second a host that began to hear at `now` answers probes
/// of, as the clock of a guest may run `PAIRING_PROBE_SKEW_SECS` behind.
pub fn first_second(now: SystemTime) -> u64 {
    second_at(now).saturating_sub(PAIRING_PROBE_SKEW_SECS)
}

impl Answerer {
    /// Hears on `bind_to` from the second `since` of Unix time on, nothing
    /// until the first refresh.
    pub fn new(bind_to: Ipv4Addr, since: u64) -> Self {
        Self {
            bind_to,
            keys: Vec::new(),
            epoch: None,
            sockets: BTreeMap::new(),
            skipped: BTreeSet::new(),
            answers: Answers::since(since),
            buffer: vec![0; DATAGRAM_BYTES],
        }
    }

    /// Hears on the ports of the pairings of `keys` around `epoch`, each
    /// socket registered in `registry` with its port as its token. A port
    /// another program holds is skipped until the epoch changes, with one
    /// line in the log.
    pub fn refresh(&mut self, registry: &Registry, keys: &[FindKey], epoch: u64) {
        if self.epoch == Some(epoch) && self.keys == keys {
            return;
        }
        if self.epoch != Some(epoch) {
            self.skipped.clear();
            let heard_from = epoch.saturating_sub(1);
            self.answers.seen.retain(|_, seen| *seen >= heard_from);
        }
        self.epoch = Some(epoch);
        self.keys = keys.to_vec();
        let mut plan = plan(keys, epoch);
        self.sockets.retain(|port, heard| {
            if let Some(pairs) = plan.remove(port) {
                heard.pairs = pairs;
                return true;
            }
            let _ = registry.deregister(&mut heard.socket);
            false
        });
        for (port, pairs) in plan {
            if self.skipped.contains(&port) {
                continue;
            }
            match open(self.bind_to, port, registry) {
                Ok(socket) => {
                    self.sockets.insert(port, Heard { socket, pairs });
                }
                Err(error) => {
                    self.skipped.insert(port);
                    warn!(
                        "could not hear paired devices on port {port} until the ports change: {error}"
                    );
                }
            }
        }
    }

    /// Hears on no port.
    pub fn close(&mut self, registry: &Registry) {
        for heard in self.sockets.values_mut() {
            let _ = registry.deregister(&mut heard.socket);
        }
        self.sockets.clear();
        self.keys.clear();
        self.epoch = None;
    }

    /// The ports it hears on.
    #[cfg(test)]
    pub fn ports(&self) -> Vec<u16> {
        self.sockets.keys().copied().collect()
    }

    /// Answers up to `PAIRING_FIND_DATAGRAMS` of what waits at the socket of
    /// `token`, so a flood never keeps the listener from its other work. `to`
    /// are this host's addresses at home and the broadcasts of their
    /// networks, `here` gives the one of them an answer to a device would
    /// come from, `listen_at` the port it takes connections on there.
    pub fn hear(
        &mut self,
        registry: &Registry,
        token: Token,
        to: &[Ipv4Addr],
        here: impl Fn(SocketAddr) -> Option<Ipv4Addr>,
        mut listen_at: impl FnMut(Ipv4Addr) -> Option<u16>,
    ) -> Hearing {
        let mut hearing = Hearing::default();
        let Ok(heard_on) = u16::try_from(token.0) else {
            return hearing;
        };
        let Some(heard) = self.sockets.get_mut(&heard_on) else {
            return hearing;
        };
        let mut failed = false;
        hearing.more = true;
        for _ in 0..PAIRING_FIND_DATAGRAMS {
            let (length, source) = match heard.socket.recv_from(&mut self.buffer) {
                Ok(received) => received,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    hearing.more = false;
                    break;
                }
                Err(error) if passing(&error) => continue,
                Err(error) => {
                    warn!(
                        "stopped hearing paired devices on port {heard_on} until the ports change: {error}"
                    );
                    let _ = registry.deregister(&mut heard.socket);
                    failed = true;
                    hearing.more = false;
                    break;
                }
            };
            let reply = self.answers.reply(
                &heard.pairs,
                &self.buffer[..length],
                source,
                to,
                Instant::now(),
                &here,
                &mut listen_at,
            );
            match reply {
                Some(Reply::Answer {
                    key,
                    answered,
                    message,
                }) => match heard.socket.send_to(&message, source) {
                    Ok(_) => {
                        info!("told a paired device where this PC is");
                        hearing.answered.push((key, answered));
                    }
                    Err(error) => {
                        warn!("could not tell a paired device where this PC is: {error}");
                    }
                },
                Some(Reply::Moved) => hearing.moved = true,
                None => {}
            }
        }
        if failed {
            self.sockets.remove(&heard_on);
            self.skipped.insert(heard_on);
        }
        hearing
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::thread;

    use mio::{Events, Poll};

    use super::*;
    use crate::pairing::find::second_of_epoch;
    use crate::pairing::wire::KEY_BYTES;

    const EPOCH: u64 = 1_965_000;
    const LOOPBACK: Ipv4Addr = Ipv4Addr::LOCALHOST;
    /// The address of a test's host at home.
    const HOME: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 20);
    /// The port a test's host takes connections on.
    pub(in crate::pairing) const PORT: u16 = 51_234;
    /// How long a test waits for an answer it should not get.
    pub(in crate::pairing) const QUIET: Duration = Duration::from_millis(100);

    /// The first second of `epoch`, which a test's probe of it is sent at.
    pub(in crate::pairing) fn second_of(epoch: u64) -> u64 {
        second_of_epoch(epoch)
    }

    /// The find key of a test's guest. Tests run side by side on loopback,
    /// so each one takes keys of its own, whose ports differ.
    pub(in crate::pairing) fn guest(byte: u8) -> FindKey {
        FindKey::new(&[1; KEY_BYTES], &[byte; KEY_BYTES])
    }

    fn at(address: &str) -> SocketAddr {
        address.parse().unwrap()
    }

    /// Binds each port of `keys` around `epoch` and each of `also` on
    /// loopback and holds it for the hosts of this thread, unless another
    /// socket holds one now. Test runs of other checkouts may run beside
    /// this one with the same keys, so a test sends only to ports it holds.
    fn reserve(keys: &[FindKey], epoch: u64, also: &[u16]) -> bool {
        let mut ports: BTreeSet<u16> = plan(keys, epoch).into_keys().collect();
        ports.extend(also);
        let bound: Option<Vec<_>> = ports
            .into_iter()
            .map(|port| {
                std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, port))
                    .ok()
                    .map(|socket| (port, socket))
            })
            .collect();
        bound.is_some_and(|bound| {
            RESERVED.with_borrow_mut(|reserved| reserved.extend(bound));
            true
        })
    }

    /// An epoch whose ports of `keys` this thread holds from now on, until
    /// one of its hosts takes them.
    pub(in crate::pairing) fn free_epoch(keys: &[FindKey]) -> u64 {
        free_epoch_and(keys, |_| Vec::new())
    }

    /// The same, holding also the ports `also` names for the epoch, where
    /// a test's guest sends what no host should answer.
    pub(in crate::pairing) fn free_epoch_and(
        keys: &[FindKey],
        also: impl Fn(u64) -> Vec<u16>,
    ) -> u64 {
        (EPOCH..EPOCH + 1_000)
            .find(|&epoch| reserve(keys, epoch, &also(epoch)))
            .expect("a free epoch")
    }

    /// The ports this thread holds, for a host on another thread.
    pub(in crate::pairing) fn take_reserved() -> BTreeMap<u16, std::net::UdpSocket> {
        RESERVED.take()
    }

    /// Holds `ports`, which another thread reserved, for the hosts of this
    /// one.
    pub(in crate::pairing) fn hold_reserved(ports: BTreeMap<u16, std::net::UdpSocket>) {
        RESERVED.with_borrow_mut(|reserved| reserved.extend(ports));
    }

    /// A test's host on loopback, which answers when told to.
    pub(in crate::pairing) struct Host {
        pub poll: Poll,
        pub answerer: Answerer,
        /// The addresses it was asked to take connections at.
        pub bound: Vec<Ipv4Addr>,
    }

    impl Host {
        /// A host that began to hear in the epoch before `epoch`, so it
        /// hears probes of every epoch it may.
        pub fn new(keys: &[FindKey], epoch: u64) -> Self {
            Self::since(keys, epoch, second_of(epoch - 1))
        }

        /// A host that began to hear at the second `since`.
        pub fn since(keys: &[FindKey], epoch: u64, since: u64) -> Self {
            let poll = Poll::new().unwrap();
            let mut answerer = Answerer::new(Ipv4Addr::LOCALHOST, since);
            answerer.refresh(poll.registry(), keys, epoch);
            Self {
                poll,
                answerer,
                bound: Vec::new(),
            }
        }

        /// The same host as one started again on its ports at the second
        /// `since` for `keys`, which forgot what it answered. It keeps the
        /// sockets it holds, so no other test takes a port between.
        pub fn restart(&mut self, keys: &[FindKey], since: u64) {
            let epoch = self.answerer.epoch.expect("a host that hears");
            self.answerer.refresh(self.poll.registry(), keys, epoch);
            self.answerer.answers = Answers::since(since);
            self.bound.clear();
        }

        /// Answers what reached it, which a test sent before.
        pub fn answer(&mut self) -> Hearing {
            let mut events = Events::with_capacity(8);
            self.poll.poll(&mut events, Some(QUIET)).unwrap();
            let mut all = Hearing::default();
            for event in &events {
                let hearing = self.answerer.hear(
                    self.poll.registry(),
                    event.token(),
                    &[Ipv4Addr::LOCALHOST],
                    |_| Some(Ipv4Addr::LOCALHOST),
                    |address| {
                        self.bound.push(address);
                        Some(PORT)
                    },
                );
                all.answered.extend(hearing.answered);
                all.moved |= hearing.moved;
                all.more |= hearing.more;
            }
            all
        }
    }

    /// A device's socket on loopback, which sent `probes` to `ports`. It
    /// takes a port below those pairing uses, as one the system picks may lie
    /// among them, where another test's probe would reach it.
    pub(in crate::pairing) fn send(probes: &[(u16, Message)]) -> std::net::UdpSocket {
        let device = (1..crate::constants::PAIRING_DYNAMIC_PORT_LOWEST)
            .rev()
            .find_map(|port| std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, port)).ok())
            .expect("a free port below the pairing ports");
        for (port, probe) in probes {
            device.send_to(probe, (Ipv4Addr::LOCALHOST, *port)).unwrap();
        }
        device
    }

    /// What `device` hears within `wait`.
    pub(in crate::pairing) fn heard(device: &std::net::UdpSocket, wait: Duration) -> Vec<Vec<u8>> {
        let until = Instant::now() + wait;
        let mut heard = Vec::new();
        let mut buffer = [0; MESSAGE_BYTES + 1];
        while let Some(left) = until
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
        {
            device.set_read_timeout(Some(left)).unwrap();
            match device.recv_from(&mut buffer) {
                Ok((length, _)) => heard.push(buffer[..length].to_vec()),
                // Windows reports each probe that went to a closed port.
                Err(error) if error.kind() == io::ErrorKind::ConnectionReset => {}
                Err(_) => break,
            }
        }
        heard
    }

    #[test]
    fn answers_guest_probe_with_address() {
        // The address is where the host takes connections.
        let key = guest(2);
        let epoch = free_epoch(&[key]);
        let mut host = Host::new(&[key], epoch);
        let (nonce, probe) = key.probe(second_of(epoch), Ipv4Addr::LOCALHOST).unwrap();
        let device = send(&[(key.port(epoch), probe)]);
        let hearing = host.answer();
        let answers = heard(&device, QUIET);
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].len(), MESSAGE_BYTES);
        let read = key.read_answer(epoch, &nonce, Ipv4Addr::LOCALHOST, &answers[0]);
        assert_eq!(
            read.map(|answered| answered.at),
            Some(SocketAddrV4::new(Ipv4Addr::LOCALHOST, PORT))
        );
        assert_eq!(hearing.answered, [(key, read.unwrap())]);
        assert_eq!(host.bound, [Ipv4Addr::LOCALHOST]);
    }

    #[test]
    fn stranger_gets_and_binds_nothing() {
        // A stranger sends another pairing's probe, random noise and zeros.
        let key = guest(3);
        let epoch = free_epoch(&[key]);
        let mut host = Host::new(&[key], epoch);
        let mut noise = [0; MESSAGE_BYTES];
        getrandom::fill(&mut noise).unwrap();
        let device = send(&[
            (
                key.port(epoch),
                guest(4).probe(second_of(epoch), LOOPBACK).unwrap().1,
            ),
            (key.port(epoch), noise),
            (key.port(epoch), [0; MESSAGE_BYTES]),
        ]);
        assert_eq!(host.answer(), Hearing::default());
        assert!(heard(&device, QUIET).is_empty());
        assert!(host.bound.is_empty());
    }

    #[test]
    fn answers_looks_one_epoch_off() {
        let key = guest(20);
        let epoch = free_epoch_and(&[key], |epoch| {
            vec![key.port(epoch - 2), key.port(epoch + 2)]
        });
        let mut host = Host::new(&[key], epoch);
        for (off, answered) in [
            (epoch - 2, 0),
            (epoch - 1, 1),
            (epoch, 1),
            (epoch + 1, 1),
            (epoch + 2, 0),
        ] {
            // Started anew each time, as a host answers a look from one
            // address only once in a while.
            host.restart(&[key], second_of(epoch - 1));
            // A guest sends in its own epoch alone.
            let probe = key.probe(second_of(off), LOOPBACK).unwrap().1;
            let device = send(&[(key.port(off), probe)]);
            host.answer();
            assert_eq!(heard(&device, QUIET).len(), answered, "a guest in {off}");
        }
    }

    #[test]
    fn shared_socket_tells_pairings_apart() {
        // Two pairings whose ports meet in one epoch share one socket.
        let (first, second, epoch) = (EPOCH..EPOCH + 1_000)
            .find_map(|epoch| {
                let mut ports = HashMap::new();
                (100..=u8::MAX).find_map(|byte| {
                    let key = guest(byte);
                    let met = *ports.entry(key.port(epoch)).or_insert(key);
                    (met != key && reserve(&[met, key], epoch, &[])).then_some((met, key, epoch))
                })
            })
            .unwrap();
        let mut host = Host::new(&[first, second], epoch);
        assert_eq!(
            host.answerer.ports().len(),
            plan(&[first, second], epoch).len()
        );
        assert_eq!(host.answerer.sockets[&first.port(epoch)].pairs.len(), 2);
        for (key, other) in [(first, second), (second, first)] {
            let (nonce, probe) = key.probe(second_of(epoch), LOOPBACK).unwrap();
            let device = send(&[(key.port(epoch), probe)]);
            host.answer();
            let answers = heard(&device, QUIET);
            let from = Ipv4Addr::LOCALHOST;
            assert!(key.read_answer(epoch, &nonce, from, &answers[0]).is_some());
            assert!(
                other
                    .read_answer(epoch, &nonce, from, &answers[0])
                    .is_none()
            );
        }
    }

    #[test]
    fn removed_guest_heard_no_more() {
        let (kept, removed) = (guest(30), guest(31));
        let epoch = free_epoch(&[kept, removed]);
        let mut host = Host::new(&[kept, removed], epoch);
        host.answerer.refresh(host.poll.registry(), &[kept], epoch);
        assert_eq!(
            host.answerer.ports(),
            plan(&[kept], epoch).keys().copied().collect::<Vec<_>>()
        );
        // Nor does a probe of it that reaches a port it still hears on.
        let probe = removed.probe(second_of(epoch), LOOPBACK).unwrap().1;
        let probes: Vec<_> = host
            .answerer
            .ports()
            .into_iter()
            .map(|port| (port, probe))
            .collect();
        let device = send(&probes);
        host.answer();
        assert!(heard(&device, QUIET).is_empty());
    }

    #[test]
    fn held_port_skipped_this_epoch() {
        // Another program holds the port a pairing would hear on.
        let (key, other) = (guest(40), guest(41));
        let epoch = free_epoch(&[key, other]);
        let taken = key.port(epoch);
        let holder = RESERVED.with_borrow_mut(|reserved| reserved.remove(&taken).unwrap());
        let mut host = Host::new(&[key], epoch);
        assert!(!host.answerer.ports().contains(&taken));
        // The other program lets go of it, for this host alone.
        hold_reserved(BTreeMap::from([(taken, holder)]));
        // Not tried again in the same epoch, so it logs once.
        host.answerer
            .refresh(host.poll.registry(), &[key, other], epoch);
        assert!(!host.answerer.ports().contains(&taken));
        // The next epoch still hears there, as the epoch before it.
        host.answerer
            .refresh(host.poll.registry(), &[key, other], epoch + 1);
        assert!(host.answerer.ports().contains(&taken));
    }

    #[test]
    fn flood_is_read_in_parts() {
        // Reading in parts lets the listener get to its other work.
        let key = guest(42);
        let epoch = free_epoch(&[key]);
        let mut host = Host::new(&[key], epoch);
        let noise = vec![(key.port(epoch), [7; MESSAGE_BYTES]); PAIRING_FIND_DATAGRAMS * 2 - 1];
        let _device = send(&noise);
        thread::sleep(QUIET);
        let token = Token(usize::from(key.port(epoch)));
        let registry = host.poll.registry();
        let first = host.answerer.hear(registry, token, &[], |_| None, |_| None);
        assert!(first.more);
        let rest = host.answerer.hear(registry, token, &[], |_| None, |_| None);
        assert!(!rest.more);
    }

    /// Replies of `answers` to a probe of `key` from `source` at `now`.
    fn reply(
        answers: &mut Answers,
        key: FindKey,
        source: SocketAddr,
        now: Instant,
    ) -> Option<Reply> {
        let (_, probe) = key.probe(second_of(EPOCH), HOME).unwrap();
        answers.reply(
            &[(key, EPOCH)],
            &probe,
            source,
            &[HOME],
            now,
            |_| Some(Ipv4Addr::LOCALHOST),
            |_| Some(PORT),
        )
    }

    #[test]
    fn answers_home_probes_within_limit() {
        // The host answers only from an address at home, so many times a window.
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
        let (_, probe) = key.probe(second_of(EPOCH), HOME).unwrap();
        let moved = answers.reply(&heard, &probe, home, &[HOME], now, |_| None, |_| Some(PORT));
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
    fn probe_heard_again_never_answered() {
        let key = guest(2);
        let heard = [(key, EPOCH)];
        let mut answers = Answers::default();
        let now = Instant::now();
        let home = at("192.168.1.30:50000");
        let (_, probe) = key.probe(second_of(EPOCH), HOME).unwrap();
        let answer = |answers: &mut Answers, at: Instant, here: Option<Ipv4Addr>| {
            answers.reply(&heard, &probe, home, &[HOME], at, |_| here, |_| Some(PORT))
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
    fn ignores_probe_before_start() {
        let key = guest(2);
        let heard = [(key, EPOCH)];
        let home = at("192.168.1.30:50000");
        let started = second_of(EPOCH) + 100;
        let reply = |answers: &mut Answers, probe: &Message| {
            answers.reply(
                &heard,
                probe,
                home,
                &[HOME],
                Instant::now(),
                |_| Some(Ipv4Addr::LOCALHOST),
                |_| Some(PORT),
            )
        };
        // Answered before the host started again, then sent again by one
        // who recorded it, in the same epoch.
        let (_, recorded) = key.probe(started - 1, HOME).unwrap();
        assert!(reply(&mut Answers::since(started - 60), &recorded).is_some());
        let mut again = Answers::since(started);
        assert_eq!(reply(&mut again, &recorded), None);
        // A probe the guest sends now gets its answer.
        let (_, fresh) = key.probe(started, HOME).unwrap();
        assert!(matches!(
            reply(&mut again, &fresh),
            Some(Reply::Answer { .. })
        ));
    }

    #[test]
    fn answers_clock_slightly_behind() {
        let key = guest(44);
        let heard = [(key, EPOCH)];
        let home = at("192.168.1.30:50000");
        let started = second_of(EPOCH) + PAIRING_PROBE_SKEW_SECS + 100;
        let mut answers = Answers::since(first_second(
            std::time::UNIX_EPOCH + Duration::from_secs(started),
        ));
        let mut reply = |sent: u64| {
            let (_, probe) = key.probe(sent, HOME).unwrap();
            answers.reply(
                &heard,
                &probe,
                home,
                &[HOME],
                Instant::now(),
                |_| Some(Ipv4Addr::LOCALHOST),
                |_| Some(PORT),
            )
        };
        // A minute behind still counts, past the allowance it does not.
        assert!(reply(started - 60).is_some());
        assert_eq!(reply(started - PAIRING_PROBE_SKEW_SECS - 1), None);
    }

    #[test]
    fn restart_skips_heard_probe() {
        let key = guest(43);
        let epoch = free_epoch(&[key]);
        let sent = second_of(epoch) + 30;
        let (nonce, probe) = key.probe(sent, LOOPBACK).unwrap();
        let mut host = Host::since(&[key], epoch, sent - 10);
        let device = send(&[(key.port(epoch), probe)]);
        host.answer();
        assert_eq!(heard(&device, QUIET).len(), 1);
        // As after a restart, which forgot the nonces it answered.
        host.restart(&[key], sent + 1);
        let device = send(&[(key.port(epoch), probe)]);
        assert_eq!(host.answer(), Hearing::default());
        assert!(heard(&device, QUIET).is_empty());
        let (nonce_now, now) = key.probe(sent + 1, LOOPBACK).unwrap();
        let device = send(&[(key.port(epoch), now)]);
        host.answer();
        let answers = heard(&device, QUIET);
        assert_ne!(nonce, nonce_now);
        assert!(
            key.read_answer(epoch, &nonce_now, LOOPBACK, &answers[0])
                .is_some()
        );
    }

    #[test]
    fn answers_each_look_round_once() {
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
    fn closed_host_answers_nothing() {
        // The host takes no connections at any address.
        let key = guest(2);
        let (_, probe) = key.probe(second_of(EPOCH), HOME).unwrap();
        let mut answers = Answers::default();
        let reply = answers.reply(
            &[(key, EPOCH)],
            &probe,
            at("192.168.1.30:50000"),
            &[HOME],
            Instant::now(),
            |_| Some(Ipv4Addr::LOCALHOST),
            |_| None,
        );
        assert_eq!(reply, None);
    }

    #[test]
    fn probe_to_old_address_unanswered() {
        let key = guest(2);
        let heard = [(key, EPOCH)];
        let mut answers = Answers::default();
        let now = Instant::now();
        let here = [HOME, Ipv4Addr::new(192, 168, 1, 255)];
        let reply = |answers: &mut Answers, to: Ipv4Addr, source: &str| {
            let (_, probe) = key.probe(second_of(EPOCH), to).unwrap();
            answers.reply(
                &heard,
                &probe,
                at(source),
                &here,
                now,
                |_| Some(HOME),
                |_| Some(PORT),
            )
        };
        // The device that holds the host's old address now sends it on.
        let old = Ipv4Addr::new(192, 168, 1, 7);
        assert_eq!(reply(&mut answers, old, "192.168.1.7:50000"), None);
        // Sent to where the host is now, straight or by broadcast, it passes.
        for (to, source) in [(here[0], "192.168.1.30:1"), (here[1], "192.168.1.31:1")] {
            let answered = reply(&mut answers, to, source);
            assert!(matches!(answered, Some(Reply::Answer { .. })), "{to}");
        }
    }
}
