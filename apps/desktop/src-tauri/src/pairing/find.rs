// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a paired guest and its host send to find each other in the network
//! at home. Before a sync the guest sends a probe and the host answers with
//! the port it takes connections on. Both hold a nonce, a tag under a key
//! worked out from the two static keys and random bytes, so they name
//! neither device, and go to ports that change with every epoch. Nothing in
//! an answer is trusted beyond where to dial, as the handshake with the
//! pinned key decides as with every sync.
//!
//! The find key is HKDF-SHA256 without a salt of the host's static public
//! key followed by the guest's, expanded with `KEY_LABEL`. Neither key
//! crosses the network readable without the code of the pairing: by QR code
//! the guest sends its key sealed to the host's, which only the code shows,
//! and by typed code both go under keys of the code, which the host checks
//! before it sends its own (`wire`). Someone who knew the code and stood
//! between the two could learn both, and a find key learned so lets them
//! make the host answer and spend its answers, which holds syncs up but
//! lets no one in, as the handshake with the pinned keys decides. An epoch
//! is the Unix time in seconds divided by `PAIRING_FIND_EPOCH_SECS`, and
//! goes into a tag as eight bytes, big-endian. Each tag is HMAC-SHA256 under
//! the find key of a label, the epoch and what follows them below.
//!
//! - The port of an epoch: `PAIRING_DYNAMIC_PORT_LOWEST` plus the first two
//!   bytes of the tag of `PORT_LABEL`, big-endian, modulo the size of the
//!   range.
//! - A probe, `MESSAGE_BYTES` long: a random nonce of `NONCE_BYTES`, the
//!   tag of `PROBE_LABEL`, the nonce, the IPv4 address it goes to in four
//!   bytes and the second it was sent in eight, Unix time, big-endian, then
//!   that second masked with the first eight bytes of the tag of
//!   `TIME_LABEL` and the nonce, and random bytes to the end. Its second
//!   lies in its epoch. The host reads it only for an address of its own at
//!   home or the broadcast of its network there, so a probe that went to an
//!   address the host had before, which another device may hold now, gets
//!   an answer nowhere. It answers only a probe sent at most
//!   `PAIRING_PROBE_SKEW_SECS` before it began to hear, as it keeps the
//!   nonces it answered only in memory, so a probe someone recorded more
//!   than that before the host started again gets no second answer.
//! - An answer, as long: a random nonce of its own, the port masked with
//!   the first two bytes of the tag of `MASK_LABEL` and both nonces, the
//!   probe's first, the tag of `ANSWER_LABEL`, both nonces, the IPv4
//!   address the answer comes from in four bytes and the masked port, and
//!   random bytes to the end. It names the probe's nonce only inside its
//!   tags, is never larger than a probe, and fails its tag when sent again
//!   from another address.
//! - A gate, `GATE_BYTES` long, which the guest opens the connection an
//!   answer led it to with: the answer's nonce and the tag of `GATE_LABEL`,
//!   both nonces, the probe's first, the address in four bytes and the port
//!   in two, big-endian. The host lets a sync in only by the gate of an
//!   answer it gave lately, once, so only its guest gets to its handshake.

use std::io;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::{SystemTime, UNIX_EPOCH};

use hkdf::Hkdf;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

use super::wire::{KEY_BYTES, Key};
use crate::constants::{
    PAIRING_DYNAMIC_PORT_HIGHEST, PAIRING_DYNAMIC_PORT_LOWEST, PAIRING_FIND_EPOCH_SECS,
    PAIRING_PORT_TRIES,
};
use crate::error::{Result, VaultimeError};

const KEY_LABEL: &[u8] = b"vaultime find key 1";
const PORT_LABEL: &[u8] = b"vaultime find port 1";
const PROBE_LABEL: &[u8] = b"vaultime find probe 1";
const TIME_LABEL: &[u8] = b"vaultime find time 1";
const MASK_LABEL: &[u8] = b"vaultime find mask 1";
const ANSWER_LABEL: &[u8] = b"vaultime find answer 1";
const GATE_LABEL: &[u8] = b"vaultime find gate 1";

