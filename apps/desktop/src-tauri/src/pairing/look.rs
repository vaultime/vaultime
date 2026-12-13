// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The guest's side of finding (`find`): before a sync it looks for its
//! host, only in a network at home where the two met before, and only from
//! its address there, which a VPN that takes the network's traffic leaves
//! it none of. In each round it sends a probe straight to every address the
//! host had, through the router where one lies in another range, then one
//! by broadcast, as a firewall on the guest relates an answer only to what
//! went out straight.
//! It sends in its own epoch alone, so looks in different epochs share no
//! port, and it trusts an answer only for where to dial.

use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant, SystemTime};

use log::warn;
use mio::net::UdpSocket;
use mio::{Events, Interest, Poll, Registry, Token};

use super::answer::{DATAGRAM_BYTES, from_home, passing};
use super::find::{
    Answered, FindKey, Nonce, bind_dynamic, epoch_at, epoch_of, second_at, second_of_epoch,
};
use super::net::{DISCARD_PORT, HomeNet, source_toward};
use super::pins::KnownNet;
use crate::constants::{
    PAIRING_EVENTS, PAIRING_FIND_DATAGRAMS, PAIRING_FIND_PROBES, PAIRING_FIND_REPEAT_MS,
    PAIRING_FIND_WAIT_MS,
};

/// How long Windows' firewall lets unicast answers to a broadcast in.
const WINDOWS_ANSWERS_MS: u64 = 3_000;
// A guest on Windows hears every answer that comes while it waits.
const _: () = assert!(PAIRING_FIND_WAIT_MS < WINDOWS_ANSWERS_MS);
// Each round of a look may take an answer.
const _: () = assert!(PAIRING_FIND_REPEAT_MS < PAIRING_FIND_WAIT_MS / PAIRING_FIND_PROBES as u64);

/// Where a look found the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    /// The answer, whose address and port the guest dials.
    pub answered: Answered,
    /// The network at home it was found from.
    pub net: HomeNet,
}

/// What a look came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Looked {
    Found(Found),
    /// This device is in no network at home now.
    NoHome,
    /// It is in none where it met the host.
    NotKnown,
    /// Its routes lead out of the network it met the host in, as through
    /// a VPN that takes all traffic.
    Elsewhere,
    /// No answer came.
    NoAnswer,
}

/// How a test's guest finds its host, as a test never broadcasts in the
/// network it runs in.
#[cfg(test)]
#[derive(Clone, Copy, Debug)]
pub(super) enum TestFind {
    /// The host answered at this address, for a test about something else.
    At(std::net::SocketAddrV4),
    /// The guest probes on loopback in this epoch and waits this long.
    Probe(u64, Duration),
}

#[cfg(test)]
thread_local! {
    /// How a test's guest finds its host, none finding nothing.
    pub(super) static TEST_FIND: std::cell::Cell<Option<TestFind>> = const { std::cell::Cell::new(None) };
}

/// Loopback as a network at home, for tests.
#[cfg(test)]
pub(super) const LOOPBACK: HomeNet = HomeNet {
    address: Ipv4Addr::LOCALHOST,
    prefix: 8,
    router: None,
};

/// The answer a test's host gives at `at` when the test is about
/// something else (`TestFind::At`).
#[cfg(test)]
pub(super) fn test_answered(at: std::net::SocketAddrV4) -> Answered {
    Answered {
        epoch: 1_965_000,
        probe: [0; 16],
        answer: [1; 16],
        at,
    }
}

/// A probe's way: the address it goes from and the one it goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Route {
    net: HomeNet,
    to: Ipv4Addr,
}

