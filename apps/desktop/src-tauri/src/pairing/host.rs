// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The host's side of a connection from a guest: a pairing while a code is
//! open and a sync of a pinned guest, nothing else. A sync gets to its
//! handshake only by the gate of an answer the host gave lately
//! (`tickets`), and only the guest answered then gets past it. A
//! connection holds one of a few places for handshakes, at most a couple of
//! them for each address, and only the handshake's time, until the guest's
//! first frame decrypts. Then it takes
//! one of a few places for syncs and pairings and the time a whole sync may
//! take. A guest's sync waits for the one before it of the same guest to
//! merge. A guest whose pairing ended hears farewell in place of a sync.

use std::cell::{Cell, RefCell};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use chrono::Utc;
use log::info;

use super::device::{self, Local};
use super::net::home_networks;
use super::pins::{self, Pin, Removed, Role};
use super::sync::{self, Hello, UNPAIRED};
use super::turns::Turn;
use super::wire::{self, Key, Limits, Opening, Pattern, Timed};
use super::{KeyTrouble, Reading, log_name, own_key, pair};
use crate::backup::cloud_merge::AutoMerge;
use crate::backup::paired;
use crate::constants::{
    PAIRING_BACKUP_MIN_AGE_SECS, PAIRING_CONNECTION_SECS, PAIRING_HANDSHAKE_SECS,
    PAIRING_HANDSHAKES_AT_ONCE, PAIRING_HANDSHAKES_PER_SENDER, PAIRING_IDLE_SECS,
    PAIRING_SYNC_QUEUE_SECS, PAIRING_SYNCS_AT_ONCE,
};
use crate::error::{Result, VaultimeError};

#[cfg(test)]
thread_local! {
    /// How long a test's host lets a guest's sync wait for its turn.
    pub(super) static TEST_QUEUE: std::cell::Cell<Option<Duration>> = const { std::cell::Cell::new(None) };
    /// How long a test's host gives a connection before it proved itself.
    pub(super) static TEST_SHAKE: std::cell::Cell<Option<Duration>> = const { std::cell::Cell::new(None) };
}