/// The length of a probe and of an answer.
pub const MESSAGE_BYTES: usize = 64;
const NONCE_BYTES: usize = 16;
const TAG_BYTES: usize = 32;
const PORT_BYTES: usize = 2;
const TIME_BYTES: usize = 8;
/// The length of a gate.
pub const GATE_BYTES: usize = NONCE_BYTES + TAG_BYTES;
const _: () = assert!(NONCE_BYTES + TAG_BYTES + TIME_BYTES <= MESSAGE_BYTES);
const _: () = assert!(NONCE_BYTES + PORT_BYTES + TAG_BYTES <= MESSAGE_BYTES);
const PORT_SPAN: u32 = PAIRING_DYNAMIC_PORT_HIGHEST as u32 - PAIRING_DYNAMIC_PORT_LOWEST as u32 + 1;
// Two bytes modulo the span make every port as likely.
const _: () = assert!((u16::MAX as u32 + 1).is_multiple_of(PORT_SPAN));

pub type Message = [u8; MESSAGE_BYTES];
pub type Nonce = [u8; NONCE_BYTES];
pub type Gate = [u8; GATE_BYTES];

/// The nonce of the answer `gate` follows, by which the host finds it.
pub fn gate_nonce(gate: &Gate) -> Nonce {
    gate[..NONCE_BYTES].try_into().expect("a nonce's length")
}

/// The port of the dynamic range that two bytes pick.
pub fn dynamic_port(bytes: [u8; 2]) -> u16 {
    let offset = u32::from(u16::from_be_bytes(bytes)) % PORT_SPAN;
    PAIRING_DYNAMIC_PORT_LOWEST + offset as u16
}

/// What `bind` makes of a random port of the dynamic range, trying up to
/// `PAIRING_PORT_TRIES` of them, as Hyper-V and WSL reserve blocks of the
/// range on Windows. A firewall rule for Vaultime opens that range alone,
/// and Linux picks its own ports below it.
pub fn bind_dynamic<T>(mut bind: impl FnMut(u16) -> io::Result<T>) -> io::Result<T> {
    let mut failed = io::Error::other("no port to try");
    for _ in 0..PAIRING_PORT_TRIES {
        let mut bytes = [0; 2];
        getrandom::fill(&mut bytes).map_err(io::Error::other)?;
        match bind(dynamic_port(bytes)) {
            Ok(bound) => return Ok(bound),
            Err(error) => failed = error,
        }
    }
    Err(failed)
}

/// The second of Unix time at `now`. A clock before 1970 counts as its
/// first.
pub fn second_at(now: SystemTime) -> u64 {
    now.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// The epoch of the second `second` of Unix time.
pub fn epoch_of(second: u64) -> u64 {
    second / PAIRING_FIND_EPOCH_SECS
}

/// The first second of `epoch`.
pub fn second_of_epoch(epoch: u64) -> u64 {
    epoch.saturating_mul(PAIRING_FIND_EPOCH_SECS)
}

/// The epoch at `now`.
pub fn epoch_at(now: SystemTime) -> u64 {
    epoch_of(second_at(now))
}

/// The epochs a host in `epoch` hears in: the one before, its own and the
/// next. A guest sends in its own alone, so two clocks less than an epoch
/// apart always meet, and looks in different epochs share no port.
pub fn around(epoch: u64) -> [u64; 3] {
    [epoch.saturating_sub(1), epoch, epoch.saturating_add(1)]
}

fn random() -> Result<Message> {
    let mut message = [0; MESSAGE_BYTES];
    getrandom::fill(&mut message).map_err(|error| {
        VaultimeError::Invalid(format!("no randomness to find a paired device: {error}"))
    })?;
    Ok(message)
}

/// One answer as both sides know it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Answered {
    pub epoch: u64,
    /// The nonce of the probe it answers.
    pub probe: Nonce,
    /// Its own nonce.
    pub answer: Nonce,
    /// Where the host takes the connection.
    pub at: SocketAddrV4,
}

/// The key a host and its guest find each other with.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct FindKey([u8; KEY_BYTES]);

// Never its bytes, so no log line holds the key.
impl std::fmt::Debug for FindKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FindKey(..)")
    }
}

