// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! How the server serves the requests of a connection, with a deadline for
//! every phase, so no client holds a connection by sending or reading byte
//! by byte. hyper waits for a request's head only so long from when the
//! connection is ready for one, and a body or an answer may pause only so
//! long and has to keep up with a least rate all along once its grace
//! passed (`Pace`), an upload's body too (`paced_body`). Each request
//! carries the peer's address for the limits.
//! It counts as in flight, so the cap of connections never closes its
//! connection for a new one, only from when the server begins its work, once
//! its body arrived whole or an upload holds its account's lock (`Work`),
//! until its answer went out whole.

use std::any::Any;
use std::convert::Infallible;
use std::future::Future;
use std::io::{self, ErrorKind};
use std::net::SocketAddr;
use std::pin::{Pin, pin};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, DefaultBodyLimit, FromRequestParts, Request};
use axum::http::header::CONTENT_LENGTH;
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::serve::Listener;
use hyper::body::{Body as HttpBody, Frame, Incoming, SizeHint};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::server::graceful::GracefulShutdown;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::time::{Instant, Sleep};
use tower::layer::util::Stack;
use tower::{Layer, Service, ServiceExt};

use crate::connections::{Connection, InFlight, Pace, SignedIn, Watched, poll_until};
use crate::constants::{
    HEAD_TIMEOUT_SECS, LEAST_TRANSFER_BYTES_PER_SEC, PROXIED_HEAD_TIMEOUT_SECS,
    TRANSFER_GRACE_SECS, UPLOAD_IDLE_SECS,
};

/// How long each phase of a request may take.
#[derive(Clone, Copy, Debug)]
pub struct Deadlines {
    /// For a request's head, from when the connection is ready for one:
    /// once hyper took it, after any handshake, or once the answer before
    /// went out.
    pub head: Duration,
    /// For a pause of a request's body or of its answer.
    pub pause: Duration,
    /// For a body or an answer before it has to keep up with `least_rate`.
    pub grace: Duration,
    /// The slowest a body or an answer may come or go once its grace
    /// passed, in bytes per second: at every moment it has to have moved
    /// what the time since its grace takes at this rate.
    pub least_rate: u64,
}

impl Deadlines {
    /// For clients that reach the server directly.
    pub fn direct() -> Self {
        Self {
            head: Duration::from_secs(HEAD_TIMEOUT_SECS),
            pause: Duration::from_secs(UPLOAD_IDLE_SECS),
            grace: Duration::from_secs(TRANSFER_GRACE_SECS),
            least_rate: LEAST_TRANSFER_BYTES_PER_SEC,
        }
    }

    /// For a reverse proxy in front, see `PROXIED_HEAD_TIMEOUT_SECS`.
    pub fn proxied() -> Self {
        Self {
            head: Duration::from_secs(PROXIED_HEAD_TIMEOUT_SECS),
            ..Self::direct()
        }
    }

    /// How a body or an answer has to move.
    pub fn pace(&self) -> Pace {
        Pace {
            pause: self.pause,
            grace: self.grace,
            least_rate: self.least_rate,
        }
    }
}

/// Serves `router` on the connections `listener` takes until `shutdown`
/// comes, then waits for the requests in flight.
pub async fn serve<L, S>(
    mut listener: L,
    router: Router,
    deadlines: Deadlines,
    shutdown: impl Future<Output = ()>,
) where
    L: Listener<Io = Watched<S>, Addr = SocketAddr>,
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut http = http1::Builder::new();
    http.timer(TokioTimer::new())
        .header_read_timeout(deadlines.head);
    let requests = TrackLayer.layer(router);
    let graceful = GracefulShutdown::new();
    let mut shutdown = pin!(shutdown);
    loop {
        let (stream, peer) = tokio::select! {
            taken = listener.accept() => taken,
            () = &mut shutdown => break,
        };
        let connected = Connected {
            connection: stream.connection(),
            deadlines,
        };
        let requests = requests.clone();
        let each = service_fn(move |request: Request<Incoming>| {
            let mut request = request.map(Body::new);
            request.extensions_mut().insert(ConnectInfo(peer));
            request.extensions_mut().insert(connected.clone());
            requests.clone().oneshot(request)
        });
        // The stream logs a connection that ends with a request unanswered.
        tokio::spawn(graceful.watch(http.serve_connection(TokioIo::new(stream), each)));
    }
    drop(listener);
    graceful.shutdown().await;
}

