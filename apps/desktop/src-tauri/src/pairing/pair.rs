// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Pairing itself. The host opens a code, the guest dials with it and
//! introduces itself, the player lets it in on the host, the host
//! introduces itself back and the guest accepts it. The host pins the guest
//! and says so, then the guest pins the host and confirms, and a host that
//! hears no confirmation takes its pin away again. Each side decides once:
//! the guest's Cancel counts until it accepts, the host's closed code until
//! the guest accepted, and the player's first answer stands. Each side signs the handshake
//! with its ledger keys. A device whose id the other trusts keys for counts
//! as that device only with a signature by one of them, else it pairs with
//! its keys left for the player to confirm, never in place of a device
//! paired with another key, and never as this device.

use std::collections::HashSet;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::code::{ScanCode, TypedCode};
use super::pins::{self, KnownNet, Pin, Role, key_text};
use super::wire::{Channel, KEY_BYTES, Key, Pattern};
use crate::assets::is_plain_name;
use crate::constants::{
    MAX_LEDGER_KEYS_PER_PC, PAIRING_APPROVE_SECS, PAIRING_CODE_ADDRESSES, PAIRING_CODE_SECS,
    PAIRING_CODE_TRIES, PAIRING_CONNECTION_SECS, PAIRING_INTRODUCTION_BYTES, PAIRING_KEEP_SECS,
};
use crate::error::{Result, VaultimeError};
use crate::integrity::ledger::{Proof, Side, Standing, standing};

/// Frames of a pairing.
const ASK: u8 = 1;
const WELCOME: u8 = 2;
const TURNED_AWAY: u8 = 3;
const ACCEPTED: u8 = 4;
const KEPT: u8 = 5;
const DONE: u8 = 6;
/// What a device that turns the other away as known by other keys says.
const KNOWN_REASON: &[u8] = b"known device";
/// What a host that turns a guest away because its ledger stayed busy says.
const BUSY_REASON: &[u8] = b"busy";
/// What a host that turns a guest away because it failed on its own side
/// says.
const FAILED_REASON: &[u8] = b"failed";
/// What a guest says when the computer failed on its own side, which the
/// computer shows there.
pub(super) const FAILED_THERE: &str = "The computer could not finish the pairing on its side and says why there. Try again with a new code.";

/// What each side tells the other when they pair.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Introduction {
    pub device_id: String,
    pub name: String,
    pub platform: String,
    pub ledger_keys: Vec<String>,
    /// Where a host listens, for the guest to dial next time.
    #[serde(default)]
    pub addresses: Vec<String>,
    /// Signatures over this pairing's handshake by the ledger keys the
    /// device holds, which prove it is the device it names.
    #[serde(default)]
    pub proofs: Vec<Proof>,
}

/// The ledger, as far as a pairing reads and writes it.
pub trait Ledger {
    /// The keys this device trusts for `device_id`, `None` for one it has
    /// seen without trusting any.
    fn known(&self, device_id: &str) -> Result<Option<HashSet<String>>>;
    /// Notes that this device trusts `keys` for `device_id`, waiting for
    /// the ledger no later than `until`, and fails as busy after that.
    fn trust(&self, device_id: &str, keys: &HashSet<String>, until: Instant) -> Result<()>;
    /// This device's proofs that it is the device `me` names, from `side`
    /// of the handshake `transcript`.
    fn prove(&self, side: Side, me: &Introduction, transcript: &[u8]) -> Result<Vec<Proof>>;
}

/// How the claim of `other` to its id stands, as it introduced itself from
/// `side` over `channel`. None when it may not pair: as this device, or in
/// place of a device paired here with another key that it cannot prove to
/// be.
fn claim<S: Read + Write>(
    me: &Introduction,
    other: &Introduction,
    side: Side,
    channel: &Channel<S>,
    app_dir: &Path,
    ledger: &dyn Ledger,
) -> Result<Option<Standing>> {
    if other.device_id == me.device_id || !is_plain_name(&other.device_id) {
        return Ok(None);
    }
    let known = ledger.known(&other.device_id)?;
    let stands = standing(
        known.as_ref(),
        side,
        &other.device_id,
        &other.ledger_keys,
        channel.transcript(),
        &other.proofs,
    );
    let key = key_text(channel.remote());
    let replaces = pins::load(app_dir)?
        .devices
        .iter()
        .any(|pin| pin.device_id == other.device_id && pin.key != key);
    Ok((!replaces || stands == Standing::Proven).then_some(stands))
}

