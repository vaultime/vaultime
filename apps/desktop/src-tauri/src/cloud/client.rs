// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Requests to the Vaultime server the player runs. Every change to the
//! account carries a signature of the account key over a challenge the
//! server handed out once, the request's path and its body.
//!
//! Every change of a signed-in device carries an id, one for each change
//! the player starts, so a server that replays answers a change sent again
//! under its id with what it answered the first time, and nothing happens
//! twice. A change goes again only to such a server, as its health check
//! says. A renewal carries the id the sign-in record names for it. The
//! changes that open a sign-in, as a sign-up, carry none yet, as such a
//! server renews a sign-in that sent an id only under ids of its own.

use std::io::Read;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ed25519_dalek::{Signer, SigningKey};
use log::warn;
use reqwest::blocking::{Client, Request, RequestBuilder, Response};
use reqwest::header::{CONTENT_TYPE, HeaderValue, RETRY_AFTER};
use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::backup::remote::{USER_AGENT, checked_base_url};
use crate::cloud::anchor::Anchor;
use crate::cloud::certificate::{self, Refused, Seen};
use crate::cloud::record::Trust;
use crate::constants::{
    CLOUD_ANSWER_MAX_BYTES, CLOUD_IDLE_CONNECTION_TIMEOUT, CLOUD_LEAST_TRANSFER_BYTES_PER_SEC,
    CLOUD_REQUEST_TIMEOUT, LOST_ANSWER_RESEND_PAUSE_MS, LOST_ANSWER_RESENDS, REPLAY_VERSION,
    REQUEST_ID_BYTES, REQUEST_IN_PROGRESS_WAIT_MAX_SECS,
};
use crate::error::{PinnedBy, Result, VaultimeError};
use crate::hex;

/// Header of a signed request. Same as `SIGNATURE_HEADER` in the API.
const SIGNATURE_HEADER: &str = "vaultime-signature";
/// Header that names a change by its id, written as a Structured Field
/// string.
const IDEMPOTENCY_KEY_HEADER: &str = "idempotency-key";
/// Error code of the server when another install now writes as this PC.
const WRITER_MOVED: &str = "writer_moved";
/// The code of a backup the server refuses as too soon after the last.
pub(crate) const TOO_SOON: &str = "too_soon";
/// The code of a change of keys whose current password is wrong.
const WRONG_PASSWORD: &str = "wrong_password";
/// The code of a change another send of which still runs on the server.
const REQUEST_IN_PROGRESS: &str = "request_in_progress";
/// The code of a change whose id named a change with another body before.
const IDEMPOTENCY_KEY_REUSED: &str = "idempotency_key_reused";
/// Header of an answer the server gives from what it kept for an id.
const REPLAYED_HEADER: &str = "idempotent-replayed";

/// Shown for a server too old for what a step needs: to sign in at all, or
/// to take account changes and a phone's join.
pub const SERVER_OUTDATED: &str =
    "this server runs an older Vaultime. Its owner needs to update it first.";

/// Shown when the server refused a change as its id named another one
/// before, which only a mistake in Vaultime makes.
const KEY_REUSED: &str = "the server refused this change, as Vaultime sent another one under \
    its id before. Try again, and if it stays, update Vaultime.";

/// The client of the server this device reached last, with the checks it
/// made for it, so the next requests there reuse its connections and the
/// thread it runs them on. A sign-out kept for later takes a client of its
/// own, so one that waits for another server never pushes it out.
struct Reused {
    address: String,
    pin: Option<(String, PinnedBy)>,
    anchor: Option<Anchor>,
    http: Client,
    refused: Refused,
}

/// The client kept for the next requests.
#[cfg(not(test))]
fn reused() -> MutexGuard<'static, Option<Reused>> {
    static REUSED: Mutex<Option<Reused>> = Mutex::new(None);
    REUSED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The same for each test thread, as each reaches servers of its own.
#[cfg(test)]
fn reused() -> MutexGuard<'static, Option<Reused>> {
    thread_local! {
        static REUSED: &'static Mutex<Option<Reused>> = Box::leak(Box::default());
    }
    REUSED
        .with(|reused| *reused)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// A server at one address.
pub struct Server {
    http: Client,
    refused: Refused,
    address: String,
    /// The certificate a code pinned for these requests, if one did.
    code_pin: Option<String>,
    /// The certificate these requests trust by its fingerprint, if any,
    /// with where it came from.
    pin: Option<(String, PinnedBy)>,
    /// The authority a phone keeps for the server, which these requests
    /// trust beyond the system's, if any.
    anchor: Option<Anchor>,
}

/// The server's error envelope.
#[derive(Deserialize)]
struct Envelope {
    error: Problem,
}

#[derive(Deserialize)]
struct Problem {
    #[serde(default)]
    code: Option<String>,
    message: String,
    #[serde(default)]
    retry_after_secs: Option<i64>,
}

/// What the server answered to a request that failed.
#[derive(Debug)]
pub struct Refusal {
    pub status: StatusCode,
    pub code: Option<String>,
    pub message: String,
    /// When a refusal for now lifts, in seconds, as the server says it.
    pub retry_after_secs: Option<i64>,
    /// Whether the message is the server's own, from its error envelope.
    said: bool,
}

impl Refusal {
    /// Whether the server turned the request itself down, which sending it
    /// again changes nothing about, unlike a server that failed or asks to
    /// wait.
    pub fn is_final(&self) -> bool {
        self.status.is_client_error()
            && !matches!(
                self.status,
                StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_MANY_REQUESTS
            )
    }

    fn of(response: Response) -> Self {
        let status = response.status();
        // One longer than any answer reads as one without a message.
        let body = body_within(response, CLOUD_ANSWER_MAX_BYTES)
            .ok()
            .flatten()
            .map_or_default(|body| String::from_utf8_lossy(&body).into_owned());
        let (code, message, retry_after_secs, said) = match serde_json::from_str::<Envelope>(&body)
        {
            Ok(envelope) => (
                envelope.error.code,
                envelope.error.message,
                envelope.error.retry_after_secs,
                true,
            ),
            // A proxy in front of a server that is down answers with a page.
            Err(_) if !body.trim().is_empty() && !body.trim().starts_with('<') => {
                (None, body.trim().to_owned(), None, false)
            }
            Err(_) => (
                None,
                format!("the cloud server answered with error {}", status.as_u16()),
                None,
                false,
            ),
        };
        Self {
            status,
            code,
            message,
            retry_after_secs,
            said,
        }
    }

    /// Whether the message is the server's own, not a proxy's text or one
    /// made up for the status.
    pub fn said(&self) -> bool {
        self.said
    }

