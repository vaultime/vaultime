// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The connections the server takes, watched so that one that ends while a
//! request comes in or waits for its answer leaves a warning in the log,
//! without the client's address. A request that got lost on the way then
//! shows whether it reached the server. As clients can cause such lines at
//! will, each kind comes at most so often, with how many came since. Where
//! clients reach the server directly, a connection that stays idle is cut.

use std::fmt::Display;
use std::future::Future;
use std::io::{self, ErrorKind, IoSlice};
use std::net::SocketAddr;
use std::pin::Pin;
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
/// tell where a request ends.
pub struct Watched<S> {
    inner: S,
    /// Bytes came in after the last ones went out.
    unanswered: bool,
    /// The connections of the listener that ended with something
    /// unanswered, which the log names only so often.
    ends: Arc<Tally>,
    idle: Option<Idle>,
}

/// How long a connection may go without a byte either way.
struct Idle {
    limit: Duration,
    last_byte: Instant,
    /// Wakes the connection when the limit may have passed. It is set again
    /// only then, not with every byte.
    timer: Pin<Box<Sleep>>,
}

impl<S> Watched<S> {
    /// One whose end with something unanswered counts in `ends`.
    pub fn new(inner: S, ends: Arc<Tally>) -> Self {
        Self {
            inner,
            unanswered: false,
            ends,
            idle: None,
        }
    }

    /// One that is cut once no byte came or went for `limit`.
    pub fn idle_for(inner: S, limit: Duration, ends: Arc<Tally>) -> Self {
        let last_byte = Instant::now();
        Self {
            inner,
            unanswered: false,
            ends,
            idle: Some(Idle {
                limit,
                last_byte,
                timer: Box::pin(tokio::time::sleep_until(last_byte + limit)),
            }),
        }
    }

    /// Warns once when the connection ends with something unanswered.
    fn ended(&mut self, why: &dyn Display) {
        if std::mem::take(&mut self.unanswered) {
            self.ends.note(Some(why));
        }
    }

    fn moved(&mut self) {
        if let Some(idle) = &mut self.idle {
            idle.last_byte = Instant::now();
        }
    }

    /// For a read or write that waits: the error that cuts the connection
    /// once it stayed idle too long, else the wait.
    fn waiting<T>(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<T>> {
        let Some(idle) = &mut self.idle else {
            return Poll::Pending;
        };
        let limit = loop {
            if idle.timer.as_mut().poll(cx).is_pending() {
                return Poll::Pending;
            }
            let deadline = idle.last_byte + idle.limit;
            if deadline <= Instant::now() {
                break idle.limit;
            }
            idle.timer.as_mut().reset(deadline);
        };
        let error = io::Error::new(
            ErrorKind::TimedOut,
            format!(
                "no byte came or went for {} s, so the server cut it",
                limit.as_secs()
            ),
        );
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
                self.unanswered = false;
                self.moved();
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
        let (before, room) = (buf.filled().len(), buf.remaining());
        let read = Pin::new(&mut this.inner).poll_read(cx, buf);
        match &read {
            Poll::Ready(Ok(())) if buf.filled().len() > before => {
                this.unanswered = true;
                this.moved();
            }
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
        this.settled(flushed, cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        let shut = Pin::new(&mut this.inner).poll_shutdown(cx);
        this.settled(shut, cx)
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
    use axum::serve::ListenerExt;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tracing::subscriber::DefaultGuard;

    use super::*;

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
        tokio::spawn(async move {
            let listener = PlainListener::new(tcp).tap_io(|_| {});
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
        });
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
        tokio::spawn(async move {
            axum::serve(
                listener.tap_io(|_| {}),
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
        });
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
