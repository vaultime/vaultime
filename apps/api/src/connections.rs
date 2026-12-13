// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The connections the server takes, watched so that one that ends while a
//! request comes in or waits for its answer leaves a warning in the log,
//! without the client's address. A request that got lost on the way then
//! shows whether it reached the server. As clients can cause such lines at
//! will, each kind comes at most so often, with how many came since. An
//! answer that passes its deadline ends its connection, and where clients
//! reach the server directly, so does a connection that stays idle. There
//! one address gets only so many connections at once, and once all of them
//! together hold what the server takes, a new one closes a connection
//! without a request in flight, of the network that holds the most such
//! connections, or is closed itself while every connection has a request
//! in flight.

use std::cmp::Reverse;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Display;
use std::future::Future;
use std::io::{self, ErrorKind, IoSlice};
use std::net::SocketAddr;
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
    ACCEPT_RETRY_MS, LOG_REPEAT_INTERVAL_SECS, MAX_OPEN_CONNECTIONS,
    MAX_OPEN_CONNECTIONS_PER_ADDRESS,
};
use crate::limits::{AddressRange, Ladder};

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
    /// The place of the connection among those of its address, which it
    /// frees when it drops.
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
    /// The account of the last request on it that carried a session that
    /// checked out, so the cap closes it only once no connection of anyone
    /// else is left to close, and then of the account that holds the most.
    account: Mutex<Option<Uuid>>,
}

/// In `Connection::state`, the server asked the connection to close.
const CLOSING: usize = 1;
/// In `Connection::state`, the end of an answer waits to go out.
const UNFLUSHED: usize = 2;
/// In `Connection::state`, one request in flight.
const IN_FLIGHT: usize = 4;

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
/// answer ended last and goes out with the next flush.
#[derive(Default)]
struct Answers {
    current: Option<Answering>,
    ended: Option<u64>,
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
        Some(InFlight(Arc::clone(self), request))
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

    /// Notes that a request on the connection carried a session of
    /// `account` that checked out.
    pub fn signed_in(&self, account: Uuid) {
        *self.account.lock().unwrap_or_else(PoisonError::into_inner) = Some(account);
    }

    /// The account of the last signed-in request on the connection.
    fn account(&self) -> Option<Uuid> {
        *self.account.lock().unwrap_or_else(PoisonError::into_inner)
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
            request: held.1,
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
            let mut answers = self.answers();
            if answers.current.map(|answer| answer.request) == answers.ended {
                answers.current = None;
            }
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

/// A request in flight on its connection, and its number. Once it drops,
/// its answer counts as out whole when the stream next wrote out all it was
/// given.
pub struct InFlight(Arc<Connection>, u64);

impl Drop for InFlight {
    fn drop(&mut self) {
        // The end first, so the answer never looks out before it is.
        self.0.answers().ended = Some(self.1);
        self.0.state.fetch_or(UNFLUSHED, Ordering::AcqRel);
        self.0.state.fetch_sub(IN_FLIGHT, Ordering::AcqRel);
    }
}

/// What each address holds of a listener that clients reach directly, so
/// that no one address takes what all of them share. An address counts as
/// in the limits on requests (`limits::client_ladder`): alone with the
/// server's own certificate, as it sees no device behind it, and past a
/// proxy not listed by its block of a home, as there. Once all of them together hold what the
/// server takes, a new connection closes one without a request in flight,
/// in its handshake, waiting for its next request or with the head or the
/// body of one still coming, as a request is in flight only once the server
/// begins its work (`requests::Work`). It picks down the ladder of networks
/// of the limits
/// (`limits::Ladder`): the top network that holds the most such
/// connections, in it the next one that holds the most, down to the
/// address, and there the oldest. Connections that carried a signed-in
/// request go only once no other is left, so a flood of anyone else's,
/// from however many networks, closes only its own. While every connection
/// has a request in flight, the new one is closed instead, until one of
/// them ends, which the deadlines of each phase of a request see to
/// (`requests`). So a device with many addresses can use up neither memory
/// nor file handles, a flood from one network closes only its own
/// connections, and no request in flight ends for a new connection.
#[derive(Clone, Default)]
pub struct PerAddress(Arc<Mutex<Table>>);

struct Table {
    held: HashMap<AddressRange, Held>,
    /// The connections of all addresses together.
    connections: usize,
    /// Of them those still in their handshake.
    handshakes: usize,
    /// The number of the next connection, so the oldest has the lowest.
    next: u64,
    /// New connections closed at once as their address held too many.
    turned_away: Tally,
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
            held: HashMap::new(),
            connections: 0,
            handshakes: 0,
            next: 0,
            turned_away: Tally::new(
                Level::WARN,
                "a device, or a proxy not listed in VAULTIME_TRUSTED_PROXIES, opened more \
                 connections at once than the server takes from one address, so it closes the \
                 new ones until some of the others end",
            ),
            closed_for_connections: Tally::new(
                Level::WARN,
                "the server holds as many connections as it takes from all addresses together, \
                 so a new one closed one without a request in flight, of the network that held \
                 the most of them",
            ),
            closed_for_handshakes: Tally::new(
                Level::WARN,
                "the server works on as many handshakes as it takes from all addresses \
                 together, so a new connection closed a handshake of the network that held the \
                 most",
            ),
            full: Tally::new(
                Level::WARN,
                "the server holds as many connections as it takes from all addresses together, \
                 each with a request in flight, so it closes new ones until one of them ends",
            ),
        }
    }
}