    /// The error the page gets for it.
    pub fn into_error(self) -> VaultimeError {
        if self.status == StatusCode::UNAUTHORIZED {
            VaultimeError::SignedOut(self.message)
        } else if self.code.as_deref() == Some(WRITER_MOVED) {
            VaultimeError::WriterMoved(self.message)
        } else if self.code.as_deref() == Some(TOO_SOON) {
            VaultimeError::Busy(self.message)
        } else if self.code.as_deref() == Some(WRONG_PASSWORD) {
            VaultimeError::Invalid(format!("{}.", self.message))
        } else {
            VaultimeError::Cloud(self.message)
        }
    }
}

/// An answer, or the server's refusal.
pub type Answer<T> = std::result::Result<T, Refusal>;

/// How a change the server makes once went.
pub enum Once<T> {
    Answered(Answer<T>),
    /// It may have reached the server, whose answer got lost, as the error
    /// says.
    Lost(VaultimeError),
}

impl<T> Once<T> {
    /// The answer, with an answer that got lost as the error.
    pub fn into_answer(self) -> Result<Answer<T>> {
        match self {
            Self::Answered(answer) => Ok(answer),
            Self::Lost(error) => Err(error),
        }
    }
}

/// The id of a change the player started: random bits from the system,
/// sent with every send of that change, and kept as its hex where the
/// sign-in record names it ahead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RequestId(String);

impl TryFrom<String> for RequestId {
    type Error = String;

    fn try_from(text: String) -> std::result::Result<Self, String> {
        let well_formed = text.len() == 2 * REQUEST_ID_BYTES
            && text
                .bytes()
                .all(|digit| matches!(digit, b'0'..=b'9' | b'a'..=b'f'));
        if well_formed {
            Ok(Self(text))
        } else {
            Err("a request id is 32 lowercase hex digits".into())
        }
    }
}

impl From<RequestId> for String {
    fn from(id: RequestId) -> Self {
        id.0
    }
}

impl RequestId {
    pub fn new() -> Result<Self> {
        let mut bytes = [0_u8; REQUEST_ID_BYTES];
        getrandom::fill(&mut bytes)
            .map_err(|error| VaultimeError::Cloud(format!("no random bytes: {error}")))?;
        Ok(Self(hex::encode(&bytes)))
    }

    /// The id as its header carries it, a Structured Field string.
    fn header(&self) -> HeaderValue {
        HeaderValue::from_str(&format!("\"{}\"", self.0)).expect("hex in quotes is a header value")
    }
}

/// A change as it goes to the server, made once for each change the player
/// starts, so every send of it carries the same id and the same body.
#[derive(Clone)]
pub struct Change {
    id: RequestId,
    method: Method,
    path: String,
    body: Option<Zeroizing<Vec<u8>>>,
    /// The signature of the body by the new keys of an account, as a
    /// sign-up carries.
    body_signature: Option<String>,
}

impl Change {
    /// A change to `path` of the API, with `body` as JSON.
    pub fn new(method: Method, path: &str, body: Option<&impl Serialize>) -> Result<Self> {
        let body = body
            .map(|body| serde_json::to_vec(body).map(Zeroizing::new))
            .transpose()
            .map_err(|error| VaultimeError::Cloud(format!("failed to write a request: {error}")))?;
        Ok(Self {
            id: RequestId::new()?,
            method,
            path: path.to_owned(),
            body,
            body_signature: None,
        })
    }

    /// A change the sign-in record named under `id`, with the body it kept.
    pub fn named(id: RequestId, method: Method, path: &str, body: Vec<u8>) -> Self {
        Self {
            id,
            method,
            path: path.to_owned(),
            body: Some(Zeroizing::new(body)),
            body_signature: None,
        }
    }

    /// The same change with its body signed by the new keys of an account
    /// under `label`, as a sign-up or the move of an account of 0.7.
    #[must_use]
    pub fn signed_by_keys(mut self, label: &str, signer: &SigningKey) -> Self {
        self.body_signature = Some(body_signature(signer, label, self.bytes()));
        self
    }

    pub fn id(&self) -> &RequestId {
        &self.id
    }

    fn bytes(&self) -> &[u8] {
        self.body.as_deref().map_or(&[], Vec::as_slice)
    }
}

/// What a send of a change found.
enum Tried {
    /// Nothing left this device.
    Unsent(VaultimeError),
    /// An answer that holds for the change, or a refusal of it.
    Answered(Answer<Response>),
    /// The server failed it and made nothing of this send.
    Failed(Refusal),
    /// It may have reached the server, whose answer got lost.
    Lost(VaultimeError),
    /// Another send of it still runs on the server, which asks to wait.
    Running(Refusal, Duration),
    /// The server refuses its id, which named another change before.
    Reused(Refusal),
}

/// Whether the server gave `response` from what it kept for its id, as an
/// answer to a send before.
pub fn replayed(response: &Response) -> bool {
    response
        .headers()
        .get(REPLAYED_HEADER)
        .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(b"true"))
}

/// What the health check of a server says of its replay.
#[derive(Deserialize)]
struct Health {
    /// Servers before 0.9 send none.
    #[serde(default)]
    replay: u32,
}

/// The servers this run found to replay, by address. One without it is
/// asked again each time, as its owner may update it meanwhile.
#[cfg(not(test))]
fn replaying() -> MutexGuard<'static, Vec<String>> {
    static REPLAYING: Mutex<Vec<String>> = Mutex::new(Vec::new());
    REPLAYING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The same for each test thread, as each runs servers of its own.
#[cfg(test)]
fn replaying() -> MutexGuard<'static, Vec<String>> {
    thread_local! {
        static REPLAYING: &'static Mutex<Vec<String>> = Box::leak(Box::default());
    }
    REPLAYING.with(|replaying| replaying.lock().unwrap_or_else(PoisonError::into_inner))
}

/// Notes the server at `address` as one that replays, as an earlier step
/// of this run found, for tests of what comes after.
#[cfg(test)]
pub(crate) fn note_replaying(address: &str) {
    replaying().push(checked_base_url(address).unwrap());
}

/// The pause before a change goes again after its answer got lost or the
/// server failed it.
fn resend_pause() -> Duration {
    Duration::from_millis(LOST_ANSWER_RESEND_PAUSE_MS)
}

/// How long the server asks to wait before a change goes again, by the
/// seconds of its `Retry-After` header, at most
/// `REQUEST_IN_PROGRESS_WAIT_MAX_SECS`, else the pause before any resend.
fn asked_wait(retry_after: Option<&str>) -> Duration {
    retry_after
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map_or_else(resend_pause, |secs| {
            Duration::from_secs(secs.min(REQUEST_IN_PROGRESS_WAIT_MAX_SECS))
        })
}

