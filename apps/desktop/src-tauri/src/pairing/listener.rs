// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The host's listener. It runs only while a code is open or a guest is
//! paired. It hears the paired guests that look for this PC on the ports of
//! their pairings (`answer`) on every address, answers only from an address
//! of this PC's at home, and tells them where it takes the connection. It
//! takes connections only while one is due: at the address a code names
//! while the code is open, and at an address it answered from while an
//! answer there is good (`tickets`), each time on a new port of the dynamic
//! range. It hands each connection to `host`.

use std::collections::BTreeSet;
use std::io::{self, ErrorKind};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use log::{info, warn};
use mio::net::TcpListener;
use mio::{Events, Interest, Poll, Registry, Token};

use super::answer::Answerer;
use super::device::Local;
use super::find::{self, FindKey};
use super::host;
use super::net::{home_networks, source_toward};
use super::pair;
use super::pins::{self, Pin, Pins};
use super::tickets::TICKETS;
use super::wire::Key;
use crate::constants::{
    PAIRING_ADDRESS_CHECK_SECS, PAIRING_ANSWERED_SECS, PAIRING_DYNAMIC_PORT_LOWEST, PAIRING_EVENTS,
    PAIRING_FIND_DATAGRAMS, PAIRING_GUEST_LISTEN_TICK_MS, PAIRING_LISTEN_TICK_MS,
    PAIRING_LOG_EVERY_SECS, PAIRING_PORT_TRIES,
};
use crate::error::{Result, VaultimeError};

const TICK: Duration = Duration::from_millis(PAIRING_LISTEN_TICK_MS);
const GUEST_TICK: Duration = Duration::from_millis(PAIRING_GUEST_LISTEN_TICK_MS);
const ADDRESS_CHECK: Duration = Duration::from_secs(PAIRING_ADDRESS_CHECK_SECS);
const LOG_EVERY: Duration = Duration::from_secs(PAIRING_LOG_EVERY_SECS);

static RUNNING: AtomicBool = AtomicBool::new(false);
static LAST_LOGGED: Mutex<Option<Instant>> = Mutex::new(None);
static LAST_FAILED: Mutex<Option<Instant>> = Mutex::new(None);
/// Where the code opened last takes connections, until the listener takes
/// it over.
static CODE: Mutex<Option<std::net::TcpListener>> = Mutex::new(None);

/// The paired guests, as the pins said when they were read last.
#[derive(Default)]
struct Guests {
    /// The revision of the pins they were read at.
    read_at: Option<u64>,
    paired: bool,
    /// The find keys of the guests with their static keys, none while this
    /// PC's public key is not noted, which every code notes.
    keys: Vec<(FindKey, Key)>,
}

impl Guests {
    /// Reads the pins again only once they changed, as the listener asks
    /// at every turn. Pins that do not read keep the listener going, which
    /// a guest's sync then needs.
    fn paired(&mut self, app_dir: &Path) -> bool {
        let revision = pins::revision();
        if self.read_at != Some(revision) {
            self.read_at = Some(revision);
            if let Ok(pins) = pins::load(app_dir) {
                self.paired = pins.guests().next().is_some();
                self.keys = find_keys(&pins);
            } else {
                self.paired = true;
                self.keys.clear();
            }
        }
        self.paired
    }
}

/// The find keys of the guests `pins` holds, for this PC's public key, with
/// their static keys.
fn find_keys(pins: &Pins) -> Vec<(FindKey, Key)> {
    pins.own_key().map_or_default(|own| {
        pins.guests()
            .filter_map(Pin::key)
            .map(|guest| (FindKey::new(&own, &guest), guest))
            .collect()
    })
}

/// Whether a code is open or a guest is paired.
fn wanted(local: &Local, guests: &mut Guests) -> bool {
    code_open() || guests.paired(&local.app.app_dir)
}

fn code_open() -> bool {
    pair::status().is_some_and(|status| {
        status == pair::Status::Open || matches!(status, pair::Status::Asking { .. })
    })
}

/// The longest wait for a socket before the listener checks the code, the
/// pins, its answers and the epoch again, short only while a player waits
/// for a device to pair, as a PC with a paired phone listens all day.
fn tick() -> Duration {
    if code_open() { TICK } else { GUEST_TICK }
}