/// What a request knows of its connection, in its extensions.
#[derive(Clone)]
pub struct Connected {
    connection: Arc<Connection>,
    deadlines: Deadlines,
}

impl Connected {
    /// Notes that the request carried a session of `who` that checked out,
    /// so the cap of connections closes its connection last.
    pub fn signed_in(&self, who: SignedIn) {
        self.connection.signed_in(who);
    }

    /// `response` under the deadlines of its answer, holding its request
    /// in flight with what `begun` holds until it went out. A refused one
    /// has no grace, see `Begun::refused`.
    fn answer(&self, response: Response, begun: Begun, refused: bool) -> Response {
        let pace = Pace {
            grace: if refused {
                Duration::ZERO
            } else {
                self.deadlines.grace
            },
            ..self.deadlines.pace()
        };
        if let Some(in_flight) = &begun.in_flight {
            self.connection.answering(in_flight, pace);
        }
        response.map(|body| {
            Body::new(Answer {
                body,
                held: Some(begun),
                pace,
                since: Instant::now(),
                moved: 0,
                last: Instant::now(),
                timer: None,
            })
        })
    }
}

/// What a request began of the work it asks for, which its body, its
/// handler and `Track` share. The request counts as in flight from `begin`
/// on, which its body calls once it arrived whole and an upload once it
/// holds its account's lock, so a request whose body still comes holds
/// nothing the cap of connections may not take back, as one whose head
/// still comes. A request that `Track` did not see, as in a test that
/// calls the routes alone, has nothing to begin.
#[derive(Clone, Default)]
pub struct Work(Option<Arc<Mutex<Begun>>>);

/// What a request holds until its answer went out.
#[derive(Default)]
struct Begun {
    connection: Option<Arc<Connection>>,
    in_flight: Option<InFlight>,
    /// What else it holds, as its places among the requests one device, one
    /// account or all requests without a sign-in may have in flight, which
    /// its connection keeps once the request ends until its answer went
    /// out whole (`InFlight::park`).
    kept: Vec<Box<dyn Any + Send>>,
    /// A place it takes once it begins, see `Work::take_when_begun`.
    taking: Option<Taking>,
    /// The answer of a request that found no place as it began, which
    /// takes the place of the route's.
    refusal: Option<Response>,
    /// Whether its answer goes out at the least rate from its start, so one
    /// that a client leaves unread holds its connection no longer than it
    /// takes: a refusal for want of a place, or the answer of a renewal
    /// that holds none of its account, see `Work::renews`.
    refused: bool,
}

impl Drop for Begun {
    fn drop(&mut self) {
        if let Some(in_flight) = self.in_flight.as_mut() {
            in_flight.park(std::mem::take(&mut self.kept));
        }
    }
}

/// Takes a place for a request once it begins, or gives the answer of one
/// that finds none, see `Work::take_when_begun`.
pub type Taking = Box<dyn FnOnce() -> Result<Box<dyn Any + Send>, Response> + Send>;

impl Work {
    fn of(connection: &Arc<Connection>) -> Self {
        Self(Some(Arc::new(Mutex::new(Begun {
            connection: Some(Arc::clone(connection)),
            in_flight: None,
            kept: Vec::new(),
            taking: None,
            refusal: None,
            refused: false,
        }))))
    }

    /// Counts the request as in flight from now on, and says whether it is,
    /// as it is not once the server asked its connection to close.
    pub fn begin(&self) -> bool {
        let Some(mut begun) = self.begun() else {
            return true;
        };
        if begun.in_flight.is_none() {
            begun.in_flight = begun.connection.as_ref().and_then(Connection::hand_over);
        }
        begun.in_flight.is_some()
    }

