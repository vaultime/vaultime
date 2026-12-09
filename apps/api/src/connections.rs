// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The connections the server takes, watched so that one that ends while a
//! request comes in or waits for its answer leaves a warning in the log,
//! without the client's address. A request that got lost on the way then
//! shows whether it reached the server. As clients can cause such lines at
//! will, each kind comes at most so often, with how many came since. An
//! answer that passes its deadline ends its connection, and where clients
//! reach the server directly, so does a connection that stays idle.

use std::fmt::Display;
use std::future::Future;
use std::io::{self, ErrorKind, IoSlice};
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::serve::Listener;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{Instant, Interval, MissedTickBehavior, Sleep};
use tracing::{Level, info, warn};

use crate::constants::{ACCEPT_RETRY_MS, LOG_REPEAT_INTERVAL_SECS};

/// A connection's stream that notes whether the client sent something the
/// server has not answered yet. The rest of a request the server answered
/// early, which hyper reads after the answer, counts too, as bytes do not
/// tell where a request ends. It ends the connection once the answer it
/// writes passes its deadline (`Connection::answering`), and with an idle
/// limit once no byte came or went for that long.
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
}

/// Why the server cuts a connection.
#[derive(Clone, Copy)]
enum Cut {
    /// No byte came or went for this long.
    Idle(Duration),
    /// Its answer took longer than this.
    Late(Duration),
    /// Its answer sent no byte for this long.
    Stalled(Duration),
}

impl Cut {
    fn error(self) -> io::Error {
        let why = match self {
            Self::Idle(limit) => format!("no byte came or went for {} s", limit.as_secs()),
            Self::Late(limit) => format!("its answer took over {} s", limit.as_secs()),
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
        }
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
            let stalled = answer.since.max(self.last_write) + answer.pause;
            if answer.due <= stalled {
                let took = answer.due.saturating_duration_since(answer.since);
                (answer.due, Cut::Late(took))
            } else {
                (stalled, Cut::Stalled(answer.pause))
            }
        });
        idle.into_iter().chain(answer).min_by_key(|(at, _)| *at)
    }

    /// For a read or write that waits: the error that cuts the connection
    /// once it passed a deadline, else the wait.
    fn waiting<T>(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<T>> {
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
            Poll::Ready(Ok(count)) if *count > 0 => self.went(),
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
        let written = Pin::new(&mut this.inner).poll_write(cx, data);
        this.wrote(written, cx)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let this = &mut *self;
        let written = Pin::new(&mut this.inner).poll_write_vectored(cx, data);
        this.wrote(written, cx)
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        let flushed = Pin::new(&mut this.inner).poll_flush(cx);
        if let Poll::Ready(Ok(())) = flushed {
            this.connection.flushed();
        }
        this.settled(flushed, cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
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

/// What the requests on one connection are at, which its stream and its
/// requests share: how many are in flight, each from when hyper hands it
/// over until its answer went out whole, and the deadlines of the answer
/// the server writes, which the stream keeps.
#[derive(Default)]
pub struct Connection {
    /// `IN_FLIGHT` for each request in flight, and `UNFLUSHED` while the
    /// end of an answer waits to go out.
    state: AtomicUsize,
    answer: Mutex<Option<Answering>>,
}

/// In `Connection::state`, the end of an answer waits to go out.
const UNFLUSHED: usize = 1;
/// In `Connection::state`, one request in flight.
const IN_FLIGHT: usize = 2;

/// The deadlines of the answer the server writes on a connection.
#[derive(Clone, Copy)]
pub struct Answering {
    /// When it began.
    pub since: Instant,
    /// When all of it has to be out.
    pub due: Instant,
    /// How long it may go without a byte going out.
    pub pause: Duration,
}

impl Connection {
    /// Holds a request in flight until the guard drops.
    pub fn hand_over(self: &Arc<Self>) -> InFlight {
        self.state.fetch_add(IN_FLIGHT, Ordering::AcqRel);
        InFlight(Arc::clone(self))
    }

    /// Puts the answer of a request in flight under `answer`.
    pub fn answering(&self, answer: Answering) {
        *self.answer_now() = Some(answer);
    }

    fn answer(&self) -> Option<Answering> {
        *self.answer_now()
    }

    /// Notes that the stream wrote out all it was given, so the end of an
    /// answer that came before went out too.
    fn flushed(&self) {
        let before = self.state.fetch_and(!UNFLUSHED, Ordering::AcqRel);
        // A request handed over meanwhile keeps the deadlines of its answer.
        if before & UNFLUSHED != 0 && before < IN_FLIGHT {
            *self.answer_now() = None;
        }
    }

    fn answer_now(&self) -> MutexGuard<'_, Option<Answering>> {
        self.answer.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A request in flight on its connection. Once it drops, its answer counts
/// as out whole when the stream next wrote out all it was given.
pub struct InFlight(Arc<Connection>);

impl Drop for InFlight {
    fn drop(&mut self) {
        // The end first, so the answer never looks out before it is.
        self.0.state.fetch_or(UNFLUSHED, Ordering::AcqRel);
        self.0.state.fetch_sub(IN_FLIGHT, Ordering::AcqRel);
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

/// Takes connections of plain http, as from a reverse proxy in front.
pub struct PlainListener {
    tcp: TcpListener,
    /// See `Watched::ends`.
    ends: Arc<Tally>,
    /// When to say the count of `ends`.
    flush: Interval,
}

impl PlainListener {
    pub fn new(tcp: TcpListener) -> Self {
        Self {
            tcp,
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
                    return (Watched::new(stream, Arc::clone(&self.ends)), peer);
                }
                _ = self.flush.tick() => self.ends.flush(),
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
        let listener = PlainListener::new(tcp);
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
        let mut listener = PlainListener::new(tcp);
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
