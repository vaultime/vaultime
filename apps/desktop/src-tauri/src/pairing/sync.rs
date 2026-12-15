// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! A sync of two paired devices. The guest dials, the host greets it with
//! where it listens, then each hands the other its backup for paired
//! devices, the host first: the side that takes says which backup of the
//! other it merged last, the side that hands over sends nothing when it has
//! nothing newer, else the manifest, the taker names the files it lacks and
//! gets those, or says why it turns the backup away, and the sync goes on.
//! Each half gets its own time, so a long first half leaves the second its
//! own. Each merges what it took once the connection is closed. A side that
//! cannot go on says why before it closes. A side whose pairing ended says
//! farewell in place of its first offer or frame, the host only once the
//! guest's first frame proved it, and the other side confirms it once it
//! let go of the pairing too.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{Read, Write};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::wire::{Channel, FRAME_DATA_BYTES};
use crate::backup::paired::{self, Incoming, MOVED, NEWER, Outgoing};
use crate::constants::{HASH_BUFFER_BYTES, PAIRING_MANIFEST_BYTES, PAIRING_MESSAGE_BYTES};
use crate::error::{Result, VaultimeError};
use crate::hex;

/// Frames of a sync.
const HELLO: u8 = 10;
const SINCE: u8 = 11;
const NOTHING_NEWER: u8 = 12;
const MANIFEST: u8 = 13;
const WANT: u8 = 14;
const FILE: u8 = 15;
const DATA: u8 = 16;
const DONE: u8 = 17;
const REFUSED: u8 = 18;
const SKIPPED: u8 = 19;
const FAREWELL: u8 = 20;

/// The bytes of a number in a frame, big-endian.
const NUMBER_BYTES: usize = size_of::<u64>();
/// The bytes of a file's first frame: its place in the manifest and its
/// length.
const FILE_HEADER_BYTES: usize = 2 * NUMBER_BYTES;

/// What a host tells its guest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// The host's addresses at home now, without the port, which it names
    /// in each answer to a look.
    pub addresses: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Since {
    /// The id of the backup of the other side held here while it waits for
    /// the player, else of the one merged here last.
    since: Option<String>,
}

/// Why a host turns away a guest it no longer pins.
pub(super) const UNPAIRED: &str = "A device that is no longer paired.";

/// Why one side ended a sync early, which it tells the other before it
/// closes the connection, or turned away the other's backup.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "snake_case")]
enum Refusal {
    /// It syncs with too many devices, or still with the other one.
    Busy,
    /// It no longer has the other one among its paired devices.
    Unpaired,
    /// The other one continues as another device since a restore.
    Moved,
    /// The other one's backups are of a newer Vaultime than it reads.
    Newer,
    /// What the other one sent did not hold up.
    Rejected,
    /// Something failed on its own side, which it says only there, as its
    /// words may name its folders.
    Failed,
    /// A reason only a newer Vaultime knows.
    #[serde(other)]
    Unknown,
}

impl Refusal {
    /// What this side tells the other of `error`.
    fn of(error: &VaultimeError) -> Self {
        match error {
            VaultimeError::Busy(_) => Self::Busy,
            VaultimeError::Invalid(message) => match message.as_str() {
                UNPAIRED => Self::Unpaired,
                MOVED => Self::Moved,
                NEWER => Self::Newer,
                _ => Self::Rejected,
            },
            _ => Self::Failed,
        }
    }

    /// What this side shows of the other's refusal, which the computer
    /// sent when `from_host`, else its guest.
    fn heard(self, from_host: bool) -> VaultimeError {
        let (other, others) = if from_host {
            ("The computer", "the computer")
        } else {
            ("The other device", "the other device")
        };
        match self {
            Self::Busy => VaultimeError::Busy(format!(
                "{other} is busy with another sync. Try again in a moment."
            )),
            Self::Unpaired => VaultimeError::Invalid(format!(
                concat!(
                    "{other} no longer has this ",
                    device!(),
                    " among its paired devices. Remove {others} under Devices at home and pair again."
                ),
                other = other,
                others = others,
            )),
            Self::Moved => VaultimeError::Invalid(format!(
                concat!(
                    "Since a restore, this ",
                    device!(),
                    " continues as another ",
                    any_device!(),
                    ", which {others} does not know. Remove {others} under Devices at home and pair again."
                ),
                others = others,
            )),
            Self::Newer => VaultimeError::Invalid(format!(
                concat!(
                    "{other} runs an older Vaultime, which cannot read the backups of this ",
                    device!(),
                    ". Update Vaultime there, then sync again."
                ),
                other = other,
            )),
            Self::Rejected => VaultimeError::Invalid(format!(
                concat!(
                    "{other} could not take the backup of this ",
                    device!(),
                    ". Update Vaultime on both, then sync again."
                ),
                other = other,
            )),
            Self::Failed => VaultimeError::Backup(format!(
                "{other} could not finish the sync on its side and says why there."
            )),
            Self::Unknown => VaultimeError::Backup(format!(
                "{other} could not finish the sync. Update Vaultime on both, then sync again."
            )),
        }
    }
}