/// Takes connections at `address` on a random port of the dynamic range,
/// trying up to `PAIRING_PORT_TRIES` of them.
fn bind_free(address: Ipv4Addr) -> io::Result<std::net::TcpListener> {
    let mut failed = io::Error::other("no port to try");
    for _ in 0..PAIRING_PORT_TRIES {
        let mut bytes = [0; 2];
        getrandom::fill(&mut bytes).map_err(io::Error::other)?;
        match std::net::TcpListener::bind((address, find::dynamic_port(bytes))) {
            Ok(listener) => return Ok(listener),
            Err(error) => failed = error,
        }
    }
    Err(failed)
}

/// Takes connections for a code at `address`, on a new port, which the
/// code names.
pub fn bind_for_code(address: Ipv4Addr) -> Result<std::net::TcpListener> {
    bind_free(address).map_err(|error| {
        VaultimeError::Offline(format!(
            "Vaultime could not take connections at {address}: {error}"
        ))
    })
}

/// Closes the socket of a code that ended before the listener took it over.
fn drop_ended_code() {
    if !code_open() {
        CODE.lock().unwrap_or_else(PoisonError::into_inner).take();
    }
}

/// Hands the socket of the code just opened to the listener, which takes
/// connections there while the code is open.
pub fn hand_over(local: &Arc<Local>, socket: std::net::TcpListener) {
    *CODE.lock().unwrap_or_else(PoisonError::into_inner) = Some(socket);
    ensure(local);
}

/// Starts the listener unless it runs, when a code is open or a guest is
/// paired. It stops by itself once neither is so.
pub fn ensure(local: &Arc<Local>) {
    if !wanted(local, &mut Guests::default()) {
        drop_ended_code();
        return;
    }
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    let local = Arc::clone(local);
    thread::spawn(move || {
        let listened = listen(&local);
        RUNNING.store(false, Ordering::SeqCst);
        if let Err(error) = listened {
            warn!("the listener for paired devices stopped: {error}");
            // Nothing else starts it again before the next code.
            thread::sleep(ADDRESS_CHECK);
        }
        // A code opened just as the loop let go starts it again too.
        ensure(&local);
    });
}

/// Where the listener takes connections.
struct Bound {
    at: SocketAddrV4,
    token: Token,
    connections: TcpListener,
    /// Whether the code open now names it.
    for_code: bool,
}

/// Whether the listener still takes connections at `at`: only at an
/// address of `homes`, while the code it was bound for is open or an
/// answer that named it is `pending`.
fn needed(
    at: SocketAddrV4,
    for_code: bool,
    code_open: bool,
    pending: &[SocketAddrV4],
    homes: &[Ipv4Addr],
) -> bool {
    homes.contains(at.ip()) && ((for_code && code_open) || pending.contains(&at))
}

/// Registers `socket` with a token none of `bound` has. The find sockets
/// take their port as theirs, none below the dynamic range.
fn adopt(
    socket: std::net::TcpListener,
    for_code: bool,
    bound: &[Bound],
    registry: &Registry,
) -> io::Result<Bound> {
    socket.set_nonblocking(true)?;
    let SocketAddr::V4(at) = socket.local_addr()? else {
        return Err(io::Error::other("a socket of IPv6"));
    };
    let token = (0..usize::from(PAIRING_DYNAMIC_PORT_LOWEST))
        .map(Token)
        .find(|token| bound.iter().all(|bound| bound.token != *token))
        .ok_or_else(|| io::Error::other("no token left"))?;
    let mut connections = TcpListener::from_std(socket);
    registry.register(&mut connections, token, Interest::READABLE)?;
    info!("taking connections of paired devices at {at}");
    Ok(Bound {
        at,
        token,
        connections,
        for_code,
    })
}

/// The port the listener takes connections on at `address`, on a new port
/// when it takes none there yet.
fn listen_at(bound: &mut Vec<Bound>, address: Ipv4Addr, registry: &Registry) -> Option<u16> {
    if let Some(found) = bound.iter().find(|bound| *bound.at.ip() == address) {
        return Some(found.at.port());
    }
    let adopted = bind_free(address).and_then(|socket| adopt(socket, false, bound, registry));
    match adopted {
        Ok(adopted) => {
            let port = adopted.at.port();
            bound.push(adopted);
            Some(port)
        }
        Err(error) => {
            warn!("could not take connections of paired devices at {address}: {error}");
            None
        }
    }
}

