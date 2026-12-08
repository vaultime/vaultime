// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The host's listener. It runs only while a code is open or a guest is
//! paired, on this PC's address at home and the port it picked once, and
//! hands each connection to `host`.

use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use log::{info, warn};

use super::device::Local;
use super::host::{self, port};
use super::net::home_address;
use super::{pair, pins};
use crate::constants::{
    PAIRING_ADDRESS_CHECK_SECS, PAIRING_GUEST_LISTEN_TICK_MS, PAIRING_HANDSHAKE_SECS,
    PAIRING_LISTEN_TICK_MS, PAIRING_LOG_EVERY_SECS,
};
use crate::error::{Result, VaultimeError};

const TICK: Duration = Duration::from_millis(PAIRING_LISTEN_TICK_MS);
const GUEST_TICK: Duration = Duration::from_millis(PAIRING_GUEST_LISTEN_TICK_MS);
// A guest's connection waits through a handshake for its first answer, so
// a look now and then leaves it most of that time.
const _: () = assert!(PAIRING_GUEST_LISTEN_TICK_MS * 4 <= PAIRING_HANDSHAKE_SECS * 1_000);
const ADDRESS_CHECK: Duration = Duration::from_secs(PAIRING_ADDRESS_CHECK_SECS);
const LOG_EVERY: Duration = Duration::from_secs(PAIRING_LOG_EVERY_SECS);

static RUNNING: AtomicBool = AtomicBool::new(false);
static LAST_LOGGED: Mutex<Option<Instant>> = Mutex::new(None);

/// Whether a guest is paired, as the pins said when they were read last.
#[derive(Default)]
struct Guests {
    /// The revision of the pins they were read at.
    read_at: Option<u64>,
    paired: bool,
}

impl Guests {
    /// Reads the pins again only once they changed, as the listener asks
    /// at every look. Pins that do not read keep the listener
    /// going, which a guest's sync then needs.
    fn paired(&mut self, app_dir: &Path) -> bool {
        let revision = pins::revision();
        if self.read_at != Some(revision) {
            self.read_at = Some(revision);
            self.paired = match pins::load(app_dir) {
                Ok(pins) => pins.guests().next().is_some(),
                Err(_) => true,
            };
        }
        self.paired
    }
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

/// The wait before the next look, short only while a player waits for a
/// device to pair, as a PC with a paired phone listens all day.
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
        match listened {
            // A code opened just as the loop let go starts it again.
            Ok(()) => ensure(&local),
            Err(error) => warn!("the listener for paired devices stopped: {error}"),
        }
    });
}

fn listen(local: &Arc<Local>) -> Result<()> {
    let port = port(&local.app.app_dir)?;
    let mut bound: Option<(Ipv4Addr, TcpListener)> = None;
    let mut checked: Option<Instant> = None;
    let mut guests = Guests::default();
    while wanted(local, &mut guests) {
        if checked.is_none_or(|checked| checked.elapsed() >= ADDRESS_CHECK) {
            checked = Some(Instant::now());
            let address = home_address();
            if bound.as_ref().map(|(bound, _)| *bound) != address {
                bound = address.and_then(|address| bind(address, port));
            }
        }
        let Some((_, listener)) = &bound else {
            thread::sleep(tick());
            continue;
        };
        match listener.accept() {
            Ok((stream, peer)) => take(stream, peer, local),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => thread::sleep(tick()),
            Err(error) => {
                warn!("the listener for paired devices could not take a connection: {error}");
                thread::sleep(tick());
            }
        }
    }
    info!("no paired device needs this PC to listen any longer");
    Ok(())
}

fn bind(address: Ipv4Addr, port: u16) -> Option<(Ipv4Addr, TcpListener)> {
    match TcpListener::bind((address, port)).and_then(|listener| {
        listener.set_nonblocking(true)?;
        Ok(listener)
    }) {
        Ok(listener) => {
            info!("listening for paired devices at {address}:{port}");
            Some((address, listener))
        }
        Err(error) => {
            warn!("could not listen for paired devices at {address}:{port}: {error}");
            None
        }
    }
}

fn refused(peer: SocketAddr, error: &VaultimeError) {
    let mut last = LAST_LOGGED.lock().unwrap_or_else(PoisonError::into_inner);
    if last.is_none_or(|last| last.elapsed() >= LOG_EVERY) {
        *last = Some(Instant::now());
        info!("refused a connection from {peer}: {error}");
    }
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
    use crate::pairing::pins::{Pin, Role};

    #[test]
    fn the_listener_sees_a_guest_paired_after_it_last_read_the_pins() {
        let dir = crate::test_support::scratch("listener-guests");
        std::fs::create_dir_all(&*dir).unwrap();
        let mut guests = Guests::default();
        assert!(!guests.paired(&dir));
        pins::update(&dir, |pins| {
            pins.pin(Pin {
                role: Role::Guest,
                device_id: "phone".into(),
                name: "Pixel".into(),
                platform: "android".into(),
                key: pins::key_text(&[1; 32]),
                addresses: Vec::new(),
                paired_at: "2026-12-03T01:00:00Z".into(),
                last_sync: None,
                last_error: None,
                waiting: None,
            });
        })
        .unwrap();
        assert!(guests.paired(&dir));
    }
}
