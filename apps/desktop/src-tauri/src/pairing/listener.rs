// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The host's listener. It runs only while a code is open or a guest is
//! paired, on this PC's address at home and the port it picked once, and
//! hands each connection to `host`.

use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use log::{info, warn};

use super::device::Local;
use super::host::{self, home_address, port};
use super::{pair, pins};
use crate::constants::{
    PAIRING_ADDRESS_CHECK_SECS, PAIRING_LISTEN_TICK_MS, PAIRING_LOG_EVERY_SECS,
};
use crate::error::{Result, VaultimeError};

const TICK: Duration = Duration::from_millis(PAIRING_LISTEN_TICK_MS);
const ADDRESS_CHECK: Duration = Duration::from_secs(PAIRING_ADDRESS_CHECK_SECS);
const LOG_EVERY: Duration = Duration::from_secs(PAIRING_LOG_EVERY_SECS);

static RUNNING: AtomicBool = AtomicBool::new(false);
static LAST_LOGGED: Mutex<Option<Instant>> = Mutex::new(None);

/// Whether a code is open or a guest is paired. Pins that do not read keep
/// the listener going, which a guest's sync then needs.
fn wanted(local: &Local) -> bool {
    pair::status().is_some_and(|status| {
        status == pair::Status::Open || matches!(status, pair::Status::Asking { .. })
    }) || match pins::load(&local.app.app_dir) {
        Ok(pins) => pins.guests().next().is_some(),
        Err(_) => true,
    }
}

/// Starts the listener unless it runs, when a code is open or a guest is
/// paired. It stops by itself once neither is so.
pub fn ensure(local: &Arc<Local>) {
    if !wanted(local) || RUNNING.swap(true, Ordering::SeqCst) {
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
    while wanted(local) {
        if checked.is_none_or(|checked| checked.elapsed() >= ADDRESS_CHECK) {
            checked = Some(Instant::now());
            let address = home_address();
            if bound.as_ref().map(|(bound, _)| *bound) != address {
                bound = address.and_then(|address| bind(address, port));
            }
        }
        let Some((_, listener)) = &bound else {
            thread::sleep(TICK);
            continue;
        };
        match listener.accept() {
            Ok((stream, peer)) => take(stream, peer, local),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => thread::sleep(TICK),
            Err(error) => {
                warn!("the listener for paired devices could not take a connection: {error}");
                thread::sleep(TICK);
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