fn listen(local: &Arc<Local>) -> Result<()> {
    let failed = |error: std::io::Error| VaultimeError::Offline(error.to_string());
    let mut poll = Poll::new().map_err(failed)?;
    let mut events = Events::with_capacity(PAIRING_EVENTS);
    let mut bound: Vec<Bound> = Vec::new();
    // All addresses, as Linux hands a broadcast only to a socket bound so.
    let mut looks = Answerer::new(Ipv4Addr::UNSPECIFIED);
    let mut addresses = Vec::new();
    let mut checked: Option<Instant> = None;
    let mut guests = Guests::default();
    // Sockets read only in part, which wait for no new event.
    let mut ready: BTreeSet<Token> = BTreeSet::new();
    while wanted(local, &mut guests) {
        if checked.is_none_or(|checked| checked.elapsed() >= ADDRESS_CHECK) {
            checked = Some(Instant::now());
            addresses = home_networks().iter().map(|net| net.address).collect();
        }
        let code = CODE.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(socket) = code {
            for earlier in &mut bound {
                earlier.for_code = false;
            }
            match adopt(socket, true, &bound, poll.registry()) {
                Ok(adopted) => bound.push(adopted),
                Err(error) => warn!("could not take connections for the code: {error}"),
            }
        }
        let open = code_open();
        let pending = TICKETS.pending(Instant::now());
        bound.retain_mut(|kept| {
            let keep = needed(kept.at, kept.for_code, open, &pending, &addresses);
            if !keep {
                let _ = poll.registry().deregister(&mut kept.connections);
                info!(
                    "no longer taking connections of paired devices at {}",
                    kept.at
                );
            }
            keep
        });
        if addresses.is_empty() {
            looks.close(poll.registry());
        } else {
            let epoch = find::epoch_at(SystemTime::now());
            let keys: Vec<FindKey> = guests.keys.iter().map(|(key, _)| *key).collect();
            looks.refresh(poll.registry(), &keys, epoch);
        }
        let wait = if ready.is_empty() {
            tick()
        } else {
            Duration::ZERO
        };
        match poll.poll(&mut events, Some(wait)) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(failed(error)),
        }
        ready.extend(events.iter().map(mio::event::Event::token));
        for token in std::mem::take(&mut ready) {
            let more = if let Some(place) = bound.iter().position(|kept| kept.token == token) {
                let kept = &mut bound[place];
                accept(&mut kept.connections, token, poll.registry(), local)
            } else {
                let hearing = looks.hear(
                    poll.registry(),
                    token,
                    |device| source_toward(device).filter(|from| addresses.contains(from)),
                    |address| listen_at(&mut bound, address, poll.registry()),
                );
                if hearing.moved {
                    checked = None;
                }
                let until = Instant::now() + Duration::from_secs(PAIRING_ANSWERED_SECS);
                for (key, answered) in hearing.answered {
                    if let Some((_, guest)) = guests.keys.iter().find(|(found, _)| *found == key) {
                        TICKETS.give(key, *guest, answered, until);
                    }
                }
                hearing.more
            };
            if more {
                ready.insert(token);
            }
        }
    }
    drop_ended_code();
    info!("no paired device needs this PC to listen any longer");
    Ok(())
}

/// Takes up to `PAIRING_FIND_DATAGRAMS` of the connections that wait, so a
/// flood never keeps the listener from its other work. True while more
/// may wait.
fn accept(
    connections: &mut TcpListener,
    token: Token,
    registry: &Registry,
    local: &Arc<Local>,
) -> bool {
    for _ in 0..PAIRING_FIND_DATAGRAMS {
        match connections.accept() {
            Ok((stream, peer)) => take(stream.into(), peer, local),
            Err(error) if error.kind() == ErrorKind::WouldBlock => return false,
            // A device that hung up before its turn ends only its own.
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::Interrupted
                        | ErrorKind::ConnectionReset
                        | ErrorKind::ConnectionAborted
                ) => {}
            Err(error) => {
                seldom(&LAST_FAILED, || {
                    warn!("the listener for paired devices could not take a connection: {error}");
                });
                // A failure that lasts, like too many open files, comes back
                // at once, and Windows reports the socket again only once it
                // is registered anew.
                thread::sleep(tick());
                let _ = registry.reregister(connections, token, Interest::READABLE);
                return false;
            }
        }
    }
    true
}

