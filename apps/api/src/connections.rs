// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The connections the server takes, watched so that one that ends while a
//! request comes in or waits for its answer leaves a warning in the log,
//! without the client's address. A request that got lost on the way then
//! shows whether it reached the server. As clients can cause such lines at
//! will, each kind comes at most so often, with how many came since. An
//! answer that passes its deadline ends its connection, and where clients
//! reach the server directly, so does a connection that stays idle. There
//! the server holds only so many connections at once, whatever their
//! addresses, and once it holds them a new one closes a connection without
//! a request in flight, one that never carried a signed-in request first,
//! of the address that holds the most in the network that does, or is
//! closed itself while every connection has a request in flight.

use std::any::Any;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Display;
use std::future::Future;
use std::hash::Hash;
use std::io::{self, ErrorKind, IoSlice};
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::serve::Listener;
use futures_util::task::AtomicWaker;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{Instant, Interval, MissedTickBehavior, Sleep};
use tracing::{Level, info, warn};
use uuid::Uuid;

use crate::constants::{
    ACCEPT_RETRY_MS, CONNECTION_SOURCE_IPV4_PREFIX_BITS, CONNECTION_SOURCE_IPV6_PREFIX_BITS,
    LOG_REPEAT_INTERVAL_SECS, MAX_OPEN_CONNECTIONS,
};
use crate::limits::AddressRange;

/// A connection's stream that notes whether the client sent something the
/// server has not answered yet. The rest of a request the server answered
/// early, which hyper reads after the answer, counts too, as bytes do not
/// tell where a request ends. It ends the connection once the answer it
/// writes passes its deadline (`Connection::answering`), with an idle limit
/// once no byte came or went for that long, and with a slot once its table
/// asks it to close to make room for a new connection.
pub struct Watched<S> {
    inner: S,
    /// Bytes came in after the last ones went out.
    unanswered: bool,
    /// The connections of the listener that ended with something
    /// unanswered, which the log names only so often.
    ends: Arc<Tally>,
    /// What the requests on the connection are at.
    connection: Arc<Connection>,
    /// How long the connection may go without a byte either way.
    idle: Option<Duration>,
    /// When a byte last came or went.
    last_byte: Instant,
    /// When a byte last went out.
    last_write: Instant,
    /// Wakes the connection when a deadline may have passed. It is set again
    /// only then, not with every byte.
    timer: Option<Pin<Box<Sleep>>>,
    /// The place of the connection in its listener's table, which it frees
    /// when it drops.
    slot: Option<Slot>,
}

/// Why the server cuts a connection.
#[derive(Clone, Copy)]
enum Cut {
    /// No byte came or went for this long.
    Idle(Duration),
    /// Its answer fell behind this least rate, in bytes per second.
    Slow(u64),
    /// Its answer sent no byte for this long.
    Stalled(Duration),
}

impl Cut {
    fn error(self) -> io::Error {
        let why = match self {
            Self::Idle(limit) => format!("no byte came or went for {} s", limit.as_secs()),
            Self::Slow(rate) => format!("its answer fell behind {rate} bytes a second"),
            Self::Stalled(limit) => format!("its answer sent no byte for {} s", limit.as_secs()),
        };
        io::Error::new(ErrorKind::TimedOut, format!("{why}, so the server cut it"))
    }
}

impl<S> Watched<S> {
    /// One whose end with something unanswered counts in `ends`.
    pub fn new(inner: S, ends: Arc<Tally>) -> Self {
        Self::with_idle(inner, None, ends)
    }

    /// One that is cut once no byte came or went for `limit`.
    pub fn idle_for(inner: S, limit: Duration, ends: Arc<Tally>) -> Self {
        Self::with_idle(inner, Some(limit), ends)
    }

    fn with_idle(inner: S, idle: Option<Duration>, ends: Arc<Tally>) -> Self {
        let now = Instant::now();
        Self {
            inner,
            unanswered: false,
            ends,
            connection: Arc::default(),
            idle,
            last_byte: now,
            last_write: now,
            timer: None,
            slot: None,
        }
    }

    /// One that holds `slot` until it drops, so its table may ask it to
    /// close.
    pub fn holding(mut self, slot: Slot) -> Self {
        self.connection = Arc::clone(&slot.connection);
        self.slot = Some(slot);
        self
    }

    /// What the requests on the connection are at, which they tell it.
    pub fn connection(&self) -> Arc<Connection> {
        Arc::clone(&self.connection)
    }

    /// Warns once when the connection ends with something unanswered.
    fn ended(&mut self, why: &dyn Display) {
        if std::mem::take(&mut self.unanswered) {
            self.ends.note(Some(why));
        }
    }

    fn came(&mut self) {
        self.unanswered = true;
        self.last_byte = Instant::now();
    }

    fn went(&mut self) {
        self.unanswered = false;
        let now = Instant::now();
        self.last_byte = now;
        self.last_write = now;
    }

    /// The deadline the connection meets first, and what passing it cuts.
    fn deadline(&self) -> Option<(Instant, Cut)> {
        let idle = self
            .idle
            .map(|limit| (self.last_byte + limit, Cut::Idle(limit)));
        let answer = self.connection.answer().map(|answer| {
            let moved = self.connection.written().saturating_sub(answer.written);
            let behind = answer.pace.due(answer.since, moved);
            let stalled = answer.since.max(self.last_write) + answer.pace.pause;
            if behind <= stalled {
                (behind, Cut::Slow(answer.pace.least_rate))
            } else {
                (stalled, Cut::Stalled(answer.pace.pause))
            }
        });
        idle.into_iter().chain(answer).min_by_key(|(at, _)| *at)
    }

    /// The error that ends the connection once its table asked it to close
    /// to make room for a new one. With `cx`, an ask that comes later wakes
    /// the task.
    fn made_room(&mut self, cx: Option<&mut Context<'_>>) -> Option<io::Error> {
        self.slot.as_ref()?;
        let asked = match cx {
            Some(cx) => self.connection.poll_closed(cx).is_ready(),
            None => self.connection.asked(),
        };
        if !asked {
            return None;
        }
        let error = io::Error::new(
            ErrorKind::ConnectionAborted,
            "the server closed it to make room for a new connection",
        );
        self.ended(&error);
        Some(error)
    }

