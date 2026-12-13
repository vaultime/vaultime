// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The encrypted channel between two paired devices: one cleartext byte that
//! names the handshake, for a sync the gate of the answer that led the guest
//! there (`find`), a Noise handshake whose prologue holds both, then frames
//! of one kind byte and data. Each Noise message travels with its length in
//! two bytes before it, as the Noise specification suggests for streams,
//! and the handshake's messages carry no data.
//!
//! The patterns: `IKpsk2` for the QR code, whose guest knows the host's key
//! and the code's secret. `XXpsk1` for the typed code, so the host reads the
//! guest's first message only with the code and sends its own key to no one
//! who lacks it. IK for a sync, whose host ends the handshake at the first
//! message of a key it gave no answer to. One deviation: the typed code's
//! secret holds 130 bits where Noise asks for 256, and anyone who sees the
//! first message may test guesses of it offline, which 130 bits make
//! hopeless.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use snow::{Builder, HandshakeState, TransportState};
use x25519_dalek::{PublicKey, StaticSecret};

use super::find::{GATE_BYTES, Gate};
use crate::error::{Result, VaultimeError};

pub const KEY_BYTES: usize = 32;
/// The most a Noise message holds, and its tag.
const MESSAGE_BYTES: usize = 65_535;
const TAG_BYTES: usize = 16;
/// The most data one frame carries, after its kind byte.
pub const FRAME_DATA_BYTES: usize = MESSAGE_BYTES - TAG_BYTES - 1;
const PROLOGUE: &[u8] = b"vaultime pair 1";

pub type Key = [u8; KEY_BYTES];

/// Which handshake a connection starts with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pattern {
    /// Pairing by the QR code: the guest knows the host's key, both the
    /// code's secret.
    Scanned,
    /// Pairing by the typed code, whose bits are the only thing both know.
    Typed,
    /// A sync of two paired devices, each knowing the other's key.
    Sync,
}

impl Pattern {
    fn byte(self) -> u8 {
        match self {
            Self::Scanned => 1,
            Self::Typed => 2,
            Self::Sync => 3,
        }
    }

    fn from_byte(byte: u8) -> Option<Self> {
        [Self::Scanned, Self::Typed, Self::Sync]
            .into_iter()
            .find(|pattern| pattern.byte() == byte)
    }

    fn noise(self) -> &'static str {
        match self {
            Self::Scanned => "Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s",
            Self::Typed => "Noise_XXpsk1_25519_ChaChaPoly_BLAKE2s",
            Self::Sync => "Noise_IK_25519_ChaChaPoly_BLAKE2s",
        }
    }

    fn psk_place(self) -> Option<u8> {
        match self {
            Self::Scanned => Some(2),
            Self::Typed => Some(1),
            Self::Sync => None,
        }
    }

    /// Whether the guest knows the host's key before the handshake.
    fn knows_host(self) -> bool {
        self != Self::Typed
    }
}

/// What a dial sends in the clear before its handshake.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Opening {
    pub pattern: Pattern,
    /// The gate a sync opens with, none for a pairing.
    pub gate: Option<Gate>,
}

impl Opening {
    /// The opening of a pairing by `pattern`.
    pub fn pairing(pattern: Pattern) -> Self {
        Self {
            pattern,
            gate: None,
        }
    }

    /// The opening of a sync, with the gate of the answer that led there.
    pub fn sync(gate: Gate) -> Self {
        Self {
            pattern: Pattern::Sync,
            gate: Some(gate),
        }
    }

    fn bytes(&self) -> Result<Vec<u8>> {
        if self.gate.is_some() != (self.pattern == Pattern::Sync) {
            return Err(VaultimeError::Invalid(
                "Only a sync opens with a gate.".into(),
            ));
        }
        let mut bytes = vec![self.pattern.byte()];
        bytes.extend(self.gate.iter().flatten());
        Ok(bytes)
    }
}

/// Reads what a dial sent before its handshake.
pub fn read_opening<S: Read>(stream: &mut S) -> Result<Opening> {
    let mut byte = [0];
    stream
        .read_exact(&mut byte)
        .map_err(|error| broke(&error))?;
    let pattern = Pattern::from_byte(byte[0])
        .ok_or_else(|| VaultimeError::Invalid("A handshake of another kind.".into()))?;
    if pattern != Pattern::Sync {
        return Ok(Opening::pairing(pattern));
    }
    let mut gate = [0; GATE_BYTES];
    stream
        .read_exact(&mut gate)
        .map_err(|error| broke(&error))?;
    Ok(Opening::sync(gate))
}