impl FindKey {
    /// The find key of the host whose static public key is `host` and the
    /// guest whose static public key is `guest`.
    pub fn new(host: &Key, guest: &Key) -> Self {
        let mut both = [0; 2 * KEY_BYTES];
        both[..KEY_BYTES].copy_from_slice(host);
        both[KEY_BYTES..].copy_from_slice(guest);
        let mut key = [0; KEY_BYTES];
        Hkdf::<Sha256>::new(None, &both)
            .expand(KEY_LABEL, &mut key)
            .expect("32 bytes is a valid length");
        Self(key)
    }

    fn mac(&self, label: &[u8], epoch: u64) -> Hmac<Sha256> {
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(&self.0)
            .expect("HMAC takes keys of any length");
        mac.update(label);
        mac.update(&epoch.to_be_bytes());
        mac
    }

    /// The port the host hears this pairing's probes on in `epoch`.
    pub fn port(&self, epoch: u64) -> u16 {
        let tag = self.mac(PORT_LABEL, epoch).finalize().into_bytes();
        dynamic_port([tag[0], tag[1]])
    }

    fn probe_mac(&self, epoch: u64, nonce: &Nonce, to: Ipv4Addr, sent: u64) -> Hmac<Sha256> {
        let mut mac = self.mac(PROBE_LABEL, epoch);
        mac.update(nonce);
        mac.update(&to.octets());
        mac.update(&sent.to_be_bytes());
        mac
    }

    fn time_mask(&self, epoch: u64, nonce: &Nonce) -> u64 {
        let mut mac = self.mac(TIME_LABEL, epoch);
        mac.update(nonce);
        let tag = mac.finalize().into_bytes();
        u64::from_be_bytes(tag[..TIME_BYTES].try_into().expect("eight bytes"))
    }

    /// A new probe sent at the second `sent` of Unix time to `to`, of the
    /// epoch of that second, and its nonce.
    pub fn probe(&self, sent: u64, to: Ipv4Addr) -> Result<(Nonce, Message)> {
        let epoch = epoch_of(sent);
        let mut message = random()?;
        let nonce: Nonce = message[..NONCE_BYTES].try_into().expect("a nonce's length");
        let tag = self
            .probe_mac(epoch, &nonce, to, sent)
            .finalize()
            .into_bytes();
        let masked = sent ^ self.time_mask(epoch, &nonce);
        let rest = &mut message[NONCE_BYTES..];
        rest[..TAG_BYTES].copy_from_slice(&tag);
        rest[TAG_BYTES..][..TIME_BYTES].copy_from_slice(&masked.to_be_bytes());
        Ok((nonce, message))
    }

    /// The nonce of `data` and the second it was sent when it is a probe of
    /// this pairing in `epoch` sent to `to`.
    pub fn read_probe(&self, epoch: u64, to: Ipv4Addr, data: &[u8]) -> Option<(Nonce, u64)> {
        let message: &Message = data.try_into().ok()?;
        let nonce: Nonce = message[..NONCE_BYTES].try_into().ok()?;
        let rest = &message[NONCE_BYTES..];
        let masked = u64::from_be_bytes(rest[TAG_BYTES..][..TIME_BYTES].try_into().ok()?);
        let sent = masked ^ self.time_mask(epoch, &nonce);
        self.probe_mac(epoch, &nonce, to, sent)
            .verify_slice(&rest[..TAG_BYTES])
            .ok()?;
        (epoch_of(sent) == epoch).then_some((nonce, sent))
    }

    fn mask(&self, epoch: u64, probe: &Nonce, own: &[u8]) -> u16 {
        let mut mac = self.mac(MASK_LABEL, epoch);
        mac.update(probe);
        mac.update(own);
        let tag = mac.finalize().into_bytes();
        u16::from_be_bytes([tag[0], tag[1]])
    }

    fn answer_mac(
        &self,
        epoch: u64,
        probe: &Nonce,
        own: &[u8],
        from: Ipv4Addr,
        masked: &[u8],
    ) -> Hmac<Sha256> {
        let mut mac = self.mac(ANSWER_LABEL, epoch);
        mac.update(probe);
        mac.update(own);
        mac.update(&from.octets());
        mac.update(masked);
        mac
    }

