// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The host's listener. It runs only while a code is open or pairs a device,
//! or a guest is paired. It hears the paired guests that look for this PC on
//! the ports of their pairings (`answer`) on every address, answers only from
//! an address of this PC's at home, and tells them where it takes the
//! connection. It takes connections only while one is due: at the address a
//! code names while the code is open, and at an address it answered from
//! while an answer there is good (`tickets`), each time on a new port of the
//! dynamic range. It hands each connection to `host`.

use std::collections::BTreeSet;
use std::io::{self, ErrorKind};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use chrono::{DateTime, Utc};
use log::{info, warn};
use mio::net::TcpListener;
use mio::{Events, Interest, Poll, Registry, Token};

use super::answer::{Answerer, first_second};
use super::device::Local;
use super::find::{self, FindKey};
use super::host;
use super::net::{HomeNet, home_networks, source_toward};
use super::pair;
use super::pins::{self, Pin, Pins};
use super::wire::Key;
use crate::constants::{
    PAIRING_ADDRESS_CHECK_SECS, PAIRING_ANSWERED_SECS, PAIRING_DYNAMIC_PORT_LOWEST, PAIRING_EVENTS,
    PAIRING_FIND_DATAGRAMS, PAIRING_GUEST_LISTEN_TICK_MS, PAIRING_LISTEN_TICK_MS,
    PAIRING_LOG_EVERY_SECS,
};
use crate::error::{Result, VaultimeError};

const TICK: Duration = Duration::from_millis(PAIRING_LISTEN_TICK_MS);
const GUEST_TICK: Duration = Duration::from_millis(PAIRING_GUEST_LISTEN_TICK_MS);
const ADDRESS_CHECK: Duration = Duration::from_secs(PAIRING_ADDRESS_CHECK_SECS);
const LOG_EVERY: Duration = Duration::from_secs(PAIRING_LOG_EVERY_SECS);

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
    /// When the first removal of a guest that still waits ends.
    ends: Option<DateTime<Utc>>,
}

impl Guests {
    /// Reads the pins again only once they changed or a removal ended by
    /// `now`, as the listener asks at every turn. A guest removed here
    /// still counts while its removal waits, so it can hear it. Pins that
    /// do not read keep the listener going, which a guest's sync then needs.
    fn paired(&mut self, app_dir: &Path, now: DateTime<Utc>) -> bool {
        let revision = pins::revision();
        if self.read_at != Some(revision) || self.ended(now) {
            self.read_at = Some(revision);
            if let Ok(pins) = pins::load(app_dir) {
                self.paired = pins.guests().any(|pin| pin.lingers(now));
                self.keys = find_keys(&pins, now);
                self.ends = pins
                    .guests()
                    .filter(|pin| pin.lingers(now))
                    .filter_map(|pin| pin.removal.as_ref()?.ends())
                    .min();
            } else {
                self.paired = true;
                self.keys.clear();
                self.ends = None;
            }
        }
        self.paired
    }

    fn ended(&self, now: DateTime<Utc>) -> bool {
        self.ends.is_some_and(|ends| ends <= now)
    }
}

/// The find keys of the guests `pins` holds that count at `now`, for this
/// PC's public key, with their static keys.
fn find_keys(pins: &Pins, now: DateTime<Utc>) -> Vec<(FindKey, Key)> {
    pins.own_key().map_or_default(|own| {
        pins.guests()
            .filter(|pin| pin.lingers(now))
            .filter_map(Pin::key)
            .map(|guest| (FindKey::new(&own, &guest), guest))
            .collect()
    })
}

/// Whether a code is open or pairs a device, or a guest counts. A removal
/// that ended lets go of its pin first.
fn wanted(local: &Local, guests: &mut Guests) -> bool {
    let now = Utc::now();
    if guests.ended(now)
        && let Err(error) = super::device::sweep(&local.app)
    {
        warn!("could not let go of the removed pairings: {error}");
    }
    code_pairs(&local.pairing.codes) || guests.paired(&local.app.app_dir, now)
}

/// Whether a code is open or pairs a device the player let in, which is
/// pinned only once it confirmed, so the listener is there for its syncs.
fn code_pairs(codes: &pair::Codes) -> bool {
    codes.status().is_some_and(|status| {
        matches!(
            status,
            pair::Status::Open | pair::Status::Asking { .. } | pair::Status::Welcoming { .. }
        )
    })
}