/// Runs `log` unless it ran for `last` within `PAIRING_LOG_EVERY_SECS`.
fn seldom(last: &Mutex<Option<Instant>>, log: impl FnOnce()) {
    let mut last = last.lock().unwrap_or_else(PoisonError::into_inner);
    if last.is_none_or(|last| last.elapsed() >= LOG_EVERY) {
        *last = Some(Instant::now());
        log();
    }
}

fn refused(peer: SocketAddr, error: &VaultimeError) {
    seldom(&LAST_LOGGED, || {
        info!("refused a connection from {peer}: {error}");
    });
}

fn take(stream: TcpStream, peer: SocketAddr, local: &Arc<Local>) {
    let Some(place) = host::handshake_place() else {
        return;
    };
    let local = Arc::clone(local);
    thread::spawn(move || {
        if let Err(error) = host::serve(stream, &local, place) {
            refused(peer, &error);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pairing::pins::Role;
    use crate::pairing::wire;

    const OWN: [u8; 32] = [3; 32];

    fn guest(key: u8) -> Pin {
        Pin {
            role: Role::Guest,
            device_id: format!("phone {key}"),
            name: "Pixel".into(),
            platform: "android".into(),
            key: pins::key_text(&wire::public_of(&[key; 32])),
            addresses: Vec::new(),
            paired_at: "2026-12-03T01:00:00Z".into(),
            last_sync: None,
            last_error: None,
            waiting: None,
            networks: Vec::new(),
        }
    }

    #[test]
    fn the_listener_hears_the_guests_paired_after_it_last_read_the_pins() {
        let dir = crate::test_support::scratch("listener-guests");
        std::fs::create_dir_all(&*dir).unwrap();
        let mut guests = Guests::default();
        assert!(!guests.paired(&dir));
        pins::update(&dir, |pins| {
            pins.own = Some(pins::key_text(&wire::public_of(&OWN)));
            pins.pin(guest(1));
        })
        .unwrap();
        assert!(guests.paired(&dir));
        let (own, theirs) = (wire::public_of(&OWN), wire::public_of(&[1; 32]));
        assert_eq!(guests.keys, [(FindKey::new(&own, &theirs), theirs)]);
        // A guest removed is heard no more.
        pins::update(&dir, |pins| pins.devices.clear()).unwrap();
        assert!(!guests.paired(&dir));
        assert!(guests.keys.is_empty());
    }

    #[test]
    fn without_its_own_public_key_the_listener_hears_no_guest_and_reads_no_store() {
        let dir = crate::test_support::scratch("listener-no-own");
        std::fs::create_dir_all(&*dir).unwrap();
        pins::update(&dir, |pins| pins.pin(guest(1))).unwrap();
        let mut guests = Guests::default();
        // Paired, so it listens, but it never reads the credential store to
        // work the keys out, which only a code notes.
        assert!(guests.paired(&dir));
        assert!(guests.keys.is_empty());
    }

    #[test]
    fn the_socket_of_a_code_that_ended_before_the_listener_took_it_closes() {
        let _turn = crate::pairing::tests::turn();
        pair::close();
        let socket = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let at = socket.local_addr().unwrap();
        *CODE.lock().unwrap() = Some(socket);
        drop_ended_code();
        assert!(CODE.lock().unwrap().is_none());
        assert!(TcpStream::connect_timeout(&at, Duration::from_millis(100)).is_err());
    }

    #[test]
    fn a_listener_takes_connections_only_where_a_code_or_an_answer_needs_them() {
        let home = Ipv4Addr::new(192, 168, 1, 20);
        let at = SocketAddrV4::new(home, 51_000);
        let homes = [home];
        assert!(needed(at, true, true, &[], &homes));
        assert!(!needed(at, true, false, &[], &homes));
        assert!(needed(at, false, false, &[at], &homes));
        // Another code's socket, an answer that named another port and an
        // address no longer at home need none.
        assert!(!needed(at, false, true, &[], &homes));
        let other = SocketAddrV4::new(home, 51_001);
        assert!(!needed(at, false, false, &[other], &homes));
        assert!(!needed(at, true, true, &[at], &[]));
    }
}