/// The JSON of `once`, with an answer that broke off as one that got lost.
fn read_once<T: DeserializeOwned>(once: Once<Response>) -> Once<T> {
    match once {
        Once::Answered(Ok(response)) => match read(response) {
            Ok(answer) => Once::Answered(Ok(answer)),
            Err(error) => Once::Lost(error),
        },
        Once::Answered(Err(refusal)) => Once::Answered(Err(refusal)),
        Once::Lost(error) => Once::Lost(error),
    }
}

impl Server {
    pub fn new(address: &str) -> Result<Self> {
        Self::with_pin(address, None)
    }

    /// The server at `address`, trusting the certificate of `pin` for these
    /// requests only, else the one the player trusted for the address.
    pub fn with_pin(address: &str, pin: Option<String>) -> Result<Self> {
        let address = checked_base_url(address)?;
        let trusted = certificate::pin_for(&address, pin.clone())?;
        Self::pinned(address, pin, trusted, None)
    }

    /// The server at `address` of a sign-in that trusts `trust` there,
    /// whatever the player trusted for the address since.
    pub fn trusting(address: &str, trust: &Trust) -> Result<Self> {
        let pin = trust
            .leaf()
            .map(|fingerprint| (fingerprint.to_owned(), PinnedBy::ThisDevice));
        Self::pinned(
            checked_base_url(address)?,
            None,
            pin,
            trust.anchor().cloned(),
        )
    }

    /// The server at `address` to tell of a sign-out kept for later,
    /// through the authority `anchor` the sign-in trusted where it names
    /// one, else the certificate of `pin` as `with_pin` takes it, on a
    /// client of its own, which leaves the one kept for the next requests
    /// alone.
    pub fn for_sign_out(
        address: &str,
        pin: Option<String>,
        anchor: Option<Anchor>,
    ) -> Result<Self> {
        let address = checked_base_url(address)?;
        if anchor.is_some() {
            return Self::fresh(address, None, None, anchor);
        }
        let trusted = certificate::pin_for(&address, pin.clone())?;
        Self::fresh(address, pin, trusted, None)
    }

    fn pinned(
        address: String,
        code_pin: Option<String>,
        pin: Option<(String, PinnedBy)>,
        anchor: Option<Anchor>,
    ) -> Result<Self> {
        let mut last = reused();
        if let Some(kept) = last
            .as_ref()
            .filter(|kept| kept.address == address && kept.pin == pin && kept.anchor == anchor)
        {
            return Ok(Self {
                http: kept.http.clone(),
                refused: kept.refused.clone(),
                address,
                code_pin,
                pin,
                anchor,
            });
        }
        let server = Self::fresh(address, code_pin, pin.clone(), anchor.clone())?;
        let before = last.replace(Reused {
            address: server.address.clone(),
            pin,
            anchor,
            http: server.http.clone(),
            refused: server.refused.clone(),
        });
        // The client before waits for its thread when it goes, so it goes
        // without holding the others up.
        drop(last);
        drop(before);
        Ok(server)
    }

    /// The server at `address` on a client of its own, with the checks
    /// `pinned` names.
    fn fresh(
        address: String,
        code_pin: Option<String>,
        pin: Option<(String, PinnedBy)>,
        anchor: Option<Anchor>,
    ) -> Result<Self> {
        let (tls, refused) = certificate::tls_with(pin.clone(), anchor.as_ref())?;
        Ok(Self {
            code_pin,
            ..Self::with_tls(address, tls, refused, pin, anchor)?
        })
    }

    /// The same server with the same checks on connections of its own, so
    /// its first request makes a handshake and its checks see the
    /// certificate the server shows now, not one an open connection still
    /// holds.
    pub fn unshared(&self) -> Result<Self> {
        let (tls, refused) = certificate::tls_with(self.pin.clone(), self.anchor.as_ref())?;
        Self::with_tls(
            self.address.clone(),
            tls,
            refused,
            self.pin.clone(),
            self.anchor.clone(),
        )
    }

    /// What a sign-in through these requests trusts on the server beyond
    /// the system's checks: the certificate the player trusted for it, a
    /// code's where the system's checks refuse it, as no authority they
    /// know vouches for it, or the authority a phone keeps for it.
    pub fn trust(&self) -> Trust {
        match &self.pin {
            Some((fingerprint, PinnedBy::ThisDevice)) => Trust::Leaf(fingerprint.clone()),
            Some((_, PinnedBy::Code)) => self
                .seen()
                .filter(|seen| seen.own)
                .map_or(Trust::None, |seen| Trust::Leaf(seen.fingerprint)),
            None => self.anchor.clone().map_or(Trust::None, Trust::Anchor),
        }
    }

    /// The certificate the checks for this server let through last.
    pub fn seen(&self) -> Option<Seen> {
        self.refused.seen()
    }

    fn with_tls(
        address: String,
        tls: rustls::ClientConfig,
        refused: Refused,
        pin: Option<(String, PinnedBy)>,
        anchor: Option<Anchor>,
    ) -> Result<Self> {
        let http = Client::builder()
            .tls_backend_preconfigured(tls)
            .timeout(answer_wait(0, CLOUD_ANSWER_MAX_BYTES))
            .pool_idle_timeout(CLOUD_IDLE_CONNECTION_TIMEOUT)
            // The API never redirects, and a redirect would take a token or
            // a login key elsewhere.
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(USER_AGENT)
            .build()
            .map_err(|error| {
                VaultimeError::Cloud(format!("failed to build HTTP client: {error}"))
            })?;
        Ok(Self {
            http,
            refused,
            address,
            code_pin: None,
            pin,
            anchor,
        })
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    /// The certificate a code pinned for these requests, if one did.
    pub fn code_pin(&self) -> Option<&str> {
        self.code_pin.as_deref()
    }

    /// A request to `path` of the API, with the token of a session if any.
    pub fn request(&self, method: Method, path: &str, token: Option<&str>) -> RequestBuilder {
        let request = self.http.request(method, format!("{}{path}", self.address));
        match token {
            Some(token) => request.bearer_auth(token),
            None => request,
        }
    }

    /// Sends `request` and reads its JSON answer. The outer error is a
    /// request that never got an answer.
    pub fn send<T: DeserializeOwned>(&self, request: RequestBuilder) -> Result<Answer<T>> {
        read_answer(self.exchange(request)?)
    }

    /// Sends `request`, which sends no body, for an answer of at most
    /// `largest` bytes, as a list, waiting as long as that takes.
    pub fn send_within<T: DeserializeOwned>(
        &self,
        request: RequestBuilder,
        largest: usize,
    ) -> Result<Answer<T>> {
        let request = request.timeout(answer_wait(0, largest));
        read_answer_within(self.exchange(request)?, largest)
    }

    /// Sends `request` and hands back the answer as it comes, as for a
    /// download.
    pub fn exchange(&self, request: RequestBuilder) -> Result<Answer<Response>> {
        let response = request
            .send()
            .map_err(|error| self.refused.explain(unreachable(error)))?;
        if response.status().is_success() {
            Ok(Ok(response))
        } else {
            Ok(Err(Refusal::of(response)))
        }
    }

    /// Sends a JSON `body` and reads the answer, failing on a refusal.
    pub fn call<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        body: Option<&impl Serialize>,
    ) -> Result<T> {
        let mut request = self.request(method, path, token);
        if let Some(body) = body {
            request = request.json(body);
        }
        self.send(request)?.map_err(Refusal::into_error)
    }