    /// `begin`, as the error of a request whose connection closes, and
    /// the place `take_when_begun` asked for, as the error of a request
    /// that finds none.
    fn begin_or_end(&self) -> io::Result<()> {
        if !self.begin() {
            return Err(io::Error::new(ErrorKind::ConnectionAborted, CLOSING));
        }
        if self.take_pending() {
            Ok(())
        } else {
            Err(io::Error::other(NO_PLACE))
        }
    }

    /// Takes the place `take_when_begun` asked for, if it waits still, and
    /// says whether the request has what it asked for. One that finds none
    /// gets the answer `taking` gave.
    fn take_pending(&self) -> bool {
        let Some(mut begun) = self.begun() else {
            return true;
        };
        let Some(taking) = begun.taking.take() else {
            return true;
        };
        match taking() {
            Ok(place) => {
                begun.kept.push(place);
                true
            }
            Err(refusal) => {
                begun.refusal = Some(refusal);
                begun.refused = true;
                false
            }
        }
    }

    /// Gives the request's answer no grace, see `Begun::refused`.
    pub fn refuse(&self) {
        if let Some(mut begun) = self.begun() {
            begun.refused = true;
        }
    }

    /// Holds `place`, one of the account whose session the request renews,
    /// until its answer went out, which has its grace from now on. Until
    /// then a renewal counts as refused, as no account answers for it.
    pub fn renews(&self, place: impl Any + Send) {
        if let Some(mut begun) = self.begun() {
            begun.kept.push(Box::new(place));
            begun.refused = false;
        }
    }

    /// Whether the server tracks the request, as it does but in a test that
    /// calls the routes alone.
    pub fn tracked(&self) -> bool {
        self.0.is_some()
    }

    /// Has the request take a place through `taking` once it begins its
    /// work, so one whose body is still on its way holds none, and hold it
    /// until its answer went out. A request that began already takes it at
    /// once and gets the answer `taking` gives when it finds none. One
    /// whose body finds none ends that body in an error, and the answer
    /// `taking` gave takes the place of the route's. An untracked request
    /// takes nothing.
    pub fn take_when_begun(&self, taking: Taking) -> Result<(), Response> {
        let Some(mut begun) = self.begun() else {
            return Ok(());
        };
        if begun.in_flight.is_none() {
            begun.taking = Some(taking);
            return Ok(());
        }
        let place = taking()?;
        begun.kept.push(place);
        Ok(())
    }

    /// The answer of a request that found no place as it began.
    fn refusal(&self) -> Option<Response> {
        self.begun()?.refusal.take()
    }

    /// Whether the request's answer has no grace, see `Begun::refused`.
    fn refused(&self) -> bool {
        self.begun().is_some_and(|begun| begun.refused)
    }

    /// Holds `held` until the request's answer went out.
    pub fn keep(&self, held: impl Any + Send) {
        if let Some(mut begun) = self.begun() {
            begun.kept.push(Box::new(held));
        }
    }

    /// What the request holds, for its answer to hold on.
    fn finish(&self) -> Begun {
        self.begun()
            .map(|mut begun| std::mem::take(&mut *begun))
            .unwrap_or_default()
    }