fn code_open(codes: &pair::Codes) -> bool {
    codes.status().is_some_and(|status| {
        status == pair::Status::Open || matches!(status, pair::Status::Asking { .. })
    })
}

/// The longest wait for a socket before the listener checks the code, the
/// pins, its answers and the epoch again, short only while a player waits
/// for a device to pair, as a PC with a paired phone listens all day.
fn tick(codes: &pair::Codes) -> Duration {
    if code_open(codes) { TICK } else { GUEST_TICK }
}

/// Takes connections at `address` on a random port of the dynamic range.
fn bind_free(address: Ipv4Addr) -> io::Result<std::net::TcpListener> {
    find::bind_dynamic(|port| std::net::TcpListener::bind((address, port)))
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
fn drop_ended_code(local: &Local) {
    if !code_open(&local.pairing.codes) {
        local
            .pairing
            .code
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }
}

/// Hands the socket of the code just opened to the listener, which takes
/// connections there while the code is open.
pub fn hand_over(local: &Arc<Local>, socket: std::net::TcpListener) {
    *local
        .pairing
        .code
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Some(socket);
    ensure(local);
}

/// Starts the listener unless it runs, when a code is open or pairs a
/// device, or a guest is paired. It stops by itself once neither is so.
pub fn ensure(local: &Arc<Local>) {
    if !wanted(local, &mut Guests::default()) {
        drop_ended_code(local);
        return;
    }
    if local.pairing.listening.swap(true, Ordering::SeqCst) {
        return;
    }
    let local = Arc::clone(local);
    thread::spawn(move || {
        let listened = listen(&local, &Setup::system(&local));
        local.pairing.listening.store(false, Ordering::SeqCst);
        if let Err(error) = listened {
            warn!("the listener for paired devices stopped: {error}");
            // Its socket went with it, so no device reaches the code.
            local.pairing.codes.unreachable();
            // Nothing else starts it again before the next code.
            thread::sleep(ADDRESS_CHECK);
        }
        // A code opened just as the loop let go starts it again too.
        ensure(&local);
    });
}

/// What the listener binds, asks and hands on, which tests point at
/// loopback.
struct Setup {
    /// Where it hears looks.
    hear_at: Ipv4Addr,
    /// This PC's networks at home, from an address in one of which each
    /// answer comes.
    homes: fn() -> Vec<HomeNet>,
    /// The address this PC sends from toward a device.
    toward: fn(SocketAddr) -> Option<Ipv4Addr>,
    /// The epoch a test hears in, none for the clock's.
    epoch: Option<u64>,
    /// How long an answer lets its guest in.
    answered: Duration,
    /// A test's wait between two turns, none for `tick`.
    tick: Option<Duration>,
    serve: Box<dyn Fn(TcpStream, SocketAddr)>,
    /// Ends the listener, for a test.
    stop: Arc<AtomicBool>,
}

impl Setup {
    fn system(local: &Arc<Local>) -> Self {
        let local = Arc::clone(local);
        Self {
            // All addresses, as Linux hands a broadcast only to a socket
            // bound so.
            hear_at: Ipv4Addr::UNSPECIFIED,
            homes: home_networks,
            toward: source_toward,
            epoch: None,
            answered: Duration::from_secs(PAIRING_ANSWERED_SECS),
            tick: None,
            serve: Box::new(move |stream, peer| take(stream, peer, &local)),
            stop: Arc::default(),
        }
    }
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
    info!("taking connections of paired devices on port {}", at.port());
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
            warn!("could not take connections of paired devices at an address at home: {error}");
            None
        }
    }
}

/// Takes connections where `code`, the socket of a code just opened, names,
/// and no longer where neither the code open nor an answer needs them or at
/// an address no longer at home. A code whose connections it cannot take
/// ends, as no device would reach it.
fn tend(
    codes: &pair::Codes,
    bound: &mut Vec<Bound>,
    registry: &Registry,
    addresses: &[Ipv4Addr],
    code: Option<std::net::TcpListener>,
    pending: &[SocketAddrV4],
) {
    if let Some(socket) = code {
        for earlier in bound.iter_mut() {
            earlier.for_code = false;
        }
        match adopt(socket, true, bound, registry) {
            Ok(adopted) => bound.push(adopted),
            Err(error) => {
                warn!("could not take connections for the code: {error}");
                codes.unreachable();
            }
        }
    }
    let open = code_open(codes);
    bound.retain_mut(|kept| {
        let keep = needed(kept.at, kept.for_code, open, pending, addresses);
        if !keep {
            if kept.for_code && open {
                codes.unreachable();
            }
            let _ = registry.deregister(&mut kept.connections);
            info!(
                "no longer taking connections of paired devices on port {}",
                kept.at.port()
            );
        }
        keep
    });
}