    /// One send of `change` with the token of a session if any.
    fn change_request(&self, change: &Change, token: Option<&str>) -> RequestBuilder {
        let mut request = self.request(change.method.clone(), &change.path, token);
        if let Some(signature) = &change.body_signature {
            request = request.header(SIGNATURE_HEADER, signature);
        }
        if let Some(body) = &change.body {
            request = request
                .timeout(body_wait(body.len()))
                .header(CONTENT_TYPE, "application/json")
                .body(body.to_vec());
        }
        request
    }

    /// Sends `change`, whose body carries its own signature if any, as a
    /// sign-up does, under its id on every send, see `deliver`.
    pub fn send_change<T: DeserializeOwned>(
        &self,
        change: &Change,
        token: Option<&str>,
    ) -> Result<Once<T>> {
        Ok(read_once(self.deliver(change.id(), || {
            Ok(self.change_request(change, token))
        })?))
    }

    /// The answer the server kept for `change`, which goes once more under
    /// its id with `token`, also one that ran out, and without a signature,
    /// so it makes nothing. None when the server kept no answer that took
    /// the change.
    pub fn kept_answer<T: DeserializeOwned>(
        &self,
        change: &Change,
        token: &str,
    ) -> Result<Option<T>> {
        let request = Change {
            body_signature: None,
            ..change.clone()
        };
        match self.deliver(request.id(), || {
            Ok(self.change_request(&request, Some(token)))
        })? {
            Once::Answered(Ok(response)) if replayed(&response) => read(response).map(Some),
            _ => Ok(None),
        }
    }

    /// Sends `change` signed by `signer` over a challenge, as an account
    /// change, under its id on every send, see `deliver`. Each send signs
    /// over the challenge `challenge` hands out for it, as the one before
    /// may be spent.
    pub fn send_signed<T: DeserializeOwned>(
        &self,
        change: &Change,
        token: Option<&str>,
        signer: &SigningKey,
        mut challenge: impl FnMut() -> Result<String>,
    ) -> Result<Once<T>> {
        Ok(read_once(self.deliver(change.id(), || {
            let signature = change_signature(
                signer,
                &challenge()?,
                change.method.as_str(),
                &change.path,
                change.bytes(),
            );
            Ok(self
                .change_request(change, token)
                .header(SIGNATURE_HEADER, signature))
        })?))
    }

    /// Sends what `build` makes. A read goes once and fails when it got no
    /// answer. A change carries `id` on every send and goes again, built
    /// anew, after a pause when its answer got lost or the server failed it,
    /// and after the wait the server asks for while another send of it
    /// still runs there, at most `LOST_ANSWER_RESENDS` times and only to a
    /// server that replays, which answers a send that came through before
    /// with what it answered then. A change that may have come through ends
    /// as lost. It fails when nothing left this device, or when the server
    /// refuses its id as another change's.
    pub fn deliver(
        &self,
        id: &RequestId,
        mut build: impl FnMut() -> Result<RequestBuilder>,
    ) -> Result<Once<Response>> {
        // What the sends before found, kept for a resend that never leaves.
        let mut before: Option<Once<Response>> = None;
        // Whether a send before may have reached the server.
        let mut arrived = false;
        let mut resends = 0;
        loop {
            let made = build().and_then(|request| {
                let (client, request) = request.build_split();
                request.map(|request| (client, request)).map_err(|error| {
                    VaultimeError::Cloud(format!("failed to write a request: {error}"))
                })
            });
            let (client, mut request) = match made {
                Ok(made) => made,
                Err(error) => return before.ok_or(error),
            };
            if request.method().is_safe() {
                return self.exchange_built(&client, request).map(Once::Answered);
            }
            request
                .headers_mut()
                .insert(IDEMPOTENCY_KEY_HEADER, id.header());
            let (outcome, wait) = match self.try_change(&client, request) {
                Tried::Unsent(error) => return before.ok_or(error),
                Tried::Answered(answer) => return Ok(Once::Answered(answer)),
                Tried::Reused(refusal) => {
                    log::error!(
                        "the server refused a change as its id named another one: {}",
                        refusal.message
                    );
                    return Err(VaultimeError::Cloud(KEY_REUSED.into()));
                }
                Tried::Failed(refusal) if arrived => {
                    (Once::Lost(refusal.into_error()), resend_pause())
                }
                Tried::Failed(refusal) => (Once::Answered(Err(refusal)), resend_pause()),
                Tried::Lost(error) => {
                    arrived = true;
                    (Once::Lost(error), resend_pause())
                }
                Tried::Running(refusal, wait) => {
                    arrived = true;
                    (Once::Lost(refusal.into_error()), wait)
                }
            };
            if resends == LOST_ANSWER_RESENDS || !self.replays_now() {
                return Ok(outcome);
            }
            resends += 1;
            warn!("a change goes again under its id, as its answer got lost or the server failed");
            before = Some(outcome);
            std::thread::sleep(wait);
        }
    }

    /// Sends a read once, as `exchange` does.
    fn exchange_built(&self, client: &Client, request: Request) -> Result<Answer<Response>> {
        let response = client
            .execute(request)
            .map_err(|error| self.refused.explain(unreachable(error)))?;
        if response.status().is_success() {
            Ok(Ok(response))
        } else {
            Ok(Err(Refusal::of(response)))
        }
    }

    /// One send of a change, told apart by what may follow it.
    fn try_change(&self, client: &Client, request: Request) -> Tried {
        let response = match client.execute(request) {
            Ok(response) => response,
            Err(error) if error.is_connect() || error.is_builder() => {
                return Tried::Unsent(self.refused.explain(unreachable(error)));
            }
            Err(error) => return Tried::Lost(unreachable(error)),
        };
        let status = response.status();
        if status.is_success() {
            return Tried::Answered(Ok(response));
        }
        let wait = asked_wait(
            response
                .headers()
                .get(RETRY_AFTER)
                .and_then(|value| value.to_str().ok()),
        );
        let refusal = Refusal::of(response);
        let code = refusal.code.as_deref();
        match status {
            // A proxy that gave up waiting for the server, which may have
            // made it.
            StatusCode::BAD_GATEWAY | StatusCode::GATEWAY_TIMEOUT => {
                Tried::Lost(refusal.into_error())
            }
            StatusCode::INTERNAL_SERVER_ERROR | StatusCode::SERVICE_UNAVAILABLE => {
                Tried::Failed(refusal)
            }
            StatusCode::CONFLICT if code == Some(REQUEST_IN_PROGRESS) => {
                Tried::Running(refusal, wait)
            }
            StatusCode::UNPROCESSABLE_ENTITY if code == Some(IDEMPOTENCY_KEY_REUSED) => {
                Tried::Reused(refusal)
            }
            _ => Tried::Answered(Err(refusal)),
        }
    }