    fn begun(&self) -> Option<MutexGuard<'_, Begun>> {
        let begun = self.0.as_ref()?;
        Some(begun.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl<S: Sync> FromRequestParts<S> for Work {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Infallible> {
        Ok(parts.extensions.get::<Self>().cloned().unwrap_or_default())
    }
}

/// The length a request's `Content-Length` header names, so a body past the
/// cap is refused before any of it is read.
fn declared_length(headers: &HeaderMap) -> Option<u64> {
    headers.get(CONTENT_LENGTH)?.to_str().ok()?.parse().ok()
}

/// Gives each request its `Work`, begins it at once when it has no body
/// and otherwise once its body arrived whole, and holds it in flight until
/// its answer, which it puts under its deadlines, went out whole.
#[derive(Clone, Copy)]
struct TrackLayer;

impl<S> Layer<S> for TrackLayer {
    type Service = Track<S>;

    fn layer(&self, inner: S) -> Track<S> {
        Track(inner)
    }
}

#[derive(Clone)]
struct Track<S>(S);

impl<S> Service<Request> for Track<S>
where
    S: Service<Request, Response = Response, Error = Infallible>,
    S::Future: Send + 'static,
{
    type Response = Response;
    type Error = Infallible;
    type Future = Pin<Box<dyn Future<Output = Result<Response, Infallible>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        self.0.poll_ready(cx)
    }

    fn call(&mut self, mut request: Request) -> Self::Future {
        let Some(connected) = request.extensions().get::<Connected>().cloned() else {
            return Box::pin(self.0.call(request));
        };
        let work = Work::of(&connected.connection);
        request.extensions_mut().insert(work.clone());
        let request = if request.body().is_end_stream() {
            if !work.begin() {
                return Box::pin(std::future::ready(Ok(closing())));
            }
            request
        } else {
            let arriving = work.clone();
            request.map(|body| {
                Body::new(Arriving {
                    body,
                    work: arriving,
                })
            })
        };
        let answering = self.0.call(request);
        Box::pin(async move {
            let response = answering.await?;
            // An answer before its body, as a refusal, goes out in flight too,
            // with the place it waited for, as of a route that reads none.
            if !work.begin() {
                return Ok(closing());
            }
            work.take_pending();
            let response = work.refusal().unwrap_or(response);
            let refused = work.refused();
            Ok(connected.answer(response, work.finish(), refused))
        })
    }
}

/// Why a request ends whose connection the server asked to close.
pub const CLOSING: &str = "the server closed the connection to make room for a new one";

/// Why the body of a request ends that found no place as it began.
const NO_PLACE: &str = "the server takes no more such requests at the moment";

/// The answer of a request whose connection the server asked to close,
/// which ends it before this answer goes out.
fn closing() -> Response {
    StatusCode::SERVICE_UNAVAILABLE.into_response()
}

/// A request's body that begins its request's work once it arrived whole.
struct Arriving {
    body: Body,
    work: Work,
}

impl HttpBody for Arriving {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        let this = &mut *self;
        let polled = ready!(Pin::new(&mut this.body).poll_frame(cx));
        let whole = match &polled {
            None => true,
            Some(Ok(_)) => this.body.is_end_stream(),
            Some(Err(_)) => false,
        };
        if whole && let Err(error) = this.work.begin_or_end() {
            return Poll::Ready(Some(Err(axum::Error::new(error))));
        }
        Poll::Ready(polled)
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

/// An answer's body, which holds its request in flight until it ends and
/// ends in an error once it falls behind its pace, also while the stream
/// waits for it and sees no deadline (`Watched`).
struct Answer {
    body: Body,
    held: Option<Begun>,
    pace: Pace,
    since: Instant,
    /// The bytes it gave so far.
    moved: u64,
    /// When it last gave a part, or else when it began.
    last: Instant,
    timer: Option<Pin<Box<Sleep>>>,
}

impl HttpBody for Answer {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        let this = &mut *self;
        let polled = Pin::new(&mut this.body).poll_frame(cx);
        match &polled {
            Poll::Ready(Some(Ok(frame))) => {
                this.moved = this.moved.saturating_add(data_bytes(frame));
                this.last = Instant::now();
                return polled;
            }
            Poll::Ready(_) => {
                this.held = None;
                return polled;
            }
            Poll::Pending => {}
        }
        match falls_behind(
            this.pace,
            (this.since, this.moved, this.last),
            &mut this.timer,
            cx,
        ) {
            Poll::Ready(why) => {
                this.held = None;
                let error = io::Error::new(ErrorKind::TimedOut, format!("the answer {why}"));
                Poll::Ready(Some(Err(axum::Error::new(error))))
            }
            Poll::Pending => Poll::Pending,
        }
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

/// The bytes of data `frame` carries.
fn data_bytes(frame: &Frame<Bytes>) -> u64 {
    frame
        .data_ref()
        .map_or(0, |data| u64::try_from(data.len()).unwrap_or(u64::MAX))
}

/// Waits with `timer` until what began at `since`, moved `moved` bytes and
/// last moved at `last` falls behind `pace` or pauses too long, and then
/// says which.
fn falls_behind(
    pace: Pace,
    (since, moved, last): (Instant, u64, Instant),
    timer: &mut Option<Pin<Box<Sleep>>>,
    cx: &mut Context<'_>,
) -> Poll<&'static str> {
    loop {
        let behind = pace.due(since, moved);
        let stalled = last + pace.pause;
        let deadline = behind.min(stalled);
        if deadline <= Instant::now() {
            return Poll::Ready(if behind <= stalled {
                "fell behind the least rate"
            } else {
                "paused too long"
            });
        }
        let timer = timer.get_or_insert_with(|| Box::pin(tokio::time::sleep_until(deadline)));
        if poll_until(timer, deadline, cx).is_pending() {
            return Poll::Pending;
        }
    }
}

/// Layers that hold the body of each request to `max_bytes`, the most its
/// route takes. A body whose length says it is larger is refused at once,
/// unread, and one that names no length fails once it brought more
/// (`DefaultBodyLimit`). A body may pause for `Deadlines::pause` and has to
/// keep up with its `Pace` all along. Past either it ends in an error, which
/// the route answers.
pub fn body_limit(max_bytes: usize) -> Stack<BodyDeadline, DefaultBodyLimit> {
    let deadline = BodyDeadline {
        max_bytes: u64::try_from(max_bytes).unwrap_or(u64::MAX),
    };
    Stack::new(deadline, DefaultBodyLimit::max(max_bytes))
}

/// The deadlines and the declared length of `body_limit`.
#[derive(Clone, Copy)]
pub struct BodyDeadline {
    max_bytes: u64,
}

impl<S> Layer<S> for BodyDeadline {
    type Service = Deadlined<S>;