/// Looks for the host of the pairing `key` that had `hosts`, from those of
/// the networks at home `current` this device is in that match one of the
/// `known` networks of the pairing.
pub fn look(key: &FindKey, hosts: &[Ipv4Addr], known: &[KnownNet], current: &[HomeNet]) -> Looked {
    #[cfg(test)]
    if let Some(test) = TEST_FIND.get() {
        return match test {
            TestFind::At(at) => Looked::Found(Found {
                answered: test_answered(at),
                net: LOOPBACK,
            }),
            TestFind::Probe(epoch, wait) => {
                let route = Route {
                    net: LOOPBACK,
                    to: Ipv4Addr::LOCALHOST,
                };
                probe(key, &[route], epoch, wait).map_or(Looked::NoAnswer, Looked::Found)
            }
        };
    }
    let routes = match ways(hosts, known, current, |to| {
        source_toward(SocketAddr::from((to, DISCARD_PORT)))
    }) {
        Ok(routes) => routes,
        Err(looked) => return looked,
    };
    // A test never sends into the network it runs in.
    if cfg!(test) {
        return Looked::NoAnswer;
    }
    probe(
        key,
        &routes,
        epoch_at(SystemTime::now()),
        Duration::from_millis(PAIRING_FIND_WAIT_MS),
    )
    .map_or(Looked::NoAnswer, Looked::Found)
}

/// The probes of one round, or why there are none: no network at home in
/// `current`, none of them `known`, or no route that stays in one.
fn ways(
    hosts: &[Ipv4Addr],
    known: &[KnownNet],
    current: &[HomeNet],
    toward: impl Fn(Ipv4Addr) -> Option<Ipv4Addr>,
) -> Result<Vec<Route>, Looked> {
    if current.is_empty() {
        return Err(Looked::NoHome);
    }
    let known_here: Vec<HomeNet> = current
        .iter()
        .filter(|net| known.iter().any(|known| known.matches(net)))
        .copied()
        .collect();
    if known_here.is_empty() {
        return Err(Looked::NotKnown);
    }
    let routes = routes(&known_here, hosts, toward);
    if routes.is_empty() {
        return Err(Looked::Elsewhere);
    }
    Ok(routes)
}

/// The probes of one round from the networks `known_here`: one straight to
/// each of `hosts` at home, then the broadcast of each network, those whose
/// route by `toward`, which gives the address that sends toward another,
/// leaves from the network's own address. The host's addresses go
/// whichever network they lie in, as a router may join two at home.
fn routes(
    known_here: &[HomeNet],
    hosts: &[Ipv4Addr],
    toward: impl Fn(Ipv4Addr) -> Option<Ipv4Addr>,
) -> Vec<Route> {
    let mut straight = Vec::new();
    let mut broadcast = Vec::new();
    for net in known_here {
        let stays = |to: Ipv4Addr| toward(to) == Some(net.address);
        for &host in hosts {
            let route = Route {
                net: *net,
                to: host,
            };
            if from_home(host.into()) && stays(host) && !straight.contains(&route) {
                straight.push(route);
            }
        }
        // The broadcast leaves the way the network's other devices do.
        let inside = Ipv4Addr::from(u32::from(net.network()).wrapping_add(1));
        if stays(inside) {
            broadcast.push(Route {
                net: *net,
                to: net.broadcast(),
            });
        }
    }
    straight.extend(broadcast);
    straight
}

/// A socket that sends from `from`, broadcasts too, on a random port of the
/// dynamic range, so that the firewall rule for Vaultime lets in the
/// answers to a broadcast, which a firewall relates to nothing it sent.
fn sender(from: Ipv4Addr, token: Token, registry: &Registry) -> io::Result<UdpSocket> {
    let socket = bind_dynamic(|port| std::net::UdpSocket::bind((from, port)))?;
    socket.set_broadcast(true)?;
    socket.set_nonblocking(true)?;
    let mut socket = UdpSocket::from_std(socket);
    registry.register(&mut socket, token, Interest::READABLE)?;
    Ok(socket)
}

/// A probe that went out.
struct Sent {
    nonce: Nonce,
    route: Route,
}