fn listen(local: &Arc<Local>, setup: &Setup) -> Result<()> {
    let failed = |error: std::io::Error| VaultimeError::Offline(error.to_string());
    let mut poll = Poll::new().map_err(failed)?;
    let mut events = Events::with_capacity(PAIRING_EVENTS);
    let mut bound: Vec<Bound> = Vec::new();
    // Probes of a test's epoch were sent before it began.
    let since = setup.epoch.map_or_else(
        || first_second(SystemTime::now()),
        |epoch| find::second_of_epoch(epoch.saturating_sub(1)),
    );
    let mut looks = Answerer::new(setup.hear_at, since);
    let mut addresses = Vec::new();
    // Where a probe may have gone: those and the broadcasts of their networks.
    let mut destinations = Vec::new();
    let mut checked: Option<Instant> = None;
    let mut guests = Guests::default();
    // Sockets read only in part, which wait for no new event.
    let mut ready: BTreeSet<Token> = BTreeSet::new();
    while wanted(local, &mut guests) && !setup.stop.load(Ordering::SeqCst) {
        // A code just opened may name an address the last check did not
        // see yet, as after the router gave this computer a new one, so the
        // networks are checked after the code is taken.
        let code = local
            .pairing
            .code
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if code.is_some() || checked.is_none_or(|checked| checked.elapsed() >= ADDRESS_CHECK) {
            checked = Some(Instant::now());
            let homes = (setup.homes)();
            addresses = homes.iter().map(|net| net.address).collect();
            destinations = homes
                .iter()
                .flat_map(|net| [net.address, net.broadcast()])
                .collect();
        }
        let pending = local.pairing.tickets.pending(Instant::now());
        tend(
            &local.pairing.codes,
            &mut bound,
            poll.registry(),
            &addresses,
            code,
            &pending,
        );
        #[cfg(test)]
        local.pairing.note_bound(bound.iter().map(|kept| kept.at));
        if addresses.is_empty() {
            looks.close(poll.registry());
        } else {
            let epoch = setup
                .epoch
                .unwrap_or_else(|| find::epoch_at(SystemTime::now()));
            let keys: Vec<FindKey> = guests.keys.iter().map(|(key, _)| *key).collect();
            looks.refresh(poll.registry(), &keys, epoch);
        }
        let wait = if ready.is_empty() {
            setup.tick.unwrap_or_else(|| tick(&local.pairing.codes))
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
                accept(
                    &mut kept.connections,
                    token,
                    poll.registry(),
                    &setup.serve,
                    tick(&local.pairing.codes),
                )
            } else {
                let hearing = looks.hear(
                    poll.registry(),
                    token,
                    &destinations,
                    |device| (setup.toward)(device).filter(|from| addresses.contains(from)),
                    |address| listen_at(&mut bound, address, poll.registry()),
                );
                if hearing.moved {
                    checked = None;
                }
                let until = Instant::now() + setup.answered;
                for (key, answered) in hearing.answered {
                    if let Some((_, guest)) = guests.keys.iter().find(|(found, _)| *found == key) {
                        local.pairing.tickets.give(key, *guest, answered, until);
                    }
                }
                hearing.more
            };
            if more {
                ready.insert(token);
            }
        }
    }
    drop_ended_code(local);
    #[cfg(test)]
    local.pairing.note_bound([]);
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
    serve: &dyn Fn(TcpStream, SocketAddr),
    pause: Duration,
) -> bool {
    for _ in 0..PAIRING_FIND_DATAGRAMS {
        match connections.accept() {
            Ok((stream, peer)) => serve(stream.into(), peer),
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
                thread::sleep(pause);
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

fn refused(error: &VaultimeError) {
    seldom(&LAST_LOGGED, || {
        info!("refused a connection: {error}");
    });
}

fn take(stream: TcpStream, peer: SocketAddr, local: &Arc<Local>) {
    take_with(stream, peer, local, host::serve);
}

/// Has `serve` serve a connection from `peer` on a thread of its own while
/// a place for its handshake is free, then starts the listener again unless
/// it runs, as a pairing pins its guest only at its end, when the player
/// may have closed the code and the listener stopped with it.
fn take_with(
    stream: TcpStream,
    peer: SocketAddr,
    local: &Arc<Local>,
    serve: impl FnOnce(TcpStream, &Local, host::Shaking) -> Result<()> + Send + 'static,
) {
    let Some(place) = host::handshake_place(local, peer.ip()) else {
        return;
    };
    let local = Arc::clone(local);
    thread::spawn(move || {
        if let Err(error) = serve(stream, &local, place) {
            refused(&error);
        }
        ensure(&local);
    });
}

/// What a test's listener of `pc` reads and writes, with a pairing of
/// its own.
#[cfg(test)]
pub(crate) fn test_local(pc: &crate::backup::testing::Pc) -> Arc<Local> {
    use crate::assets::AssetManager;
    use crate::constants::{ASSET_CACHE_DIR, DATABASE_FILE};
    use crate::db::connection::Database;
    Arc::new(Local {
        db: Arc::new(Database::open(&pc.context.app_dir.join(DATABASE_FILE)).unwrap()),
        assets: AssetManager::new(pc.context.app_dir.join(ASSET_CACHE_DIR)),
        app: pc.context.clone(),
        merged: Box::new(|| {}),
        noted: Box::new(|| {}),
        home: Box::new(|| Ok(true)),
        networks: Box::new(Vec::new),
        pairing: super::Pairing::default(),
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::net::UdpSocket;
    use std::sync::mpsc;

    use super::*;
    use crate::assets::AssetManager;
    use crate::backup::testing::Pc;
    use crate::constants::{ASSET_CACHE_DIR, DATABASE_FILE};
    use crate::db::connection::Database;
    use crate::integrity::ledger::{Proof, Side};
    use crate::pairing::answer::tests::{QUIET, free_epoch, heard, hold_reserved, take_reserved};
    use crate::pairing::find::{Answered, GATE_BYTES};
    use crate::pairing::pins::Role;
    use crate::pairing::wire::{self, Opening};
    use crate::pairing::{KEY_LOCKED, host::UNANSWERED};
    use crate::secure_storage;

    const OWN: [u8; 32] = [3; 32];
    const SOON: Duration = Duration::from_secs(10);
    /// A test's wait between two turns of its listener.
    const TURN: Duration = Duration::from_millis(50);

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
            locked: false,
            removal: None,
        }
    }

    #[test]
    fn listener_hears_newly_paired_guests() {
        // Paired after it last read the pins, until removed or forgotten.
        let dir = crate::test_support::scratch("listener-guests");
        std::fs::create_dir_all(&*dir).unwrap();
        let mut guests = Guests::default();
        let now = Utc::now();
        assert!(!guests.paired(&dir, now));
        pins::update(&dir, |pins| {
            pins.own = Some(pins::key_text(&wire::public_of(&OWN)));
            pins.pin(guest(1));
        })
        .unwrap();
        assert!(guests.paired(&dir, now));
        let (own, theirs) = (wire::public_of(&OWN), wire::public_of(&[1; 32]));
        assert_eq!(guests.keys, [(FindKey::new(&own, &theirs), theirs)]);
        // A guest removed here is heard while it may still hear so, and
        // no more once its removal ended, with no change to the pins.
        pins::update(&dir, |pins| {
            pins.devices[0].removal = Some(pins::Removal {
                side: pins::Removed::Here,
                at: now.to_rfc3339(),
            });
        })
        .unwrap();
        assert!(guests.paired(&dir, now));
        assert_eq!(guests.keys.len(), 1);
        let ended = now + chrono::TimeDelta::seconds(crate::constants::PAIRING_REMOVAL_KEEP_SECS);
        assert!(!guests.paired(&dir, ended));
        assert!(guests.keys.is_empty());
        // A guest forgotten is heard no more.
        pins::update(&dir, |pins| pins.devices.clear()).unwrap();
        assert!(!guests.paired(&dir, now));
        assert!(guests.keys.is_empty());
    }

    #[test]
    fn keyless_listener_reads_no_store() {
        // Without its own public key in the pins, it hears no guest either.
        let dir = crate::test_support::scratch("listener-no-own");
        std::fs::create_dir_all(&*dir).unwrap();
        pins::update(&dir, |pins| pins.pin(guest(1))).unwrap();
        let mut guests = Guests::default();
        // Paired, so it listens, but it never reads the credential store to
        // work the keys out, which only a code notes.
        assert!(guests.paired(&dir, Utc::now()));
        assert!(guests.keys.is_empty());
    }

    #[test]
    fn ended_code_frees_its_socket() {
        let pc = Pc::new("listener-ended");
        let local = test_local(&pc);
        let socket = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        *local.pairing.code.lock().unwrap() = Some(socket);
        drop_ended_code(&local);
        // Gone from its slot, which closes it. No dial checks its port, which
        // another test may hold by then.
        assert!(local.pairing.code.lock().unwrap().is_none());
    }

    /// How the device `device_id` introduces itself.
    fn introduction(device_id: &str) -> pair::Introduction {
        pair::Introduction {
            device_id: device_id.into(),
            name: device_id.to_uppercase(),
            platform: "windows".into(),
            app_version: "0.8.0".into(),
            ledger_keys: Vec::new(),
            addresses: Vec::new(),
            proofs: Vec::new(),
        }
    }

    /// Opens a code of `local` that names where `socket` takes connections.
    fn open_code(local: &Local, socket: &std::net::TcpListener) -> pair::Shown {
        local
            .pairing
            .codes
            .open(
                vec![socket.local_addr().unwrap()],
                [5; 32],
                introduction("pc"),
            )
            .unwrap()
    }

    /// A ledger that knows no device, says when a trust begins and holds it
    /// until told, as one a backup keeps busy.
    struct Holding {
        began: mpsc::Sender<()>,
        release: Mutex<mpsc::Receiver<()>>,
    }

    impl Holding {
        /// A ledger that holds each trust until the sender it gives says so,
        /// with word of when a trust began from the receiver.
        fn new() -> (Self, mpsc::Receiver<()>, mpsc::Sender<()>) {
            let (began, beginning) = mpsc::channel();
            let (release, held) = mpsc::channel();
            let holding = Self {
                began,
                release: Mutex::new(held),
            };
            (holding, beginning, release)
        }

        /// One that holds no trust, as no one can tell it.
        fn open() -> Self {
            let (holding, _, release) = Self::new();
            drop(release);
            holding
        }
    }

    impl pair::Ledger for Holding {
        fn known(&self, _: &str) -> Result<Option<HashSet<String>>> {
            Ok(Some(HashSet::new()))
        }

        fn trust(&self, _: &str, _: &HashSet<String>, _: Instant) -> Result<()> {
            let _ = self.began.send(());
            let _ = self.release.lock().unwrap().recv_timeout(SOON);
            Ok(())
        }

        fn prove(&self, _: Side, _: &pair::Introduction, _: &[u8]) -> Result<Vec<Proof>> {
            Ok(Vec::new())
        }
    }

    /// Serves a pairing from `peer` as the host does once the listener took
    /// it, with `ledger`.
    fn serve_pairing(
        mut stream: TcpStream,
        peer: SocketAddr,
        local: &Local,
        ledger: &Holding,
    ) -> Result<()> {
        // Taken without blocking, as the listener polls.
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(SOON)).unwrap();
        let opening = wire::read_opening(&mut stream)?;
        let codes = &local.pairing.codes;
        let (code, secret) = codes.secret_for(opening.pattern, peer.ip()).unwrap();
        let channel = wire::answer(stream, &opening, &OWN, Some(&secret), |_| true)?;
        let app_dir = &local.app.app_dir;
        pair::serve(codes, channel, peer.ip(), app_dir, ledger, code, || Ok(()))
    }

    /// Pairs a guest with `local`, a host of no guest yet whose listener
    /// starts as `ensure` starts it and takes the pairing as `take` does, the
    /// player letting it in, with `meanwhile` run while the host's ledger
    /// holds the trust. Hands back the host's listener.
    fn pair_holding(
        local: &Arc<Local>,
        meanwhile: impl FnOnce(&Local) + Send + 'static,
    ) -> thread::JoinHandle<Result<()>> {
        let socket = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = socket.local_addr().unwrap();
        let shown = open_code(local, &socket);
        *local.pairing.code.lock().unwrap() = Some(socket);
        let (holding, began, release) = Holding::new();
        let holding = Arc::new(holding);
        let (sent, served) = mpsc::channel();
        assert!(!local.pairing.listening.swap(true, Ordering::SeqCst));
        let listening = {
            let local = Arc::clone(local);
            thread::spawn(move || {
                let serving = Arc::clone(&local);
                let setup = Setup {
                    hear_at: Ipv4Addr::LOCALHOST,
                    homes: || vec![crate::pairing::look::LOOPBACK],
                    toward,
                    epoch: Some(free_epoch(&[])),
                    answered: Duration::from_secs(1),
                    tick: Some(TURN),
                    serve: Box::new(move |stream, peer| {
                        let (holding, sent) = (Arc::clone(&holding), sent.clone());
                        take_with(stream, peer, &serving, move |stream, local, _| {
                            let served = serve_pairing(stream, peer, local, &holding);
                            let said = served.as_ref().map(drop);
                            sent.send(said.map_err(VaultimeError::user_message))
                                .unwrap();
                            served
                        });
                    }),
                    stop: Arc::default(),
                };
                let listened = listen(&local, &setup);
                local.pairing.listening.store(false, Ordering::SeqCst);
                listened
            })
        };
        let player = {
            let local = Arc::clone(local);
            thread::spawn(move || {
                wait_until(|| {
                    matches!(
                        local.pairing.codes.status(),
                        Some(pair::Status::Asking { .. })
                    )
                });
                local.pairing.codes.answer(true).unwrap();
                began.recv_timeout(SOON).unwrap();
                meanwhile(&local);
                release.send(()).unwrap();
            })
        };
        let guest_dir = crate::test_support::scratch("listener-welcome-guest");
        std::fs::create_dir_all(&*guest_dir).unwrap();
        let stream = TcpStream::connect(address).unwrap();
        stream.set_read_timeout(Some(SOON)).unwrap();
        let opening = Opening::pairing(wire::Pattern::Typed);
        let channel =
            wire::dial(stream, &opening, &[1; 32], None, Some(&shown.typed.psk())).unwrap();
        let met = (address, None);
        let guest = Holding::open();
        pair::ask(
            channel,
            &introduction("phone"),
            met,
            &guest_dir,
            &guest,
            || Ok(()),
        )
        .unwrap();
        player.join().unwrap();
        assert_eq!(served.recv_timeout(SOON).unwrap(), Ok(()));
        listening
    }

    /// Forgets the guests of `local`, which stops its listener, and waits
    /// until every thread let go of it, so its database closes before its
    /// folder goes.
    fn let_go(local: &Arc<Local>) {
        pins::update(&local.app.app_dir, |pins| pins.devices.clear()).unwrap();
        wait_until(|| Arc::strong_count(local) == 1);
    }

    #[test]
    fn listens_through_slow_welcome() {
        let pc = Pc::new("listener-welcome");
        let local = test_local(&pc);
        // Held for a few turns, each of which would end a listener that
        // counts no welcome, as the guest is pinned only at its end.
        let listening = pair_holding(&local, |_| thread::sleep(TURN * 5));
        assert!(matches!(
            local.pairing.codes.status(),
            Some(pair::Status::Paired { .. })
        ));
        assert!(!listening.is_finished(), "the listener stopped");
        let_go(&local);
        listening.join().unwrap().unwrap();
    }

    #[test]
    fn closed_welcome_listens_again() {
        let pc = Pc::new("listener-closed");
        let local = test_local(&pc);
        // The player closes the dialog after the last check of the code, so
        // the listener stops before the guest is pinned.
        let listening = pair_holding(&local, |local| {
            local.pairing.codes.close();
            wait_until(|| !local.pairing.listening.load(Ordering::SeqCst));
        });
        listening.join().unwrap().unwrap();
        assert_eq!(pins::load(&local.app.app_dir).unwrap().guests().count(), 1);
        // Its first sync finds a listener again.
        wait_until(|| local.pairing.listening.load(Ordering::SeqCst));
        let_go(&local);
    }

    /// Whether the test's PC got its new address at home yet.
    static MOVED: AtomicBool = AtomicBool::new(false);
    /// How often the test's listener asked for the networks at home.
    static CHECKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    fn moved_homes() -> Vec<HomeNet> {
        CHECKS.fetch_add(1, Ordering::SeqCst);
        if MOVED.load(Ordering::SeqCst) {
            vec![crate::pairing::look::LOOPBACK]
        } else {
            Vec::new()
        }
    }

    /// Waits until `done`, at most `SOON`.
    fn wait_until(done: impl Fn() -> bool) {
        let until = Instant::now() + SOON;
        while !done() {
            assert!(Instant::now() < until, "waited in vain");
            thread::sleep(TURN);
        }
    }

    #[test]
    fn new_code_sees_new_address() {
        // Kept until the database closes, so its folder goes.
        let pc = Pc::new("listener-moved");
        let local = test_local(&pc);
        let socket = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        open_code(&local, &socket);
        let stop: Arc<AtomicBool> = Arc::default();
        let listening = {
            let (local, stop) = (Arc::clone(&local), Arc::clone(&stop));
            thread::spawn(move || {
                let setup = Setup {
                    hear_at: Ipv4Addr::LOCALHOST,
                    homes: moved_homes,
                    toward,
                    epoch: Some(free_epoch(&[])),
                    answered: Duration::from_secs(1),
                    tick: Some(TURN),
                    serve: Box::new(|_, _| {}),
                    stop,
                };
                listen(&local, &setup)
            })
        };
        // It checked the networks at home before the router gave this PC
        // the new address the code names, far less than a check ago.
        wait_until(|| CHECKS.load(Ordering::SeqCst) > 0);
        MOVED.store(true, Ordering::SeqCst);
        *local.pairing.code.lock().unwrap() = Some(socket);
        wait_until(|| local.pairing.code.lock().unwrap().is_none());
        thread::sleep(TURN * 3);
        assert_eq!(local.pairing.codes.status(), Some(pair::Status::Open));
        stop.store(true, Ordering::SeqCst);
        listening.join().unwrap().unwrap();
    }

    #[test]
    fn unreachable_code_ends() {
        // Kept until the database closes, so its folder goes.
        let pc = Pc::new("listener-code");
        let local = test_local(&pc);
        let socket = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        open_code(&local, &socket);
        *local.pairing.code.lock().unwrap() = Some(socket);
        // As after this PC's address in the network changed, the address
        // the code names is no longer one at home.
        let setup = Setup {
            hear_at: Ipv4Addr::LOCALHOST,
            homes: Vec::new,
            toward,
            epoch: Some(free_epoch(&[])),
            answered: Duration::from_secs(1),
            tick: Some(TURN),
            serve: Box::new(|_, _| {}),
            stop: Arc::default(),
        };
        listen(&local, &setup).unwrap();
        assert_eq!(
            local.pairing.codes.status(),
            Some(pair::Status::Ended {
                reason: pair::End::Unreachable
            })
        );
    }

    #[test]
    fn connections_only_where_needed() {
        // Needed by an open code or an answer at an address at home.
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

    /// Whether the test's host sends from outside its network at home, as
    /// through a VPN that takes the network's traffic.
    static AWAY: AtomicBool = AtomicBool::new(false);

    fn toward(_: SocketAddr) -> Option<Ipv4Addr> {
        if AWAY.load(Ordering::SeqCst) {
            Some(Ipv4Addr::new(10, 8, 0, 2))
        } else {
            Some(Ipv4Addr::LOCALHOST)
        }
    }

    /// The answer to a new probe of `key` in `epoch` from `device`, none
    /// within `wait`.
    fn look(device: &UdpSocket, key: FindKey, epoch: u64, wait: Duration) -> Option<Answered> {
        let until = Instant::now() + wait;
        while Instant::now() < until {
            let sent = find::second_of_epoch(epoch);
            let (nonce, probe) = key.probe(sent, Ipv4Addr::LOCALHOST).unwrap();
            device
                .send_to(&probe, (Ipv4Addr::LOCALHOST, key.port(epoch)))
                .unwrap();
            let answered = heard(device, QUIET)
                .iter()
                .find_map(|answer| key.read_answer(epoch, &nonce, Ipv4Addr::LOCALHOST, answer));
            if answered.is_some() {
                return answered;
            }
        }
        None
    }

    /// Dials `at` for a sync as the guest `[1; 32]`, opening with `gate`.
    fn dial(at: SocketAddrV4, gate: find::Gate) -> Result<()> {
        let stream =
            TcpStream::connect(at).map_err(|error| VaultimeError::Offline(error.to_string()))?;
        stream.set_read_timeout(Some(SOON)).unwrap();
        let host = wire::public_of(&OWN);
        wire::dial(stream, &Opening::sync(gate), &[1; 32], Some(&host), None).map(drop)
    }

    #[test]
    fn takes_connection_only_by_gate() {
        // Only where it answered, and no longer once the answer is spent or ran out.
        const ANSWERED: Duration = Duration::from_millis(300);
        let pc = Pc::new("listener");
        let app_dir = pc.context.app_dir.clone();
        pins::update(&app_dir, |pins| {
            pins.own = Some(pins::key_text(&wire::public_of(&OWN)));
            pins.pin(guest(1));
        })
        .unwrap();
        let key = FindKey::new(&wire::public_of(&OWN), &wire::public_of(&[1; 32]));
        let epoch = free_epoch(&[key]);
        let local = Arc::new(Local {
            db: Arc::new(Database::open(&app_dir.join(DATABASE_FILE)).unwrap()),
            assets: AssetManager::new(app_dir.join(ASSET_CACHE_DIR)),
            app: pc.context.clone(),
            merged: Box::new(|| {}),
            noted: Box::new(|| {}),
            home: Box::new(|| Ok(true)),
            networks: Box::new(Vec::new),
            pairing: crate::pairing::Pairing::default(),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let (sent, served) = mpsc::channel();
        let ports = take_reserved();
        let running = {
            let (local, stop) = (Arc::clone(&local), Arc::clone(&stop));
            thread::spawn(move || {
                hold_reserved(ports);
                // A keyring the player did not unlock, so a connection that
                // reads the key says so.
                secure_storage::lock_quietly(true);
                let serving = Arc::clone(&local);
                let setup = Setup {
                    hear_at: Ipv4Addr::LOCALHOST,
                    homes: || vec![crate::pairing::look::LOOPBACK],
                    toward,
                    epoch: Some(epoch),
                    answered: ANSWERED,
                    tick: Some(TURN),
                    serve: Box::new(move |stream, _| {
                        let sender = stream.peer_addr().unwrap().ip();
                        let place = host::handshake_place(&serving, sender).unwrap();
                        let served = host::serve(stream, &serving, place);
                        sent.send(served.map_err(|error| error.user_message()))
                            .unwrap();
                    }),
                    stop,
                };
                listen(&local, &setup).unwrap();
            })
        };
        let device = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let answered = look(&device, key, epoch, SOON).expect("the listener answered");
        assert_eq!(*answered.at.ip(), Ipv4Addr::LOCALHOST);
        wait_until(|| local.pairing.held(answered.at));
        // A connection without the gate of that answer ends before the host
        // reads its key, and leaves the answer to its guest.
        assert!(dial(answered.at, [7; GATE_BYTES]).is_err());
        assert_eq!(served.recv_timeout(SOON).unwrap(), Err(UNANSWERED.into()));
        // With it, it gets past the gate, here to the key the store keeps.
        assert!(dial(answered.at, key.gate(&answered)).is_err());
        assert_eq!(served.recv_timeout(SOON).unwrap(), Err(KEY_LOCKED.into()));
        // The answer is spent, so the listener takes no connection there once
        // no other answer there waits, as one to a probe the test sent again
        // while a busy machine answered late.
        wait_until(|| {
            !local
                .pairing
                .tickets
                .pending(Instant::now())
                .contains(&answered.at)
        });
        wait_until(|| !local.pairing.binds(answered.at));
        // From outside home it answers nothing.
        AWAY.store(true, Ordering::SeqCst);
        assert_eq!(look(&device, key, epoch, QUIET * 6), None);
        AWAY.store(false, Ordering::SeqCst);
        // An answer no guest takes up stops taking connections once it ran
        // out.
        let unused = look(&device, key, epoch, SOON).expect("the listener answered");
        wait_until(|| local.pairing.held(unused.at));
        thread::sleep(ANSWERED);
        wait_until(|| !local.pairing.binds(unused.at));
        stop.store(true, Ordering::SeqCst);
        running.join().unwrap();
        assert!(served.try_recv().is_err(), "a connection reached the host");
    }
}