    fn layer(&self, inner: S) -> Deadlined<S> {
        Deadlined {
            inner,
            max_bytes: self.max_bytes,
        }
    }
}

/// A route under `BodyDeadline`.
#[derive(Clone)]
pub struct Deadlined<S> {
    inner: S,
    max_bytes: u64,
}

impl<S> Service<Request> for Deadlined<S>
where
    S: Service<Request, Response = Response, Error = Infallible>,
    S::Future: Send + 'static,
{
    type Response = Response;
    type Error = Infallible;
    type Future = Pin<Box<dyn Future<Output = Result<Response, Infallible>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, request: Request) -> Self::Future {
        if declared_length(request.headers()).is_some_and(|bytes| bytes > self.max_bytes) {
            let refused = (
                StatusCode::PAYLOAD_TOO_LARGE,
                "the request's body is too large",
            );
            return Box::pin(std::future::ready(Ok(refused.into_response())));
        }
        let deadlines = request
            .extensions()
            .get::<Connected>()
            .map_or_else(Deadlines::direct, |connected| connected.deadlines);
        let request = request.map(|body| paced(body, deadlines.pace()));
        Box::pin(self.inner.call(request))
    }
}

/// The body of `request`, which ends in an error once it falls behind the
/// pace of its connection's deadlines, for an upload that streams it.
pub fn paced_body(request: Request) -> Body {
    let deadlines = request
        .extensions()
        .get::<Connected>()
        .map_or_else(Deadlines::direct, |connected| connected.deadlines);
    paced(request.into_body(), deadlines.pace())
}

/// `body`, which ends in an error once it falls behind `pace`.
pub fn paced(body: Body, pace: Pace) -> Body {
    Body::new(Timed::new(body, pace))
}

/// A request's body that ends in an error once it falls behind its pace.
struct Timed {
    body: Body,
    pace: Pace,
    since: Instant,
    /// The bytes that came so far.
    moved: u64,
    /// When a part last came, or else when the body began.
    last: Instant,
    timer: Option<Pin<Box<Sleep>>>,
}

impl Timed {
    fn new(body: Body, pace: Pace) -> Self {
        let now = Instant::now();
        Self {
            body,
            pace,
            since: now,
            moved: 0,
            last: now,
            timer: None,
        }
    }
}

impl HttpBody for Timed {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        let this = &mut *self;
        let polled = Pin::new(&mut this.body).poll_frame(cx);
        if let Poll::Ready(Some(Ok(frame))) = &polled {
            this.moved = this.moved.saturating_add(data_bytes(frame));
            this.last = Instant::now();
        }
        if polled.is_ready() {
            return polled;
        }
        match falls_behind(
            this.pace,
            (this.since, this.moved, this.last),
            &mut this.timer,
            cx,
        ) {
            Poll::Ready(why) => {
                let error =
                    io::Error::new(ErrorKind::TimedOut, format!("the request's body {why}"));
                Poll::Ready(Some(Err(axum::Error::new(error))))
            }
            Poll::Pending => Poll::Pending,
        }
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::future::pending;