/// The ledger keys a device claims when it pairs: the one it signs with,
/// then the others in a fixed order, as many as a cloud server keeps for a
/// PC, so its introduction fits `PAIRING_INTRODUCTION_BYTES`.
pub(super) fn claimed_keys(current: &str, own: HashSet<String>) -> Vec<String> {
    let mut others: Vec<String> = own
        .into_iter()
        .filter(|key| !key.eq_ignore_ascii_case(current))
        .collect();
    others.sort();
    others.truncate(MAX_LEDGER_KEYS_PER_PC - 1);
    let mut keys = vec![current.to_owned()];
    keys.extend(others);
    keys
}

/// `me` with its proofs for `side` of the handshake of `channel`.
fn proven<S: Read + Write>(
    me: &Introduction,
    side: Side,
    channel: &Channel<S>,
    ledger: &dyn Ledger,
) -> Result<Introduction> {
    Ok(Introduction {
        proofs: ledger.prove(side, me, channel.transcript())?,
        ..me.clone()
    })
}

/// How the code a host opened is going.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, rename = "PairingStatus"))]
pub enum Status {
    Open,
    /// A device asks to pair, waiting for the player. `unproven` when this
    /// device trusts keys for the id it names and none of them signed, so
    /// it only says it is that device.
    Asking {
        name: String,
        platform: String,
        unproven: bool,
    },
    /// The player let the device in, and it pairs unless it stops before
    /// it confirmed, or the player closes the code before it accepted.
    Welcoming {
        name: String,
    },
    Paired {
        name: String,
    },
    Ended {
        reason: End,
    },
    /// This PC failed on its own side after the player let the device in,
    /// as `message` says.
    Failed {
        message: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, rename = "PairingEnd"))]
pub enum End {
    /// The code ran out, or the device that asked got no answer in time.
    Expired,
    TurnedAway,
    /// The device is this one or known here by other keys.
    KnownDevice,
    /// The device stopped answering or stopped pairing after the player let
    /// it in.
    Lost,
    /// A backup held the ledger longer than the device would wait to be let
    /// in, so neither pinned the other.
    Busy,
    /// This PC could take no connections for the code, as when its address
    /// in the network changed.
    Unreachable,
}

/// The code a host shows, as the page shows it.
#[derive(Clone, Debug)]
pub struct Shown {
    pub scan: ScanCode,
    pub typed: TypedCode,
    pub expires_at: DateTime<Utc>,
}

/// The code a host opened and how it is going.
struct Open {
    /// Which code this is, so a connection to one never changes another.
    code: u64,
    shown: Shown,
    me: Introduction,
    deadline: Instant,
    /// The addresses that tried a wrong code, with how often.
    failed: Vec<(IpAddr, u32)>,
    status: Status,
    answer: Option<bool>,
}

/// The code a host has open, one at a time, and how it is going.
#[derive(Default)]
pub struct Codes {
    open: Mutex<Option<Open>>,
    /// The codes opened so far, so each gets a number of its own.
    opened: AtomicU64,
    /// Wakes a wait for the player when the code changes.
    answered: Condvar,
}