fn noise_error(error: snow::Error) -> VaultimeError {
    VaultimeError::Invalid(format!(
        "The other device did not finish the handshake: {error}"
    ))
}

fn ended() -> VaultimeError {
    VaultimeError::Offline("The other device ended the connection.".into())
}

/// What a read or write of a timed stream fails with once the whole
/// connection's time is up.
#[derive(Debug)]
struct Deadline;

impl std::fmt::Display for Deadline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the connection's time is up")
    }
}

impl std::error::Error for Deadline {}

/// Why a read or write broke off, as the player can act on it.
fn broke(error: &io::Error) -> VaultimeError {
    if matches!(error.get_ref(), Some(inner) if inner.is::<Deadline>()) {
        // The images that came in stay, so the next sync takes only the rest.
        return VaultimeError::Offline(
            "The sync took longer than one connection may last. The next sync goes on with what is left."
                .into(),
        );
    }
    match error.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => {
            VaultimeError::Offline("The other device stopped answering.".into())
        }
        _ => ended(),
    }
}

/// Whether `other` is a key a pairing can pin: one whose shared secret with
/// any key depends on both, which a low-order point does not.
pub fn usable_key(own: &Key, other: &Key) -> bool {
    StaticSecret::from(*own)
        .diffie_hellman(&PublicKey::from(*other))
        .was_contributory()
}

/// The public half of a static key.
pub fn public_of(own: &Key) -> Key {
    PublicKey::from(&StaticSecret::from(*own)).to_bytes()
}

/// How long one read or write of a connection may wait, and when the
/// connection ends whatever comes. Shared, so the side that serves moves
/// them on once the other side proved itself.
#[derive(Clone)]
pub struct Limits(Arc<Mutex<(Duration, Instant)>>);

impl Limits {
    pub fn new(idle: Duration, deadline: Instant) -> Self {
        Self(Arc::new(Mutex::new((idle, deadline))))
    }

    pub fn set(&self, idle: Duration, deadline: Instant) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = (idle, deadline);
    }

    /// Gives the connection `lasts` from now, as each half of a sync gets
    /// its own time.
    pub fn renew(&self, lasts: Duration) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).1 = Instant::now() + lasts;
    }

    fn wait(&self) -> io::Result<Duration> {
        let (idle, deadline) = *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, Deadline));
        }
        Ok(left.min(idle))
    }
}

/// A TCP stream held to its limits at every read and write, so a peer that
/// sends a byte now and then cannot keep it open.
pub struct Timed {
    stream: TcpStream,
    limits: Limits,
}

impl Timed {
    pub fn new(stream: TcpStream, limits: Limits) -> Result<Self> {
        stream
            .set_nonblocking(false)
            .map_err(|error| VaultimeError::Offline(error.to_string()))?;
        Ok(Self { stream, limits })
    }

    /// The address this side of the stream has.
    pub fn local_addr(&self) -> io::Result<std::net::SocketAddr> {
        self.stream.local_addr()
    }

    /// A copy of the connection, which another thread may shut.
    pub fn try_clone(&self) -> io::Result<TcpStream> {
        self.stream.try_clone()
    }

    /// The limits it is held to, which the side that holds them may move.
    pub fn limits(&self) -> Limits {
        self.limits.clone()
    }
}

impl Read for Timed {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.stream.set_read_timeout(Some(self.limits.wait()?))?;
        self.stream.read(buffer)
    }
}