    /// For a read or write that waits: the error that cuts the connection
    /// once it passed a deadline or its table closes it to make room, else
    /// the wait.
    fn waiting<T>(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<T>> {
        if let Some(error) = self.made_room(Some(cx)) {
            return Poll::Ready(Err(error));
        }
        let cut = loop {
            let Some((deadline, cut)) = self.deadline() else {
                return Poll::Pending;
            };
            if deadline <= Instant::now() {
                break cut;
            }
            let timer = self
                .timer
                .get_or_insert_with(|| Box::pin(tokio::time::sleep_until(deadline)));
            if poll_until(timer, deadline, cx).is_pending() {
                return Poll::Pending;
            }
        };
        let error = cut.error();
        self.ended(&error);
        Poll::Ready(Err(error))
    }

    fn wrote(
        &mut self,
        written: Poll<io::Result<usize>>,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<usize>> {
        match &written {
            Poll::Ready(Ok(count)) if *count > 0 => {
                self.went();
                self.connection.wrote(*count);
            }
            Poll::Ready(Err(error)) => self.ended(error),
            Poll::Pending => return self.waiting(cx),
            Poll::Ready(Ok(_)) => {}
        }
        written
    }

    fn settled(
        &mut self,
        done: Poll<io::Result<()>>,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        match &done {
            Poll::Ready(Err(error)) => self.ended(error),
            Poll::Pending => return self.waiting(cx),
            Poll::Ready(Ok(())) => {}
        }
        done
    }
}

impl<S> Drop for Watched<S> {
    fn drop(&mut self) {
        self.ended(&"the server closed it");
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Watched<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = &mut *self;
        if let Some(error) = this.made_room(None) {
            return Poll::Ready(Err(error));
        }
        let (before, room) = (buf.filled().len(), buf.remaining());
        let read = Pin::new(&mut this.inner).poll_read(cx, buf);
        match &read {
            Poll::Ready(Ok(())) if buf.filled().len() > before => this.came(),
            Poll::Ready(Ok(())) if room > 0 => this.ended(&"the client closed it"),
            Poll::Ready(Err(error)) => this.ended(error),
            Poll::Pending => return this.waiting(cx),
            Poll::Ready(Ok(())) => {}
        }
        read
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Watched<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = &mut *self;
        if let Some(error) = this.made_room(None) {
            return Poll::Ready(Err(error));
        }
        let written = Pin::new(&mut this.inner).poll_write(cx, data);
        this.wrote(written, cx)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let this = &mut *self;
        if let Some(error) = this.made_room(None) {
            return Poll::Ready(Err(error));
        }
        let written = Pin::new(&mut this.inner).poll_write_vectored(cx, data);
        this.wrote(written, cx)
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        if let Some(error) = this.made_room(None) {
            return Poll::Ready(Err(error));
        }
        let flushed = Pin::new(&mut this.inner).poll_flush(cx);
        if let Poll::Ready(Ok(())) = flushed {
            this.connection.flushed();
        }
        this.settled(flushed, cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        if let Some(error) = this.made_room(None) {
            return Poll::Ready(Err(error));
        }
        let shut = Pin::new(&mut this.inner).poll_shutdown(cx);
        this.settled(shut, cx)
    }
}

/// Polls `timer` towards `deadline`. It moves only to an earlier deadline
/// or once it went off, so a deadline that moves later with each byte sets
/// no timer each time, and the caller looks again once it goes off.
pub fn poll_until(
    timer: &mut Pin<Box<Sleep>>,
    deadline: Instant,
    cx: &mut Context<'_>,
) -> Poll<()> {
    if timer.is_elapsed() || timer.deadline() > deadline {
        timer.as_mut().reset(deadline);
    }
    timer.as_mut().poll(cx)
}

/// What a connection and the requests on it are at, which its stream, its
/// requests and the table of its listener share: whether the server asked
/// it to close, how many requests are in flight, each from when the server
/// begins its work, once its body arrived whole (`requests::Work`), until
/// its answer went out whole, and the deadlines of the answer the server
/// writes, which the stream keeps.
#[derive(Default)]
pub struct Connection {
    /// `CLOSING` once the server asked the connection to close, `IN_FLIGHT`
    /// for each request in flight, and `UNFLUSHED` while the end of an
    /// answer waits to go out. All in one word, so the server never closes
    /// a connection with a request in flight, nor hands one over to a
    /// connection it closes.
    state: AtomicUsize,
    /// The task that waits for the connection, which an ask to close wakes.
    waker: AtomicWaker,
    answers: Mutex<Answers>,
    /// The number of the next request handed over, by which its answer is
    /// known.
    next_request: AtomicU64,
    /// The bytes the stream wrote out, by which an answer's pace counts.
    written: AtomicU64,
    /// Who the last request on it that carried a session that checked out
    /// came from, and when a request last began or ended on it, by which
    /// the cap of connections picks the one it closes (`Connections`).
    marks: Mutex<Marks>,
}

/// In `Connection::state`, the server asked the connection to close.
const CLOSING: usize = 1;
/// In `Connection::state`, the end of an answer waits to go out.
const UNFLUSHED: usize = 2;
/// In `Connection::state`, one request in flight.
const IN_FLIGHT: usize = 4;

/// Who a signed-in request came from: its device, or for a session of 0.7,
/// which has no device, its account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SignedIn {
    Device(Uuid),
    OldAccount(Uuid),
}

/// What the cap of connections reads of a connection.
struct Marks {
    signed_in: Option<SignedIn>,
    /// When a request last began or ended on it, else when it opened.
    active: Instant,
}

impl Default for Marks {
    fn default() -> Self {
        Self {
            signed_in: None,
            active: Instant::now(),
        }
    }
}

/// How a body or an answer has to move: within `grace` of its start and
/// from then on at `least_rate` at least, all along, so one that trickles
/// ends right after its grace while a slow line finishes whatever its size,
/// and never with a pause longer than `pause`.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    pub pause: Duration,
    pub grace: Duration,
    /// In bytes per second.
    pub least_rate: u64,
}

impl Pace {
    /// When what began at `since` falls behind, having moved `moved` bytes.
    pub fn due(&self, since: Instant, moved: u64) -> Instant {
        let nanos = u128::from(moved) * 1_000_000_000 / u128::from(self.least_rate.max(1));
        let paced = Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX));
        since
            .checked_add(self.grace.saturating_add(paced))
            .unwrap_or_else(far_future)
    }
}

/// A moment no deadline reaches.
fn far_future() -> Instant {
    Instant::now() + Duration::from_secs(u64::from(u32::MAX))
}

/// The deadlines of the answer the server writes on a connection.
#[derive(Clone, Copy)]
pub struct Answering {
    /// The request it answers, see `Connection::hand_over`.
    pub request: u64,
    /// When it began.
    pub since: Instant,
    pub pace: Pace,
    /// The bytes the stream wrote out before it began.
    pub written: u64,
}

/// The answer the server writes on a connection, and the request whose
/// answer ended last and goes out with the next flush, with the places
/// among the requests in flight that request held, see `InFlight::park`.
#[derive(Default)]
struct Answers {
    current: Option<Answering>,
    ended: Option<u64>,
    parked: Vec<Box<dyn Any + Send>>,
}

impl Connection {
    /// Holds a request in flight until the guard drops, unless the server
    /// asked the connection to close. The guard knows the request by a
    /// number of its own.
    pub fn hand_over(self: &Arc<Self>) -> Option<InFlight> {
        self.state
            .try_update(Ordering::AcqRel, Ordering::Acquire, |state| {
                (state & CLOSING == 0).then_some(state + IN_FLIGHT)
            })
            .ok()?;
        let request = self.next_request.fetch_add(1, Ordering::Relaxed);
        self.touch();
        Some(InFlight {
            connection: Arc::clone(self),
            request,
            places: Vec::new(),
        })
    }

    /// Asks the connection to close unless a request is in flight on it, or
    /// the end of an answer waits to go out, and says whether it did.
    fn close_idle(&self) -> bool {
        let asked = self
            .state
            .compare_exchange(0, CLOSING, Ordering::AcqRel, Ordering::Acquire)
            .is_ok();
        if asked {
            self.waker.wake();
        }
        asked
    }

    /// Whether `close_idle` would close it.
    fn idle(&self) -> bool {
        self.state.load(Ordering::Acquire) == 0
    }

    /// Notes that a request on the connection carried a session of `who`
    /// that checked out.
    pub fn signed_in(&self, who: SignedIn) {
        self.marks().signed_in = Some(who);
    }

    /// Notes that a request began or ended on the connection.
    fn touch(&self) {
        self.marks().active = Instant::now();
    }