    /// Whether the server keeps the answer of each change under its id and
    /// answers a resend with it, as its health check says. Read once a run
    /// for a server that does.
    pub fn replays(&self) -> Result<bool> {
        if replaying().contains(&self.address) {
            return Ok(true);
        }
        let health: Health = self
            .send(self.request(Method::GET, "/healthz", None))?
            .map_err(Refusal::into_error)?;
        let replays = health.replay >= REPLAY_VERSION;
        let mut found = replaying();
        if replays && !found.contains(&self.address) {
            found.push(self.address.clone());
        }
        Ok(replays)
    }

    /// Notes whether the server replays by `replay`, the request ids it
    /// replays as a challenge's answer names them, so this run's next
    /// sends go by what it says now. Returns whether it replays.
    pub fn note_replay(&self, replay: u32) -> bool {
        let replays = replay >= REPLAY_VERSION;
        let mut found = replaying();
        found.retain(|address| *address != self.address);
        if replays {
            found.push(self.address.clone());
        }
        replays
    }

    /// The same, as no when the health check does not answer.
    fn replays_now(&self) -> bool {
        self.replays().unwrap_or_else(|error| {
            warn!("could not ask whether the server takes a change again: {error}");
            false
        })
    }

    /// Fails with `SERVER_OUTDATED` unless the server replays, before a
    /// change whose answer must never get lost: an account change or a
    /// phone's join.
    pub fn require_replay(&self) -> Result<()> {
        if self.replays()? {
            Ok(())
        } else {
            Err(VaultimeError::Cloud(SERVER_OUTDATED.into()))
        }
    }
}

/// How long a request with a body of `bytes` may take: what the body and
/// the largest answer that lists nothing take at the server's least rate
/// beside the time of an answer, so Vaultime never gives up on a body that
/// a line keeping that rate still sends.
pub fn body_wait(bytes: usize) -> Duration {
    answer_wait(bytes, CLOUD_ANSWER_MAX_BYTES)
}

/// How long a request that sends `sent` bytes and gets an answer of up to
/// `largest` bytes may take: what both take at the server's least rate
/// beside the time of an answer, as for a body.
pub fn answer_wait(sent: usize, largest: usize) -> Duration {
    let bytes = u64::try_from(sent.saturating_add(largest)).unwrap_or(u64::MAX);
    CLOUD_REQUEST_TIMEOUT + Duration::from_secs(bytes.div_ceil(CLOUD_LEAST_TRANSFER_BYTES_PER_SEC))
}

/// `request` with `body` as JSON, waited for as `body_wait` says.
pub fn json_body(request: RequestBuilder, body: &impl Serialize) -> RequestBuilder {
    json_body_within(request, body, CLOUD_ANSWER_MAX_BYTES)
}

/// `request` with `body` as JSON, waited for as `answer_wait` says for an
/// answer of up to `largest` bytes, or a refusal, which may take up to
/// `CLOUD_ANSWER_MAX_BYTES`.
pub fn json_body_within(
    request: RequestBuilder,
    body: &impl Serialize,
    largest: usize,
) -> RequestBuilder {
    match serde_json::to_vec(body) {
        Ok(bytes) => request
            .timeout(answer_wait(
                bytes.len(),
                largest.max(CLOUD_ANSWER_MAX_BYTES),
            ))
            .header(CONTENT_TYPE, "application/json")
            .body(bytes),
        // Reqwest keeps the error, which sending the request reports.
        Err(_) => request.json(body),
    }
}

/// The JSON of an answer that is not a refusal.
pub fn read_answer<T: DeserializeOwned>(answer: Answer<Response>) -> Result<Answer<T>> {
    match answer {
        Ok(response) => read(response).map(Ok),
        Err(refusal) => Ok(Err(refusal)),
    }
}

/// The JSON of an answer that is not a refusal, of at most `largest` bytes.
pub fn read_answer_within<T: DeserializeOwned>(
    answer: Answer<Response>,
    largest: usize,
) -> Result<Answer<T>> {
    match answer {
        Ok(response) => read_within(response, largest).map(Ok),
        Err(refusal) => Ok(Err(refusal)),
    }
}

/// The JSON of an answer that lists nothing. Answers without a body read
/// as JSON null.
pub fn read<T: DeserializeOwned>(response: Response) -> Result<T> {
    read_within(response, CLOUD_ANSWER_MAX_BYTES)
}

/// The JSON of an answer of at most `largest` bytes, refused once it says
/// or brings more, so a server that misbehaves cannot fill the memory.
pub fn read_within<T: DeserializeOwned>(response: Response, largest: usize) -> Result<T> {
    match body_within(response, largest).map_err(|error| broke_off(&error))? {
        Some(body) => parse(&body),
        None => Err(too_long()),
    }
}

/// The body of `response` while it holds at most `largest` bytes, else
/// None, read no further than one byte past them.
fn body_within(response: Response, largest: usize) -> std::io::Result<Option<Vec<u8>>> {
    let most = u64::try_from(largest).unwrap_or(u64::MAX);
    if response
        .content_length()
        .is_some_and(|length| length > most)
    {
        return Ok(None);
    }
    let mut body = Vec::new();
    response
        .take(most.saturating_add(1))
        .read_to_end(&mut body)?;
    Ok((body.len() <= largest).then_some(body))
}

/// An answer longer than any the server gives to the request, as a server
/// sends for a while after an update that left an account more backups than
/// it keeps, or one of another version does.
fn too_long() -> VaultimeError {
    VaultimeError::Cloud(
        "the cloud server sent more than such an answer holds. Try again in a few minutes, \
         and if it stays, update Vaultime and the server."
            .into(),
    )
}

/// `body` as JSON, an empty one as JSON null.
fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T> {
    let body: &[u8] = if body.is_empty() { b"null" } else { body };
    serde_json::from_slice(body).map_err(|error| {
        VaultimeError::Cloud(format!(
            "the cloud server's answer is not readable: {error}"
        ))
    })
}

/// The header of a change signed over `challenge`, as the server checks it:
/// the method, the API path without the server's own prefix, and the body.
pub fn change_signature(
    signer: &SigningKey,
    challenge: &str,
    method: &str,
    path: &str,
    body: &[u8],
) -> String {
    let message = format!(
        "vaultime change v1\n{challenge}\n{method} {path}\n{}",
        hex::encode(&Sha256::digest(body))
    );
    format!(
        "{challenge}.{}",
        hex::encode(&signer.sign(message.as_bytes()).to_bytes())
    )
}