/// What one address holds.
struct Held {
    /// The networks of its ladder, the top first and the address last.
    networks: Vec<AddressRange>,
    /// Its connections by their number.
    open: BTreeMap<u64, Open>,
    /// Of them those still in their handshake.
    handshakes: usize,
}

/// A connection of an address.
struct Open {
    handshaking: bool,
    connection: Arc<Connection>,
}

/// What one address, or all of them together, may hold at once.
#[derive(Clone, Copy)]
pub struct Caps {
    pub connections: usize,
    pub handshakes: usize,
}

impl PerAddress {
    /// A slot for a new connection of the address on `ladder` in its
    /// handshake, or none while the address is at one of `caps`. At one of
    /// `all`, the caps of all addresses together, it first closes another
    /// connection: at the cap of handshakes a handshake
    /// (`Table::close_handshake`), which frees a place among the connections
    /// too, else one without a request in flight (`Table::close_idle`), or
    /// none while every connection has one.
    pub fn take(&self, ladder: &Ladder, caps: Caps, all: Caps) -> Option<Slot> {
        self.take_at(ladder, caps, all, Instant::now())
    }

    fn take_at(&self, ladder: &Ladder, caps: Caps, all: Caps, now: Instant) -> Option<Slot> {
        let address = ladder.own();
        let mut table = self.table();
        let (open, handshakes) = table
            .held
            .get(&address)
            .map_or((0, 0), |held| (held.open.len(), held.handshakes));
        if open >= caps.connections || handshakes >= caps.handshakes {
            table.turned_away.note_at(None, now);
            return None;
        }
        if table.handshakes >= all.handshakes {
            if table.close_handshake() {
                table.closed_for_handshakes.note_at(None, now);
            }
        } else if table.connections >= all.connections {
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
            connection: Arc::clone(&connection),
        };
        let held = table.held.entry(address).or_insert_with(|| Held {
            networks: ladder.networks().collect(),
            open: BTreeMap::new(),
            handshakes: 0,
        });
        held.open.insert(id, open);
        held.handshakes += 1;
        table.connections += 1;
        table.handshakes += 1;
        Some(Slot {
            table: self.clone(),
            address,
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
            &table.turned_away,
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

/// A connection the cap may close: its address, its number and the account
/// of the last signed-in request on it.
type Candidate = (AddressRange, u64, Option<Uuid>);
/// How the cap picks the connection to close of some candidates.
type Pick = fn(&Table, &[Candidate]) -> Option<(AddressRange, u64)>;

impl Table {
    /// Closes a handshake the ladder picks (`pick`), and says whether there
    /// was one.
    fn close_handshake(&mut self) -> bool {
        let handshakes = self.open_where(|open| open.handshaking);
        self.close_one(handshakes, Self::pick)
    }

    /// Closes a connection without a request in flight, one that never
    /// carried a signed-in request while there is one, which the ladder
    /// picks (`pick`), else one of the account that holds the most such
    /// connections, its oldest (`pick_signed_in`), and says whether there
    /// was one.
    fn close_idle(&mut self) -> bool {
        let (signed_in, anyone): (Vec<_>, Vec<_>) = self
            .open_where(|open| open.connection.idle())
            .into_iter()
            .partition(|(_, _, account)| account.is_some());
        self.close_one(anyone, Self::pick) || self.close_one(signed_in, Self::pick_signed_in)
    }

    /// The connections that `keep` keeps, by address and number, with the
    /// account of the last signed-in request on each.
    fn open_where(&self, keep: impl Fn(&Open) -> bool) -> Vec<Candidate> {
        self.held
            .iter()
            .flat_map(|(address, held)| {
                held.open
                    .iter()
                    .filter(|(_, open)| keep(open))
                    .map(|(id, open)| (*address, *id, open.connection.account()))
            })
            .collect()
    }

    /// Closes the one of `candidates` that `pick` picks, else, as one got a
    /// request meanwhile, the next, and says whether one went.
    fn close_one(&mut self, mut candidates: Vec<Candidate>, pick: Pick) -> bool {
        while let Some((address, id)) = pick(self, &candidates) {
            if self.close(address, id) {
                return true;
            }
            candidates.retain(|(other, other_id, _)| (*other, *other_id) != (address, id));
        }
        false
    }

    /// Of signed-in `candidates`, the oldest connection of the account that
    /// holds the most of them, so no account, however many networks its
    /// connections come from, closes those of another first. Of accounts
    /// that hold as many, the one with the oldest connection goes first.
    fn pick_signed_in(&self, candidates: &[Candidate]) -> Option<(AddressRange, u64)> {
        let mut accounts: HashMap<Uuid, (usize, Reverse<u64>)> = HashMap::new();
        for (_, id, account) in candidates {
            let Some(account) = account else { continue };
            let (count, oldest) = accounts.entry(*account).or_insert((0, Reverse(*id)));
            *count += 1;
            *oldest = (*oldest).max(Reverse(*id));
        }
        let (chosen, _) = accounts.into_iter().max_by_key(|(_, held)| *held)?;
        candidates
            .iter()
            .filter(|(_, _, account)| *account == Some(chosen))
            .min_by_key(|(_, id, _)| *id)
            .map(|(address, id, _)| (*address, *id))
    }

    /// Of `candidates`, the network of the top rung that holds the most, in
    /// it the network of the next rung that holds the most, down to the
    /// address, and there the oldest connection. Of networks that hold as
    /// many, the one with the oldest connection goes first.
    fn pick(&self, candidates: &[Candidate]) -> Option<(AddressRange, u64)> {
        let mut left: Vec<(&[AddressRange], AddressRange, u64)> = candidates
            .iter()
            .filter_map(|(address, id, _)| {
                let held = self.held.get(address)?;
                Some((held.networks.as_slice(), *address, *id))
            })
            .collect();
        for rung in 0.. {
            let mut networks: HashMap<AddressRange, (usize, Reverse<u64>)> = HashMap::new();
            for (ladder, _, id) in &left {
                if let Some(network) = ladder.get(rung) {
                    let (count, oldest) = networks.entry(*network).or_insert((0, Reverse(*id)));
                    *count += 1;
                    *oldest = (*oldest).max(Reverse(*id));
                }
            }
            let Some((chosen, _)) = networks.into_iter().max_by_key(|(_, held)| *held) else {
                break;
            };
            left.retain(|(ladder, _, _)| ladder.get(rung) == Some(&chosen));
        }
        left.into_iter()
            .min_by_key(|(_, _, id)| *id)
            .map(|(_, address, id)| (address, id))
    }

    /// Asks the connection `id` of `address` to close unless it has a
    /// request in flight, takes it off the table, and says whether it did.
    fn close(&mut self, address: AddressRange, id: u64) -> bool {
        let closed = self
            .held
            .get(&address)
            .and_then(|held| held.open.get(&id))
            .is_some_and(|open| open.connection.close_idle());
        if closed {
            self.release(address, id);
        }
        closed
    }

    /// Takes the connection `id` of `address` off the table, unless it went
    /// already.
    fn release(&mut self, address: AddressRange, id: u64) {
        let Entry::Occupied(mut entry) = self.held.entry(address) else {
            return;
        };
        let held = entry.get_mut();
        let Some(open) = held.open.remove(&id) else {
            return;
        };
        if open.handshaking {
            held.handshakes -= 1;
            self.handshakes -= 1;
        }
        if held.open.is_empty() {
            entry.remove();
        }
        self.connections -= 1;
    }

    /// Counts the connection `id` of `address` as past its handshake.
    fn shook_hands(&mut self, address: AddressRange, id: u64) {
        if let Some(held) = self.held.get_mut(&address)
            && let Some(open) = held.open.get_mut(&id)
            && std::mem::take(&mut open.handshaking)
        {
            held.handshakes -= 1;
            self.handshakes -= 1;
        }
    }
}

/// A connection of one address, counted until it drops or the server
/// closes it to make room, and its handshake until it finished.
pub struct Slot {
    table: PerAddress,
    address: AddressRange,
    id: u64,
    connection: Arc<Connection>,
}

impl Slot {
    /// Counts the connection as past its handshake.
    pub fn shook_hands(&mut self) {
        self.table.table().shook_hands(self.address, self.id);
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
        self.table.table().release(self.address, self.id);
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
/// proxy listed in `proxies` keeps as many as it likes, under limits of its
/// own. Any other address reaches the server directly, as when the port is
/// published beyond the machine, and gets the caps of a server with its own
/// certificate (`PerAddress`).
pub struct PlainListener {
    tcp: TcpListener,
    proxies: Vec<AddressRange>,
    per_address: PerAddress,
    /// See `MAX_OPEN_CONNECTIONS_PER_ADDRESS`.
    caps: Caps,
    /// See `MAX_OPEN_CONNECTIONS`.
    all: Caps,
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
            per_address: PerAddress::default(),
            caps: Caps {
                connections: MAX_OPEN_CONNECTIONS_PER_ADDRESS,
                handshakes,
            },
            all: Caps {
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
                    // As its requests count, see `limits::client_ladder`.
                    let ladder = Ladder::of(peer.ip(), false);
                    let Some(mut slot) = self.per_address.take(&ladder, self.caps, self.all) else {
                        continue;
                    };
                    slot.shook_hands();
                    return (watched.holding(slot), peer);
                }
                _ = self.flush.tick() => {
                    self.ends.flush();
                    self.per_address.flush();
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

    /// Caps of all addresses together that a test does not reach.
    const ROOMY: Caps = Caps {
        connections: 64,
        handshakes: 64,
    };

    fn address(last: u8) -> Ladder {
        Ladder::of(std::net::IpAddr::from([192, 0, 2, last]), true)
    }

    /// The ladder of a device at `address`.
    fn at(address: &str) -> Ladder {
        Ladder::of(address.parse().unwrap(), true)
    }

    #[test]
    fn caps_each_address_alone() {
        let held = PerAddress::default();
        let caps = Caps {
            connections: 2,
            handshakes: 1,
        };
        let one = address(1);
        let mut first = held.take(&one, caps, ROOMY).unwrap();
        assert!(held.take(&one, caps, ROOMY).is_none());
        // The same address as an IPv6 socket sees it.
        let mapped = at("::ffff:192.0.2.1");
        assert!(held.take(&mapped, caps, ROOMY).is_none());
        assert!(held.take(&address(2), caps, ROOMY).is_some());
        first.shook_hands();
        let mut second = held.take(&one, caps, ROOMY).unwrap();
        second.shook_hands();
        assert!(
            held.take(&one, caps, ROOMY).is_none(),
            "two connections are open"
        );
        drop((first, second));
        assert!(held.take(&one, caps, ROOMY).is_some());
        let table = held.table();
        assert!(table.held.is_empty(), "nothing stays behind");
        assert_eq!((table.connections, table.handshakes), (0, 0));
    }

    #[test]
    fn dropped_stream_frees_slot() {
        let held = PerAddress::default();
        let caps = Caps {
            connections: 1,
            handshakes: 1,
        };
        let one = address(1);
        let mut slot = held.take(&one, caps, ROOMY).unwrap();
        slot.shook_hands();
        let stream = Watched::new(tokio::io::empty(), unanswered_ends()).holding(slot);
        assert!(held.take(&one, caps, ROOMY).is_none());
        drop(stream);
        assert!(held.take(&one, caps, ROOMY).is_some());
    }

    /// Slots that the server asked to close, by their names.
    fn closed<'a>(slots: &[(&'a str, &Slot)]) -> Vec<&'a str> {
        slots
            .iter()
            .filter(|(_, slot)| slot.connection.asked())
            .map(|(name, _)| *name)
            .collect()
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
    fn full_closes_idle_of_busiest() {
        // The busiest is the address that holds the most connections.
        let held = PerAddress::default();
        let all = Caps {
            connections: 5,
            handshakes: 8,
        };
        // The oldest, on the address that holds the most.
        let mut busy = held.take(&address(1), ROOMY, all).unwrap();
        busy.shook_hands();
        let _request = busy.connection.hand_over().unwrap();
        let mut lone = held.take(&address(2), ROOMY, all).unwrap();
        lone.shook_hands();
        let mut first = held.take(&address(1), ROOMY, all).unwrap();
        first.shook_hands();
        let second = held.take(&address(1), ROOMY, all).unwrap();
        // Its answer went out, and it waits for the next request.
        let mut answered = held.take(&address(3), ROOMY, all).unwrap();
        answered.shook_hands();
        drop(answered.connection.hand_over());
        answered.connection.flushed();
        let slots = [
            ("busy", &busy),
            ("lone", &lone),
            ("first", &first),
            ("second", &second),
            ("answered", &answered),
        ];
        let mut newer = Vec::new();
        for names in [
            &["first"][..],
            &["lone", "first"],
            &["lone", "first", "second"],
            &["lone", "first", "second", "answered"],
        ] {
            let new = held.take(&address(9), ROOMY, all).unwrap();
            newer.push((new.connection.hand_over(), new));
            assert_eq!(closed(&slots), names);
        }
        // Only requests in flight are left, so a new one is closed.
        assert!(held.take(&address(10), ROOMY, all).is_none());
        assert!(!busy.connection.asked());
        assert!(!newer.iter().any(|(_, slot)| slot.connection.asked()));
    }

    #[test]
    fn full_closes_handshake_of_busiest() {
        let held = PerAddress::default();
        let all = Caps {
            connections: 8,
            handshakes: 3,
        };
        let lone = held.take(&address(1), ROOMY, all).unwrap();
        let first = held.take(&address(2), ROOMY, all).unwrap();
        let second = held.take(&address(2), ROOMY, all).unwrap();
        let _new = held.take(&address(3), ROOMY, all).unwrap();
        let slots = [("lone", &lone), ("first", &first), ("second", &second)];
        assert_eq!(closed(&slots), ["first"]);
        let table = held.table();
        assert_eq!((table.connections, table.handshakes), (3, 3));
    }

    #[test]
    fn flood_closes_its_own() {
        let held = PerAddress::default();
        let all = Caps {
            connections: 6,
            handshakes: 64,
        };
        // A device at home and a phone, both waiting for their next request.
        let mut home = held.take(&at("192.168.1.20"), ROOMY, all).unwrap();
        home.shook_hands();
        let mut phone = held.take(&at("2a02:8070:1::7"), ROOMY, all).unwrap();
        phone.shook_hands();
        // A tunnel's /64, a new address for each connection.
        let mut flood = Vec::new();
        for n in 1..=40 {
            flood.push(
                held.take(&at(&format!("2001:db8:1:2ab::{n:x}")), ROOMY, all)
                    .unwrap(),
            );
        }
        assert!(!home.connection.asked() && !phone.connection.asked());
        let open = flood.iter().filter(|slot| !slot.connection.asked()).count();
        assert_eq!(open, 4);
        // Of the flood, the oldest went first.
        assert!(flood[..36].iter().all(|slot| slot.connection.asked()));
    }

    #[test]
    fn wide_flood_spares_signed_in() {
        let held = PerAddress::default();
        let all = Caps {
            connections: 4,
            handshakes: 64,
        };
        let mut devices = Vec::new();
        for address in ["192.0.2.1", "198.51.100.7"] {
            let mut slot = held.take(&at(address), ROOMY, all).unwrap();
            slot.shook_hands();
            slot.connection.signed_in(Uuid::new_v4());
            devices.push(slot);
        }
        // One connection from each of many /16s.
        let mut flood = Vec::new();
        for n in 1..=40 {
            flood.push(held.take(&at(&format!("{n}.1.0.1")), ROOMY, all).unwrap());
        }
        assert!(!devices.iter().any(|slot| slot.connection.asked()));
        // Once no one else's is left to close, a signed-in one goes too.
        drop(flood);
        let mut busy = Vec::new();
        for last in 1..=3 {
            let slot = held
                .take(&at(&format!("203.0.113.{last}")), ROOMY, all)
                .unwrap();
            busy.push((slot.connection.hand_over(), slot));
        }
        assert_eq!(
            devices
                .iter()
                .filter(|slot| slot.connection.asked())
                .count(),
            1
        );
    }

    #[test]
    fn account_flood_closes_own_connections() {
        // One signed in account floods from many /16s beside a home network.
        let held = PerAddress::default();
        let all = Caps {
            connections: 8,
            handshakes: 64,
        };
        // A home network whose devices of one account keep three.
        let home = Uuid::new_v4();
        let mut devices = Vec::new();
        for last in 1..=3 {
            let mut slot = held
                .take(&at(&format!("192.0.2.{last}")), ROOMY, all)
                .unwrap();
            slot.shook_hands();
            slot.connection.signed_in(home);
            devices.push(slot);
        }
        // Another account signs in from one address in each of many /16s.
        let flooding = Uuid::new_v4();
        let mut flood = Vec::new();
        for n in 1..=5 {
            let mut slot = held.take(&at(&format!("{n}.1.0.1")), ROOMY, all).unwrap();
            slot.shook_hands();
            slot.connection.signed_in(flooding);
            flood.push(slot);
        }
        for n in 6..=10 {
            let mut slot = held.take(&at(&format!("{n}.1.0.1")), ROOMY, all).unwrap();
            slot.shook_hands();
            slot.connection.signed_in(flooding);
            flood.push(slot);
        }
        assert!(!devices.iter().any(|slot| slot.connection.asked()));
        // Its oldest went first.
        assert!(flood[..5].iter().all(|slot| slot.connection.asked()));
    }

    #[test]
    fn full_warns_each_interval() {
        let (logged, _guard) = capture_logs();
        let warned = |line: &str| text(&logged).matches(line).count();
        let start = Instant::now();
        let interval = Duration::from_secs(LOG_REPEAT_INTERVAL_SECS);
        for (all, line) in [
            (
                (1, 8),
                "so a new one closed one without a request in flight",
            ),
            ((8, 1), "as many handshakes as it takes"),
        ] {
            let held = PerAddress::default();
            let all = Caps {
                connections: all.0,
                handshakes: all.1,
            };
            // Each new one closes the one before, so the server never holds none.
            let mut open = Vec::new();
            for last in 1..=4 {
                open.push(held.take_at(&address(last), ROOMY, all, start).unwrap());
            }
            assert_eq!(warned(line), 1);
            open.push(
                held.take_at(&address(5), ROOMY, all, start + interval)
                    .unwrap(),
            );
            assert_eq!(warned(line), 2);
        }
        // A request in flight on the one connection the server takes.
        let held = PerAddress::default();
        let all = Caps {
            connections: 1,
            handshakes: 8,
        };
        let busy = held.take_at(&address(1), ROOMY, all, start).unwrap();
        let _request = busy.connection.hand_over().unwrap();
        for _ in 0..3 {
            assert!(held.take_at(&address(2), ROOMY, all, start).is_none());
        }
        assert_eq!(warned("each with a request in flight"), 1);
        let logged = text(&logged);
        assert_eq!(
            logged
                .matches("and 2 more since the last such line")
                .count(),
            2,
            "{logged}"
        );
        assert!(!logged.contains("192.0.2"), "{logged}");
    }

    #[test]
    fn turned_away_warns_each_interval() {
        let (logged, _guard) = capture_logs();
        let warned = || text(&logged).matches("more connections at once").count();
        let held = PerAddress::default();
        let caps = Caps {
            connections: 1,
            handshakes: 1,
        };
        let start = Instant::now();
        let first = held.take_at(&address(1), caps, ROOMY, start).unwrap();
        assert!(held.take_at(&address(1), caps, ROOMY, start).is_none());
        // Another address, and the first again after it held nothing.
        let _other = held.take_at(&address(2), caps, ROOMY, start).unwrap();
        assert!(held.take_at(&address(2), caps, ROOMY, start).is_none());
        drop(first);
        let _again = held.take_at(&address(1), caps, ROOMY, start).unwrap();
        assert!(held.take_at(&address(1), caps, ROOMY, start).is_none());
        assert_eq!(warned(), 1);
        held.flush_at(start);
        assert_eq!(warned(), 2);
        let later = start + Duration::from_secs(LOG_REPEAT_INTERVAL_SECS);
        assert!(held.take_at(&address(1), caps, ROOMY, later).is_none());
        assert_eq!(warned(), 3);
        let logged = text(&logged);
        assert!(
            logged.contains("2 more times since the last such line"),
            "{logged}"
        );
        assert!(!logged.contains("192.0.2"), "{logged}");
    }

    #[tokio::test]
    async fn closed_slot_ends_stream() {
        let held = PerAddress::default();
        let all = Caps {
            connections: 1,
            handshakes: 1,
        };
        let (_client, server) = tokio::io::duplex(64);
        let mut slot = held.take(&address(1), ROOMY, all).unwrap();
        slot.shook_hands();
        let mut stream = Watched::new(server, unanswered_ends()).holding(slot);
        let reading = tokio::spawn(async move {
            let mut byte = [0_u8; 1];
            stream.read(&mut byte).await
        });
        // The read waits for a byte that never comes.
        tokio::task::yield_now().await;
        let _newer = held.take(&address(2), ROOMY, all).unwrap();
        let read = tokio::time::timeout(Duration::from_secs(5), reading)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(read.unwrap_err().kind(), ErrorKind::ConnectionAborted);
    }

    #[tokio::test]
    async fn plain_caps_all_but_proxies() {
        for (proxies, capped) in [
            (Vec::new(), true),
            (vec!["127.0.0.1".parse().unwrap()], false),
        ] {
            let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = tcp.local_addr().unwrap();
            let mut listener = PlainListener::new(tcp, proxies);
            listener.caps.connections = 1;
            let app = Router::new().route("/", post(|body: String| async move { body }));
            tokio::spawn(serve(listener, app, Deadlines::proxied(), pending()));
            let _first = TcpStream::connect(address).await.unwrap();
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
            assert_eq!(answer.starts_with(b"HTTP/1.1 200"), !capped, "{answer:?}");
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
