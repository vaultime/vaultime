// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! A sync of two paired devices. The guest dials, the host greets it with
//! where it listens, then each hands the other its backup for paired
//! devices, the host first: the side that takes says which backup of the
//! other it merged last, the side that hands over sends nothing when it has
//! nothing newer, else the manifest, the taker names the files it lacks and
//! gets those. Each merges what it took once the connection is closed. A
//! side that cannot go on says why before it closes.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{Read, Write};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::wire::{Channel, FRAME_DATA_BYTES};
use crate::backup::merge::instant;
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

/// What a host tells its guest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// Where the host listens now.
    pub addresses: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Since {
    /// When the newest backup of the other side merged here was made.
    since: Option<String>,
}

/// Why a host turns away a guest it no longer pins.
pub(super) const UNPAIRED: &str = "A device that is no longer paired.";

/// Why one side ended a sync early, which it tells the other before it
/// closes the connection.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "why", content = "message", rename_all = "snake_case")]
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
    /// Something failed on its own side, as its message says.
    Failed(String),
    /// A reason only a newer Vaultime knows.
    #[serde(other)]
    Unknown,
}

impl Refusal {
    /// What this side tells the other of `error`, nothing once the
    /// connection is gone.
    fn of(error: &VaultimeError) -> Option<Self> {
        Some(match error {
            VaultimeError::Offline(_) => return None,
            VaultimeError::Busy(_) => Self::Busy,
            VaultimeError::Invalid(message) => match message.as_str() {
                UNPAIRED => Self::Unpaired,
                MOVED => Self::Moved,
                NEWER => Self::Newer,
                _ => Self::Rejected,
            },
            error => Self::Failed(error.user_message()),
        })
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
            Self::Failed(message) => {
                VaultimeError::Backup(format!("{other} could not finish the sync. {message}"))
            }
            Self::Unknown => VaultimeError::Backup(format!(
                "{other} could not finish the sync. Update Vaultime on both, then sync again."
            )),
        }
    }
}

/// Tells the other side why this one ends the sync, before it began too.
pub fn turn_away<S: Read + Write>(channel: &mut Channel<S>, why: &VaultimeError) {
    let Some(refusal) = Refusal::of(why) else {
        return;
    };
    if let Ok(data) = serde_json::to_vec(&refusal) {
        // The other side may have gone meanwhile.
        let _ = channel.send(REFUSED, &data);
    }
}