    /// Who the last signed-in request on the connection came from, and when
    /// a request last began or ended on it.
    fn marked(&self) -> (Option<SignedIn>, Instant) {
        let marks = self.marks();
        (marks.signed_in, marks.active)
    }

    fn marks(&self) -> MutexGuard<'_, Marks> {
        self.marks.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn asked(&self) -> bool {
        self.state.load(Ordering::Acquire) & CLOSING != 0
    }

    /// Ready once the server asked the connection to close, else wakes the
    /// task when it does.
    fn poll_closed(&self, cx: &mut Context<'_>) -> Poll<()> {
        if self.asked() {
            return Poll::Ready(());
        }
        self.waker.register(cx.waker());
        // An ask between the first look and the register found no waker.
        if self.asked() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }

    /// Puts the answer of the request `held` under `pace` from now on.
    pub fn answering(&self, held: &InFlight, pace: Pace) {
        self.answers().current = Some(Answering {
            request: held.request,
            since: Instant::now(),
            pace,
            written: self.written(),
        });
    }

    fn answer(&self) -> Option<Answering> {
        self.answers().current
    }

    /// Notes that the stream wrote out all it was given, so the end of an
    /// answer that came before went out too. The deadlines of another
    /// request's answer, as of one pipelined after an early answer, stay.
    fn flushed(&self) {
        let before = self.state.fetch_and(!UNFLUSHED, Ordering::AcqRel);
        if before & UNFLUSHED != 0 {
            let parked = {
                let mut answers = self.answers();
                if answers.current.map(|answer| answer.request) == answers.ended {
                    answers.current = None;
                }
                std::mem::take(&mut answers.parked)
            };
            // Its answer went out whole, so its places go back.
            drop(parked);
        }
    }

    fn wrote(&self, count: usize) {
        let count = u64::try_from(count).unwrap_or(u64::MAX);
        self.written.fetch_add(count, Ordering::Relaxed);
    }

    fn written(&self) -> u64 {
        self.written.load(Ordering::Relaxed)
    }

    fn answers(&self) -> MutexGuard<'_, Answers> {
        self.answers.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A request in flight on its connection, its number, and its places among
/// the requests in flight once it parked them. Once it drops, its answer
/// counts as out whole when the stream next wrote out all it was given.
pub struct InFlight {
    connection: Arc<Connection>,
    request: u64,
    places: Vec<Box<dyn Any + Send>>,
}

impl InFlight {
    /// Has the connection hold `places` from when the request ends until
    /// its answer went out whole, as only then the connection may close
    /// for a new one. A connection holds those of its last request whose
    /// answer still goes out, so answers piled up unread on one connection
    /// hold the places of one request, as they hold one connection.
    pub fn park(&mut self, places: Vec<Box<dyn Any + Send>>) {
        self.places.extend(places);
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        // The end first, so the answer never looks out before it is.
        let earlier = {
            let mut answers = self.connection.answers();
            answers.ended = Some(self.request);
            std::mem::replace(&mut answers.parked, std::mem::take(&mut self.places))
        };
        drop(earlier);
        let state = &self.connection.state;
        state.fetch_or(UNFLUSHED, Ordering::AcqRel);
        state.fetch_sub(IN_FLIGHT, Ordering::AcqRel);
        self.connection.touch();
    }
}

/// The connections of a listener that clients reach directly, all in one
/// table whatever their address, as an address tells little of the devices
/// behind it: a home, a carrier's shared address or Docker puts many under
/// one, and one device may come from many. The table caps them all
/// together (`Caps`) and refuses no address its share. Only to pick the
/// connection it closes at a cap it groups them by their source
/// (`source_of`), the network of their address, and within the source that
/// holds the most by their address (`first_of_flood`). So a flood from one
/// address closes its own first, also at home, where every device shares
/// one network, and a host that takes many addresses of its network closes
/// those of that network before any other's. Once it holds as many
/// handshakes as it takes, a new connection closes the handshake of that
/// address that waited longest, which frees a place among the connections
/// too. Once it holds as many connections, a new one closes one without a
/// request in flight, in its handshake, waiting for its next request or
/// with the head or the body of one still coming, as a request is in flight
/// only once the server begins its work (`requests::Work`): while there is
/// one that never carried a signed-in request, the least recently active of
/// the address that holds the most of those, else one of the device that
/// holds the most, again its least recently active. Where sources,
/// addresses or devices hold as many, the one whose next to close waited
/// longest goes, so with one each the table closes as it would without
/// them. A connection is active when a request begins or ends on it, so one
/// that trickles the head of a request counts from when it opened. While
/// every connection has a request in flight, the new one is closed instead,
/// until one of them ends, which the deadlines of each phase of a request
/// see to (`requests`). So no flood uses up memory or file handles, none
/// closes the connections of signed-in devices while others are left, and
/// no request in flight ends for a new connection.
/// Up to 0.8 the table counted by address, refused an address past its
/// share and picked down a ladder of networks, which shared one address
/// among the devices behind it.
#[derive(Clone, Default)]
pub struct Connections(Arc<Mutex<Table>>);

struct Table {
    /// The connections by their number, the oldest first.
    open: BTreeMap<u64, Open>,
    /// Of them those still in their handshake.
    handshakes: usize,
    /// The number of the next connection.
    next: u64,
    /// Connections closed to make room at the cap of connections.
    closed_for_connections: Tally,
    /// Handshakes closed to make room at the cap of handshakes.
    closed_for_handshakes: Tally,
    /// New connections closed at once as every connection had a request in
    /// flight.
    full: Tally,
}

impl Default for Table {
    fn default() -> Self {
        Self {
            open: BTreeMap::new(),
            handshakes: 0,
            next: 0,
            closed_for_connections: Tally::new(
                Level::WARN,
                "the server holds as many connections as it takes, so a new one closed one \
                 without a request in flight, one that never carried a signed-in request of the \
                 address that held the most in the network that did while there was one, else \
                 one of the device that held the most",
            ),
            closed_for_handshakes: Tally::new(
                Level::WARN,
                "the server works on as many handshakes as it takes, so a new connection closed \
                 the handshake that waited longest of the address that held the most in the \
                 network that did",
            ),
            full: Tally::new(
                Level::WARN,
                "the server holds as many connections as it takes, each with a request in \
                 flight, so it closes new ones until one of them ends",
            ),
        }
    }
}

/// A connection in the table.
struct Open {
    handshaking: bool,
    /// The address it comes from.
    peer: IpAddr,
    connection: Arc<Connection>,
}

/// Where a connection from `peer` comes from, as the table groups it to
/// pick the one it closes: the network of the first
/// `CONNECTION_SOURCE_IPV6_PREFIX_BITS` of an IPv6 address or the first
/// `CONNECTION_SOURCE_IPV4_PREFIX_BITS` of an IPv4 one, so one host counts
/// as one source whichever of its network's addresses it takes.
fn source_of(peer: IpAddr) -> AddressRange {
    let prefix = match peer {
        IpAddr::V4(_) => CONNECTION_SOURCE_IPV4_PREFIX_BITS,
        IpAddr::V6(_) => CONNECTION_SOURCE_IPV6_PREFIX_BITS,
    };
    AddressRange::first_bits(peer, prefix)
}

/// What a listener's table holds at most at once.
#[derive(Clone, Copy)]
pub struct Caps {
    pub connections: usize,
    pub handshakes: usize,
}

impl Connections {
    /// A slot for a new connection from `peer` in its handshake. At one of
    /// `caps` it first closes another connection: at the cap of handshakes
    /// one of those (`Table::close_handshake`), which frees a place among
    /// the connections too, else one without a request in flight
    /// (`Table::close_idle`), or, while every connection has one, it takes
    /// none.
    pub fn take(&self, caps: Caps, peer: IpAddr) -> Option<Slot> {
        self.take_at(caps, peer, Instant::now())
    }