impl Write for Timed {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.stream.set_write_timeout(Some(self.limits.wait()?))?;
        self.stream.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

/// A finished handshake: frames go both ways, each sealed.
pub struct Channel<S> {
    stream: S,
    noise: TransportState,
    remote: Key,
    /// The handshake's hash, the same on both sides and on no other
    /// connection, which claims sign.
    transcript: Vec<u8>,
    sealed: Vec<u8>,
}

fn read_message<S: Read>(stream: &mut S, into: &mut Vec<u8>) -> Result<()> {
    let mut length = [0; 2];
    stream
        .read_exact(&mut length)
        .map_err(|error| broke(&error))?;
    into.resize(usize::from(u16::from_be_bytes(length)), 0);
    stream.read_exact(into).map_err(|error| broke(&error))
}

fn write_message<S: Write>(stream: &mut S, message: &[u8]) -> Result<()> {
    let length = u16::try_from(message.len())
        .map_err(|_| VaultimeError::Invalid("A message too long to send.".into()))?;
    stream
        .write_all(&length.to_be_bytes())
        .and_then(|()| stream.write_all(message))
        .and_then(|()| stream.flush())
        .map_err(|error| broke(&error))
}

fn builder<'a>(pattern: Pattern, own: &'a Key, prologue: &'a [u8]) -> Result<Builder<'a>> {
    let params = pattern
        .noise()
        .parse()
        .map_err(|error: snow::Error| VaultimeError::Invalid(error.to_string()))?;
    Builder::new(params)
        .local_private_key(own)
        .and_then(|builder| builder.prologue(prologue))
        .map_err(noise_error)
}

fn prologue(opened: &[u8]) -> Vec<u8> {
    let mut prologue = PROLOGUE.to_vec();
    prologue.extend_from_slice(opened);
    prologue
}

/// Runs the handshake's messages until it is done. `admit` sees the other
/// side's key as soon as it is known and ends the handshake by saying no.
fn shake<S: Read + Write>(
    stream: &mut S,
    mut state: HandshakeState,
    mut admit: impl FnMut(&Key) -> bool,
) -> Result<(TransportState, Key, Vec<u8>)> {
    let mut message = vec![0; MESSAGE_BYTES];
    let mut payload = vec![0; MESSAGE_BYTES];
    let mut admitted = false;
    while !state.is_handshake_finished() {
        if state.is_my_turn() {
            let length = state
                .write_message(&[], &mut message)
                .map_err(noise_error)?;
            write_message(stream, &message[..length])?;
        } else {
            let mut received = Vec::new();
            read_message(stream, &mut received)?;
            let length = state
                .read_message(&received, &mut payload)
                .map_err(noise_error)?;
            if length != 0 {
                return Err(VaultimeError::Invalid(
                    "A handshake with data in it.".into(),
                ));
            }
        }
        if !admitted && let Some(remote) = state.get_remote_static() {
            let remote: Key = remote.try_into().map_err(|_| ended())?;
            if !admit(&remote) {
                return Err(VaultimeError::Invalid(
                    "A device this one does not know.".into(),
                ));
            }
            admitted = true;
        }
    }
    let remote: Key = state
        .get_remote_static()
        .and_then(|remote| remote.try_into().ok())
        .ok_or_else(ended)?;
    let transcript = state.get_handshake_hash().to_vec();
    Ok((
        state.into_transport_mode().map_err(noise_error)?,
        remote,
        transcript,
    ))
}

/// Dials as the guest, opening with `opening`. `host` is the host's key
/// where the pattern knows it, `psk` the secret of a pairing.
pub fn dial<S: Read + Write>(
    mut stream: S,
    opening: &Opening,
    own: &Key,
    host: Option<&Key>,
    psk: Option<&Key>,
) -> Result<Channel<S>> {
    let pattern = opening.pattern;
    let opened = opening.bytes()?;
    let prologue = prologue(&opened);
    let mut builder = builder(pattern, own, &prologue)?;
    if pattern.knows_host() {
        let host = host
            .filter(|host| usable_key(own, host))
            .ok_or_else(|| VaultimeError::Invalid("No usable key of the host.".into()))?;
        builder = builder.remote_public_key(host).map_err(noise_error)?;
    }
    if let Some(place) = pattern.psk_place() {
        let psk = psk.ok_or_else(|| VaultimeError::Invalid("No code to pair with.".into()))?;
        builder = builder.psk(place, psk).map_err(noise_error)?;
    }
    let state = builder.build_initiator().map_err(noise_error)?;
    stream.write_all(&opened).map_err(|error| broke(&error))?;
    let (noise, remote, transcript) = shake(&mut stream, state, |remote| usable_key(own, remote))?;
    Ok(Channel::new(stream, noise, remote, transcript))
}

/// Answers as the host a dial that opened with `opening`, which it read and
/// let in. `secret` is the secret of the code open for a pairing, `admit`
/// whether the guest's key may go on.
pub fn answer<S: Read + Write>(
    mut stream: S,
    opening: &Opening,
    own: &Key,
    secret: Option<&Key>,
    mut admit: impl FnMut(&Key) -> bool,
) -> Result<Channel<S>> {
    let pattern = opening.pattern;
    let prologue = prologue(&opening.bytes()?);
    let mut builder = builder(pattern, own, &prologue)?;
    if let Some(place) = pattern.psk_place() {
        let psk =
            secret.ok_or_else(|| VaultimeError::Invalid("No code is open to pair with.".into()))?;
        builder = builder.psk(place, psk).map_err(noise_error)?;
    }
    let state = builder.build_responder().map_err(noise_error)?;
    let (noise, remote, transcript) = shake(&mut stream, state, |remote| {
        usable_key(own, remote) && admit(remote)
    })?;
    Ok(Channel::new(stream, noise, remote, transcript))
}

impl<S: Read + Write> Channel<S> {
    fn new(stream: S, noise: TransportState, remote: Key, transcript: Vec<u8>) -> Self {
        Self {
            stream,
            noise,
            remote,
            transcript,
            sealed: vec![0; MESSAGE_BYTES],
        }
    }