impl Codes {
    fn open_code(&self) -> MutexGuard<'_, Option<Open>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens a new code in place of any other, for `addresses` of this host
    /// with its key `host`.
    pub fn open(&self, addresses: Vec<SocketAddr>, host: Key, me: Introduction) -> Result<Shown> {
        let mut secret = [0; KEY_BYTES];
        getrandom::fill(&mut secret).map_err(|error| {
            VaultimeError::Invalid(format!("no randomness for a code: {error}"))
        })?;
        let lasts = Duration::from_secs(PAIRING_CODE_SECS);
        // Its IPv4 addresses, as many as a code names, all a guest keeps.
        let me = Introduction {
            addresses: addresses
                .iter()
                .filter(|address| address.is_ipv4())
                .take(PAIRING_CODE_ADDRESSES)
                .map(|address| address.ip().to_string())
                .collect(),
            ..me
        };
        let shown = Shown {
            scan: ScanCode {
                addresses,
                host,
                secret,
            },
            typed: TypedCode::new()?,
            expires_at: Utc::now() + lasts,
        };
        *self.open_code() = Some(Open {
            code: self.opened.fetch_add(1, Ordering::Relaxed) + 1,
            shown: shown.clone(),
            me,
            deadline: Instant::now() + lasts,
            failed: Vec::new(),
            status: Status::Open,
            answer: None,
        });
        self.answered.notify_all();
        Ok(shown)
    }

    /// How the open code is going, none when no code is open.
    pub fn status(&self) -> Option<Status> {
        let mut guard = self.open_code();
        let open = guard.as_mut()?;
        if open.status == Status::Open && Instant::now() > open.deadline {
            open.status = Status::Ended {
                reason: End::Expired,
            };
        }
        Some(open.status.clone())
    }

    /// The player's answer to the device that asks.
    pub fn answer(&self, allow: bool) -> Result<()> {
        let mut guard = self.open_code();
        let open = guard
            .as_mut()
            .filter(|open| matches!(open.status, Status::Asking { .. }))
            .ok_or_else(|| VaultimeError::Invalid("No device waits to pair.".into()))?;
        // The first answer stands, so a no after a yes changes nothing.
        if open.answer.is_some() {
            return Err(VaultimeError::Invalid(
                "You answered this device already.".into(),
            ));
        }
        open.answer = Some(allow);
        self.answered.notify_all();
        Ok(())
    }

    /// Ends the open code as one no device can reach, while no device is let
    /// in on it.
    pub fn unreachable(&self) {
        let mut guard = self.open_code();
        if let Some(open) = guard.as_mut().filter(|open| open.status == Status::Open) {
            open.status = Status::Ended {
                reason: End::Unreachable,
            };
            drop(guard);
            self.answered.notify_all();
        }
    }

    /// Ends the open code.
    pub fn close(&self) {
        *self.open_code() = None;
        self.answered.notify_all();
    }

    /// Whether a code is open that takes `pattern` from `sender`: which code it
    /// is and its secret. An address that tried a wrong code too often gets
    /// none, while the code works for every other.
    pub fn secret_for(&self, pattern: Pattern, sender: IpAddr) -> Option<(u64, Key)> {
        let guard = self.open_code();
        let open = guard.as_ref()?;
        if open.status != Status::Open || Instant::now() > open.deadline {
            return None;
        }
        if open
            .failed
            .iter()
            .any(|(failed, tries)| *failed == sender && *tries >= PAIRING_CODE_TRIES)
        {
            return None;
        }
        let secret = match pattern {
            Pattern::Scanned => open.shown.scan.secret,
            Pattern::Typed => open.shown.typed.psk(),
            Pattern::Sync => return None,
        };
        Some((open.code, secret))
    }

    /// Counts a handshake or first frame from `sender` that failed, which
    /// shuts that address out of the code after a few. The code stays open for
    /// every other, so no device ends it with a wrong code or junk. Only what
    /// the checks refuse counts, as a wrong code is refused, like a key of low
    /// order or a handshake with data in it. A device that merely hangs up
    /// guessed nothing.
    pub fn failed_try(&self, sender: IpAddr, error: &VaultimeError) {
        if !matches!(error, VaultimeError::Invalid(_)) {
            return;
        }
        if let Some(open) = self
            .open_code()
            .as_mut()
            .filter(|open| open.status == Status::Open)
        {
            match open.failed.iter_mut().find(|(failed, _)| *failed == sender) {
                Some((_, tries)) => *tries += 1,
                None => open.failed.push((sender, 1)),
            }
        }
    }