/// The second a probe of `epoch` sent now names: the clock's, kept within
/// that epoch, as a look that crosses into the next still sends to its port.
fn second_in(epoch: u64) -> u64 {
    let now = second_at(SystemTime::now());
    if epoch_of(now) == epoch {
        return now;
    }
    now.clamp(second_of_epoch(epoch), second_of_epoch(epoch + 1) - 1)
}

/// Sends the probes of `key` along `routes` to its port of `epoch`, in
/// `PAIRING_FIND_PROBES` rounds within `wait` as Wi-Fi may lose one, each
/// probe with a nonce of its own, and returns the first answer.
fn probe(key: &FindKey, routes: &[Route], epoch: u64, wait: Duration) -> Option<Found> {
    let mut poll = Poll::new()
        .inspect_err(|error| warn!("could not look for the paired computer: {error}"))
        .ok()?;
    let mut sockets: Vec<(Ipv4Addr, UdpSocket)> = Vec::new();
    for route in routes {
        if sockets.iter().any(|(from, _)| *from == route.net.address) {
            continue;
        }
        match sender(route.net.address, Token(sockets.len()), poll.registry()) {
            Ok(socket) => sockets.push((route.net.address, socket)),
            Err(error) => warn!("could not look for the paired computer: {error}"),
        }
    }
    if sockets.is_empty() {
        return None;
    }
    let port = key.port(epoch);
    let mut sent: Vec<Sent> = Vec::new();
    let mut unsent = None;
    let mut events = Events::with_capacity(PAIRING_EVENTS);
    let mut buffer = vec![0; DATAGRAM_BYTES];
    let mut ready: Vec<Token> = Vec::new();
    let started = Instant::now();
    for round in 1..=PAIRING_FIND_PROBES {
        for route in routes {
            let Some((_, socket)) = sockets.iter().find(|(from, _)| *from == route.net.address)
            else {
                continue;
            };
            let (nonce, probe) = key.probe(second_in(epoch), route.to).ok()?;
            match socket.send_to(&probe, SocketAddr::from((route.to, port))) {
                Ok(_) => sent.push(Sent {
                    nonce,
                    route: *route,
                }),
                Err(error) => unsent = Some(error),
            }
        }
        let until = started + wait * round / PAIRING_FIND_PROBES;
        while let Some(left) = until
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
        {
            let left = if ready.is_empty() {
                left
            } else {
                Duration::ZERO
            };
            match poll.poll(&mut events, Some(left)) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    warn!("could not hear the paired computer: {error}");
                    return None;
                }
            }
            ready.extend(events.iter().map(mio::event::Event::token));
            ready.dedup();
            for token in std::mem::take(&mut ready) {
                let Some((_, socket)) = sockets.get(token.0) else {
                    continue;
                };
                match answered(socket, key, epoch, &sent, &mut buffer, until) {
                    Heard::Found(found) => return Some(found),
                    Heard::More => ready.push(token),
                    Heard::Nothing => {}
                }
            }
        }
    }
    if let Some(error) = unsent {
        warn!("some probes for the paired computer did not go out: {error}");
    }
    None
}

/// What reading a socket came to.
enum Heard {
    Found(Found),
    /// Datagrams still wait there.
    More,
    Nothing,
}