    /// The other side's static key, as the handshake proved it.
    pub fn remote(&self) -> &Key {
        &self.remote
    }

    /// The handshake's hash, which only this connection shares.
    pub fn transcript(&self) -> &[u8] {
        &self.transcript
    }

    /// Whether this side dialed, as a guest does.
    pub fn dialed(&self) -> bool {
        self.noise.is_initiator()
    }

    pub fn send(&mut self, kind: u8, data: &[u8]) -> Result<()> {
        if data.len() > FRAME_DATA_BYTES {
            return Err(VaultimeError::Invalid("A frame too long to send.".into()));
        }
        let mut plain = Vec::with_capacity(data.len() + 1);
        plain.push(kind);
        plain.extend_from_slice(data);
        let length = self
            .noise
            .write_message(&plain, &mut self.sealed)
            .map_err(noise_error)?;
        write_message(&mut self.stream, &self.sealed[..length])
    }

    /// The next frame, its kind and its data.
    pub fn receive(&mut self) -> Result<(u8, Vec<u8>)> {
        let mut received = Vec::new();
        read_message(&mut self.stream, &mut received)?;
        let mut plain = vec![0; received.len()];
        let length = self
            .noise
            .read_message(&received, &mut plain)
            .map_err(noise_error)?;
        plain.truncate(length);
        if plain.is_empty() {
            return Err(VaultimeError::Invalid("An empty frame.".into()));
        }
        let kind = plain.remove(0);
        Ok((kind, plain))
    }
}

#[cfg(test)]
mod tests {
    use std::net::{TcpListener, TcpStream};
    use std::thread;
    use std::time::Duration;

    use super::*;

    const SOON: Duration = Duration::from_secs(10);

    fn key(byte: u8) -> Key {
        [byte; KEY_BYTES]
    }

    const GATE: Gate = [4; GATE_BYTES];

    fn opening(pattern: Pattern) -> Opening {
        if pattern == Pattern::Sync {
            Opening::sync(GATE)
        } else {
            Opening::pairing(pattern)
        }
    }