    /// Sets the status of the code `code`, while it is the one open.
    fn set_status(&self, code: u64, status: Status) {
        if let Some(open) = self.open_code().as_mut().filter(|open| open.code == code) {
            open.status = status;
        }
    }

    /// Waits at most `wait` until the player answers the device that asks
    /// for the code `code`. None when that code ended first, or when the
    /// wait ran out, which ends it as expired.
    fn wait_for_the_player(&self, code: u64, wait: Duration) -> Option<bool> {
        let until = Instant::now() + wait;
        let mut guard = self.open_code();
        loop {
            let open = guard
                .as_mut()
                .filter(|open| open.code == code && matches!(open.status, Status::Asking { .. }))?;
            if open.answer.is_some() {
                return open.answer;
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                // Under the lock, so no answer comes after it.
                open.status = Status::Ended {
                    reason: End::Expired,
                };
                return None;
            }
            guard = self
                .answered
                .wait_timeout(guard, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

fn introduction(data: &[u8]) -> Result<Introduction> {
    if data.len() > PAIRING_INTRODUCTION_BYTES {
        return Err(VaultimeError::Invalid(
            "An introduction too long to read.".into(),
        ));
    }
    serde_json::from_slice(data)
        .map_err(|_| VaultimeError::Invalid("The other device sent no introduction.".into()))
}

fn json(value: &impl Serialize) -> Vec<u8> {
    serde_json::to_vec(value).expect("an introduction always serializes")
}

/// Serves a guest at `sender` that finished a pairing handshake with the
/// code `code`: asks the player, then pins it. `proven` runs once the
/// guest's first frame came in sealed with the code.
pub fn serve<S: Read + Write>(
    codes: &Codes,
    mut channel: Channel<S>,
    sender: IpAddr,
    app_dir: &Path,
    ledger: &dyn Ledger,
    code: u64,
    proven: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let guest = match channel.receive() {
        Ok((ASK, data)) => introduction(&data)?,
        Ok(_) => {
            return Err(VaultimeError::Invalid(
                "A pairing without a request.".into(),
            ));
        }
        Err(error) => {
            // Only a frame sealed with the code proves it was known.
            codes.failed_try(sender, &error);
            return Err(error);
        }
    };
    proven()?;
    let ended = || VaultimeError::Invalid("The code ended meanwhile.".into());
    let me = codes
        .open_code()
        .as_ref()
        .filter(|open| open.code == code && open.status == Status::Open)
        .map(|open| open.me.clone())
        .ok_or_else(ended)?;
    // Without the code's lock, as the ledger may wait for the database.
    let stands = claim(&me, &guest, Side::Guest, &channel, app_dir, ledger)?;
    {
        let mut guard = codes.open_code();
        let open = guard
            .as_mut()
            .filter(|open| open.code == code && open.status == Status::Open)
            .ok_or_else(ended)?;
        let Some(stands) = stands else {
            open.status = Status::Ended {
                reason: End::KnownDevice,
            };
            drop(guard);
            return channel.send(TURNED_AWAY, KNOWN_REASON);
        };
        open.status = Status::Asking {
            name: guest.name.clone(),
            platform: guest.platform.clone(),
            unproven: stands == Standing::Unproven,
        };
        open.answer = None;
    }
    match codes.wait_for_the_player(code, Duration::from_secs(PAIRING_APPROVE_SECS)) {
        Some(true) => {}
        answer => {
            if answer == Some(false) {
                codes.set_status(
                    code,
                    Status::Ended {
                        reason: End::TurnedAway,
                    },
                );
            }
            return channel.send(TURNED_AWAY, b"turned away");
        }
    }
    codes.set_status(
        code,
        Status::Welcoming {
            name: guest.name.clone(),
        },
    );
    // From the player's yes on, every way out ends the code, so the page
    // never waits on a device that is gone.
    let welcomed = welcome(codes, &mut channel, &me, &guest, code, app_dir, ledger);
    codes.set_status(
        code,
        match &welcomed {
            Ok(true) => Status::Paired {
                name: guest.name.clone(),
            },
            Ok(false) => Status::Ended {
                reason: End::KnownDevice,
            },
            Err(unwelcome) => unwelcome.status(),
        },
    );
    welcomed.map(drop).map_err(Unwelcome::into_error)
}

/// How a welcome went wrong: the device went or stopped pairing, or this
/// side failed on its own, as its error says.
enum Unwelcome {
    Lost(VaultimeError),
    Own(VaultimeError),
}

impl Unwelcome {
    /// How the code ends: a ledger a backup kept busy as busy, any other
    /// failure of this side with its own message.
    fn status(&self) -> Status {
        match self {
            Self::Lost(_) => Status::Ended { reason: End::Lost },
            Self::Own(VaultimeError::Busy(_)) => Status::Ended { reason: End::Busy },
            Self::Own(error) => Status::Failed {
                message: error.user_message(),
            },
        }
    }

    fn into_error(self) -> VaultimeError {
        match self {
            Self::Lost(error) | Self::Own(error) => error,
        }
    }
}

/// Tells the guest that this side failed on its own, before the welcome
/// ends with `error`, so it stops waiting at once and pins nothing either.
fn failed_here<S: Read + Write>(channel: &mut Channel<S>, error: VaultimeError) -> Unwelcome {
    let reason = match &error {
        VaultimeError::Busy(_) => BUSY_REASON,
        _ => FAILED_REASON,
    };
    let _ = channel.send(TURNED_AWAY, reason);
    Unwelcome::Own(error)
}

/// Introduces the host to the guest the player let in, and pins it once it
/// accepts, trusting its keys as far as its standing lets it, while the
/// code stays open. False when the guest turned the host away as known by
/// other keys. A ledger that stays busy until the guest would stop waiting
/// fails it before either pins, and a guest that never confirms takes the
/// pin away again.
fn welcome<S: Read + Write>(
    codes: &Codes,
    channel: &mut Channel<S>,
    me: &Introduction,
    guest: &Introduction,
    code: u64,
    app_dir: &Path,
    ledger: &dyn Ledger,
) -> std::result::Result<bool, Unwelcome> {
    use Unwelcome::Lost;
    let mine =
        proven(me, Side::Host, channel, ledger).map_err(|error| failed_here(channel, error))?;
    channel.send(WELCOME, &json(&mine)).map_err(Lost)?;
    match channel.receive().map_err(Lost)? {
        (ACCEPTED, _) => {}
        (TURNED_AWAY, reason) if reason == KNOWN_REASON => return Ok(false),
        (TURNED_AWAY, _) => {
            return Err(Lost(VaultimeError::Invalid(
                "The other device stopped pairing.".into(),
            )));
        }
        _ => {
            return Err(Lost(VaultimeError::Invalid(
                "The other device sent no answer.".into(),
            )));
        }
    }
    // A code the player closed meanwhile turns the device away, the last
    // moment before either side keeps anything.
    if codes
        .open_code()
        .as_ref()
        .is_none_or(|open| open.code != code)
    {
        let _ = channel.send(TURNED_AWAY, b"turned away");
        return Err(Lost(VaultimeError::Invalid(
            "You closed the code before the device paired.".into(),
        )));
    }
    // Weighed again, as a merge while the player decided may have brought
    // keys for the id it names.
    let Some(stands) = claim(me, guest, Side::Guest, channel, app_dir, ledger)
        .map_err(|error| failed_here(channel, error))?
    else {
        let _ = channel.send(TURNED_AWAY, KNOWN_REASON);
        return Ok(false);
    };
    let until = Instant::now() + Duration::from_secs(PAIRING_KEEP_SECS);
    let trusted = if stands.trusts() {
        ledger.trust(
            &guest.device_id,
            &guest.ledger_keys.iter().cloned().collect(),
            until,
        )
    } else {
        Ok(())
    };
    if let Err(error) = trusted {
        return Err(failed_here(channel, error));
    }
    let pin = pin_of(Role::Guest, guest, channel.remote());
    let replaced = pins::pin_anew(app_dir, &pin).map_err(|error| failed_here(channel, error))?;
    let confirmed = channel
        .send(KEPT, &[])
        .and_then(|()| match channel.receive()?.0 {
            DONE => Ok(()),
            _ => Err(VaultimeError::Invalid(
                "The other device did not confirm the pairing.".into(),
            )),
        });
    if let Err(error) = confirmed {
        // A guest whose confirmation got lost finds this computer answering
        // it no more, which its row says.
        pins::update(app_dir, |pins| pins.unpin(&pin, replaced))
            .map_err(|error| failed_here(channel, error))?;
        return Err(Lost(error));
    }
    Ok(true)
}

fn pin_of(role: Role, other: &Introduction, key: &Key) -> Pin {
    Pin {
        role,
        device_id: other.device_id.clone(),
        name: other.name.clone(),
        platform: other.platform.clone(),
        key: key_text(key),
        addresses: pins::host_addresses(other.addresses.iter().map(String::as_str)),
        paired_at: Utc::now().to_rfc3339(),
        last_sync: None,
        last_error: None,
        waiting: None,
        networks: Vec::new(),
        locked: false,
        removal: None,
    }
}

/// Pairs as the guest over a channel that finished its handshake to the
/// host at `dialed` from the network `met`, and pins the host once the host
/// pinned this device. `accept` runs right before the guest accepts the
/// host, and its error, like the player's Cancel, ends the pairing there.
/// Returns the host's pin.
pub fn ask<S: Read + Write>(
    mut channel: Channel<S>,
    me: &Introduction,
    (dialed, met): (SocketAddr, Option<KnownNet>),
    app_dir: &Path,
    ledger: &dyn Ledger,
    accept: impl FnOnce() -> Result<()>,
) -> Result<Pin> {
    let mine = proven(me, Side::Guest, &channel, ledger)?;
    channel.send(ASK, &json(&mine))?;
    let host = match channel.receive()? {
        (WELCOME, data) => introduction(&data)?,
        (TURNED_AWAY, reason) if reason == FAILED_REASON => {
            return Err(VaultimeError::Invalid(FAILED_THERE.into()));
        }
        (TURNED_AWAY, _) => {
            return Err(VaultimeError::Invalid(
                "The computer did not let this device pair.".into(),
            ));
        }
        _ => {
            return Err(VaultimeError::Invalid(
                "The computer sent no answer.".into(),
            ));
        }
    };
    let Some(stands) = claim(me, &host, Side::Host, &channel, app_dir, ledger)? else {
        let _ = channel.send(TURNED_AWAY, KNOWN_REASON);
        return Err(VaultimeError::Invalid(
            concat!(
                "That computer is known here by other keys, so this ",
                device!(),
                " does not pair with it. If it lost its keys or Vaultime was set up there anew, pick Remove and then Forget now on its row under Devices at home, then pair again."
            )
            .into(),
        ));
    };
    if let Err(error) = accept() {
        let _ = channel.send(TURNED_AWAY, b"stopped");
        return Err(error);
    }
    channel.send(ACCEPTED, &[])?;
    match channel.receive()? {
        (KEPT, _) => {}
        (TURNED_AWAY, reason) if reason == BUSY_REASON => {
            return Err(VaultimeError::Busy(
                "The computer was busy with a backup and did not finish the pairing. Try again in a moment."
                    .into(),
            ));
        }
        (TURNED_AWAY, reason) if reason == FAILED_REASON => {
            return Err(VaultimeError::Invalid(FAILED_THERE.into()));
        }
        _ => {
            return Err(VaultimeError::Invalid(
                "The computer did not finish the pairing.".into(),
            ));
        }
    }
    let mut pin = pin_of(Role::Host, &host, channel.remote());
    // The address that answered first, the others after.
    let dialed = dialed.ip().to_string();
    pin.addresses = pins::host_addresses(
        std::iter::once(dialed.as_str()).chain(host.addresses.iter().map(String::as_str)),
    );
    pin.networks = met.into_iter().collect();
    let replaced = pins::pin_anew(app_dir, &pin)?;
    if let Err(error) = channel.send(DONE, &[]) {
        // The host takes its pin away without the confirmation.
        pins::update(app_dir, |pins| pins.unpin(&pin, replaced))?;
        return Err(error);
    }
    // Nothing waits on this device any more, so it waits as long as a
    // connection may last. The keys of a computer that only says it is the
    // one known here count once the player confirms them, as for a backup
    // that brings them, and so do those a ledger did not take.
    if stands.trusts() {
        let until = Instant::now() + Duration::from_secs(PAIRING_CONNECTION_SECS);
        let keys = host.ledger_keys.iter().cloned().collect();
        if let Err(error) = ledger.trust(&host.device_id, &keys, until) {
            log::warn!(
                "the keys of the computer this device paired with wait for the player, as the ledger did not take them: {error}"
            );
        }
    }
    Ok(pin)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unanswered_device_expires_code() {
        // The wait for the player ran out, which is no answer.
        let codes = Codes::default();
        let me = Introduction {
            device_id: "pc".into(),
            name: "PC".into(),
            platform: "windows".into(),
            ledger_keys: Vec::new(),
            addresses: Vec::new(),
            proofs: Vec::new(),
        };
        codes.open(Vec::new(), [1; KEY_BYTES], me).unwrap();
        let code = codes.open_code().as_ref().unwrap().code;
        let asking = Status::Asking {
            name: "Phone".into(),
            platform: "android".into(),
            unproven: false,
        };
        codes.set_status(code, asking);
        assert_eq!(codes.wait_for_the_player(code, Duration::ZERO), None);
        assert_eq!(
            codes.status(),
            Some(Status::Ended {
                reason: End::Expired
            })
        );
        assert!(codes.answer(true).is_err(), "an answer comes too late");
    }

    #[test]
    fn largest_introduction_is_read() {
        // Each text at its longest in what JSON writes longest, a control character.
        use crate::constants::{
            DEVICE_ID_MAX_CHARS, DEVICE_NAME_MAX_CHARS, PAIRING_PLATFORM_MAX_CHARS,
        };
        assert!(std::env::consts::OS.chars().count() <= PAIRING_PLATFORM_MAX_CHARS);
        let own = (0..2 * MAX_LEDGER_KEYS_PER_PC)
            .map(|n| format!("{n:064x}"))
            .collect();
        let keys = claimed_keys(&"f".repeat(64), own);
        assert_eq!(keys.len(), MAX_LEDGER_KEYS_PER_PC);
        let largest = Introduction {
            device_id: "\u{1}".repeat(DEVICE_ID_MAX_CHARS),
            name: "\u{1}".repeat(DEVICE_NAME_MAX_CHARS),
            platform: "\u{1}".repeat(PAIRING_PLATFORM_MAX_CHARS),
            proofs: keys
                .iter()
                .map(|key| Proof {
                    key: key.clone(),
                    signature: "f".repeat(2 * ed25519_dalek::SIGNATURE_LENGTH),
                })
                .collect(),
            ledger_keys: keys,
            addresses: vec!["255.255.255.255".into(); PAIRING_CODE_ADDRESSES],
        };
        assert_eq!(introduction(&json(&largest)).unwrap(), largest);
    }

    #[test]
    fn claims_current_key_first() {
        // The others follow in a fixed order, the same on every pairing.
        let current = "b".repeat(64);
        let own = HashSet::from(["c".repeat(64), current.to_uppercase(), "a".repeat(64)]);
        assert_eq!(
            claimed_keys(&current, own),
            [current.clone(), "a".repeat(64), "c".repeat(64)]
        );
    }
}