    fn take_at(&self, caps: Caps, peer: IpAddr, now: Instant) -> Option<Slot> {
        let mut table = self.table();
        if table.handshakes >= caps.handshakes {
            if table.close_handshake() {
                table.closed_for_handshakes.note_at(None, now);
            }
        } else if table.open.len() >= caps.connections {
            if !table.close_idle() {
                table.full.note_at(None, now);
                return None;
            }
            table.closed_for_connections.note_at(None, now);
        }
        let id = table.next;
        table.next += 1;
        let connection = Arc::new(Connection::default());
        let open = Open {
            handshaking: true,
            // An IPv6 socket shows an IPv4 address as an IPv6 one.
            peer: peer.to_canonical(),
            connection: Arc::clone(&connection),
        };
        table.open.insert(id, open);
        table.handshakes += 1;
        Some(Slot {
            table: self.clone(),
            id,
            connection,
        })
    }

    /// Says how many came of each kind of line the table counts since the
    /// log last said it.
    pub fn flush(&self) {
        self.flush_at(Instant::now());
    }

    fn flush_at(&self, now: Instant) {
        let table = self.table();
        for tally in [
            &table.closed_for_connections,
            &table.closed_for_handshakes,
            &table.full,
        ] {
            tally.flush_at(now);
        }
    }

    fn table(&self) -> MutexGuard<'_, Table> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A connection the cap may close: its number, the address it comes from,
/// who the last signed-in request on it came from, and when a request last
/// began or ended on it.
#[derive(Clone, Copy)]
struct Candidate {
    id: u64,
    peer: IpAddr,
    signed_in: Option<SignedIn>,
    active: Instant,
}

impl Candidate {
    /// What orders candidates, the least recently active first, and of
    /// those as active the oldest.
    fn quiet(&self) -> (Instant, u64) {
        (self.active, self.id)
    }
}

/// Of `candidates`, while one never carried a signed-in request, the one
/// of those that `first_of_flood` picks, the least recently active first,
/// else the least recently active one of the device that holds the most.
fn pick(candidates: &[Candidate]) -> Option<u64> {
    let anyone = candidates
        .iter()
        .filter(|candidate| candidate.signed_in.is_none())
        .map(|candidate| (candidate.peer, candidate.quiet(), candidate.id));
    first_of_flood(anyone).or_else(|| {
        let signed_in = candidates
            .iter()
            .filter_map(|candidate| Some((candidate.signed_in?, candidate.quiet(), candidate.id)));
        first_of_most(signed_in).map(|(_, id)| id)
    })
}

/// Of `members`, each the address a connection comes from, its place in
/// line and the connection, the connection first in line of the address
/// that holds the most, among those of the source that holds the most.
fn first_of_flood<O: Copy + Ord>(
    members: impl Iterator<Item = (IpAddr, O, u64)> + Clone,
) -> Option<u64> {
    let by_source = members
        .clone()
        .map(|(peer, place, id)| (source_of(peer), place, id));
    let (source, _) = first_of_most(by_source)?;
    let of_source = members.filter(|(peer, ..)| source_of(*peer) == source);
    first_of_most(of_source).map(|(_, id)| id)
}

/// Of `members`, each a group, its place in line and a connection, the
/// group that holds the most and its connection first in line. Of groups
/// that hold as many, the one whose first comes earlier in line goes.
fn first_of_most<G: Copy + Eq + Hash, O: Copy + Ord>(
    members: impl IntoIterator<Item = (G, O, u64)>,
) -> Option<(G, u64)> {
    let mut held: HashMap<G, (usize, Reverse<O>, u64)> = HashMap::new();
    for (group, place, id) in members {
        let (count, first, first_id) = held.entry(group).or_insert((0, Reverse(place), id));
        *count += 1;
        if Reverse(place) > *first {
            (*first, *first_id) = (Reverse(place), id);
        }
    }
    held.into_iter()
        .max_by_key(|(_, (count, first, _))| (*count, *first))
        .map(|(group, (.., id))| (group, id))
}

impl Table {
    /// Closes the handshake that `first_of_flood` picks, the one that
    /// waited longest first, and says whether there was one.
    fn close_handshake(&mut self) -> bool {
        let handshakes = self
            .open
            .iter()
            .filter(|(_, open)| open.handshaking)
            .map(|(id, open)| (open.peer, *id, *id));
        let oldest = first_of_flood(handshakes);
        oldest.is_some_and(|id| self.close(id))
    }

    /// Closes a connection without a request in flight that `pick` picks,
    /// else, as one got a request meanwhile, the next, and says whether one
    /// went.
    fn close_idle(&mut self) -> bool {
        let mut candidates: Vec<Candidate> = self
            .open
            .iter()
            .filter(|(_, open)| open.connection.idle())
            .map(|(id, open)| {
                let (signed_in, active) = open.connection.marked();
                Candidate {
                    id: *id,
                    peer: open.peer,
                    signed_in,
                    active,
                }
            })
            .collect();
        while let Some(id) = pick(&candidates) {
            if self.close(id) {
                return true;
            }
            candidates.retain(|candidate| candidate.id != id);
        }
        false
    }

    /// Asks the connection `id` to close unless it has a request in flight,
    /// takes it off the table, and says whether it did.
    fn close(&mut self, id: u64) -> bool {
        let closed = self
            .open
            .get(&id)
            .is_some_and(|open| open.connection.close_idle());
        if closed {
            self.release(id);
        }
        closed
    }

    /// Takes the connection `id` off the table, unless it went already.
    fn release(&mut self, id: u64) {
        if let Some(open) = self.open.remove(&id)
            && open.handshaking
        {
            self.handshakes -= 1;
        }
    }

    /// Counts the connection `id` as past its handshake.
    fn shook_hands(&mut self, id: u64) {
        if let Some(open) = self.open.get_mut(&id)
            && std::mem::take(&mut open.handshaking)
        {
            self.handshakes -= 1;
        }
    }
}

/// A connection in its listener's table, counted until it drops or the
/// server closes it to make room, and its handshake until it finished.
pub struct Slot {
    table: Connections,
    id: u64,
    connection: Arc<Connection>,
}

impl Slot {
    /// Counts the connection as past its handshake.
    pub fn shook_hands(&mut self) {
        self.table.table().shook_hands(self.id);
    }

    /// Waits until the server asks the connection to close to make room for
    /// a new one.
    pub fn closed(&self) -> impl Future<Output = ()> + Send + 'static {
        let connection = Arc::clone(&self.connection);
        std::future::poll_fn(move |cx| connection.poll_closed(cx))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.table.table().release(self.id);
    }
}

/// Counts a kind of line that clients can cause as often as they like, so
/// that the log says it at once only when it did not within
/// `LOG_REPEAT_INTERVAL_SECS`, and no device fills the disk with it. Each
/// such interval the listener says how many came since (`Tally::flush`), so
/// no count waits for one more that may never come.
pub struct Tally {
    level: Level,
    /// What happened, the start of each line.
    line: &'static str,
    count: Mutex<Count>,
}

struct Count {
    /// When the log last said the line.
    said: Option<Instant>,
    /// How many came since that it did not say.
    unsaid: u64,
}

impl Tally {
    pub const fn new(level: Level, line: &'static str) -> Self {
        Self {
            level,
            line,
            count: Mutex::new(Count {
                said: None,
                unsaid: 0,
            }),
        }
    }

