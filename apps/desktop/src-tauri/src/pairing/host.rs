// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The host's side of a connection from a guest: a pairing while a code is
//! open and a sync of a pinned guest, nothing else. A connection holds one
//! of a few places for handshakes, and only the handshake's time, until the
//! guest's first frame decrypts. Then it takes one of a few places for
//! syncs and pairings and the time a whole sync may take. A guest's sync
//! waits for the one before it of the same guest to merge.

use std::cell::RefCell;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use chrono::Utc;

use super::device::Local;
use super::pins::{self, Pin};
use super::sync::{self, Hello, UNPAIRED};
use super::turns::{Turn, Turns};
use super::wire::{self, Key, Limits, Pattern, Timed};
use super::{own_key, pair};
use crate::backup::cloud_merge::AutoMerge;
use crate::backup::paired;
use crate::constants::{
    PAIRING_BACKUP_MIN_AGE_SECS, PAIRING_CONNECTION_SECS, PAIRING_HANDSHAKE_SECS,
    PAIRING_HANDSHAKES_AT_ONCE, PAIRING_IDLE_SECS, PAIRING_PORT_HIGHEST, PAIRING_PORT_LOWEST,
    PAIRING_SYNC_QUEUE_SECS, PAIRING_SYNCS_AT_ONCE,
};
use crate::error::{Result, VaultimeError};

/// An address in a range no network routes, to find the one this PC sends
/// from without sending anything.
const PROBE: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), 9);

static HANDSHAKES: AtomicUsize = AtomicUsize::new(0);
static SYNCS: AtomicUsize = AtomicUsize::new(0);
/// The guests syncing now, by key.
static SYNCING: Turns<Key> = Turns::new();

#[cfg(test)]
thread_local! {
    /// How long a test's host lets a guest's sync wait for its turn.
    pub(super) static TEST_QUEUE: std::cell::Cell<Option<Duration>> = const { std::cell::Cell::new(None) };
    /// How long a test's host gives a connection before it proved itself.
    pub(super) static TEST_SHAKE: std::cell::Cell<Option<Duration>> = const { std::cell::Cell::new(None) };
}

/// Holds a guest's turn as a sync of it would.
#[cfg(test)]
pub(super) fn hold_turn(guest: Key) -> Turn<Key> {
    SYNCING.take(guest, Duration::ZERO).expect("a free turn")
}

fn handshake_time() -> Duration {
    #[cfg(test)]
    if let Some(shake) = TEST_SHAKE.get() {
        return shake;
    }
    Duration::from_secs(PAIRING_HANDSHAKE_SECS)
}

fn queue_wait() -> Duration {
    #[cfg(test)]
    if let Some(wait) = TEST_QUEUE.get() {
        return wait;
    }
    Duration::from_secs(PAIRING_SYNC_QUEUE_SECS)
}

/// This PC's address in the network at home: the one it sends from on its
/// default route, when that is a private one. Mesh VPN ranges and link-local
/// addresses are left out, and so are adapters without a default route,
/// like those of virtual machines.
pub fn home_address() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect(PROBE).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(address) if address.is_private() => Some(address),
        _ => None,
    }
}

/// The port this PC listens on, picked once from a range most programs
/// leave free.
pub fn port(app_dir: &std::path::Path) -> Result<u16> {
    if let Some(port) = pins::load(app_dir)?.port {
        return Ok(port);
    }
    pins::update(app_dir, |pins| {
        *pins.port.get_or_insert_with(|| {
            let mut bytes = [0; 2];
            let _ = getrandom::fill(&mut bytes);
            let span = PAIRING_PORT_HIGHEST - PAIRING_PORT_LOWEST + 1;
            PAIRING_PORT_LOWEST + u16::from_be_bytes(bytes) % span
        })
    })
}