/// Tells the other side why this one ends the sync, as `served` failed.
fn refuse<S: Read + Write, T>(channel: &mut Channel<S>, served: &Result<T>) {
    if let Err(error) = served {
        turn_away(channel, error);
    }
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
        let refusal: Refusal = serde_json::from_slice(&data).map_err(|_| unexpected())?;
        return Err(refusal.heard(channel.dialed()));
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

/// The bytes a frame of `kind` announced, at most `cap` of them.
fn receive_bytes<S: Read + Write>(channel: &mut Channel<S>, kind: u8, cap: u64) -> Result<Vec<u8>> {
    let data = expect(channel, kind)?;
    let length = length_of(&data)?;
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

/// Hands over the backup `outgoing` gives unless the other side merged it
/// or a newer one before, which it says first. `outgoing` runs only once
/// that first frame came in sealed, which proves the other side.
pub fn hand_over<S: Read + Write>(
    channel: &mut Channel<S>,
    outgoing: impl FnOnce() -> Result<Option<Outgoing>>,
) -> Result<()> {
    let since: Since = receive_json(channel, SINCE)?;
    let outgoing = outgoing()?;
    let newer = outgoing.as_ref().filter(|outgoing| {
        since
            .since
            .as_deref()
            .is_none_or(|since| instant(&outgoing.created_at) > instant(since))
    });
    let Some(outgoing) = newer else {
        return channel.send(NOTHING_NEWER, &[]);
    };
    send_bytes(channel, MANIFEST, &outgoing.manifest)?;
    // Each file goes once, however often the other side names it.
    let wanted: BTreeSet<usize> = receive_json(channel, WANT)?;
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
    channel.send(DONE, &[])
}

/// Takes in the other side's backup unless it has none newer than `since`,
/// the newest of it merged here. Returns the backup that came in whole, kept
/// in its folder for the merge.
pub fn take_in<S: Read + Write>(
    channel: &mut Channel<S>,
    app_dir: &std::path::Path,
    device_id: &str,
    since: Option<String>,
) -> Result<Option<String>> {
    send_json(channel, SINCE, &Since { since })?;
    let (kind, data) = receive(channel)?;
    match kind {
        NOTHING_NEWER => return Ok(None),
        MANIFEST => {}
        _ => return Err(unexpected()),
    }
    let length = length_of(&data)?;
    if length > PAIRING_MANIFEST_BYTES {
        return Err(too_much());
    }
    let mut raw = Vec::new();
    while (raw.len() as u64) < length {
        raw.extend_from_slice(&expect(channel, DATA)?);
    }
    if raw.len() as u64 != length {
        return Err(unexpected());
    }
    let mut incoming = paired::incoming(app_dir, device_id, raw)?;
    send_json(channel, WANT, &incoming.wanted())?;
    for _ in 0..incoming.wanted().len() {
        receive_file(channel, &mut incoming)?;
    }
    expect(channel, DONE)?;
    let created_at = incoming.created_at().to_owned();
    incoming.finish()?;
    Ok(Some(created_at))
}

/// Writes the next file into its place, checking its length and checksum as
/// it comes.
fn receive_file<S: Read + Write>(channel: &mut Channel<S>, incoming: &mut Incoming) -> Result<()> {
    let header = expect(channel, FILE)?;
    if header.len() != 16 {
        return Err(unexpected());
    }
    let index = usize::try_from(length_of(&header[..8])?).map_err(|_| unexpected())?;
    let length = length_of(&header[8..])?;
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

/// The host's side once a pinned guest finished the handshake: greets it,
/// hands over and takes in. `outgoing` runs once the guest's first frame
/// came in, and `since`, which names the newest backup of the guest merged
/// here, only after the hand over, so nothing reads the database for a
/// guest that did not prove itself. Returns when the guest's backup it took
/// was made. A failure on this side, a busy one included, reaches the
/// guest before the connection closes, and one the guest tells comes back
/// as the error.
pub fn serve<S: Read + Write>(
    channel: &mut Channel<S>,
    hello: &Hello,
    outgoing: impl FnOnce() -> Result<Option<Outgoing>>,
    app_dir: &std::path::Path,
    guest_id: &str,
    since: impl FnOnce() -> Option<String>,
) -> Result<Option<String>> {
    send_json(channel, HELLO, hello)?;
    let served =
        hand_over(channel, outgoing).and_then(|()| take_in(channel, app_dir, guest_id, since()));
    refuse(channel, &served);
    served
}

/// The guest's side: hears the host's greeting, takes in and hands over.
/// Returns the greeting and when the host's backup it took was made. A
/// failure on this side reaches the host before the connection closes.
pub fn ask<S: Read + Write>(
    channel: &mut Channel<S>,
    outgoing: impl FnOnce() -> Result<Option<Outgoing>>,
    app_dir: &std::path::Path,
    host_id: &str,
    since: Option<String>,
) -> Result<(Hello, Option<String>)> {
    let hello: Hello = receive_json(channel, HELLO)?;
    let asked = take_in(channel, app_dir, host_id, since)
        .and_then(|took| hand_over(channel, outgoing).map(|()| took));
    refuse(channel, &asked);
    Ok((hello, asked?))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::net::{TcpListener, TcpStream};
    use std::thread;
    use std::time::Duration;

    use super::*;
    use crate::backup::testing::Pc;
    use crate::pairing::wire::{self, Pattern};

    const SOON: Duration = Duration::from_secs(10);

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
                stream.set_read_timeout(Some(SOON)).unwrap();
                let (_, mut channel) =
                    wire::answer(stream, &[1; 32], |_| None, |_, _| true).unwrap();
                let proven = Cell::new(false);
                let outgoing = || {
                    proven.set(true);
                    paired::outgoing(&host.db, &host.assets, &host.context, Duration::ZERO)
                };
                serve(
                    &mut channel,
                    &Hello {
                        addresses: vec!["10.0.0.2:1".into()],
                    },
                    outgoing,
                    &host.context.app_dir,
                    "guest",
                    || {
                        assert!(proven.get(), "read only after the guest proved itself");
                        host_since
                    },
                )
                .unwrap()
            });
            guest.act();
            let stream = TcpStream::connect(address).unwrap();
            stream.set_read_timeout(Some(SOON)).unwrap();
            let mut channel = wire::dial(
                stream,
                Pattern::Sync,
                &[2; 32],
                Some(&wire::public_of(&[1; 32])),
                None,
            )
            .unwrap();
            let outgoing =
                || paired::outgoing(&guest.db, &guest.assets, &guest.context, Duration::ZERO);
            let (hello, took) = ask(
                &mut channel,
                outgoing,
                &guest.context.app_dir,
                "host",
                guest_since,
            )
            .unwrap();
            assert_eq!(hello.addresses, ["10.0.0.2:1"]);
            (served.join().unwrap(), took)
        })
    }

    #[test]
    fn each_side_takes_the_others_backup_once() {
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
            exchange(&host, &guest, (Some(from_guest), Some(from_host))),
            (None, None)
        );
    }

    #[test]
    fn a_host_that_cannot_go_on_tells_the_guest_why() {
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
                VaultimeError::Backup("could not write the backup".into()),
                "The computer could not finish the sync. Could not write the backup",
            ),
        ] {
            thread::scope(|scope| {
                let served = scope.spawn(|| {
                    let (stream, _) = listener.accept().unwrap();
                    stream.set_read_timeout(Some(SOON)).unwrap();
                    let (_, mut channel) =
                        wire::answer(stream, &[1; 32], |_| None, |_, _| true).unwrap();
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
                    )
                });
                let stream = TcpStream::connect(address).unwrap();
                stream.set_read_timeout(Some(SOON)).unwrap();
                let mut channel = wire::dial(
                    stream,
                    Pattern::Sync,
                    &[2; 32],
                    Some(&wire::public_of(&[1; 32])),
                    None,
                )
                .unwrap();
                let refused = ask(&mut channel, || Ok(None), unused, "host", None).unwrap_err();
                assert_eq!(refused.user_message(), told);
                assert!(served.join().unwrap().is_err());
            });
        }
    }

    #[test]
    fn a_guest_that_cannot_take_the_hosts_backup_tells_the_host_why() {
        let host = Pc::new("host");
        let guest = Pc::new("guest");
        let game = host.game("Velvet Static", None);
        host.play(&game, 30);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (served, asked) = thread::scope(|scope| {
            let served = scope.spawn(|| {
                host.act();
                let (stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(SOON)).unwrap();
                let (_, mut channel) =
                    wire::answer(stream, &[1; 32], |_| None, |_, _| true).unwrap();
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
                )
            });
            guest.act();
            let stream = TcpStream::connect(address).unwrap();
            stream.set_read_timeout(Some(SOON)).unwrap();
            let mut channel = wire::dial(
                stream,
                Pattern::Sync,
                &[2; 32],
                Some(&wire::public_of(&[1; 32])),
                None,
            )
            .unwrap();
            let outgoing =
                || paired::outgoing(&guest.db, &guest.assets, &guest.context, Duration::ZERO);
            let asked = ask(&mut channel, outgoing, &guest.context.app_dir, "host", None);
            (served.join().unwrap().unwrap_err(), asked.unwrap_err())
        });
        assert_eq!(asked.user_message(), NEWER);
        assert_eq!(
            served.user_message(),
            concat!(
                "The other device runs an older Vaultime, which cannot read the backups of this ",
                device!(),
                ". Update Vaultime there, then sync again."
            )
        );
        assert_eq!(paired::held(&guest.context.app_dir, "host"), None);
    }

    #[test]
    fn a_reason_of_a_newer_vaultime_still_ends_the_sync_with_advice() {
        let read = |text: &str| serde_json::from_str::<Refusal>(text).unwrap();
        assert_eq!(read(r#"{"why":"busy"}"#), Refusal::Busy);
        assert_eq!(
            read(r#"{"why":"failed","message":"Disk full"}"#),
            Refusal::Failed("Disk full".into())
        );
        let later = read(r#"{"why":"something_later"}"#);
        assert_eq!(later, Refusal::Unknown);
        assert_eq!(
            later.heard(false).user_message(),
            "The other device could not finish the sync. Update Vaultime on both, then sync again."
        );
        assert_eq!(Refusal::of(&VaultimeError::Offline("gone".into())), None);
    }

    #[test]
    fn a_guest_that_leaves_after_the_handshake_makes_the_host_read_nothing() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::scope(|scope| {
            let served = scope.spawn(|| {
                let (stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(SOON)).unwrap();
                let (_, mut channel) =
                    wire::answer(stream, &[1; 32], |_| None, |_, _| true).unwrap();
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
                );
                (served.is_err(), handed, read)
            });
            let stream = TcpStream::connect(address).unwrap();
            stream.set_read_timeout(Some(SOON)).unwrap();
            let channel = wire::dial(
                stream,
                Pattern::Sync,
                &[2; 32],
                Some(&wire::public_of(&[1; 32])),
                None,
            )
            .unwrap();
            drop(channel);
            assert_eq!(served.join().unwrap(), (true, false, false));
        });
    }
}