/// Sends why this side stops, as a frame of `kind`.
fn tell<S: Read + Write>(channel: &mut Channel<S>, kind: u8, why: &VaultimeError) -> Result<()> {
    let data = serde_json::to_vec(&Refusal::of(why))
        .map_err(|error| VaultimeError::Invalid(error.to_string()))?;
    channel.send(kind, &data)
}

/// Tells the other side why this one ends the sync, before it began too.
pub fn turn_away<S: Read + Write>(channel: &mut Channel<S>, why: &VaultimeError) {
    // A connection that is gone would carry nothing.
    if !matches!(why, VaultimeError::Offline(_)) {
        // The other side may have gone meanwhile.
        drop(tell(channel, REFUSED, why));
    }
}

/// Tells the other side why this one ends the sync, as `served` failed.
fn refuse<S: Read + Write, T>(channel: &mut Channel<S>, served: &Result<T>) {
    if let Err(error) = served {
        turn_away(channel, error);
    }
}

/// What this side shows of the reason in `data` that the other side gave.
fn heard<S: Read + Write>(channel: &Channel<S>, data: &[u8]) -> Result<VaultimeError> {
    let refusal: Refusal = serde_json::from_slice(data).map_err(|_| unexpected())?;
    Ok(refusal.heard(channel.dialed()))
}

fn unexpected() -> VaultimeError {
    VaultimeError::Invalid(
        "The other device sent something out of turn. Update Vaultime on both, then sync again."
            .into(),
    )
}

fn too_much() -> VaultimeError {
    VaultimeError::Invalid(
        "The other device sent too much. Update Vaultime on both, then sync again.".into(),
    )
}

/// The next frame, or why the other side ended the sync.
fn receive<S: Read + Write>(channel: &mut Channel<S>) -> Result<(u8, Vec<u8>)> {
    let (kind, data) = channel.receive()?;
    if kind == REFUSED {
        return Err(heard(channel, &data)?);
    }
    Ok((kind, data))
}

fn expect<S: Read + Write>(channel: &mut Channel<S>, kind: u8) -> Result<Vec<u8>> {
    match receive(channel)? {
        (received, data) if received == kind => Ok(data),
        _ => Err(unexpected()),
    }
}

fn send_json<S: Read + Write>(
    channel: &mut Channel<S>,
    kind: u8,
    value: &impl Serialize,
) -> Result<()> {
    let data =
        serde_json::to_vec(value).map_err(|error| VaultimeError::Invalid(error.to_string()))?;
    if data.len() > PAIRING_MESSAGE_BYTES {
        return Err(VaultimeError::Invalid("A message too long to send.".into()));
    }
    // Small messages may still need several frames.
    send_bytes(channel, kind, &data)
}

fn receive_json<S: Read + Write, T: for<'de> Deserialize<'de>>(
    channel: &mut Channel<S>,
    kind: u8,
) -> Result<T> {
    let data = receive_bytes(channel, kind, PAIRING_MESSAGE_BYTES as u64)?;
    serde_json::from_slice(&data).map_err(|_| unexpected())
}

/// Sends `bytes` as a frame of `kind` with their length, then in data frames.
fn send_bytes<S: Read + Write>(channel: &mut Channel<S>, kind: u8, bytes: &[u8]) -> Result<()> {
    channel.send(kind, &(bytes.len() as u64).to_be_bytes())?;
    for chunk in bytes.chunks(FRAME_DATA_BYTES) {
        channel.send(DATA, chunk)?;
    }
    Ok(())
}

fn length_of(data: &[u8]) -> Result<u64> {
    Ok(u64::from_be_bytes(
        data.try_into().map_err(|_| unexpected())?,
    ))
}