    use axum::routing::{get, post};
    use futures_util::StreamExt;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    use super::*;
    use crate::connections::PlainListener;

    /// Far beyond any test.
    const LONG: Duration = Duration::from_secs(60);
    /// A deadline a test waits out.
    const SHORT: Duration = Duration::from_millis(300);
    /// How long a test waits for the server to close a connection.
    const CLOSE_WAIT: Duration = Duration::from_secs(10);

    /// Deadlines a test does not reach.
    fn roomy() -> Deadlines {
        Deadlines {
            head: LONG,
            pause: LONG,
            grace: LONG,
            least_rate: 1,
        }
    }

    /// Serves `app` over plain http under `deadlines`.
    async fn plain(app: Router, deadlines: Deadlines) -> SocketAddr {
        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = tcp.local_addr().unwrap();
        tokio::spawn(serve(
            PlainListener::new(tcp, Vec::new()),
            app,
            deadlines,
            pending(),
        ));
        address
    }

    /// Bytes the server sends for `/big`, more than the system buffers hold.
    const BIG_BYTES: usize = 64 * 1024 * 1024;
    /// The parts it comes in.
    const PART_BYTES: usize = 64 * 1024;

    /// An app whose `/big` sends `BIG_BYTES`.
    pub(crate) fn big_app() -> Router {
        let big = || async {
            let part = Bytes::from(vec![0_u8; PART_BYTES]);
            let parts = futures_util::stream::repeat(part)
                .take(BIG_BYTES / PART_BYTES)
                .map(Ok::<_, Infallible>);
            Response::builder()
                .header(CONTENT_LENGTH, BIG_BYTES)
                .body(Body::from_stream(parts))
                .unwrap()
        };
        Router::new()
            .route("/", get(|| async { "ok" }))
            .route("/big", get(big))
    }

    fn app() -> Router {
        big_app()
            .route("/echo", post(|body: String| async move { body }))
            .route_layer(body_limit(1024))
    }

    /// Whether the server closed `stream` within `CLOSE_WAIT`, and what
    /// came before.
    async fn closed(stream: &mut TcpStream) -> (bool, Vec<u8>) {
        let mut rest = Vec::new();
        let ended = tokio::time::timeout(CLOSE_WAIT, async {
            let mut part = vec![0_u8; PART_BYTES];
            loop {
                match stream.read(&mut part).await {
                    Ok(0) | Err(_) => return,
                    Ok(count) => rest.extend_from_slice(&part[..count]),
                }
            }
        })
        .await;
        (ended.is_ok(), rest)
    }

    #[test]
    fn pace_keeps_up_from_start() {
        let pace = Deadlines {
            grace: Duration::from_secs(60),
            least_rate: 8 * 1024,
            ..roomy()
        }
        .pace();
        let since = Instant::now();
        let at = |secs| since + Duration::from_secs(secs);
        assert_eq!(pace.due(since, 0), at(60));
        assert_eq!(pace.due(since, 2 * 1024 * 1024), at(316));
        assert_eq!(pace.due(since, 1), at(60) + Duration::from_nanos(122_070));
        // No size runs out of time: 512 MiB take 18 h 12 min.
        assert_eq!(pace.due(since, 512 * 1024 * 1024), at(60 + 65_536));
        assert!(pace.due(since, u64::MAX) > at(u64::from(u32::MAX)));
    }

