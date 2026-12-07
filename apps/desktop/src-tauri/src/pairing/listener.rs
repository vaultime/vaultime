// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The host's listener. It runs only while a code is open or a guest is
//! paired, on this PC's address at home and the port it picked once, and
//! hands each connection to `host`. Meanwhile it hears the paired guests
//! that look for this PC on the ports of their pairings (`answer`), and
//! tells them where it takes connections.

use std::collections::BTreeSet;
use std::io::ErrorKind;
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
use super::host::{self, port};
use super::net::{home_address, home_networks, source_toward};
use super::pair;
use super::pins::{self, Pin, Pins};
use super::tickets::TICKETS;
use super::wire::Key;
use crate::constants::{
    PAIRING_ADDRESS_CHECK_SECS, PAIRING_EVENTS, PAIRING_FIND_DATAGRAMS,
    PAIRING_GUEST_LISTEN_TICK_MS, PAIRING_LISTEN_TICK_MS, PAIRING_LOG_EVERY_SECS,
};
use crate::error::{Result, VaultimeError};

const TICK: Duration = Duration::from_millis(PAIRING_LISTEN_TICK_MS);
const GUEST_TICK: Duration = Duration::from_millis(PAIRING_GUEST_LISTEN_TICK_MS);
const ADDRESS_CHECK: Duration = Duration::from_secs(PAIRING_ADDRESS_CHECK_SECS);
const LOG_EVERY: Duration = Duration::from_secs(PAIRING_LOG_EVERY_SECS);
/// The token of the socket that takes connections. The find sockets take
/// their port as theirs, and no port of theirs is 0.
const CONNECTIONS: Token = Token(0);

static RUNNING: AtomicBool = AtomicBool::new(false);
static LAST_LOGGED: Mutex<Option<Instant>> = Mutex::new(None);
static LAST_FAILED: Mutex<Option<Instant>> = Mutex::new(None);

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
/// pins and the epoch again, short only while a player waits for a device
/// to pair, as a PC with a paired phone listens all day.
fn tick() -> Duration {
    if code_open() { TICK } else { GUEST_TICK }
}

/// Starts the listener unless it runs, when a code is open or a guest is
/// paired. It stops by itself once neither is so.
pub fn ensure(local: &Arc<Local>) {
    if !wanted(local, &mut Guests::default()) || RUNNING.swap(true, Ordering::SeqCst) {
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
    connections: TcpListener,
}

/// This PC's addresses in its networks at home, one of which each answer
/// comes from.
fn homes() -> Vec<Ipv4Addr> {
    home_networks().iter().map(|net| net.address).collect()
}

fn listen(local: &Arc<Local>) -> Result<()> {
    let failed = |error: std::io::Error| VaultimeError::Offline(error.to_string());
    let port = port(&local.app.app_dir)?;
    let mut poll = Poll::new().map_err(failed)?;
    let mut events = Events::with_capacity(PAIRING_EVENTS);
    let mut bound: Option<Bound> = None;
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
            addresses = homes();
            let address = home_address();
            if bound.as_ref().map(|bound| *bound.at.ip()) != address {
                if let Some(mut gone) = bound.take() {
                    let _ = poll.registry().deregister(&mut gone.connections);
                }
                looks.close(poll.registry());
                bound = address.and_then(|address| bind(address, port, poll.registry()));
            }
        }
        if bound.is_some() {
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
        let Some(bound) = &mut bound else {
            continue;
        };
        ready.extend(events.iter().map(mio::event::Event::token));
        let at = bound.at;
        for token in std::mem::take(&mut ready) {
            let more = if token == CONNECTIONS {
                accept(&mut bound.connections, poll.registry(), local)
            } else {
                let hearing = looks.hear(
                    poll.registry(),
                    token,
                    |device| source_toward(device).filter(|from| addresses.contains(from)),
                    |address| (address == *at.ip()).then_some(at.port()),
                );
                if hearing.moved {
                    checked = None;
                }
                for (key, answered) in hearing.answered {
                    if let Some((_, guest)) = guests.keys.iter().find(|(found, _)| *found == key) {
                        TICKETS.give(key, *guest, answered, Instant::now());
                    }
                }
                hearing.more
            };
            if more {
                ready.insert(token);
            }
        }
    }
    info!("no paired device needs this PC to listen any longer");
    Ok(())
}

fn bind(address: Ipv4Addr, port: u16, registry: &Registry) -> Option<Bound> {
    let bound = std::net::TcpListener::bind((address, port)).and_then(|listener| {
        listener.set_nonblocking(true)?;
        let mut connections = TcpListener::from_std(listener);
        registry.register(&mut connections, CONNECTIONS, Interest::READABLE)?;
        Ok(connections)
    });
    match bound {
        Ok(connections) => {
            info!("listening for paired devices at {address}:{port}");
            Some(Bound {
                at: SocketAddrV4::new(address, port),
                connections,
            })
        }
        Err(error) => {
            warn!("could not listen for paired devices at {address}:{port}: {error}");
            None
        }
    }
}

/// Takes up to `PAIRING_FIND_DATAGRAMS` of the connections that wait, so a
/// flood never keeps the listener from its other work. True while more
/// may wait.
fn accept(connections: &mut TcpListener, registry: &Registry, local: &Arc<Local>) -> bool {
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
                let _ = registry.reregister(connections, CONNECTIONS, Interest::READABLE);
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
            key: pins::key_text(&[key; 32]),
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
        let own = wire::public_of(&OWN);
        assert_eq!(guests.keys, [(FindKey::new(&own, &[1; 32]), [1; 32])]);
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
}