/// The first answer to one of the probes `sent` among up to
/// `PAIRING_FIND_DATAGRAMS` of what waits at `socket`, read until `until`.
/// A datagram is read only against the probes that went straight to where
/// it came from or by broadcast, so a flood costs a few HMACs each.
fn answered(
    socket: &UdpSocket,
    key: &FindKey,
    epoch: u64,
    sent: &[Sent],
    buffer: &mut [u8],
    until: Instant,
) -> Heard {
    for _ in 0..PAIRING_FIND_DATAGRAMS {
        if Instant::now() >= until {
            return Heard::More;
        }
        match socket.recv_from(buffer) {
            Ok((length, SocketAddr::V4(source))) if from_home((*source.ip()).into()) => {
                let from = *source.ip();
                let found = sent
                    .iter()
                    .filter(|sent| {
                        sent.route.to == from || sent.route.to == sent.route.net.broadcast()
                    })
                    .find_map(|sent| {
                        key.read_answer(epoch, &sent.nonce, from, &buffer[..length])
                            .map(|answered| Found {
                                answered,
                                net: sent.route.net,
                            })
                    });
                if let Some(found) = found {
                    return Heard::Found(found);
                }
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Heard::Nothing,
            Err(error) if passing(&error) => {}
            Err(error) => {
                warn!("could not hear the paired computer: {error}");
                return Heard::Nothing;
            }
        }
    }
    Heard::More
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddrV4;
    use std::thread;

    use super::*;
    use crate::pairing::answer::tests::{Host, PORT, free_epoch, free_epoch_and, guest};

    const SOON: Duration = Duration::from_secs(10);

    fn net(address: [u8; 4], prefix: u8) -> HomeNet {
        HomeNet {
            address: Ipv4Addr::from(address),
            prefix,
            router: None,
        }
    }

    /// Runs `look` in a guest for `key` in `epoch` while `host` answers, and
    /// returns what it found and how many probes reached the host.
    fn look_while(host: &mut Host, key: FindKey, epoch: u64, wait: Duration) -> Looked {
        thread::scope(|scope| {
            let guest = scope.spawn(move || {
                TEST_FIND.set(Some(TestFind::Probe(epoch, wait)));
                look(&key, &[], &[], &[])
            });
            while !guest.is_finished() {
                host.answer();
            }
            guest.join().unwrap()
        })
    }

    #[test]
    fn guest_finds_host_at_once() {
        // At the port the answer names, also with a clock an epoch ahead.
        let key = guest(60);
        let epoch = free_epoch(&[key]);
        let mut host = Host::new(&[key], epoch);
        let wait = Duration::from_secs(3);
        let started = Instant::now();
        let Looked::Found(found) = look_while(&mut host, key, epoch, wait) else {
            panic!("the host answered");
        };
        assert_eq!(
            found.answered.at,
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, PORT)
        );
        assert_eq!(found.net, LOOPBACK);
        // Within its first round, as the first probe got the answer.
        assert!(started.elapsed() < wait / PAIRING_FIND_PROBES);
        // A clock an epoch ahead still meets the host, a new one that
        // answers it afresh on the same ports.
        host.restart(&[key], second_of_epoch(epoch - 1));
        assert!(matches!(
            look_while(&mut host, key, epoch + 1, SOON),
            Looked::Found(_)
        ));
    }

    #[test]
    fn guest_finds_no_other_host() {
        // Neither one of another pairing nor its own two epochs off.
        let (key, other) = (guest(61), guest(62));
        let epoch = free_epoch_and(&[key, other], |epoch| vec![key.port(epoch + 2)]);
        let mut host = Host::new(&[other], epoch);
        let wait = Duration::from_millis(300);
        let started = Instant::now();
        assert_eq!(look_while(&mut host, key, epoch, wait), Looked::NoAnswer);
        assert!(started.elapsed() >= wait);
        host.restart(&[key], second_of_epoch(epoch - 1));
        assert_eq!(
            look_while(&mut host, key, epoch + 2, wait),
            Looked::NoAnswer
        );
    }

    #[test]
    fn silent_look_times_out() {
        let wait = Duration::from_millis(300);
        let started = Instant::now();
        TEST_FIND.set(Some(TestFind::Probe(1_965_000, wait)));
        assert_eq!(look(&guest(63), &[], &[], &[]), Looked::NoAnswer);
        assert!(started.elapsed() >= wait);
        assert!(started.elapsed() < SOON);
        TEST_FIND.set(None);
        assert_eq!(look(&guest(63), &[], &[], &[]), Looked::NoHome);
    }

    #[test]
    fn looks_only_in_known_networks() {
        // Known by range and router, also after the device got a new address.
        const ROUTER: [u8; 6] = [0x3c, 0xa6, 0x2f, 0x10, 0x20, 0x30];
        let home = HomeNet {
            router: Some(ROUTER),
            ..net([192, 168, 1, 30], 24)
        };
        let known = [KnownNet::of(&home)];
        let hosts = [Ipv4Addr::new(192, 168, 1, 20)];
        let stays = |_: Ipv4Addr| Some(Ipv4Addr::new(192, 168, 1, 31));
        // On mobile data, no network at home at all.
        assert_eq!(ways(&hosts, &known, &[], stays), Err(Looked::NoHome));
        // Another network, numbered alike but with another router, as in a
        // hotel, and one of another range.
        let hotel = HomeNet {
            router: Some([0x02; 6]),
            ..net([192, 168, 1, 31], 24)
        };
        for elsewhere in [hotel, net([10, 0, 0, 5], 24)] {
            assert_eq!(
                ways(&hosts, &known, &[elsewhere], stays),
                Err(Looked::NotKnown)
            );
        }
        // The same network after the router gave this device a new address.
        let again = HomeNet {
            address: Ipv4Addr::new(192, 168, 1, 31),
            ..home
        };
        assert!(ways(&hosts, &known, &[again], stays).is_ok());
        // A VPN that takes the network's traffic leaves it no route.
        let taken = |_: Ipv4Addr| Some(Ipv4Addr::new(10, 8, 0, 2));
        assert_eq!(
            ways(&hosts, &known, &[again], taken),
            Err(Looked::Elsewhere)
        );
    }

    #[test]
    fn straight_first_then_broadcast() {
        // Each probe stays within the network it goes out from.
        let home = net([192, 168, 1, 30], 24);
        let mesh = net([192, 168, 68, 9], 22);
        // The host had an address behind the mesh's router, one on the
        // internet and one of a network a VPN takes.
        let hosts = [
            Ipv4Addr::new(192, 168, 1, 20),
            Ipv4Addr::new(203, 0, 113, 9),
            Ipv4Addr::new(10, 8, 0, 1),
        ];
        // In the mesh's network alone, all goes out from there but what a
        // VPN takes.
        let from_mesh = |to: Ipv4Addr| match to.octets() {
            [10, 8, ..] => Some(Ipv4Addr::new(10, 8, 0, 2)),
            _ => Some(mesh.address),
        };
        assert_eq!(
            routes(&[mesh], &hosts, from_mesh),
            [
                // Straight to the host behind the router, then by broadcast.
                Route {
                    net: mesh,
                    to: hosts[0]
                },
                Route {
                    net: mesh,
                    to: Ipv4Addr::new(192, 168, 71, 255)
                },
            ]
        );
        // A network whose own traffic a VPN takes sends nothing at all.
        let taken = |_: Ipv4Addr| Some(Ipv4Addr::new(10, 8, 0, 2));
        assert!(routes(&[home], &hosts, taken).is_empty());
        // In both, each sends what stays in it, all straight ones first.
        let in_both = |to: Ipv4Addr| match to.octets() {
            [192, 168, 1, _] => Some(home.address),
            _ => Some(mesh.address),
        };
        let both = routes(&[home, mesh], &hosts[..1], in_both);
        assert_eq!(
            both.iter().map(|route| route.to).collect::<Vec<_>>(),
            [
                hosts[0],
                Ipv4Addr::new(192, 168, 1, 255),
                Ipv4Addr::new(192, 168, 71, 255)
            ]
        );
    }

    #[test]
    fn test_host_found_where_set() {
        // Tests about something else set where their host is.
        let at = SocketAddrV4::new(Ipv4Addr::LOCALHOST, PORT);
        TEST_FIND.set(Some(TestFind::At(at)));
        let looked = look(&guest(65), &[], &[], &[]);
        TEST_FIND.set(None);
        assert!(matches!(looked, Looked::Found(found) if found.answered.at == at));
    }

    #[test]
    fn no_route_gives_up_immediately() {
        let started = Instant::now();
        assert_eq!(probe(&guest(64), &[], 1_965_000, SOON), None);
        assert!(started.elapsed() < SOON);
    }
}