/// Holds a guest's turn as a sync of it would.
#[cfg(test)]
pub(super) fn hold_turn(local: &Local, guest: Key) -> Turn<Key> {
    local
        .pairing
        .of_guests
        .take(guest, Duration::ZERO)
        .expect("a free turn")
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

/// Holds one of a few places, given back when dropped.
struct Place(Arc<AtomicUsize>);

impl Place {
    fn take(count: &Arc<AtomicUsize>, most: usize) -> Option<Self> {
        count
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |taken| {
                (taken < most).then_some(taken + 1)
            })
            .ok()
            .map(|_| Self(Arc::clone(count)))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Holds one of the places for handshakes, given back when dropped.
pub struct Shaking {
    senders: Arc<Mutex<Vec<IpAddr>>>,
    sender: IpAddr,
}

impl Drop for Shaking {
    fn drop(&mut self) {
        let mut shaking = self.senders.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(place) = shaking.iter().position(|sender| *sender == self.sender) {
            shaking.swap_remove(place);
        }
    }
}

/// A place in the handshakes `local` serves for one more connection from
/// `sender`, none while all are taken or that address holds its share.
pub fn handshake_place(local: &Local, sender: IpAddr) -> Option<Shaking> {
    let senders = &local.pairing.handshakes;
    let mut shaking = senders.lock().unwrap_or_else(PoisonError::into_inner);
    let held = shaking.iter().filter(|held| **held == sender).count();
    if shaking.len() >= PAIRING_HANDSHAKES_AT_ONCE || held >= PAIRING_HANDSHAKES_PER_SENDER {
        return None;
    }
    shaking.push(sender);
    Some(Shaking {
        senders: Arc::clone(senders),
        sender,
    })
}

/// Gives the ticket of the answer that led a test's guest `guest` to
/// `stream` (`look::TestFind::At`), once it dialed, as the listener answers
/// only a look a guest makes in its turn of syncs. Given before, the ticket
/// could run out while the guest waits for that turn.
#[cfg(test)]
pub(super) fn answer_dialed(local: &Local, stream: &TcpStream, guest: &Key) {
    if let Ok(SocketAddr::V4(to)) = stream.local_addr() {
        give_test_ticket(local, to, guest);
    }
}

#[cfg(test)]
fn give_test_ticket(local: &Local, to: std::net::SocketAddrV4, guest: &Key) {
    let own = own_key(Reading::Background).expect("a test's key");
    let key = super::find::FindKey::new(&wire::public_of(&own), guest);
    let until = Instant::now() + Duration::from_secs(crate::constants::PAIRING_ANSWERED_SECS);
    local
        .pairing
        .tickets
        .give(key, *guest, super::look::test_answered(to), until);
}

/// An address of its own for each connection a test serves, as its guests
/// all dial from loopback, which holds only one sender's places.
#[cfg(test)]
pub(super) fn test_sender() -> IpAddr {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    std::net::Ipv4Addr::from(0x0AC8_0000 | (next & 0xFFFF)).into()
}

/// Serves one connection as the listener would once it answered the look
/// of `guest`.
#[cfg(test)]
pub(crate) fn serve_one(stream: TcpStream, local: &Local, guest: &Key) -> Result<()> {
    answer_dialed(local, &stream, guest);
    let place = handshake_place(local, test_sender()).expect("a free place");
    serve(stream, local, place)
}

/// What a connection holds until the guest's first frame proves it, and
/// after.
struct Proving {
    handshake: Option<Shaking>,
    syncing: Option<Place>,
    /// The syncs the host serves now, of which this one takes a place.
    syncs: Arc<AtomicUsize>,
    limits: Limits,
    accepted: Instant,
}

impl Proving {
    /// Trades the place in the handshakes for one in the syncs, and gives
    /// the connection the time a whole sync may take.
    fn proven(&mut self) -> Result<()> {
        self.syncing = Some(
            Place::take(&self.syncs, PAIRING_SYNCS_AT_ONCE)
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

pub fn serve(stream: TcpStream, local: &Local, handshake: Shaking) -> Result<()> {
    let accepted = Instant::now();
    let shake = handshake_time();
    let limits = Limits::new(shake, accepted + shake);
    let to = stream
        .local_addr()
        .map_err(|error| VaultimeError::Offline(error.to_string()))?;
    let sender = stream
        .peer_addr()
        .map_err(|error| VaultimeError::Offline(error.to_string()))?
        .ip();
    let mut stream = Timed::new(stream, limits.clone())?;
    let opening = wire::read_opening(&mut stream)?;
    let mut proving = Proving {
        handshake: Some(handshake),
        syncing: None,
        syncs: Arc::clone(&local.pairing.syncs),
        limits,
        accepted,
    };
    if opening.pattern == Pattern::Sync {
        // A guest's sync runs in the background here, so its merge never
        // asks the store.
        return crate::secure_storage::quietly(|| {
            serve_gated(stream, &opening, to, local, &mut proving)
        });
    }
    // Only while a code is open, whose opening read the key.
    let codes = &local.pairing.codes;
    let (code, secret) = codes
        .secret_for(opening.pattern, sender)
        .ok_or_else(|| VaultimeError::Invalid("No code is open to pair with.".into()))?;
    let own = own_key(Reading::Background)?;
    let channel = wire::answer(stream, &opening, &own, Some(&secret), |_| true)
        .inspect_err(|error| codes.failed_try(sender, error))?;
    pair::serve(
        codes,
        channel,
        sender,
        &local.app.app_dir,
        &*local.db,
        code,
        || proving.proven(),
    )
}

/// What a sync gets that opened with no gate of an answer this host gave.
pub(super) const UNANSWERED: &str = "A sync this computer gave no answer for.";

/// Serves a sync that came to `to` once the gate it opened with takes a
/// ticket, and only for the guest that ticket answered. A key the store
/// would not give without asking is noted on that guest's pin.
fn serve_gated(
    stream: Timed,
    opening: &Opening,
    to: SocketAddr,
    local: &Local,
    proving: &mut Proving,
) -> Result<()> {
    let ticket = opening
        .gate
        .and_then(|gate| local.pairing.tickets.take(&gate, to, Instant::now()))
        .ok_or_else(|| VaultimeError::Invalid(UNANSWERED.into()))?;
    let own = own_key(Reading::Background).map_err(|trouble| {
        let locked = matches!(trouble, KeyTrouble::Locked);
        let error = VaultimeError::from(trouble);
        let noted = pins::update(&local.app.app_dir, |pins| {
            if let Some(pin) = pins.guest_with_mut(&ticket.guest) {
                pin.last_error = Some(error.user_message());
                pin.locked = locked;
            }
        });
        if noted.is_ok() {
            (local.noted)();
        }
        error
    })?;
    // A guest removed since gets as far as hearing so.
    let channel = wire::answer(stream, opening, &own, None, |remote| {
        *remote == ticket.guest
    })?;
    serve_sync(channel, local, proving)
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
        // for again, so what the pin said of it stands, also where a failed
        // half of that sync followed it.
        None => pin
            .last_error
            .take()
            .filter(|said| said.starts_with(NOT_MERGED))
            .map(|_| NOT_MERGED.to_owned()),
    };
    if let Some(merged) = merged {
        pin.waiting =
            (!matches!(merged.outcome, "merged" | "error")).then(|| merged.outcome.to_owned());
    }
}

/// Why a guest removed while its sync waited for its turn tries again.
const REMOVED_MEANWHILE: &str = "That device was removed meanwhile.";

/// The turn of the guest with `key`, which lasts through its merge and
/// its note.
pub(super) fn turn_of(local: &Local, key: Key) -> Result<Turn<Key>> {
    local.pairing.reached(super::Step::AsksForTurn);
    let turn = local
        .pairing
        .of_guests
        .take(key, queue_wait())
        .ok_or_else(|| VaultimeError::Busy("That device syncs already.".into()))?;
    local.pairing.reached(super::Step::TookTurn);
    Ok(turn)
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
        Ok(pin) => pin,
        Err(error) => {
            sync::turn_away(&mut channel, &error);
            return Err(error);
        }
    };
    if pin.removal.is_some() {
        return part(channel, local, proving, &pin);
    }
    // Read again once its turn came, as the player may have removed it
    // meanwhile or a sync before noted what waits.
    let pin = RefCell::new(pin);
    let addresses = home_networks()
        .iter()
        .map(|net| net.address.to_string())
        .collect();
    let device_id = pin.borrow().device_id.clone();
    let mut syncing: Option<Turn<Key>> = None;
    // A first message someone recorded and sent again gets this far, but
    // never past the guest's first frame.
    let proven = Cell::new(false);
    let limits = proving.limits.clone();
    let served = sync::serve(
        &mut channel,
        &Hello { addresses },
        || {
            // Only now did the guest prove itself, so only now does it count,
            // with the time a whole sync may take, its wait for a turn too.
            proving.proven()?;
            proven.set(true);
            // Its turn lasts through the merge and its note, so the next sync
            // of it, like the one after a phone's read, names what that merge
            // took in.
            syncing = Some(turn_of(local, key)?);
            *pin.borrow_mut() = pinned()?;
            if pin.borrow().removal.is_some() {
                // Its next try hears it.
                return Err(VaultimeError::Busy(REMOVED_MEANWHILE.into()));
            }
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
        || limits.renew(Duration::from_secs(PAIRING_CONNECTION_SECS)),
    );
    let served = match served {
        Ok(sync::Served::Exchanged(exchange)) => Ok(exchange.split()),
        Ok(sync::Served::Farewell) => {
            return removed_there(channel, local, proving, &device_id);
        }
        Err(error) => Err(error),
    };
    drop(channel);
    // Nothing of a connection that never proved itself reaches the pin.
    if !proven.get() {
        return served.and_then(|(_, went)| went);
    }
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
        // It read the key to get here.
        kept.locked = false;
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

/// Says farewell to the guest `pin` names, whose pairing ended, once its
/// first frame proved it. A guest removed here that heard it leaves no pin
/// behind.
fn part(
    mut channel: wire::Channel<Timed>,
    local: &Local,
    proving: &mut Proving,
    pin: &Pin,
) -> Result<()> {
    let key = *channel.remote();
    let mut syncing = None;
    let parted = sync::part(&mut channel, || {
        proving.proven()?;
        // A sync of it that still merges goes first.
        syncing = Some(turn_of(local, key)?);
        Ok(())
    });
    drop(channel);
    parted?;
    if pin.removed() == Some(Removed::Here) {
        let heard = |kept: &Pin| kept.key == pin.key && kept.removed() == Some(Removed::Here);
        if device::forget(&local.app, Role::Guest, &pin.device_id, heard)? {
            info!(
                "the paired {} heard that this computer removed it",
                log_name(&pin.device_id)
            );
            (local.noted)();
        }
    }
    drop(syncing);
    Ok(())
}

/// Keeps on the pin of the guest `device_id` that it removed this
/// computer, as it said in place of its first frame, which proves it,
/// confirms it once the pin keeps it and lets go of what it handed over.
fn removed_there(
    mut channel: wire::Channel<Timed>,
    local: &Local,
    proving: &mut Proving,
    device_id: &str,
) -> Result<()> {
    let key = *channel.remote();
    let mut syncing = None;
    let kept = proving.proven().and_then(|()| {
        syncing = Some(turn_of(local, key)?);
        pins::update(&local.app.app_dir, |pins| {
            if let Some(kept) = pins.guest_with_mut(&key) {
                kept.note_removed(Removed::There);
            }
            pins.holds(device_id)
        })
    });
    if let Err(error) = &kept {
        sync::turn_away(&mut channel, error);
    }
    let holds = kept?;
    info!("the paired {} removed this computer", log_name(device_id));
    (local.noted)();
    // Before letting go, which may wait for a merge, as the guest waits
    // only so long.
    let confirmed = sync::farewell(&mut channel);
    device::let_go_unless(&local.app, holds, device_id);
    drop(syncing);
    confirmed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sender_cannot_take_every_place() {
        let pc = crate::backup::testing::Pc::new("places");
        let local = super::super::listener::test_local(&pc);
        let busy: IpAddr = [10, 99, 0, 1].into();
        let other: IpAddr = [10, 99, 0, 2].into();
        let held: Vec<Shaking> = (0..PAIRING_HANDSHAKES_PER_SENDER)
            .map(|_| handshake_place(&local, busy).expect("a free place"))
            .collect();
        assert!(handshake_place(&local, busy).is_none());
        // Another device still gets in.
        let theirs = handshake_place(&local, other).expect("a place of its own");
        drop(held);
        assert!(handshake_place(&local, busy).is_some());
        drop(theirs);
    }

    #[test]
    fn combined_note_keeps_not_merged() {
        let mut pin = pins::Pin {
            role: pins::Role::Guest,
            device_id: "phone".into(),
            name: "Phone".into(),
            platform: "android".into(),
            key: String::new(),
            addresses: Vec::new(),
            paired_at: "2026-12-03T01:00:00Z".into(),
            last_sync: None,
            last_error: Some(NOT_MERGED.into()),
            waiting: None,
            networks: Vec::new(),
            locked: false,
            removal: None,
        };
        // The half of that sync that failed too, as one kept back.
        note_failed_half(&mut pin, &VaultimeError::Locked("Kept back.".into()));
        note_merged(&mut pin, None, "later".into());
        assert_eq!(pin.last_error.as_deref(), Some(NOT_MERGED));
    }

    #[test]
    fn unmerged_note_waits_for_newer() {
        // The pin keeps it while syncs bring no newer backup.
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
            networks: Vec::new(),
            locked: false,
            removal: None,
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