/// The signature of a body under `label`.
pub fn body_signature(signer: &SigningKey, label: &str, body: &[u8]) -> String {
    let message = format!("{label}\n{}", hex::encode(&Sha256::digest(body)));
    hex::encode(&signer.sign(message.as_bytes()).to_bytes())
}

/// A request that got no answer at all. The log says why, down to its first
/// cause, like a closed connection or a refused handshake.
pub fn unreachable(error: reqwest::Error) -> VaultimeError {
    no_answer(error.is_timeout(), &error)
}

/// An answer that broke off while it came, told apart as `unreachable`
/// tells a request.
fn broke_off(error: &std::io::Error) -> VaultimeError {
    let timed_out = error.kind() == std::io::ErrorKind::TimedOut
        || error
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<reqwest::Error>())
            .is_some_and(reqwest::Error::is_timeout);
    no_answer(timed_out, error)
}

fn no_answer(timed_out: bool, error: &dyn std::error::Error) -> VaultimeError {
    if timed_out {
        warn!("the cloud server took too long: {}", with_causes(error));
        return VaultimeError::Cloud(
            "the cloud server took too long to answer. Try again later.".into(),
        );
    }
    warn!("no answer from the cloud server: {}", with_causes(error));
    VaultimeError::Offline("could not reach the cloud server. Check your connection.".into())
}