    #[tokio::test]
    async fn body_at_least_rate_finishes() {
        let deadlines = Deadlines {
            grace: SHORT,
            least_rate: 100,
            ..roomy()
        };
        let address = plain(app(), deadlines).await;
        // 100 bytes a second, and 40.
        for (part, wanted) in [(10, "HTTP/1.1 200"), (4, "HTTP/1.1 4")] {
            let mut stream = TcpStream::connect(address).await.unwrap();
            stream
                .write_all(b"POST /echo HTTP/1.1\r\nhost: vaultime\r\ncontent-length: 80\r\n\r\n")
                .await
                .unwrap();
            let (mut reading, mut writing) = stream.split();
            let sending = async {
                for _ in 0..80 / part {
                    if writing.write_all(&vec![b'x'; part]).await.is_err() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                pending::<()>().await;
            };
            let mut answer = [0_u8; 12];
            tokio::select! {
                read = tokio::time::timeout(CLOSE_WAIT, reading.read_exact(&mut answer)) => {
                    read.unwrap().unwrap();
                }
                () = sending => unreachable!(),
            }
            let answer = String::from_utf8_lossy(&answer);
            assert!(answer.starts_with(wanted), "{part}: {answer}");
        }
    }

    #[tokio::test]
    async fn kept_until_answer_out() {
        struct Flag(Arc<std::sync::atomic::AtomicBool>);
        impl Drop for Flag {
            fn drop(&mut self) {
                self.0.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let connection = Arc::new(Connection::default());
        let work = Work::of(&connection);
        assert!(work.begin());
        work.keep(Flag(Arc::clone(&dropped)));
        let connected = Connected {
            connection,
            deadlines: roomy(),
        };
        let answer = connected.answer(Response::new(Body::from("ok")), work.finish(), false);
        assert!(!dropped.load(std::sync::atomic::Ordering::SeqCst));
        axum::body::to_bytes(answer.into_body(), usize::MAX)
            .await
            .unwrap();
        // Its connection holds it until the stream wrote it out, which here
        // never comes, so it goes with the connection.
        assert!(!dropped.load(std::sync::atomic::Ordering::SeqCst));
        drop(connected);
        assert!(dropped.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[tokio::test]
    async fn stuck_answer_ends_itself() {
        let stuck = futures_util::stream::pending::<Result<Bytes, Infallible>>();
        let mut answer = Answer {
            body: Body::from_stream(stuck),
            held: None,
            pace: Deadlines {
                pause: SHORT,
                ..roomy()
            }
            .pace(),
            since: Instant::now(),
            moved: 0,
            last: Instant::now(),
            timer: None,
        };
        let ended = tokio::time::timeout(
            CLOSE_WAIT,
            std::future::poll_fn(|cx| Pin::new(&mut answer).poll_frame(cx)),
        )
        .await
        .unwrap();
        assert!(matches!(ended, Some(Err(_))));
    }

    #[tokio::test]
    async fn trickled_head_cut() {
        let deadlines = Deadlines {
            head: SHORT,
            ..roomy()
        };
        let address = plain(app(), deadlines).await;
        let mut stream = TcpStream::connect(address).await.unwrap();
        let (mut reading, mut writing) = stream.split();
        let trickle = async {
            stream_head(&mut writing).await;
        };
        let (ended, _) = tokio::select! {
            ended = closed_half(&mut reading) => ended,
            () = trickle => panic!("the trickle ended first"),
        };
        assert!(ended);
    }

    /// Sends a head byte by byte, each well within the deadline, for good.
    async fn stream_head(writing: &mut tokio::net::tcp::WriteHalf<'_>) {
        for byte in b"GET / HTTP/1.1\r\n".iter().chain(std::iter::repeat(&b'x')) {
            if writing.write_all(&[*byte]).await.is_err() {
                return pending().await;
            }
            tokio::time::sleep(SHORT / 5).await;
        }
    }

    /// Whether the server closed the read half within `CLOSE_WAIT`, and
    /// what came before.
    async fn closed_half(reading: &mut tokio::net::tcp::ReadHalf<'_>) -> (bool, Vec<u8>) {
        let mut rest = Vec::new();
        let ended = tokio::time::timeout(CLOSE_WAIT, reading.read_to_end(&mut rest)).await;
        (ended.is_ok(), rest)
    }

    #[tokio::test]
    async fn trickled_body_cut() {
        let deadlines = Deadlines {
            grace: SHORT,
            least_rate: u64::MAX,
            ..roomy()
        };
        let address = plain(app(), deadlines).await;
        let mut stream = TcpStream::connect(address).await.unwrap();
        stream
            .write_all(b"POST /echo HTTP/1.1\r\nhost: vaultime\r\ncontent-length: 100\r\n\r\n")
            .await
            .unwrap();
        let (mut reading, mut writing) = stream.split();
        let trickle = async {
            loop {
                if writing.write_all(b"x").await.is_err() {
                    return pending::<()>().await;
                }
                tokio::time::sleep(SHORT / 5).await;
            }
        };
        let (ended, answer) = tokio::select! {
            ended = closed_half(&mut reading) => ended,
            () = trickle => unreachable!(),
        };
        assert!(ended);
        let answer = String::from_utf8_lossy(&answer);
        assert!(answer.starts_with("HTTP/1.1 4"), "{answer}");
    }

    #[tokio::test]
    async fn stalled_answer_cut() {
        let deadlines = Deadlines {
            pause: SHORT,
            ..roomy()
        };
        let address = plain(app(), deadlines).await;
        let mut stream = TcpStream::connect(address).await.unwrap();
        stream
            .write_all(b"GET /big HTTP/1.1\r\nhost: vaultime\r\n\r\n")
            .await
            .unwrap();
        // A reader that stops reading.
        tokio::time::sleep(SHORT * 4).await;
        let (ended, came) = closed(&mut stream).await;
        assert!(ended);
        assert!(came.len() < BIG_BYTES, "all of it came");
    }

    #[tokio::test]
    async fn late_answer_cut() {
        let deadlines = Deadlines {
            grace: SHORT,
            least_rate: u64::MAX,
            ..roomy()
        };
        let address = plain(app(), deadlines).await;
        let mut stream = TcpStream::connect(address).await.unwrap();
        stream
            .write_all(b"GET /big HTTP/1.1\r\nhost: vaultime\r\n\r\n")
            .await
            .unwrap();
        // A reader that reads on and on, but slower than it all would take.
        let mut came = 0;
        let ended = tokio::time::timeout(CLOSE_WAIT, async {
            let mut part = vec![0_u8; PART_BYTES];
            loop {
                match stream.read(&mut part).await {
                    Ok(0) | Err(_) => return,
                    Ok(count) => came += count,
                }
                tokio::time::sleep(SHORT / 30).await;
            }
        })
        .await;
        assert!(ended.is_ok());
        assert!(came < BIG_BYTES, "all of it came");
    }

    #[tokio::test]
    async fn keep_alive_outlives_answer() {
        let deadlines = Deadlines {
            pause: SHORT,
            grace: SHORT,
            least_rate: u64::MAX,
            ..roomy()
        };
        let address = plain(app(), deadlines).await;
        let mut stream = TcpStream::connect(address).await.unwrap();
        for _ in 0..2 {
            stream
                .write_all(b"GET / HTTP/1.1\r\nhost: vaultime\r\n\r\n")
                .await
                .unwrap();
            let mut answer = Vec::new();
            while !answer.ends_with(b"ok") {
                answer.push(stream.read_u8().await.unwrap());
            }
            // Past the deadlines of the answer that went out.
            tokio::time::sleep(SHORT * 3).await;
        }
    }
}