    /// Says the line, with `why`, once the log may say it again, else
    /// counts it.
    pub fn note(&self, why: Option<&dyn Display>) {
        self.note_at(why, Instant::now());
    }

    fn note_at(&self, why: Option<&dyn Display>, now: Instant) {
        let unsaid = {
            let mut count = self.count();
            let interval = Duration::from_secs(LOG_REPEAT_INTERVAL_SECS);
            if count
                .said
                .is_some_and(|said| now.saturating_duration_since(said) < interval)
            {
                count.unsaid = count.unsaid.saturating_add(1);
                return;
            }
            count.said = Some(now);
            std::mem::take(&mut count.unsaid)
        };
        let more = match unsaid {
            0 => String::new(),
            more => format!(", and {more} more since the last such line"),
        };
        match why {
            Some(why) => self.log(format_args!("{}{more}: {why}", self.line)),
            None => self.log(format_args!("{}{more}", self.line)),
        }
    }

    /// Says how many came since the log last said the line, if any did.
    pub fn flush(&self) {
        self.flush_at(Instant::now());
    }

    fn flush_at(&self, now: Instant) {
        let unsaid = {
            let mut count = self.count();
            if count.unsaid == 0 {
                return;
            }
            count.said = Some(now);
            std::mem::take(&mut count.unsaid)
        };
        let times = match unsaid {
            1 => "once more".to_owned(),
            more => format!("{more} more times"),
        };
        self.log(format_args!(
            "{}, {times} since the last such line",
            self.line
        ));
    }

    fn count(&self) -> MutexGuard<'_, Count> {
        self.count.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn log(&self, text: std::fmt::Arguments<'_>) {
        if self.level == Level::INFO {
            info!("{text}");
        } else {
            warn!("{text}");
        }
    }
}

/// The tally of a listener's connections that end with something
/// unanswered.
pub fn unanswered_ends() -> Arc<Tally> {
    Arc::new(Tally::new(
        Level::WARN,
        "a connection ended while a request came in or waited for its answer, or after an \
         answer that came before the rest of its request",
    ))
}

/// Ticks each `period`, the first time after one, when a listener says the
/// counts of its tallies.
pub fn flush_every(period: Duration) -> Interval {
    let mut interval = tokio::time::interval_at(Instant::now() + period, period);
    interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
    interval
}

/// Takes connections of plain http, as from a reverse proxy in front. A
/// proxy listed in `proxies` keeps as many as it likes, out of the table,
/// under limits of its own, and the limits on requests see to fairness
/// behind it. Any other address reaches the server directly, as when the
/// port is published beyond the machine, and its connections count in a
/// table as those of a server with its own certificate (`Connections`).
pub struct PlainListener {
    tcp: TcpListener,
    proxies: Vec<AddressRange>,
    connections: Connections,
    /// See `MAX_OPEN_CONNECTIONS`.
    caps: Caps,
    /// See `Watched::ends`.
    ends: Arc<Tally>,
    /// When to say the count of `ends`.
    flush: Interval,
}

impl PlainListener {
    pub fn new(tcp: TcpListener, proxies: Vec<AddressRange>) -> Self {
        // A connection of plain http has no handshake, so one of each.
        let handshakes = 1;
        Self {
            tcp,
            proxies,
            connections: Connections::default(),
            caps: Caps {
                connections: MAX_OPEN_CONNECTIONS,
                handshakes,
            },
            ends: unanswered_ends(),
            flush: flush_every(Duration::from_secs(LOG_REPEAT_INTERVAL_SECS)),
        }
    }
}

impl Listener for PlainListener {
    type Io = Watched<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            tokio::select! {
                (stream, peer) = accept(&self.tcp) => {
                    let watched = Watched::new(stream, Arc::clone(&self.ends));
                    if self.proxies.iter().any(|proxy| proxy.contains(peer.ip())) {
                        return (watched, peer);
                    }
                    let Some(mut slot) = self.connections.take(self.caps, peer.ip()) else {
                        continue;
                    };
                    slot.shook_hands();
                    return (watched.holding(slot), peer);
                }
                _ = self.flush.tick() => {
                    self.ends.flush();
                    self.connections.flush();
                }
            }
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.tcp.local_addr()
    }
}

/// The next connection. One that the client gave up before it was taken
/// is skipped at once, and a refusal of the system, like running out of
/// file descriptors, waits a moment, which may ease it.
pub async fn accept(tcp: &TcpListener) -> (TcpStream, SocketAddr) {
    loop {
        match tcp.accept().await {
            Ok(accepted) => return accepted,
            Err(error) if gone_before_taken(&error) => {}
            Err(error) => {
                warn!("could not take a connection: {error}");
                tokio::time::sleep(Duration::from_millis(ACCEPT_RETRY_MS)).await;
            }
        }
    }
}