    /// The answer to the probe of `epoch` with `probe`, sent from the host's
    /// address in `at` and naming its port.
    pub fn answer(
        &self,
        epoch: u64,
        probe: &Nonce,
        at: SocketAddrV4,
    ) -> Result<(Answered, Message)> {
        let mut message = random()?;
        let (own, rest) = message.split_at_mut(NONCE_BYTES);
        let masked = (at.port() ^ self.mask(epoch, probe, own)).to_be_bytes();
        let tag = self
            .answer_mac(epoch, probe, own, *at.ip(), &masked)
            .finalize()
            .into_bytes();
        rest[..PORT_BYTES].copy_from_slice(&masked);
        rest[PORT_BYTES..][..TAG_BYTES].copy_from_slice(&tag);
        let answered = Answered {
            epoch,
            probe: *probe,
            answer: own.try_into().expect("a nonce's length"),
            at,
        };
        Ok((answered, message))
    }

    /// What `data` says when it answers this pairing's probe of `epoch` with
    /// `probe` and came from `from`.
    pub fn read_answer(
        &self,
        epoch: u64,
        probe: &Nonce,
        from: Ipv4Addr,
        data: &[u8],
    ) -> Option<Answered> {
        let message: &Message = data.try_into().ok()?;
        let (own, rest) = message.split_at(NONCE_BYTES);
        let masked = &rest[..PORT_BYTES];
        self.answer_mac(epoch, probe, own, from, masked)
            .verify_slice(&rest[PORT_BYTES..][..TAG_BYTES])
            .ok()?;
        let port = u16::from_be_bytes([masked[0], masked[1]]) ^ self.mask(epoch, probe, own);
        Some(Answered {
            epoch,
            probe: *probe,
            answer: own.try_into().ok()?,
            at: SocketAddrV4::new(from, port),
        })
    }

    fn gate_mac(&self, answered: &Answered) -> Hmac<Sha256> {
        let mut mac = self.mac(GATE_LABEL, answered.epoch);
        mac.update(&answered.probe);
        mac.update(&answered.answer);
        mac.update(&answered.at.ip().octets());
        mac.update(&answered.at.port().to_be_bytes());
        mac
    }

    /// The gate a guest opens the connection `answered` led it to with.
    pub fn gate(&self, answered: &Answered) -> Gate {
        let mut gate = [0; GATE_BYTES];
        gate[..NONCE_BYTES].copy_from_slice(&answered.answer);
        gate[NONCE_BYTES..].copy_from_slice(&self.gate_mac(answered).finalize().into_bytes());
        gate
    }