/// Holds one of a few places, given back when dropped.
pub struct Place(&'static AtomicUsize);

impl Place {
    fn take(count: &'static AtomicUsize, most: usize) -> Option<Self> {
        count
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |taken| {
                (taken < most).then_some(taken + 1)
            })
            .ok()
            .map(|_| Self(count))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A place for one more connection in its handshake, none while all are
/// taken.
pub fn handshake_place() -> Option<Place> {
    Place::take(&HANDSHAKES, PAIRING_HANDSHAKES_AT_ONCE)
}

/// Serves one connection as the listener would.
#[cfg(test)]
pub(crate) fn serve_one(stream: TcpStream, local: &Local) -> Result<()> {
    let place = handshake_place().expect("a free place");
    serve(stream, local, place)
}

/// What a connection holds until the guest's first frame proves it, and
/// after.
struct Proving {
    handshake: Option<Place>,
    syncing: Option<Place>,
    limits: Limits,
    accepted: Instant,
}

impl Proving {
    /// Trades the place in the handshakes for one in the syncs, and gives
    /// the connection the time a whole sync may take.
    fn proven(&mut self) -> Result<()> {
        self.syncing = Some(
            Place::take(&SYNCS, PAIRING_SYNCS_AT_ONCE)
                .ok_or_else(|| VaultimeError::Busy("Too many devices sync at once.".into()))?,
        );
        self.handshake = None;
        self.limits.set(
            Duration::from_secs(PAIRING_IDLE_SECS),
            self.accepted + Duration::from_secs(PAIRING_CONNECTION_SECS),
        );
        Ok(())
    }
}

pub fn serve(stream: TcpStream, local: &Local, handshake: Place) -> Result<()> {
    let accepted = Instant::now();
    let shake = handshake_time();
    let limits = Limits::new(shake, accepted + shake);
    let stream = Timed::new(stream, limits.clone())?;
    let own = own_key()?;
    let mut asked = None;
    let mut code = None;
    let answered = wire::answer(
        stream,
        &own,
        |pattern| {
            asked = Some(pattern);
            pair::secret_for(pattern).map(|(open, secret)| {
                code = Some(open);
                secret
            })
        },
        // A sync of a key no longer pinned gets as far as hearing so.
        |_, _| true,
    );
    let (pattern, channel) = match answered {
        Ok(answered) => answered,
        Err(error) => {
            if matches!(asked, Some(Pattern::Scanned | Pattern::Typed)) {
                pair::failed_try(&error);
            }
            return Err(error);
        }
    };
    let mut proving = Proving {
        handshake: Some(handshake),
        syncing: None,
        limits,
        accepted,
    };
    match (pattern, code) {
        (Pattern::Sync, _) => serve_sync(channel, local, &mut proving),
        (_, Some(code)) => pair::serve(channel, &local.app.app_dir, &*local.db, code, || {
            proving.proven()
        }),
        _ => Err(VaultimeError::Invalid(
            "No code is open to pair with.".into(),
        )),
    }
}

/// What a pin notes of a backup it handed over that did not merge.
pub(super) const NOT_MERGED: &str = "What it handed over did not merge here, and the log says why. A sync tries again once that may help.";

/// Notes on the pin of a sync that went through how the backup it handed
/// over fared, `merged` none when nothing came or it waits as it did.
/// Adds to what `pin` noted of the merge why a half of the sync with it
/// failed. A busy side is no failure of the sync.
pub(super) fn note_failed_half(pin: &mut pins::Pin, error: &VaultimeError) {
    if matches!(error, VaultimeError::Busy(_)) {
        return;
    }
    let message = error.user_message();
    pin.last_error = Some(match pin.last_error.take() {
        Some(before) => format!("{before} {message}"),
        None => message,
    });
}

pub(super) fn note_merged(pin: &mut pins::Pin, merged: Option<&AutoMerge>, now: String) {
    pin.last_sync = Some(now);
    pin.last_error = match merged {
        Some(merged) => (merged.outcome == "error").then(|| NOT_MERGED.to_owned()),
        // A backup refused for what it holds stays held and is not asked
        // for again, so what the pin said of it stands.
        None => pin.last_error.take().filter(|said| said == NOT_MERGED),
    };
    if let Some(merged) = merged {
        pin.waiting =
            (!matches!(merged.outcome, "merged" | "error")).then(|| merged.outcome.to_owned());
    }
}

fn serve_sync(
    mut channel: wire::Channel<Timed>,
    local: &Local,
    proving: &mut Proving,
) -> Result<()> {
    let key = *channel.remote();
    let pinned = || -> Result<Pin> {
        pins::load(&local.app.app_dir)?
            .guest_with(&key)
            .cloned()
            .ok_or_else(|| VaultimeError::Invalid(UNPAIRED.into()))
    };
    let pin = match pinned() {
        // Read again once its turn came, as the player may have removed
        // it meanwhile or a sync before noted what waits.
        Ok(pin) => RefCell::new(pin),
        Err(error) => {
            sync::turn_away(&mut channel, &error);
            return Err(error);
        }
    };
    let addresses = home_address()
        .map(|address| {
            port(&local.app.app_dir).map(|port| vec![SocketAddr::from((address, port)).to_string()])
        })
        .transpose()?
        .unwrap_or_default();
    let device_id = pin.borrow().device_id.clone();
    let mut syncing: Option<Turn<Key>> = None;
    let served = sync::serve(
        &mut channel,
        &Hello { addresses },
        || {
            // Only now did the guest prove itself, so only now does it count,
            // with the time a whole sync may take, its wait for a turn too.
            proving.proven()?;
            // Its turn lasts through the merge and its note, so the next sync
            // of it, like the one after a phone's read, names what that merge
            // took in.
            syncing = Some(
                SYNCING
                    .take(key, queue_wait())
                    .ok_or_else(|| VaultimeError::Busy("That device syncs already.".into()))?,
            );
            *pin.borrow_mut() = pinned()?;
            paired::outgoing(
                &local.db,
                &local.assets,
                &local.app,
                Duration::from_secs(PAIRING_BACKUP_MIN_AGE_SECS),
            )
        },
        &local.app.app_dir,
        &device_id,
        // The database waits on a merge or a backup, so it is read only
        // once the guest proved itself and has the time of a sync.
        || paired::since(&local.db, &local.app.app_dir, &device_id),
    )
    .map(sync::Exchange::split);
    drop(channel);
    let pin = pin.into_inner();
    let merged = match &served {
        Ok((Some(_), _)) => paired::merge_received(
            &local.db,
            &local.assets,
            &local.app,
            &pin.device_id,
            Some(pin.name.clone()),
        ),
        _ => None,
    };
    let now = Utc::now().to_rfc3339();
    let noted = pins::update(&local.app.app_dir, |pins| {
        let Some(kept) = pins
            .devices
            .iter_mut()
            .find(|kept| kept.role == pin.role && kept.device_id == pin.device_id)
        else {
            return;
        };
        match &served {
            Ok((_, went)) => {
                note_merged(kept, merged.as_ref(), now);
                if let Err(error) = went {
                    note_failed_half(kept, error);
                }
            }
            // A busy host turned it away, which is no failure of the sync.
            Err(VaultimeError::Busy(_)) => {}
            Err(error) => kept.last_error = Some(error.user_message()),
        }
    });
    drop(syncing);
    (local.noted)();
    if merged.is_some_and(|merged| merged.sessions_added + merged.sessions_grown > 0) {
        (local.merged)();
    }
    served?.1?;
    noted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_keeps_saying_a_backup_did_not_merge_while_nothing_newer_came() {
        let mut pin = pins::Pin {
            role: pins::Role::Guest,
            device_id: "phone".into(),
            name: "Phone".into(),
            platform: "android".into(),
            key: String::new(),
            addresses: Vec::new(),
            paired_at: "2026-12-03T01:00:00Z".into(),
            last_sync: None,
            last_error: None,
            waiting: None,
        };
        let refused = AutoMerge {
            device_id: "phone".into(),
            name: None,
            backup_id: "b1".into(),
            outcome: "error",
            sessions_added: 0,
            sessions_grown: 0,
        };
        note_merged(&mut pin, Some(&refused), "now".into());
        assert_eq!(pin.last_error.as_deref(), Some(NOT_MERGED));
        note_merged(&mut pin, None, "later".into());
        assert_eq!(pin.last_error.as_deref(), Some(NOT_MERGED));
        // A sync that failed before and went through now says nothing.
        pin.last_error = Some("The computer could not be reached.".into());
        note_merged(&mut pin, None, "then".into());
        assert_eq!(pin.last_error, None);
        let merged = AutoMerge {
            outcome: "merged",
            ..refused
        };
        pin.last_error = Some(NOT_MERGED.into());
        note_merged(&mut pin, Some(&merged), "at last".into());
        assert_eq!(pin.last_error, None);
    }
}