fn gone_before_taken(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::ConnectionRefused | ErrorKind::ConnectionAborted | ErrorKind::ConnectionReset
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use axum::Router;
    use axum::routing::post;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tracing::subscriber::DefaultGuard;

    use std::future::pending;

    use super::*;
    use crate::requests::{Deadlines, serve};

    /// What the server logs on this thread from now on, until the guard
    /// goes. The tests run on one thread, so the server's tasks log there.
    pub fn capture_logs() -> (Arc<Mutex<Vec<u8>>>, DefaultGuard) {
        // While only one dispatcher lives, tracing keeps whether a callsite
        // logs as the thread that meets it first decides, which may be one
        // without a subscriber. A second one for good makes each thread ask
        // its own.
        static SECOND: std::sync::OnceLock<tracing::Dispatch> = std::sync::OnceLock::new();
        SECOND.get_or_init(|| tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default()));
        let logged = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&logged);
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(move || Sink(Arc::clone(&sink)))
            .finish();
        (logged, tracing::subscriber::set_default(subscriber))
    }

    struct Sink(Arc<Mutex<Vec<u8>>>);

    impl io::Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    pub fn text(logged: &Mutex<Vec<u8>>) -> String {
        String::from_utf8_lossy(&logged.lock().unwrap_or_else(PoisonError::into_inner)).into_owned()
    }

    /// Waits until the log holds `wanted`, for a few seconds at most.
    pub async fn until_logged(logged: &Mutex<Vec<u8>>, wanted: &str) {
        for _ in 0..500 {
            if text(logged).contains(wanted) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the log never said {wanted:?}: {}", text(logged));
    }

    #[test]
    fn captures_callsite_met_elsewhere() {
        // A subscriber another test holds at the same time hides the case,
        // so the test runs again alone, in a process of its own.
        const ALONE: &str = "VAULTIME_TEST_ALONE";
        if std::env::var_os(ALONE).is_none() {
            let (_, module) = module_path!().split_once("::").unwrap();
            let name = format!("{module}::captures_callsite_met_elsewhere");
            let run = std::process::Command::new(std::env::current_exe().unwrap())
                .args([&name, "--exact", "--test-threads=1"])
                .env(ALONE, "1")
                .output()
                .unwrap();
            let report = String::from_utf8_lossy(&run.stdout);
            assert!(run.status.success(), "{report}");
            assert!(report.contains("1 passed"), "{report}");
            return;
        }
        let (logged, _guard) = capture_logs();
        let log = || tracing::warn!("met on another thread first");
        // A thread without a subscriber of its own meets the callsite first.
        std::thread::spawn(log).join().unwrap();
        log();
        assert!(text(&logged).contains("met on another thread first"));
    }

    async fn plain_server() -> SocketAddr {
        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = tcp.local_addr().unwrap();
        let app = Router::new().route("/", post(|body: String| async move { body }));
        let listener = PlainListener::new(tcp, Vec::new());
        tokio::spawn(serve(listener, app, Deadlines::proxied(), pending()));
        address
    }

    const WARNING: &str = "a connection ended while a request came in or waited for its answer, or after an answer that came before the rest of its request";

    #[tokio::test]
    async fn cut_request_logged() {
        let (logged, _guard) = capture_logs();
        let address = plain_server().await;
        let mut stream = TcpStream::connect(address).await.unwrap();
        stream
            .write_all(b"POST / HTTP/1.1\r\nhost: vaultime\r\ncontent-length: 100\r\n\r\nhalf")
            .await
            .unwrap();
        drop(stream);
        until_logged(&logged, WARNING).await;
        assert!(!text(&logged).contains("127.0.0.1"), "{}", text(&logged));
    }

    #[tokio::test]
    async fn repeated_ends_logged_once() {
        let (logged, _guard) = capture_logs();
        let ends = unanswered_ends();
        for _ in 0..2 {
            let (mut client, server) = tokio::io::duplex(64);
            let mut stream = Watched::new(server, Arc::clone(&ends));
            client.write_all(b"POST").await.unwrap();
            stream.read_exact(&mut [0_u8; 4]).await.unwrap();
            drop(stream);
        }
        assert_eq!(
            text(&logged).matches(WARNING).count(),
            1,
            "{}",
            text(&logged)
        );
    }

    #[test]
    fn tally_says_once_per_interval() {
        let (logged, _guard) = capture_logs();
        let tally = Tally::new(Level::WARN, "a thing happened");
        let start = Instant::now();
        let interval = Duration::from_secs(LOG_REPEAT_INTERVAL_SECS);
        tally.note_at(Some(&"first"), start);
        tally.note_at(Some(&"second"), start);
        tally.note_at(None, start + interval / 2);
        tally.flush_at(start + interval / 2);
        // Nothing came since.
        tally.flush_at(start + interval);
        tally.note_at(Some(&"third"), start + interval);
        tally.note_at(Some(&"fourth"), start + interval * 2);
        let logged = text(&logged);
        assert_eq!(logged.matches("a thing happened").count(), 3, "{logged}");
        assert!(logged.contains("a thing happened: first"), "{logged}");
        assert!(
            logged.contains("a thing happened, 2 more times since the last such line"),
            "{logged}"
        );
        assert!(
            logged.contains("a thing happened, and 1 more since the last such line: fourth"),
            "{logged}"
        );
    }

    #[tokio::test]
    async fn counts_flushed_each_interval() {
        let (logged, _guard) = capture_logs();
        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = tcp.local_addr().unwrap();
        let mut listener = PlainListener::new(tcp, Vec::new());
        listener.flush = flush_every(Duration::from_millis(50));
        let app = Router::new().route("/", post(|body: String| async move { body }));
        tokio::spawn(serve(listener, app, Deadlines::proxied(), pending()));
        // The first is said at once, the second only by the count.
        for _ in 0..2 {
            let mut cut = TcpStream::connect(address).await.unwrap();
            cut.write_all(b"POST / HTTP/1.1\r\n").await.unwrap();
            drop(cut);
        }
        until_logged(&logged, "once more since the last such line").await;
    }

    /// Caps a test does not reach.
    const ROOMY: Caps = Caps {
        connections: 64,
        handshakes: 64,
    };

    /// Where the connections of a test with one source come from.
    const ONE: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 1));

    /// An address of the network `203.0.113.0/24`, one source.
    fn of_flood(last: u8) -> IpAddr {
        IpAddr::V4(std::net::Ipv4Addr::new(203, 0, 113, last))
    }

    #[test]
    fn sources_by_network() {
        let source = |address: &str| source_of(address.parse().unwrap());
        assert_eq!(source("192.0.2.1"), source("192.0.2.254"));
        assert_ne!(source("192.0.2.1"), source("192.0.3.1"));
        // As an IPv6 socket shows an IPv4 address.
        let held = Connections::default();
        let _shown = held.take(ROOMY, "::ffff:192.0.2.1".parse().unwrap());
        assert_eq!(held.table().open[&0].peer, ONE);
        // The block of a home.
        assert_eq!(source("2001:db8::1"), source("2001:db8:0:ff::1"));
        assert_ne!(source("2001:db8::1"), source("2001:db8:0:100::1"));
    }

    #[test]
    fn slots_freed_when_dropped() {
        let held = Connections::default();
        let mut first = held.take(ROOMY, ONE).unwrap();
        let second = held.take(ROOMY, ONE).unwrap();
        first.shook_hands();
        {
            let table = held.table();
            assert_eq!((table.open.len(), table.handshakes), (2, 1));
        }
        drop((first, second));
        let table = held.table();
        assert!(table.open.is_empty(), "nothing stays behind");
        assert_eq!(table.handshakes, 0);
    }

    #[test]
    fn dropped_stream_frees_slot() {
        let held = Connections::default();
        let caps = Caps {
            connections: 1,
            handshakes: 1,
        };
        let mut slot = held.take(caps, ONE).unwrap();
        slot.shook_hands();
        // A request in flight, so the cap closes nothing for a new one.
        let request = slot.connection.hand_over().unwrap();
        let stream = Watched::new(tokio::io::empty(), unanswered_ends()).holding(slot);
        assert!(held.take(caps, ONE).is_none());
        drop((request, stream));
        assert!(held.take(caps, ONE).is_some());
    }

    /// Slots that the server asked to close, by their names.
    fn closed<'a>(slots: &[(&'a str, &Slot)]) -> Vec<&'a str> {
        slots
            .iter()
            .filter(|(_, slot)| slot.connection.asked())
            .map(|(name, _)| *name)
            .collect()
    }

    /// Notes `slot` as last active `secs` after `start`.
    fn active(slot: &Slot, start: Instant, secs: u64) {
        slot.connection.marks().active = start + Duration::from_secs(secs);
    }

    #[test]
    fn closing_spares_requests() {
        let connection = Arc::new(Connection::default());
        let request = connection.hand_over().unwrap();
        assert!(!connection.close_idle(), "a request is in flight");
        drop(request);
        assert!(!connection.close_idle(), "its answer has not gone out");
        connection.flushed();
        assert!(connection.close_idle());
        assert!(connection.hand_over().is_none(), "it closes");
    }

    #[test]
    fn places_wait_for_flush() {
        // Of answers piled up unread, those of the last request hold on.
        let cap = crate::limits::InFlightCap::new(8);
        let place = || -> Vec<Box<dyn Any + Send>> { vec![Box::new(cap.hold(()).unwrap())] };
        let connection = Arc::new(Connection::default());
        let mut first = connection.hand_over().unwrap();
        first.park(place());
        drop(first);
        assert_eq!(cap.held(()), 1, "its answer has not gone out");
        let mut second = connection.hand_over().unwrap();
        second.park(place());
        drop(second);
        assert_eq!(cap.held(()), 1, "the first one's went back");
        connection.flushed();
        assert_eq!(cap.held(()), 0);
        let mut last = connection.hand_over().unwrap();
        last.park(place());
        drop((last, connection));
        assert_eq!(cap.held(()), 0, "they go with the connection");
    }

    #[test]
    fn pipelined_answer_keeps_its_deadlines() {
        let connection = Arc::new(Connection::default());
        let pace = Pace {
            pause: Duration::from_secs(1),
            grace: Duration::from_secs(1),
            least_rate: 1,
        };
        let early = connection.hand_over().unwrap();
        connection.answering(&early, pace);
        drop(early);
        // The next request came before the early answer went out.
        let next = connection.hand_over().unwrap();
        connection.flushed();
        assert!(
            connection.answer().is_none(),
            "the early one's went with it"
        );
        connection.answering(&next, pace);
        drop(next);
        // Its answer began before the one before it went out.
        let last = connection.hand_over().unwrap();
        connection.answering(&last, pace);
        connection.flushed();
        assert!(connection.answer().is_some(), "the last one's stay");
        drop(last);
        connection.flushed();
        assert!(connection.answer().is_none());
    }

    #[test]
    fn quietest_closes_first() {
        // Of connections that never carried a signed-in request.
        let held = Connections::default();
        let caps = Caps {
            connections: 4,
            handshakes: 8,
        };
        let start = Instant::now();
        let mut busy = held.take(caps, ONE).unwrap();
        busy.shook_hands();
        let _request = busy.connection.hand_over().unwrap();
        let mut quiet = held.take(caps, ONE).unwrap();
        quiet.shook_hands();
        let mut recent = held.take(caps, ONE).unwrap();
        recent.shook_hands();
        // Its handshake still runs.
        let shaking = held.take(caps, ONE).unwrap();
        active(&quiet, start, 1);
        active(&shaking, start, 2);
        active(&recent, start, 3);
        let slots = [
            ("busy", &busy),
            ("quiet", &quiet),
            ("recent", &recent),
            ("shaking", &shaking),
        ];
        let mut newer = Vec::new();
        for names in [
            &["quiet"][..],
            &["quiet", "shaking"],
            &["quiet", "recent", "shaking"],
        ] {
            let mut new = held.take(caps, ONE).unwrap();
            new.shook_hands();
            newer.push((new.connection.hand_over(), new));
            assert_eq!(closed(&slots), names);
        }
        // Only requests in flight are left, so a new one is closed.
        assert!(held.take(caps, ONE).is_none());
        assert!(!busy.connection.asked());
        assert!(!newer.iter().any(|(_, slot)| slot.connection.asked()));
    }

    #[test]
    fn full_closes_oldest_handshake() {
        // Of a lone source, whose addresses take turns.
        let held = Connections::default();
        let caps = Caps {
            connections: 8,
            handshakes: 3,
        };
        let first = held.take(caps, of_flood(1)).unwrap();
        let mut done = held.take(caps, of_flood(2)).unwrap();
        done.shook_hands();
        let second = held.take(caps, of_flood(3)).unwrap();
        let third = held.take(caps, of_flood(4)).unwrap();
        let _new = held.take(caps, of_flood(5)).unwrap();
        let slots = [
            ("first", &first),
            ("done", &done),
            ("second", &second),
            ("third", &third),
        ];
        assert_eq!(closed(&slots), ["first"]);
        let table = held.table();
        assert_eq!((table.open.len(), table.handshakes), (4, 3));
    }

    #[test]
    fn handshake_flood_closes_its_own() {
        let held = Connections::default();
        let caps = Caps {
            connections: 64,
            handshakes: 4,
        };
        // It waited longest, then a host floods from its network.
        let waiting = held.take(caps, ONE).unwrap();
        let flood: Vec<Slot> = (1..=20)
            .map(|last| held.take(caps, of_flood(last)).unwrap())
            .collect();
        assert!(!waiting.connection.asked());
        let closed = flood.iter().filter(|slot| slot.connection.asked());
        assert_eq!(closed.count(), 17, "all but the newest three");
        // Another new one of the first source closes the flood's too.
        let _again = held.take(caps, ONE).unwrap();
        assert!(!waiting.connection.asked());
        assert!(flood[17].connection.asked());
    }

    #[test]
    fn neighbors_outlast_home_flood() {
        // One machine floods from its one address of a home's network, with
        // handshakes or with connections that never sign in.
        for handshaking in [true, false] {
            let held = Connections::default();
            let caps = Caps {
                connections: if handshaking { 64 } else { 5 },
                handshakes: if handshaking { 5 } else { 64 },
            };
            let start = Instant::now();
            let take = |last: u8, secs: u64| {
                let mut slot = held.take(caps, of_flood(last)).unwrap();
                if !handshaking {
                    slot.shook_hands();
                }
                active(&slot, start, secs);
                slot
            };
            // They waited longest.
            let neighbors = [take(1, 0), take(2, 1)];
            let flood: Vec<Slot> = (2..22).map(|secs| take(9, secs)).collect();
            assert!(!neighbors.iter().any(|slot| slot.connection.asked()));
            let closed = flood.iter().filter(|slot| slot.connection.asked());
            assert_eq!(closed.count(), 17, "all but the newest three");
            // A neighbor's next one closes the flood's too.
            let _again = take(1, 22);
            assert!(!neighbors.iter().any(|slot| slot.connection.asked()));
            assert!(flood[17].connection.asked());
        }
    }

    #[test]
    fn home_block_floods_as_one() {
        // Each handshake from another /64 of one home's /56.
        let held = Connections::default();
        let caps = Caps {
            connections: 64,
            handshakes: 4,
        };
        let waiting = held.take(caps, "2001:db8:1::1".parse().unwrap()).unwrap();
        let flood: Vec<Slot> = (0..20)
            .map(|n| {
                let network = format!("2001:db8:2:{n:x}::1").parse().unwrap();
                held.take(caps, network).unwrap()
            })
            .collect();
        assert!(!waiting.connection.asked());
        let closed = flood.iter().filter(|slot| slot.connection.asked());
        assert_eq!(closed.count(), 17, "all but the newest three");
    }

    #[test]
    fn idle_flood_closes_its_own() {
        // Connections past their handshake that never signed in, as on the
        // listener of plain http.
        let held = Connections::default();
        let caps = Caps {
            connections: 4,
            handshakes: 64,
        };
        let start = Instant::now();
        let mut waiting = held.take(caps, ONE).unwrap();
        waiting.shook_hands();
        active(&waiting, start, 0);
        let mut flood = Vec::new();
        for last in 1..=20 {
            let mut slot = held.take(caps, of_flood(last)).unwrap();
            slot.shook_hands();
            active(&slot, start, u64::from(last));
            flood.push(slot);
        }
        assert!(
            !waiting.connection.asked(),
            "the quietest, of another source"
        );
        let closed = flood.iter().filter(|slot| slot.connection.asked());
        assert_eq!(closed.count(), 17);
    }

    #[test]
    fn signed_in_devices_close_last() {
        let held = Connections::default();
        let caps = Caps {
            connections: 4,
            handshakes: 64,
        };
        let mut devices = Vec::new();
        for who in [
            SignedIn::Device(Uuid::new_v4()),
            SignedIn::OldAccount(Uuid::new_v4()),
        ] {
            let mut slot = held.take(caps, ONE).unwrap();
            slot.shook_hands();
            slot.connection.signed_in(who);
            devices.push(slot);
        }
        // A flood of connections that never sign in, from anywhere.
        let mut flood = Vec::new();
        for _ in 0..40 {
            flood.push(held.take(caps, ONE).unwrap());
        }
        assert!(!devices.iter().any(|slot| slot.connection.asked()));
        // Once no one else's is left to close, a signed-in one goes too.
        drop(flood);
        let mut busy = Vec::new();
        for _ in 0..3 {
            let slot = held.take(caps, ONE).unwrap();
            busy.push((slot.connection.hand_over(), slot));
        }
        let asked = devices.iter().filter(|slot| slot.connection.asked());
        assert_eq!(asked.count(), 1);
    }

    #[test]
    fn device_holding_most_closes_first() {
        let held = Connections::default();
        let caps = Caps {
            connections: 6,
            handshakes: 64,
        };
        let start = Instant::now();
        let signed = |who: SignedIn, secs: u64| {
            let mut slot = held.take(caps, ONE).unwrap();
            slot.shook_hands();
            slot.connection.signed_in(who);
            active(&slot, start, secs);
            slot
        };
        let phone = signed(SignedIn::Device(Uuid::new_v4()), 0);
        let pc = signed(SignedIn::Device(Uuid::new_v4()), 1);
        // A device that keeps four, which were last active at these times.
        let many = SignedIn::Device(Uuid::new_v4());
        let flood: Vec<Slot> = [5, 2, 4, 3]
            .into_iter()
            .map(|secs| signed(many, secs))
            .collect();
        let mut newer = Vec::new();
        let mut take = || {
            let slot = held.take(caps, ONE).unwrap();
            newer.push((slot.connection.hand_over(), slot));
        };
        for _ in 0..3 {
            take();
        }
        let asked: Vec<bool> = flood.iter().map(|slot| slot.connection.asked()).collect();
        assert_eq!(asked, [false, true, true, true]);
        assert!(!phone.connection.asked() && !pc.connection.asked());
        // Each holds one now, and the quietest goes.
        take();
        assert!(phone.connection.asked());
        assert!(!pc.connection.asked() && !flood[0].connection.asked());
    }

    #[test]
    fn full_warns_each_interval() {
        let (logged, _guard) = capture_logs();
        let warned = |line: &str| text(&logged).matches(line).count();
        let start = Instant::now();
        let interval = Duration::from_secs(LOG_REPEAT_INTERVAL_SECS);
        for (caps, line) in [
            (
                (1, 8),
                "so a new one closed one without a request in flight",
            ),
            ((8, 1), "as many handshakes as it takes"),
        ] {
            let held = Connections::default();
            let caps = Caps {
                connections: caps.0,
                handshakes: caps.1,
            };
            // Each new one closes the one before, so the server never holds none.
            let mut open = Vec::new();
            for _ in 0..4 {
                open.push(held.take_at(caps, ONE, start).unwrap());
            }
            assert_eq!(warned(line), 1);
            open.push(held.take_at(caps, ONE, start + interval).unwrap());
            assert_eq!(warned(line), 2);
        }
        // A request in flight on the one connection the server takes.
        let held = Connections::default();
        let caps = Caps {
            connections: 1,
            handshakes: 8,
        };
        let busy = held.take_at(caps, ONE, start).unwrap();
        let _request = busy.connection.hand_over().unwrap();
        for _ in 0..3 {
            assert!(held.take_at(caps, ONE, start).is_none());
        }
        assert_eq!(warned("each with a request in flight"), 1);
        held.flush_at(start);
        let logged = text(&logged);
        assert_eq!(
            logged
                .matches("and 2 more since the last such line")
                .count(),
            2,
            "{logged}"
        );
        assert!(
            logged.contains("2 more times since the last such line"),
            "{logged}"
        );
    }

    #[tokio::test]
    async fn closed_slot_ends_stream() {
        let held = Connections::default();
        let caps = Caps {
            connections: 1,
            handshakes: 1,
        };
        let (_client, server) = tokio::io::duplex(64);
        let mut slot = held.take(caps, ONE).unwrap();
        slot.shook_hands();
        let mut stream = Watched::new(server, unanswered_ends()).holding(slot);
        let reading = tokio::spawn(async move {
            let mut byte = [0_u8; 1];
            stream.read(&mut byte).await
        });
        // The read waits for a byte that never comes.
        tokio::task::yield_now().await;
        let _newer = held.take(caps, ONE).unwrap();
        let read = tokio::time::timeout(Duration::from_secs(5), reading)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(read.unwrap_err().kind(), ErrorKind::ConnectionAborted);
    }

    #[tokio::test]
    async fn plain_counts_all_but_proxies() {
        for (proxies, counted) in [
            (Vec::new(), true),
            (vec!["127.0.0.1".parse().unwrap()], false),
        ] {
            let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = tcp.local_addr().unwrap();
            let mut listener = PlainListener::new(tcp, proxies);
            listener.caps.connections = 1;
            let began = Arc::new(tokio::sync::Notify::new());
            let waiting = Arc::clone(&began);
            let wait = move || async move {
                waiting.notify_one();
                pending::<&'static str>().await
            };
            let app = Router::new()
                .route("/", post(|body: String| async move { body }))
                .route("/wait", axum::routing::get(wait));
            tokio::spawn(serve(listener, app, Deadlines::proxied(), pending()));
            // A request in flight holds the one connection the table takes.
            let mut first = TcpStream::connect(address).await.unwrap();
            first
                .write_all(b"GET /wait HTTP/1.1\r\nhost: vaultime\r\n\r\n")
                .await
                .unwrap();
            began.notified().await;
            let mut second = TcpStream::connect(address).await.unwrap();
            second
                .write_all(b"POST / HTTP/1.1\r\nhost: vaultime\r\ncontent-length: 2\r\n\r\nok")
                .await
                .unwrap();
            let mut answer = Vec::new();
            let read = tokio::time::timeout(Duration::from_secs(5), async {
                let mut part = [0_u8; 64];
                while !answer.ends_with(b"ok") {
                    match second.read(&mut part).await {
                        Ok(0) | Err(_) => return,
                        Ok(count) => answer.extend_from_slice(&part[..count]),
                    }
                }
            })
            .await;
            assert!(read.is_ok());
            assert_eq!(answer.starts_with(b"HTTP/1.1 200"), !counted, "{answer:?}");
        }
    }

    #[tokio::test]
    async fn answered_request_not_logged() {
        let (logged, _guard) = capture_logs();
        let address = plain_server().await;
        let mut stream = TcpStream::connect(address).await.unwrap();
        stream
            .write_all(b"POST / HTTP/1.1\r\nhost: vaultime\r\ncontent-length: 2\r\n\r\nok")
            .await
            .unwrap();
        let mut answer = [0_u8; 12];
        stream.read_exact(&mut answer).await.unwrap();
        assert_eq!(&answer, b"HTTP/1.1 200");
        drop(stream);
        // A second connection that is cut short shows the first left nothing.
        let mut cut = TcpStream::connect(address).await.unwrap();
        cut.write_all(b"POST / HTTP/1.1\r\n").await.unwrap();
        drop(cut);
        until_logged(&logged, WARNING).await;
        assert_eq!(
            text(&logged).matches(WARNING).count(),
            1,
            "{}",
            text(&logged)
        );
    }
}