    /// Whether `gate` is the one of `answered`, its tag checked in constant
    /// time.
    pub fn opens(&self, answered: &Answered, gate: &Gate) -> bool {
        gate_nonce(gate) == answered.answer
            && self
                .gate_mac(answered)
                .verify_slice(&gate[NONCE_BYTES..])
                .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const EPOCH: u64 = 1_965_000;
    /// A second in `EPOCH`.
    const SENT: u64 = EPOCH * PAIRING_FIND_EPOCH_SECS + 7;
    const HOST: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 20);
    const AT: SocketAddrV4 = SocketAddrV4::new(HOST, 51_234);
    const BROADCAST: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 255);

    fn key() -> FindKey {
        FindKey::new(&[1; KEY_BYTES], &[2; KEY_BYTES])
    }

    fn other() -> FindKey {
        FindKey::new(&[1; KEY_BYTES], &[3; KEY_BYTES])
    }

    /// Whether some byte stands at the same place in every one of `messages`.
    fn fixed_place(messages: &[Message]) -> Option<usize> {
        (0..MESSAGE_BYTES).find(|&place| {
            messages
                .iter()
                .all(|message| message[place] == messages[0][place])
        })
    }

    #[test]
    fn find_key_takes_ordered_keys() {
        // Swapped keys or a third key give another find key.
        let (host, guest) = ([1; KEY_BYTES], [2; KEY_BYTES]);
        // Each side works it out alone from what its pin holds, so a
        // pairing needs no message for it.
        assert_eq!(FindKey::new(&host, &guest), key());
        assert_ne!(FindKey::new(&guest, &host), key());
        assert_ne!(FindKey::new(&host, &[3; KEY_BYTES]), key());
        assert_ne!(FindKey::new(&[3; KEY_BYTES], &guest), key());
    }

    #[test]
    fn messages_share_no_fixed_bytes() {
        // Holds for probes and answers, also for answers to one probe.
        // Thirty-two random bytes agree by chance at one place in 2^248.
        let key = key();
        let probes: Vec<(Nonce, Message)> =
            (0..32).map(|_| key.probe(SENT, HOST).unwrap()).collect();
        let messages: Vec<Message> = probes.iter().map(|(_, probe)| *probe).collect();
        assert_eq!(fixed_place(&messages), None);
        let answers: Vec<Message> = probes
            .iter()
            .map(|(nonce, _)| key.answer(EPOCH, nonce, AT).unwrap().1)
            .collect();
        assert_eq!(fixed_place(&answers), None);
        // Neither do answers to one probe, as it may be heard twice.
        let again: Vec<Message> = (0..32)
            .map(|_| key.answer(EPOCH, &probes[0].0, AT).unwrap().1)
            .collect();
        assert_eq!(fixed_place(&again), None);
    }

    #[test]
    fn probe_reads_only_as_sent() {
        // Needs its key, its epoch and the address it went to, unchanged.
        let key = key();
        let (nonce, probe) = key.probe(SENT, HOST).unwrap();
        assert_eq!(key.read_probe(EPOCH, HOST, &probe), Some((nonce, SENT)));
        assert_eq!(other().read_probe(EPOCH, HOST, &probe), None);
        assert_eq!(key.read_probe(EPOCH + 1, HOST, &probe), None);
        // Read for another address, as when it went to one the host had.
        assert_eq!(key.read_probe(EPOCH, BROADCAST, &probe), None);
        let (nonce, sent) = key.probe(SENT, BROADCAST).unwrap();
        assert_eq!(key.read_probe(EPOCH, BROADCAST, &sent), Some((nonce, SENT)));
        let short = &probe[..MESSAGE_BYTES - 1];
        assert_eq!(key.read_probe(EPOCH, HOST, short), None);
        let mut longer = probe.to_vec();
        longer.push(0);
        assert_eq!(key.read_probe(EPOCH, HOST, &longer), None);
        // Its second changed on the way, as by one who would make an old
        // probe look new.
        let mut later = probe;
        later[NONCE_BYTES + TAG_BYTES + TIME_BYTES - 1] ^= 1;
        assert_eq!(key.read_probe(EPOCH, HOST, &later), None);
        for place in [0, NONCE_BYTES, NONCE_BYTES + TAG_BYTES - 1] {
            let mut changed = probe;
            changed[place] ^= 1;
            assert_eq!(key.read_probe(EPOCH, HOST, &changed), None, "{place}");
        }
    }

    #[test]
    fn answer_reads_only_for_probe() {
        // Read only from the address it came from, with its port unchanged.
        let key = key();
        let (nonce, probe) = key.probe(SENT, HOST).unwrap();
        let (answered, answer) = key.answer(EPOCH, &nonce, AT).unwrap();
        assert_eq!(answered.at, AT);
        assert_eq!(
            key.read_answer(EPOCH, &nonce, HOST, &answer),
            Some(answered)
        );
        // Sent again from another address, as by an onlooker who would
        // send the guest elsewhere.
        let elsewhere = Ipv4Addr::new(192, 168, 1, 66);
        assert_eq!(key.read_answer(EPOCH, &nonce, elsewhere, &answer), None);
        let (other_nonce, _) = key.probe(SENT, HOST).unwrap();
        assert_eq!(key.read_answer(EPOCH, &other_nonce, HOST, &answer), None);
        assert_eq!(key.read_answer(EPOCH + 1, &nonce, HOST, &answer), None);
        assert_eq!(other().read_answer(EPOCH, &nonce, HOST, &answer), None);
        // A probe is no answer, and a port changed on the way is caught.
        assert_eq!(key.read_answer(EPOCH, &nonce, HOST, &probe), None);
        for place in [0, NONCE_BYTES, NONCE_BYTES + PORT_BYTES] {
            let mut changed = answer;
            changed[place] ^= 1;
            assert_eq!(
                key.read_answer(EPOCH, &nonce, HOST, &changed),
                None,
                "{place}"
            );
        }
    }

    #[test]
    fn gate_opens_only_its_connection() {
        // Any other epoch, probe, answer or address keeps it shut.
        let key = key();
        let (nonce, _) = key.probe(SENT, HOST).unwrap();
        let (answered, answer) = key.answer(EPOCH, &nonce, AT).unwrap();
        let read = key.read_answer(EPOCH, &nonce, HOST, &answer).unwrap();
        let gate = key.gate(&read);
        assert!(key.opens(&answered, &gate));
        assert_eq!(gate_nonce(&gate), answered.answer);
        assert!(!other().opens(&answered, &gate));
        let changed = [
            Answered {
                epoch: EPOCH + 1,
                ..answered
            },
            Answered {
                probe: [9; NONCE_BYTES],
                ..answered
            },
            Answered {
                answer: [9; NONCE_BYTES],
                ..answered
            },
            Answered {
                at: SocketAddrV4::new(Ipv4Addr::new(192, 168, 1, 21), AT.port()),
                ..answered
            },
            Answered {
                at: SocketAddrV4::new(HOST, AT.port() + 1),
                ..answered
            },
        ];
        for answered in changed {
            assert!(!key.opens(&answered, &gate), "{answered:?}");
        }
        for place in [0, NONCE_BYTES, GATE_BYTES - 1] {
            let mut changed = gate;
            changed[place] ^= 1;
            assert!(!key.opens(&answered, &changed), "{place}");
        }
        // Another answer to the same probe makes another gate.
        let (again, _) = key.answer(EPOCH, &nonce, AT).unwrap();
        assert!(!key.opens(&again, &gate));
    }

    #[test]
    fn dynamic_ports_change_each_epoch() {
        // Every port lies in the dynamic range, and another key gets other ports.
        let key = key();
        let ports: Vec<u16> = (EPOCH..EPOCH + 64).map(|epoch| key.port(epoch)).collect();
        assert!(
            ports
                .iter()
                .all(|port| *port >= PAIRING_DYNAMIC_PORT_LOWEST)
        );
        let mut distinct = ports.clone();
        distinct.sort_unstable();
        distinct.dedup();
        // 64 picks of 16384 ports repeat one with a chance below 12 %, more
        // than a few never.
        assert!(distinct.len() > 60, "{ports:?}");
        assert_ne!(
            ports,
            (EPOCH..EPOCH + 64)
                .map(|epoch| other().port(epoch))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn bind_retries_dynamic_ports() {
        // Ports that fail are skipped, up to the number of tries.
        let tried = std::cell::RefCell::new(Vec::new());
        let bound = bind_dynamic(|port| {
            tried.borrow_mut().push(port);
            if tried.borrow().len() < 3 {
                Err(io::Error::other("reserved"))
            } else {
                Ok(port)
            }
        })
        .unwrap();
        let tried = tried.into_inner();
        assert_eq!((tried.len(), tried.last()), (3, Some(&bound)));
        assert!(
            tried
                .iter()
                .all(|port| *port >= PAIRING_DYNAMIC_PORT_LOWEST)
        );
        let mut count = 0;
        let failed = bind_dynamic(|_| -> io::Result<()> {
            count += 1;
            Err(io::Error::other("reserved"))
        });
        assert!(failed.is_err());
        assert_eq!(count, PAIRING_PORT_TRIES);
    }

    #[test]
    fn epoch_lasts_its_time() {
        // A host hears the epochs on either side as well.
        let start = UNIX_EPOCH + Duration::from_secs(EPOCH * PAIRING_FIND_EPOCH_SECS);
        assert_eq!(epoch_at(start), EPOCH);
        let almost = start + Duration::from_secs(PAIRING_FIND_EPOCH_SECS - 1);
        assert_eq!(epoch_at(almost), EPOCH);
        assert_eq!(epoch_at(almost + Duration::from_secs(1)), EPOCH + 1);
        assert_eq!(epoch_at(UNIX_EPOCH - Duration::from_secs(1)), 0);
        assert_eq!(second_at(start), EPOCH * PAIRING_FIND_EPOCH_SECS);
        assert_eq!(epoch_of(SENT), EPOCH);
        assert_eq!(around(EPOCH), [EPOCH - 1, EPOCH, EPOCH + 1]);
        assert_eq!(around(0), [0, 0, 1]);
    }
}