/// The bytes `first`, a frame that gave their length, announced, at most
/// `cap` of them.
fn bytes_after<S: Read + Write>(
    channel: &mut Channel<S>,
    first: &[u8],
    cap: u64,
) -> Result<Vec<u8>> {
    let length = length_of(first)?;
    if length > cap {
        return Err(too_much());
    }
    let mut bytes = Vec::new();
    while (bytes.len() as u64) < length {
        let chunk = expect(channel, DATA)?;
        if bytes.len() as u64 + chunk.len() as u64 > length {
            return Err(unexpected());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// The bytes a frame of `kind` announced, at most `cap` of them.
fn receive_bytes<S: Read + Write>(channel: &mut Channel<S>, kind: u8, cap: u64) -> Result<Vec<u8>> {
    let first = expect(channel, kind)?;
    bytes_after(channel, &first, cap)
}

/// What a guest says first, which proves it, as only the guest that
/// finished the handshake can seal it.
enum First {
    /// The backup of the host it holds.
    Since(Since),
    /// It ended the pairing.
    Farewell,
}

fn first_of_guest<S: Read + Write>(channel: &mut Channel<S>) -> Result<First> {
    let (kind, data) = receive(channel)?;
    match kind {
        SINCE => {
            serde_json::from_slice(&bytes_after(channel, &data, PAIRING_MESSAGE_BYTES as u64)?)
                .map(First::Since)
                .map_err(|_| unexpected())
        }
        FAREWELL => Ok(First::Farewell),
        _ => Err(unexpected()),
    }
}

/// Hands over the backup `outgoing` gives unless the other side holds or
/// merged that one, which it said first, as `since`. `outgoing` runs only
/// once that first frame came in sealed, which proves the other side. The
/// inner error is why this side kept its backup back, as `outgoing` failed
/// as locked, or why the other side turned it away, after which the sync
/// goes on.
fn hand_over<S: Read + Write>(
    channel: &mut Channel<S>,
    since: &Since,
    outgoing: impl FnOnce() -> Result<Option<Outgoing>>,
) -> Result<Result<()>> {
    let outgoing = match outgoing() {
        // Play this side may not share yet, as its ledger's key waits, stays
        // here, which its pin says, and the other side hears that nothing
        // is newer.
        Err(kept) if crate::integrity::ledger::keeps_play(&kept) => {
            return channel.send(NOTHING_NEWER, &[]).map(|()| Err(kept));
        }
        outgoing => outgoing?,
    };
    let newer = outgoing
        .as_ref()
        .filter(|outgoing| since.since.as_deref() != Some(outgoing.backup_id.as_str()));
    let Some(outgoing) = newer else {
        return channel.send(NOTHING_NEWER, &[]).map(Ok);
    };
    send_bytes(channel, MANIFEST, &outgoing.manifest)?;
    let (kind, data) = receive(channel)?;
    match kind {
        WANT => {}
        SKIPPED => return Ok(Err(heard(channel, &data)?)),
        _ => return Err(unexpected()),
    }
    // Each file goes once, however often the other side names it.
    let wanted: BTreeSet<usize> =
        serde_json::from_slice(&bytes_after(channel, &data, PAIRING_MESSAGE_BYTES as u64)?)
            .map_err(|_| unexpected())?;
    let mut buffer = vec![0; FRAME_DATA_BYTES];
    for index in wanted {
        let (path, length) = outgoing.file(index)?;
        let mut file = File::open(&path).map_err(|error| {
            VaultimeError::Backup(format!("could not read {}: {error}", path.display()))
        })?;
        let mut header = (index as u64).to_be_bytes().to_vec();
        header.extend_from_slice(&length.to_be_bytes());
        channel.send(FILE, &header)?;
        let mut left = length;
        while left > 0 {
            let take = usize::try_from(left)
                .unwrap_or(usize::MAX)
                .min(FRAME_DATA_BYTES);
            file.read_exact(&mut buffer[..take]).map_err(|error| {
                VaultimeError::Backup(format!("could not read {}: {error}", path.display()))
            })?;
            channel.send(DATA, &buffer[..take])?;
            left -= take as u64;
        }
    }
    channel.send(DONE, &[]).map(Ok)
}

/// What the side that hands over offers once the other said which backup
/// of it that one holds.
enum Offer {
    Nothing,
    /// The frame that gave the manifest's length.
    Manifest(Vec<u8>),
    /// The host ended the pairing.
    Farewell,
}

/// Says that this side holds `since` of the other's backups and hears
/// what the other offers.
fn ask_since<S: Read + Write>(channel: &mut Channel<S>, since: Option<String>) -> Result<Offer> {
    send_json(channel, SINCE, &Since { since })?;
    let (kind, data) = receive(channel)?;
    match kind {
        NOTHING_NEWER => Ok(Offer::Nothing),
        MANIFEST => Ok(Offer::Manifest(data)),
        FAREWELL => Ok(Offer::Farewell),
        _ => Err(unexpected()),
    }
}

/// Takes in the backup the other side offered. Returns the id of the
/// backup that came in whole, kept in its folder for the merge, or as the
/// inner error why this side turned it away before any file came, which
/// the other side hears, and the sync goes on.
fn take_in<S: Read + Write>(
    channel: &mut Channel<S>,
    app_dir: &std::path::Path,
    device_id: &str,
    offer: Offer,
) -> Result<Result<Option<String>>> {
    let data = match offer {
        Offer::Nothing => return Ok(Ok(None)),
        Offer::Manifest(data) => data,
        // Only in place of the host's first offer.
        Offer::Farewell => return Err(unexpected()),
    };
    let raw = bytes_after(channel, &data, PAIRING_MANIFEST_BYTES)?;
    let mut incoming = match paired::incoming(app_dir, device_id, raw) {
        Ok(incoming) => incoming,
        Err(error) => {
            tell(channel, SKIPPED, &error)?;
            return Ok(Err(error));
        }
    };
    send_json(channel, WANT, &incoming.wanted())?;
    for _ in 0..incoming.wanted().len() {
        receive_file(channel, &mut incoming)?;
    }
    expect(channel, DONE)?;
    let backup_id = incoming.backup_id().to_owned();
    incoming.finish()?;
    Ok(Ok(Some(backup_id)))
}

/// Writes the next file into its place, checking its length and checksum as
/// it comes.
fn receive_file<S: Read + Write>(channel: &mut Channel<S>, incoming: &mut Incoming) -> Result<()> {
    let header = expect(channel, FILE)?;
    if header.len() != FILE_HEADER_BYTES {
        return Err(unexpected());
    }
    let (index, length) = header.split_at(NUMBER_BYTES);
    let index = usize::try_from(length_of(index)?).map_err(|_| unexpected())?;
    let length = length_of(length)?;
    let (partial, expected, sha256) = incoming.receive_to(index)?;
    if length != expected {
        return Err(VaultimeError::Invalid(
            "The other device sent a file of another size. Update Vaultime on both, then sync again."
                .into(),
        ));
    }
    let failed = |error: std::io::Error| {
        VaultimeError::Backup(format!("could not write {}: {error}", partial.display()))
    };
    let mut file = std::io::BufWriter::with_capacity(
        HASH_BUFFER_BYTES,
        File::create(&partial).map_err(failed)?,
    );
    let mut hasher = Sha256::new();
    let mut written = 0_u64;
    while written < length {
        let chunk = expect(channel, DATA)?;
        written += chunk.len() as u64;
        if written > length {
            return Err(unexpected());
        }
        hasher.update(&chunk);
        file.write_all(&chunk).map_err(failed)?;
    }
    file.into_inner()
        .map_err(|error| failed(error.into_error()))?
        .sync_all()
        .map_err(failed)?;
    if hex::encode(&hasher.finalize()) != sha256 {
        let _ = fs::remove_file(&partial);
        return Err(VaultimeError::Invalid(
            "A file came in damaged. Sync again.".into(),
        ));
    }
    incoming.keep(index)
}

/// How the two halves of a sync went once both sides got past the
/// greeting: taking in the other side's backup, by its id, and handing
/// over this side's. A half the other side turned away carries why.
#[derive(Debug)]
pub struct Exchange {
    pub took: Result<Option<String>>,
    pub handed: Result<()>,
}

impl Exchange {
    /// The backup taken, if one came, and how the sync went as one result:
    /// the half that failed, both halves' reasons when both did, and a busy
    /// side only when nothing else failed.
    pub fn split(self) -> (Option<String>, Result<()>) {
        let (took, not_taken) = match self.took {
            Ok(took) => (took, None),
            Err(error) => (None, Some(error)),
        };
        let went = match (not_taken, self.handed.err()) {
            (None, None) => Ok(()),
            (Some(error), None | Some(VaultimeError::Busy(_)))
            | (None | Some(VaultimeError::Busy(_)), Some(error)) => Err(error),
            (Some(first), Some(second)) => Err(VaultimeError::Backup(format!(
                "{} {}",
                first.user_message(),
                second.user_message()
            ))),
        };
        (took, went)
    }
}

/// How a sync went on the host's side.
#[derive(Debug)]
pub enum Served {
    Exchanged(Exchange),
    /// The guest ended the pairing, which it said in place of its first
    /// frame, and waits for this side to confirm it.
    Farewell,
}

/// The host's side once a pinned guest finished the handshake: greets it,
/// hands over and takes in. `outgoing` runs once the guest's first frame
/// came in, and `since`, which names the newest backup of the guest merged
/// here, only after the hand over, so nothing reads the database for a
/// guest that did not prove itself. `next_half` gives the connection the
/// time of the second half. A failure that ends the sync on this side, a
/// busy one included, reaches the guest before the connection closes.
pub fn serve<S: Read + Write>(
    channel: &mut Channel<S>,
    hello: &Hello,
    outgoing: impl FnOnce() -> Result<Option<Outgoing>>,
    app_dir: &std::path::Path,
    guest_id: &str,
    since: impl FnOnce() -> Option<String>,
    next_half: impl FnOnce(),
) -> Result<Served> {
    send_json(channel, HELLO, hello)?;
    let handed = first_of_guest(channel).and_then(|first| match first {
        First::Since(since) => hand_over(channel, &since, outgoing).map(Some),
        First::Farewell => Ok(None),
    });
    refuse(channel, &handed);
    let Some(handed) = handed? else {
        return Ok(Served::Farewell);
    };
    next_half();
    let took =
        ask_since(channel, since()).and_then(|offer| take_in(channel, app_dir, guest_id, offer));
    refuse(channel, &took);
    Ok(Served::Exchanged(Exchange {
        took: took.flatten(),
        handed,
    }))
}

/// How a sync went on the guest's side.
#[derive(Debug)]
pub enum Asked {
    /// With the host's greeting.
    Exchanged(Hello, Exchange),
    /// The host ended the pairing, which it said in place of its first
    /// offer, and waits for this side to confirm it.
    Farewell,
}

/// The guest's side: hears the host's greeting, takes in and hands over,
/// `next_half` giving the connection the time of the second half. A
/// failure that ends the sync on this side reaches the host before the
/// connection closes, and the host's backup that came in stays for the
/// merge however handing over went.
pub fn ask<S: Read + Write>(
    channel: &mut Channel<S>,
    outgoing: impl FnOnce() -> Result<Option<Outgoing>>,
    app_dir: &std::path::Path,
    host_id: &str,
    since: Option<String>,
    next_half: impl FnOnce(),
) -> Result<Asked> {
    let hello: Hello = receive_json(channel, HELLO)?;
    let took = ask_since(channel, since).and_then(|offer| match offer {
        Offer::Farewell => Ok(None),
        offer => take_in(channel, app_dir, host_id, offer).map(Some),
    });
    refuse(channel, &took);
    let Some(took) = took? else {
        return Ok(Asked::Farewell);
    };
    next_half();
    let handed =
        receive_json(channel, SINCE).and_then(|since: Since| hand_over(channel, &since, outgoing));
    refuse(channel, &handed);
    Ok(Asked::Exchanged(
        hello,
        Exchange {
            took,
            handed: handed.flatten(),
        },
    ))
}

/// The host's side with a guest whose pairing ended on either side:
/// greets it, hears its first frame, which proves it, as `proven` notes,
/// and says farewell. Done once the guest heard it, as it said farewell
/// first or confirmed this one.
pub fn part<S: Read + Write>(
    channel: &mut Channel<S>,
    proven: impl FnOnce() -> Result<()>,
) -> Result<()> {
    // A guest whose pairing ended learns nothing of where this host is.
    send_json(
        channel,
        HELLO,
        &Hello {
            addresses: Vec::new(),
        },
    )?;
    let first = first_of_guest(channel).and_then(|first| proven().map(|()| first));
    refuse(channel, &first);
    let first = first?;
    channel.send(FAREWELL, &[])?;
    if let First::Since(_) = first {
        expect(channel, FAREWELL)?;
    }
    Ok(())
}

/// The guest's side once the player removed its host here: hears the
/// greeting, says farewell in place of its first frame and hears the host
/// confirm it. A host that no longer pins this guest has nothing left to
/// end, which counts as heard.
pub fn leave<S: Read + Write>(channel: &mut Channel<S>) -> Result<()> {
    let (kind, data) = channel.receive()?;
    if kind == REFUSED {
        let refusal: Refusal = serde_json::from_slice(&data).map_err(|_| unexpected())?;
        if refusal == Refusal::Unpaired {
            return Ok(());
        }
        return Err(refusal.heard(channel.dialed()));
    }
    if kind != HELLO {
        return Err(unexpected());
    }
    // Where it listens no longer matters.
    bytes_after(channel, &data, PAIRING_MESSAGE_BYTES as u64)?;
    channel.send(FAREWELL, &[])?;
    expect(channel, FAREWELL).map(drop)
}

/// Confirms the other side's farewell once this side let go of the
/// pairing too, or answers a guest's.
pub fn farewell<S: Read + Write>(channel: &mut Channel<S>) -> Result<()> {
    channel.send(FAREWELL, &[])
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::net::{TcpListener, TcpStream};
    use std::thread;
    use std::time::Duration;

    use super::*;
    use crate::backup::testing::Pc;
    use crate::pairing::find::GATE_BYTES;
    use crate::pairing::wire::{self, Channel, Opening};

    const SOON: Duration = Duration::from_secs(10);

    impl Served {
        fn exchanged(self) -> Exchange {
            match self {
                Self::Exchanged(exchange) => exchange,
                Self::Farewell => panic!("a farewell in place of a sync"),
            }
        }
    }

    impl Asked {
        fn exchanged(self) -> (Hello, Exchange) {
            match self {
                Self::Exchanged(hello, exchange) => (hello, exchange),
                Self::Farewell => panic!("a farewell in place of a sync"),
            }
        }
    }

    /// Answers a sync as a host with the key `[1; 32]` that let its gate in.
    fn host_channel(mut stream: TcpStream) -> Channel<TcpStream> {
        stream.set_read_timeout(Some(SOON)).unwrap();
        let opening = wire::read_opening(&mut stream).unwrap();
        wire::answer(stream, &opening, &[1; 32], None, |_| true).unwrap()
    }

    /// Dials the host at `address` for a sync as a guest with the key
    /// `[2; 32]`.
    fn guest_channel(address: std::net::SocketAddr) -> Channel<TcpStream> {
        let stream = TcpStream::connect(address).unwrap();
        stream.set_read_timeout(Some(SOON)).unwrap();
        let opening = Opening::sync([0; GATE_BYTES]);
        let host = wire::public_of(&[1; 32]);
        wire::dial(stream, &opening, &[2; 32], Some(&host), None).unwrap()
    }

    /// One sync between `host` and `guest` over loopback, each giving its
    /// newest backup and naming `since` for the other's.
    fn exchange(
        host: &Pc,
        guest: &Pc,
        since: (Option<String>, Option<String>),
    ) -> (Option<String>, Option<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (host_since, guest_since) = since;
        thread::scope(|scope| {
            let served = scope.spawn(|| {
                host.act();
                let (stream, _) = listener.accept().unwrap();
                let mut channel = host_channel(stream);
                let proven = Cell::new(false);
                let outgoing = || {
                    proven.set(true);
                    paired::outgoing(&host.db, &host.assets, &host.context, Duration::ZERO)
                };
                let served = serve(
                    &mut channel,
                    &Hello {
                        addresses: vec!["10.0.0.2".into()],
                    },
                    outgoing,
                    &host.context.app_dir,
                    "guest",
                    || {
                        assert!(proven.get(), "read only after the guest proved itself");
                        host_since
                    },
                    || {},
                )
                .unwrap()
                .exchanged();
                served.handed.unwrap();
                served.took.unwrap()
            });
            guest.act();
            let mut channel = guest_channel(address);
            let outgoing =
                || paired::outgoing(&guest.db, &guest.assets, &guest.context, Duration::ZERO);
            let (hello, asked) = ask(
                &mut channel,
                outgoing,
                &guest.context.app_dir,
                "host",
                guest_since,
                || {},
            )
            .unwrap()
            .exchanged();
            assert_eq!(hello.addresses, ["10.0.0.2"]);
            asked.handed.unwrap();
            (served.join().unwrap(), asked.took.unwrap())
        })
    }

    #[test]
    fn each_side_takes_backup_once() {
        // Each takes the other side's backup, and one it holds never goes again.
        let host = Pc::new("host");
        let guest = Pc::new("guest");
        let game = host.game("Velvet Static", None);
        host.play(&game, 30);
        let other = guest.game("Lantern Rows", None);
        guest.play(&other, 20);

        let (from_guest, from_host) = exchange(&host, &guest, (None, None));
        let (from_guest, from_host) = (from_guest.unwrap(), from_host.unwrap());
        assert_eq!(
            paired::held(&host.context.app_dir, "guest"),
            Some(from_guest.clone())
        );
        assert_eq!(
            paired::held(&guest.context.app_dir, "host"),
            Some(from_host.clone())
        );

        // Each names what it holds, so nothing goes again.
        assert_eq!(
            exchange(&host, &guest, (Some(from_guest.clone()), Some(from_host))),
            (None, None)
        );
        // Another one named, whatever the clock of the side that made it
        // said, brings the backup.
        let ahead = Some("2099-01-01T00:00:00Z".to_owned());
        assert_eq!(
            exchange(&host, &guest, (Some(from_guest), ahead)).1,
            paired::held(&guest.context.app_dir, "host")
        );
    }

    #[test]
    fn failing_host_tells_guest_why() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let unused = std::path::Path::new("unused");
        for (failure, told) in [
            (
                VaultimeError::Busy("That device syncs already.".into()),
                "The computer is busy with another sync. Try again in a moment.",
            ),
            (
                VaultimeError::Invalid(UNPAIRED.into()),
                concat!(
                    "The computer no longer has this ",
                    device!(),
                    " among its paired devices. Remove the computer under Devices at home and pair again."
                ),
            ),
            (
                VaultimeError::Invalid(MOVED.into()),
                concat!(
                    "Since a restore, this ",
                    device!(),
                    " continues as another ",
                    any_device!(),
                    ", which the computer does not know. Remove the computer under Devices at home and pair again."
                ),
            ),
            (
                VaultimeError::Invalid(NEWER.into()),
                concat!(
                    "The computer runs an older Vaultime, which cannot read the backups of this ",
                    device!(),
                    ". Update Vaultime there, then sync again."
                ),
            ),
            (
                // Its own words about what the guest sent would name the
                // guest as the other device.
                too_much(),
                concat!(
                    "The computer could not take the backup of this ",
                    device!(),
                    ". Update Vaultime on both, then sync again."
                ),
            ),
            (
                // Its own words may name its folders, which stay there.
                VaultimeError::Backup("could not write /home/kim/backup.zip: disk full".into()),
                "The computer could not finish the sync on its side and says why there.",
            ),
        ] {
            thread::scope(|scope| {
                let served = scope.spawn(|| {
                    let (stream, _) = listener.accept().unwrap();
                    let mut channel = host_channel(stream);
                    let hello = Hello {
                        addresses: Vec::new(),
                    };
                    serve(
                        &mut channel,
                        &hello,
                        || Err(failure),
                        unused,
                        "guest",
                        || None,
                        || {},
                    )
                });
                let mut channel = guest_channel(address);
                let refused =
                    ask(&mut channel, || Ok(None), unused, "host", None, || {}).unwrap_err();
                assert_eq!(refused.user_message(), told);
                assert!(served.join().unwrap().is_err());
            });
        }
    }

    #[test]
    fn unreadable_backup_still_hands_over() {
        // A guest that cannot read the host's newer backup says why.
        let host = Pc::new("host");
        let guest = Pc::new("guest");
        let game = host.game("Velvet Static", None);
        host.play(&game, 30);
        let other = guest.game("Lantern Rows", None);
        guest.play(&other, 20);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (served, asked) = thread::scope(|scope| {
            let served = scope.spawn(|| {
                host.act();
                let (stream, _) = listener.accept().unwrap();
                let mut channel = host_channel(stream);
                // As a Vaultime whose backups have a newer version.
                let newer = || {
                    let mut outgoing =
                        paired::outgoing(&host.db, &host.assets, &host.context, Duration::ZERO)?
                            .unwrap();
                    let mut manifest: serde_json::Value =
                        serde_json::from_slice(&outgoing.manifest).unwrap();
                    manifest["backup_version"] = (crate::constants::BACKUP_VERSION + 1).into();
                    outgoing.manifest = serde_json::to_vec(&manifest).unwrap();
                    Ok(Some(outgoing))
                };
                let hello = Hello {
                    addresses: Vec::new(),
                };
                serve(
                    &mut channel,
                    &hello,
                    newer,
                    &host.context.app_dir,
                    "guest",
                    || None,
                    || {},
                )
            });
            guest.act();
            let mut channel = guest_channel(address);
            let outgoing =
                || paired::outgoing(&guest.db, &guest.assets, &guest.context, Duration::ZERO);
            let (_, asked) = ask(
                &mut channel,
                outgoing,
                &guest.context.app_dir,
                "host",
                None,
                || {},
            )
            .unwrap()
            .exchanged();
            (served.join().unwrap().unwrap().exchanged(), asked)
        });
        assert_eq!(asked.took.unwrap_err().user_message(), NEWER);
        asked.handed.unwrap();
        assert_eq!(paired::held(&guest.context.app_dir, "host"), None);
        assert_eq!(
            served.handed.unwrap_err().user_message(),
            concat!(
                "The other device runs an older Vaultime, which cannot read the backups of this ",
                device!(),
                ". Update Vaultime there, then sync again."
            )
        );
        let took = served
            .took
            .unwrap()
            .expect("the guest handed over its play");
        assert_eq!(paired::held(&host.context.app_dir, "guest"), Some(took));
    }

    #[test]
    fn each_half_gets_own_time() {
        // Each half takes most of what a connection may last.
        const LASTS: Duration = Duration::from_millis(600);
        const HALF: Duration = Duration::from_millis(400);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let timed = |stream: TcpStream| {
            let limits = wire::Limits::new(SOON, std::time::Instant::now() + LASTS);
            (wire::Timed::new(stream, limits.clone()).unwrap(), limits)
        };
        let unused = std::path::Path::new("unused");
        thread::scope(|scope| {
            let served = scope.spawn(|| {
                let (mut stream, _) = listener.accept().unwrap();
                let opening = wire::read_opening(&mut stream).unwrap();
                let (stream, limits) = timed(stream);
                let mut channel = wire::answer(stream, &opening, &[1; 32], None, |_| true).unwrap();
                let slow = || {
                    thread::sleep(HALF);
                    Ok(None)
                };
                let hello = Hello {
                    addresses: Vec::new(),
                };
                serve(
                    &mut channel,
                    &hello,
                    slow,
                    unused,
                    "guest",
                    || None,
                    || {
                        limits.renew(LASTS);
                    },
                )
            });
            let (stream, limits) = timed(TcpStream::connect(address).unwrap());
            let host = wire::public_of(&[1; 32]);
            let opening = Opening::sync([0; GATE_BYTES]);
            let mut channel = wire::dial(stream, &opening, &[2; 32], Some(&host), None).unwrap();
            let slow = || {
                thread::sleep(HALF);
                Ok(None)
            };
            let (_, asked) = ask(&mut channel, slow, unused, "host", None, || {
                limits.renew(LASTS);
            })
            .unwrap()
            .exchanged();
            asked.handed.unwrap();
            let served = served.join().unwrap().unwrap().exchanged();
            served.handed.unwrap();
            assert_eq!(served.took.unwrap(), None);
        });
    }

    #[test]
    fn sync_halves_read_as_one() {
        let busy = || VaultimeError::Busy("A backup of that device comes in already.".into());
        let newer = || VaultimeError::Invalid(NEWER.into());
        let split = |took, handed| Exchange { took, handed }.split();
        let (took, went) = split(Ok(Some("made".into())), Ok(()));
        assert_eq!(took.as_deref(), Some("made"));
        went.unwrap();
        // A busy side never hides a failure.
        let (took, went) = split(Err(busy()), Err(newer()));
        assert_eq!(
            (took, went.unwrap_err().user_message()),
            (None, NEWER.into())
        );
        let (_, went) = split(Ok(None), Err(busy()));
        assert!(matches!(went, Err(VaultimeError::Busy(_))));
        let (_, went) = split(Err(newer()), Err(VaultimeError::Invalid(MOVED.into())));
        assert_eq!(went.unwrap_err().user_message(), format!("{NEWER} {MOVED}"));
    }

    #[test]
    fn unknown_refusal_ends_with_advice() {
        // A reason only a newer Vaultime knows.
        let read = |text: &str| serde_json::from_str::<Refusal>(text).unwrap();
        assert_eq!(read(r#"{"why":"busy"}"#), Refusal::Busy);
        assert_eq!(read(r#"{"why":"failed"}"#), Refusal::Failed);
        let later = read(r#"{"why":"something_later"}"#);
        assert_eq!(later, Refusal::Unknown);
        assert_eq!(
            later.heard(false).user_message(),
            "The other device could not finish the sync. Update Vaultime on both, then sync again."
        );
    }

    /// Runs `host` on the host's side of one connection and `guest` on the
    /// guest's.
    fn both<H: Send, G>(
        host: impl FnOnce(&mut Channel<TcpStream>) -> H + Send,
        guest: impl FnOnce(&mut Channel<TcpStream>) -> G,
    ) -> (H, G) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::scope(|scope| {
            let served = scope.spawn(move || {
                let (stream, _) = listener.accept().unwrap();
                host(&mut host_channel(stream))
            });
            let asked = guest(&mut guest_channel(address));
            (served.join().unwrap(), asked)
        })
    }

    /// A guest's sync with a host that said farewell, which it confirms
    /// when `confirms`.
    fn ask_removed(channel: &mut Channel<TcpStream>, confirms: bool) -> Result<Asked> {
        let unused = std::path::Path::new("unused");
        let asked = ask(channel, || Ok(None), unused, "host", None, || {})?;
        if confirms {
            farewell(channel)?;
        }
        Ok(asked)
    }

    #[test]
    fn farewell_waits_for_proof() {
        let (parted, asked) = both(
            |channel| {
                let mut proven = false;
                let parted = part(channel, || {
                    proven = true;
                    Ok(())
                });
                (parted.is_ok(), proven)
            },
            |channel| ask_removed(channel, true),
        );
        assert_eq!(parted, (true, true));
        assert!(matches!(asked, Ok(Asked::Farewell)));

        // A guest that never confirms leaves the host as it was.
        let (parted, asked) = both(
            |channel| part(channel, || Ok(())),
            |channel| ask_removed(channel, false),
        );
        assert!(parted.is_err());
        assert!(matches!(asked, Ok(Asked::Farewell)));

        // As a first message sent again, which never seals a frame: the
        // host neither counts it nor says farewell.
        let (parted, ()) = both(
            |channel| {
                let mut proven = false;
                let parted = part(channel, || {
                    proven = true;
                    Ok(())
                });
                (parted.is_err(), proven)
            },
            |_| (),
        );
        assert_eq!(parted, (true, false));

        // A busy host says so, and the guest tries again.
        let busy = || Err(VaultimeError::Busy("Too many devices sync at once.".into()));
        let (parted, asked) = both(
            |channel| part(channel, busy),
            |channel| ask_removed(channel, true),
        );
        assert!(parted.is_err());
        assert!(matches!(asked, Err(VaultimeError::Busy(_))));
    }

    #[test]
    fn leaving_guest_ends_once_heard() {
        let unused = std::path::Path::new("unused");
        let hello = Hello {
            addresses: vec!["10.0.0.2".into()],
        };
        // The host hands over and reads nothing, and confirms.
        let (served, left) = both(
            |channel| {
                let served = serve(
                    channel,
                    &hello,
                    || panic!("nothing to hand over"),
                    unused,
                    "guest",
                    || panic!("nothing to read"),
                    || {},
                )
                .unwrap();
                farewell(channel).unwrap();
                served
            },
            leave,
        );
        assert!(matches!(served, Served::Farewell));
        left.unwrap();

        // Each removed the other, and each hears it.
        let (parted, left) = both(|channel| part(channel, || Ok(())), leave);
        parted.unwrap();
        left.unwrap();

        // A host that no longer pins the guest has nothing left to end.
        let unpaired = VaultimeError::Invalid(UNPAIRED.into());
        let ((), left) = both(|channel| turn_away(channel, &unpaired), leave);
        left.unwrap();

        // A host that never confirms leaves the guest as it was, and a busy
        // one says so.
        let (served, left) = both(
            |channel| {
                serve(
                    channel,
                    &hello,
                    || Ok(None),
                    unused,
                    "guest",
                    || None,
                    || {},
                )
            },
            leave,
        );
        assert!(matches!(served, Ok(Served::Farewell)));
        assert!(left.is_err());
        let busy = || Err(VaultimeError::Busy("Too many devices sync at once.".into()));
        let (parted, left) = both(|channel| part(channel, busy), leave);
        assert!(parted.is_err());
        assert!(matches!(left, Err(VaultimeError::Busy(_))));
    }

    #[test]
    fn early_leave_host_reads_nothing() {
        // The guest leaves right after the handshake.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::scope(|scope| {
            let served = scope.spawn(|| {
                let (stream, _) = listener.accept().unwrap();
                let mut channel = host_channel(stream);
                let (mut handed, mut read) = (false, false);
                let served = serve(
                    &mut channel,
                    &Hello {
                        addresses: Vec::new(),
                    },
                    || {
                        handed = true;
                        Ok(None)
                    },
                    std::path::Path::new("unused"),
                    "guest",
                    || {
                        read = true;
                        None
                    },
                    || {},
                );
                (served.is_err(), handed, read)
            });
            drop(guest_channel(address));
            assert_eq!(served.join().unwrap(), (true, false, false));
        });
    }
}