/// `error` with each error that caused it.
fn with_causes(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(inner) = cause {
        text.push_str(": ");
        text.push_str(&inner.to_string());
        cause = inner.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::{Signature, Verifier};
    use serde_json::{Value, json};

    use super::super::fake::{self, NO_ANSWER, serve};
    use super::*;

    #[test]
    fn sign_out_keeps_reused_client() {
        // A sign-out kept for another server goes beside the sign-in's.
        let kept = || reused().as_ref().map(|kept| kept.address.clone());
        Server::new("https://cloud.example.com").unwrap();
        Server::for_sign_out("https://old.example.com", None, None).unwrap();
        assert_eq!(kept().as_deref(), Some("https://cloud.example.com"));
    }

    #[test]
    fn json_body_waits_by_size() {
        assert_eq!(body_wait(0), answer_wait(0, CLOUD_ANSWER_MAX_BYTES));
        // About a MB, as a new backup's request names 15,000 images.
        let large = vec!["a".repeat(1000); 1000];
        let bytes = serde_json::to_vec(&large).unwrap().len();
        let request = json_body(Client::new().post("http://127.0.0.1/"), &large)
            .build()
            .unwrap();
        assert_eq!(request.timeout(), Some(&body_wait(bytes)));
        let paced =
            Duration::from_secs(u64::try_from(bytes).unwrap() / CLOUD_LEAST_TRANSFER_BYTES_PER_SEC);
        assert!(body_wait(bytes) >= CLOUD_REQUEST_TIMEOUT + paced);
    }

    #[test]
    fn answer_waits_for_both() {
        assert_eq!(answer_wait(0, 0), CLOUD_REQUEST_TIMEOUT);
        assert_eq!(answer_wait(7, CLOUD_ANSWER_MAX_BYTES), body_wait(7));
        let rate = usize::try_from(CLOUD_LEAST_TRANSFER_BYTES_PER_SEC).unwrap();
        assert_eq!(
            answer_wait(rate, 2 * rate),
            CLOUD_REQUEST_TIMEOUT + Duration::from_secs(3)
        );
        let body = json!({ "blob_ids": ["a"] });
        let sent = serde_json::to_vec(&body).unwrap().len();
        let waits = |largest: usize| {
            let request = json_body_within(Client::new().post("http://127.0.0.1/"), &body, largest);
            request.build().unwrap().timeout().copied()
        };
        let longer = 2 * CLOUD_ANSWER_MAX_BYTES;
        assert_eq!(waits(longer), Some(answer_wait(sent, longer)));
        // As long as the longest refusal takes, at least.
        assert_eq!(waits(rate), Some(body_wait(sent)));
    }

    /// A server on this PC that answers one request with `body` and no
    /// length, ending the answer by closing the connection.
    fn answer_unsized(body: &'static str) -> (String, std::thread::JoinHandle<()>) {
        use std::io::Write;

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let served = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut head = Vec::new();
            let mut byte = [0_u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                head.push(byte[0]);
            }
            let answer = format!("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{body}");
            stream.write_all(answer.as_bytes()).unwrap();
        });
        (address, served)
    }

    #[test]
    fn longer_answer_refused() {
        let fits = r#"["ab"]"#;
        let longer = r#"["abc"]"#;
        let read = |address: &str| {
            let server = Server::new(address).unwrap();
            let answer = server.exchange(server.request(Method::GET, "/v2/blobs", None));
            read_answer_within::<Value>(answer.unwrap(), fits.len())
        };
        // With its length told, and without.
        let (address, served) = serve(vec![("200 OK", fits.into()), ("200 OK", longer.into())]);
        assert_eq!(read(&address).unwrap().unwrap(), json!(["ab"]));
        let error = read(&address).unwrap_err().to_string();
        assert!(error.contains("more than such an answer holds"), "{error}");
        assert!(error.contains("Try again in a few minutes"), "{error}");
        served.join().unwrap();
        for (body, takes) in [(fits, true), (longer, false)] {
            let (address, served) = answer_unsized(body);
            assert_eq!(read(&address).is_ok(), takes, "{body}");
            served.join().unwrap();
        }
    }

    /// Sends `change` to the server at `address` with a token, signed over
    /// `challenge` on every send.
    fn signed(address: &str, change: &Change, challenge: &str) -> Result<Once<Value>> {
        let signer = SigningKey::from_bytes(&[4; 32]);
        Server::new(address)
            .unwrap()
            .send_signed(change, Some("token"), &signer, || Ok(challenge.to_owned()))
    }

    #[test]
    fn change_signed_as_server_checks() {
        let (address, handed) = serve(vec![("204 No Content", String::new())]);
        let body = json!({ "sign_out_others": true });
        let change = Change::new(Method::POST, "/v2/account/password", Some(&body)).unwrap();
        let once = signed(&format!("{address}/"), &change, "ab12").unwrap();
        assert!(matches!(once, Once::Answered(Ok(Value::Null))));

        let sent = &handed.join().unwrap()[0];
        assert!(
            sent.head.starts_with("POST /v2/account/password "),
            "{}",
            sent.head
        );
        let (challenge, signature) = sent
            .header("vaultime-signature")
            .unwrap()
            .split_once('.')
            .unwrap();
        assert_eq!(challenge, "ab12");
        let message = format!(
            "vaultime change v1\nab12\nPOST /v2/account/password\n{}",
            hex::encode(&Sha256::digest(sent.body.as_bytes()))
        );
        let signature = Signature::from_slice(&hex::decode(signature).unwrap()).unwrap();
        let signer = SigningKey::from_bytes(&[4; 32]);
        signer
            .verifying_key()
            .verify(message.as_bytes(), &signature)
            .unwrap();
    }

    #[test]
    fn signed_path_skips_server_prefix() {
        let (address, handed) = serve(vec![("200 OK", "{}".into())]);
        // A proxy that serves the API below /vaultime hands the server /v2/...
        let change = Change::new(Method::DELETE, "/v2/devices/7", None::<&Value>).unwrap();
        signed(&format!("{address}/vaultime"), &change, "c1").unwrap();
        let sent = &handed.join().unwrap()[0];
        assert!(
            sent.head.starts_with("DELETE /vaultime/v2/devices/7 "),
            "{}",
            sent.head
        );
        let signer = SigningKey::from_bytes(&[4; 32]);
        assert_eq!(
            sent.header("vaultime-signature").unwrap(),
            change_signature(&signer, "c1", "DELETE", "/v2/devices/7", b"")
        );
    }

    /// The health check of a server that names `replay`.
    fn health(replay: u32) -> (&'static str, String) {
        let body = json!({ "service": "vaultime-api", "sign_in": 2, "replay": replay });
        ("200 OK", body.to_string())
    }

    /// The id `request` carries, without its quotes.
    fn sent_id(request: &fake::Request) -> &str {
        let quoted = request.header("idempotency-key").unwrap();
        quoted
            .strip_prefix('"')
            .and_then(|id| id.strip_suffix('"'))
            .unwrap()
    }

    /// A change of the tags, as a test sends it.
    fn tags() -> Change {
        Change::new(Method::POST, "/v2/tags", Some(&json!({ "tags": [] }))).unwrap()
    }

    #[test]
    fn change_keeps_its_id() {
        // Its resend carries the same id and body, a new change a new id.
        let (address, served) = serve(vec![
            ("500 Internal Server Error", "{}".into()),
            health(1),
            ("204 No Content", String::new()),
            ("204 No Content", String::new()),
        ]);
        let change = tags();
        let once = signed(&address, &change, "c1").unwrap();
        assert!(matches!(once, Once::Answered(Ok(Value::Null))));
        signed(&address, &tags(), "c2").unwrap();

        let requests = served.join().unwrap();
        assert!(requests[1].head.starts_with("GET /healthz "));
        let id = sent_id(&requests[0]);
        assert_eq!(id, change.id().0);
        assert_eq!(id.len(), 2 * REQUEST_ID_BYTES);
        assert!(
            id.chars()
                .all(|digit| matches!(digit, '0'..='9' | 'a'..='f'))
        );
        assert_eq!(sent_id(&requests[2]), id);
        assert_eq!(requests[2].body, requests[0].body);
        assert_ne!(sent_id(&requests[3]), id);
    }

    #[test]
    fn failed_change_sent_again() {
        // A 500 or a 503, signed over a new challenge, under the same id.
        for failed in ["500 Internal Server Error", "503 Service Unavailable"] {
            let (address, served) = serve(vec![
                (failed, "{}".into()),
                ("204 No Content", String::new()),
            ]);
            note_replaying(&address);
            let change = tags();
            let mut challenges = ["c1", "c2"].into_iter();
            let once = Server::new(&address)
                .unwrap()
                .send_signed::<Value>(&change, None, &SigningKey::from_bytes(&[4; 32]), || {
                    Ok(challenges.next().unwrap().to_owned())
                })
                .unwrap();
            assert!(matches!(once, Once::Answered(Ok(Value::Null))), "{failed}");
            let requests = served.join().unwrap();
            assert_eq!(sent_id(&requests[0]), sent_id(&requests[1]));
            let challenge = |request: &fake::Request| {
                let signature = request.header("vaultime-signature").unwrap();
                signature.split_once('.').unwrap().0.to_owned()
            };
            assert_eq!(
                (challenge(&requests[0]), challenge(&requests[1])),
                ("c1".into(), "c2".into())
            );
        }
    }

    #[test]
    fn failed_twice_counts_refused() {
        // No send came through, so the last refusal holds.
        let (address, served) = serve(vec![
            ("503 Service Unavailable", "{}".into()),
            ("500 Internal Server Error", "{}".into()),
        ]);
        note_replaying(&address);
        let once = signed(&address, &tags(), "c1").unwrap();
        let Once::Answered(Err(refusal)) = once else {
            panic!("the server's refusal holds");
        };
        assert_eq!(refusal.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(served.join().unwrap().len(), 2);
    }

    #[test]
    fn lost_then_failed_counts_lost() {
        // The first may have come through, which a failure after it hides.
        let (address, served) = serve(vec![
            (NO_ANSWER, String::new()),
            ("503 Service Unavailable", "{}".into()),
        ]);
        note_replaying(&address);
        assert!(matches!(
            signed(&address, &tags(), "c1").unwrap(),
            Once::Lost(_)
        ));
        served.join().unwrap();
    }

    #[test]
    fn lost_answer_comes_again() {
        let (address, served) = serve(vec![
            (NO_ANSWER, String::new()),
            ("200 OK", r#"{"done":true}"#.into()),
        ]);
        note_replaying(&address);
        let once = signed(&address, &tags(), "c1").unwrap();
        assert!(matches!(once, Once::Answered(Ok(answer)) if answer["done"] == true));
        let requests = served.join().unwrap();
        assert_eq!(sent_id(&requests[0]), sent_id(&requests[1]));
        assert_eq!(requests[0].body, requests[1].body);
    }

    #[test]
    fn running_change_waits_asked() {
        // The first send still runs, and the server asks to wait a second.
        let running = r#"{"error":{"code":"request_in_progress","message":"it still runs"}}"#;
        let (address, served) = serve(vec![
            ("409 Conflict\r\nRetry-After: 1", running.into()),
            ("204 No Content", String::new()),
        ]);
        note_replaying(&address);
        let started = std::time::Instant::now();
        let once = signed(&address, &tags(), "c1").unwrap();
        assert!(matches!(once, Once::Answered(Ok(Value::Null))));
        assert!(started.elapsed() >= Duration::from_secs(1));
        let requests = served.join().unwrap();
        assert_eq!(sent_id(&requests[0]), sent_id(&requests[1]));
    }

    #[test]
    fn request_id_reads_as_written() {
        // The record keeps it as its hex, and takes back no other text.
        let id = RequestId::new().unwrap();
        let kept = serde_json::to_string(&id).unwrap();
        assert_eq!(serde_json::from_str::<RequestId>(&kept).unwrap(), id);
        for damaged in ["\"\"", "\"ABCDEF\"", &kept.to_uppercase(), "7"] {
            assert!(
                serde_json::from_str::<RequestId>(damaged).is_err(),
                "{damaged}"
            );
        }
    }

    #[test]
    fn asked_wait_has_a_cap() {
        assert_eq!(asked_wait(Some(" 2 ")), Duration::from_secs(2));
        let cap = Duration::from_secs(REQUEST_IN_PROGRESS_WAIT_MAX_SECS);
        assert_eq!(asked_wait(Some("86400")), cap);
        // A date or nothing waits as any resend does.
        assert_eq!(
            asked_wait(Some("Wed, 21 Oct 2026 07:28:00 GMT")),
            resend_pause()
        );
        assert_eq!(asked_wait(None), resend_pause());
    }

    #[test]
    fn reused_id_fails_change() {
        let reused = r#"{"error":{"code":"idempotency_key_reused","message":"another body"}}"#;
        let (address, served) = serve(vec![("422 Unprocessable Entity", reused.into())]);
        note_replaying(&address);
        let error = signed(&address, &tags(), "c1").err().unwrap();
        assert_eq!(error.kind(), "cloud");
        assert!(
            error.to_string().contains("sent another one under its id"),
            "{error}"
        );
        assert_eq!(served.join().unwrap().len(), 1);
    }

    #[test]
    fn older_server_gets_change_once() {
        // A server before 0.9 might make it twice.
        let (address, served) = serve(vec![("500 Internal Server Error", "{}".into()), health(0)]);
        let once = signed(&address, &tags(), "c1").unwrap();
        assert!(matches!(once, Once::Answered(Err(refusal)) if refusal.status.as_u16() == 500));
        let requests = served.join().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests[1].head.starts_with("GET /healthz "));
    }

    #[test]
    fn health_read_once_a_run() {
        // For a server that replays, while one without is asked each time.
        let (address, served) = serve(vec![
            health(1),
            ("500 Internal Server Error", "{}".into()),
            ("204 No Content", String::new()),
        ]);
        let api = Server::new(&address).unwrap();
        api.require_replay().unwrap();
        api.require_replay().unwrap();
        signed(&address, &tags(), "c1").unwrap();
        assert_eq!(served.join().unwrap().len(), 3);

        let (address, served) = serve(vec![health(0), health(0)]);
        let api = Server::new(&address).unwrap();
        for _ in 0..2 {
            let error = api.require_replay().unwrap_err();
            assert_eq!(
                error.user_message(),
                "This server runs an older Vaultime. Its owner needs to update it first."
            );
        }
        assert_eq!(served.join().unwrap().len(), 2);
    }

    #[test]
    fn reads_go_once() {
        // Without an id, also once their answer got lost.
        let (address, served) = serve(vec![("503 Service Unavailable", "{}".into())]);
        note_replaying(&address);
        let api = Server::new(&address).unwrap();
        let id = RequestId::new().unwrap();
        let once = api
            .deliver(&id, || Ok(api.request(Method::GET, "/v2/storage", None)))
            .unwrap();
        assert!(matches!(once, Once::Answered(Err(_))));
        let requests = served.join().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].header("idempotency-key"), None);
    }

    #[test]
    fn refusals_tell_their_kinds_apart() {
        // A sign out, a moved writer, a wait and a server error each read their own.
        let cases = [
            (
                "401 Unauthorized",
                r#"{"error":{"code":"unauthorized","message":"this device was removed"}}"#,
                "signed_out",
            ),
            (
                "409 Conflict",
                r#"{"error":{"code":"writer_moved","message":"another install writes as this PC"}}"#,
                "writer_moved",
            ),
            (
                "409 Conflict",
                r#"{"error":{"code":"too_soon","message":"wait at least 15 minutes between cloud backups","retry_after_secs":60}}"#,
                "busy",
            ),
            ("502 Bad Gateway", "<html>down</html>", "cloud"),
        ];
        for (status, body, kind) in cases {
            let (address, _served) = serve(vec![(status, body.into())]);
            let error = Server::new(&address)
                .unwrap()
                .call::<Value>(Method::GET, "/v2/storage", Some("token"), None::<&Value>)
                .unwrap_err();
            assert_eq!(error.kind(), kind, "{status}");
            if kind == "cloud" {
                assert!(error.to_string().contains("error 502"), "{error}");
            }
        }
    }

    #[test]
    fn answers_read_within_largest() {
        let message = "a".repeat(CLOUD_ANSWER_MAX_BYTES);
        let longer = json!({ "error": { "message": message } }).to_string();
        let (address, served) = serve(vec![
            ("200 OK", json!([message]).to_string()),
            ("400 Bad Request", longer),
        ]);
        let cloud = Server::new(&address).unwrap();
        let call = || cloud.call::<Value>(Method::GET, "/v2/storage", None, None::<&Value>);
        let error = call().unwrap_err().to_string();
        assert!(error.contains("more than such an answer holds"), "{error}");
        // A refusal that long says no more than its status.
        let error = call().unwrap_err().to_string();
        assert!(error.contains("error 400"), "{error}");
        served.join().unwrap();
    }

    #[test]
    fn self_signed_carries_only_signature() {
        let (address, served) = serve(vec![("201 Created", "{}".into())]);
        let signer = SigningKey::from_bytes(&[6; 32]);
        let body = json!({ "username": "anna" });
        let change = Change::named(
            RequestId::new().unwrap(),
            Method::POST,
            "/v2/auth/signup",
            serde_json::to_vec(&body).unwrap(),
        )
        .signed_by_keys("vaultime signup v1", &signer);
        let _: Once<Value> = Server::new(&address)
            .unwrap()
            .send_change(&change, None)
            .unwrap();
        let sent = &served.join().unwrap()[0];
        assert_eq!(
            sent.header("vaultime-signature").unwrap(),
            body_signature(&signer, "vaultime signup v1", sent.body.as_bytes())
        );
        assert_eq!(sent.header("authorization"), None);
    }

    #[test]
    fn lost_request_logs_its_causes() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/v2/storage", listener.local_addr().unwrap());
        let served = std::thread::spawn(move || drop(listener.accept().unwrap()));
        let error = Client::new().get(&address).send().unwrap_err();
        served.join().unwrap();
        let logged = with_causes(&error);
        assert!(logged.starts_with(&error.to_string()), "{logged}");
        assert!(logged.len() > error.to_string().len(), "{logged}");
    }

    #[test]
    fn hung_up_server_is_offline() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let served = std::thread::spawn(move || drop(listener.accept().unwrap()));
        let error = Server::new(&address)
            .unwrap()
            .call::<Value>(Method::GET, "/v2/storage", None, None::<&Value>)
            .unwrap_err();
        served.join().unwrap();
        assert_eq!(error.kind(), "offline");
    }
}