    /// A host on a loopback port that answers one dial with the code's
    /// `secret` and `admit`, echoes one frame and returns what it saw.
    fn host(
        own: Key,
        secret: Option<Key>,
        admit: Option<Key>,
    ) -> (u16, thread::JoinHandle<Result<(Opening, Key)>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let opening = read_opening(&mut stream)?;
            let mut channel = answer(stream, &opening, &own, secret.as_ref(), |remote| {
                admit.is_none_or(|admitted| admitted == *remote)
            })?;
            let (kind, data) = channel.receive()?;
            channel.send(kind + 1, &data)?;
            Ok((opening, *channel.remote()))
        });
        (port, handle)
    }

    fn dial_to(
        port: u16,
        pattern: Pattern,
        own: &Key,
        host: Option<&Key>,
        psk: Option<&Key>,
    ) -> Result<(u8, Vec<u8>, Key)> {
        let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(SOON)).unwrap();
        let mut channel = dial(stream, &opening(pattern), own, host, psk)?;
        channel.send(7, b"newest")?;
        let (kind, data) = channel.receive()?;
        Ok((kind, data, *channel.remote()))
    }

    #[test]
    fn connection_says_why_it_ended() {
        // Out of time, the other side went quiet, or it left.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let ours = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (theirs, _) = listener.accept().unwrap();
        let read = |limits: Limits| {
            let mut timed = Timed::new(ours.try_clone().unwrap(), limits).unwrap();
            read_message(&mut timed, &mut Vec::new())
                .unwrap_err()
                .user_message()
        };
        let later = std::time::Instant::now() + Duration::from_secs(10);
        let out_of_time = read(Limits::new(
            Duration::from_secs(1),
            std::time::Instant::now(),
        ));
        assert!(
            out_of_time.starts_with("The sync took longer"),
            "{out_of_time}"
        );
        assert_eq!(
            read(Limits::new(Duration::from_millis(50), later)),
            "The other device stopped answering."
        );
        drop(theirs);
        assert_eq!(
            read(Limits::new(Duration::from_secs(1), later)),
            "The other device ended the connection."
        );
    }

    #[test]
    fn each_pattern_carries_frames() {
        // Each side learns the other's key, for scanned, typed and sync handshakes.
        let (host_key, guest_key, secret) = (key(1), key(2), key(3));
        for pattern in [Pattern::Scanned, Pattern::Typed, Pattern::Sync] {
            let psk = pattern.psk_place().map(|_| secret);
            let (port, handle) = host(host_key, psk, None);
            let (kind, data, seen_host) = dial_to(
                port,
                pattern,
                &guest_key,
                Some(&public_of(&host_key)),
                psk.as_ref(),
            )
            .unwrap();
            assert_eq!((kind, data.as_slice()), (8, b"newest".as_slice()));
            assert_eq!(seen_host, public_of(&host_key));
            let (seen, seen_guest) = handle.join().unwrap().unwrap();
            assert_eq!(
                (seen, seen_guest),
                (opening(pattern), public_of(&guest_key))
            );
        }
    }

    #[test]
    fn changed_gate_fails_handshake() {
        // The handshake holds the opening, so a change on the way shows.
        let (host_key, guest_key) = (key(1), key(2));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let host = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut opening = read_opening(&mut stream)?;
            // As by someone on the way, who let the handshake through.
            opening.gate = Some([5; GATE_BYTES]);
            answer(stream, &opening, &host_key, None, |_| true).map(|_| ())
        });
        let stream = TcpStream::connect(address).unwrap();
        stream.set_read_timeout(Some(SOON)).unwrap();
        let dialed = dial(
            stream,
            &Opening::sync(GATE),
            &guest_key,
            Some(&public_of(&host_key)),
            None,
        );
        assert!(dialed.is_err());
        assert!(host.join().unwrap().is_err());
        // A sync opens with a gate and a pairing without.
        let no_gate = Opening {
            pattern: Pattern::Sync,
            gate: None,
        };
        assert!(no_gate.bytes().is_err());
        let gated = Opening {
            pattern: Pattern::Typed,
            gate: Some(GATE),
        };
        assert!(gated.bytes().is_err());
    }

    #[test]
    fn wrong_secret_or_host_fails() {
        let (host_key, guest_key) = (key(1), key(2));
        let (port, handle) = host(host_key, Some(key(3)), None);
        let wrong = key(4);
        assert!(
            dial_to(
                port,
                Pattern::Scanned,
                &guest_key,
                Some(&public_of(&host_key)),
                Some(&wrong)
            )
            .is_err()
        );
        assert!(handle.join().unwrap().is_err());

        let (port, handle) = host(host_key, Some(key(3)), None);
        assert!(dial_to(port, Pattern::Typed, &guest_key, None, Some(&wrong)).is_err());
        assert!(handle.join().unwrap().is_err());

        // A guest that pinned another host never gets past the first message.
        let (port, handle) = host(host_key, None, None);
        assert!(
            dial_to(
                port,
                Pattern::Sync,
                &guest_key,
                Some(&public_of(&key(5))),
                None
            )
            .is_err()
        );
        assert!(handle.join().unwrap().is_err());
    }

    /// What a host at `port` sends back to a first message of `pattern`
    /// made with `psk`, until it closes the connection.
    fn reply_to_first_message(
        port: u16,
        pattern: Pattern,
        host: Option<&Key>,
        psk: Option<&Key>,
    ) -> Vec<u8> {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(SOON)).unwrap();
        let opened = opening(pattern).bytes().unwrap();
        let prologue = prologue(&opened);
        let own = key(2);
        let mut builder = builder(pattern, &own, &prologue).unwrap();
        if let Some(host) = host {
            builder = builder.remote_public_key(host).unwrap();
        }
        if let (Some(place), Some(psk)) = (pattern.psk_place(), psk) {
            builder = builder.psk(place, psk).unwrap();
        }
        let mut state = builder.build_initiator().unwrap();
        let mut message = vec![0; MESSAGE_BYTES];
        let length = state.write_message(&[], &mut message).unwrap();
        stream.write_all(&opened).unwrap();
        write_message(&mut stream, &message[..length]).unwrap();
        let mut reply = Vec::new();
        // Windows may report the closed connection as reset.
        let _ = stream.read_to_end(&mut reply);
        reply
    }

    #[test]
    fn wrong_code_hides_host_key() {
        let host_key = key(1);
        let (port, handle) = host(host_key, Some(key(3)), None);
        // The host ends at the first message, before it sent its own key.
        let reply = reply_to_first_message(port, Pattern::Typed, None, Some(&key(4)));
        assert!(reply.is_empty(), "the host sent {} bytes", reply.len());
        assert!(handle.join().unwrap().is_err());
        // With the code it answers, and the guest learns the host's key.
        let (port, handle) = host(host_key, Some(key(3)), None);
        let (_, _, seen) = dial_to(port, Pattern::Typed, &key(2), None, Some(&key(3))).unwrap();
        assert_eq!(seen, public_of(&host_key));
        handle.join().unwrap().unwrap();
    }

    #[test]
    fn unanswered_key_ends_sync() {
        let host_key = key(1);
        let (port, handle) = host(host_key, None, Some(public_of(&key(9))));
        let reply = reply_to_first_message(port, Pattern::Sync, Some(&public_of(&host_key)), None);
        assert!(reply.is_empty(), "the host sent {} bytes", reply.len());
        assert!(handle.join().unwrap().is_err());
    }

    #[test]
    fn host_ends_unpinned_key_sync() {
        let (host_key, guest_key) = (key(1), key(2));
        let (port, handle) = host(host_key, None, Some(public_of(&key(9))));
        assert!(
            dial_to(
                port,
                Pattern::Sync,
                &guest_key,
                Some(&public_of(&host_key)),
                None
            )
            .is_err()
        );
        assert!(handle.join().unwrap().is_err());
    }

    #[test]
    fn no_open_code_refuses_pairing() {
        let (port, handle) = host(key(1), None, None);
        assert!(
            dial_to(
                port,
                Pattern::Scanned,
                &key(2),
                Some(&public_of(&key(1))),
                Some(&key(3))
            )
            .is_err()
        );
        assert!(handle.join().unwrap().is_err());
    }

    #[test]
    fn trickling_peer_cut_at_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let trickler = thread::spawn(move || {
            let mut stream = TcpStream::connect(address).unwrap();
            for _ in 0..40 {
                if stream.write_all(&[0]).is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
        });
        let (stream, _) = listener.accept().unwrap();
        let started = Instant::now();
        let limits = Limits::new(SOON, started + Duration::from_millis(300));
        let mut timed = Timed::new(stream, limits).unwrap();
        let mut buffer = [0; 64];
        assert!(timed.read_exact(&mut buffer).is_err());
        assert!(started.elapsed() < Duration::from_secs(1));
        drop(timed);
        trickler.join().unwrap();
    }

    #[test]
    fn low_order_key_unusable() {
        // The identity point, whose shared secret with any key is zero.
        let mut low = [0; KEY_BYTES];
        low[0] = 1;
        assert!(!usable_key(&key(1), &low));
        assert!(usable_key(&key(1), &public_of(&key(2))));
    }
}
