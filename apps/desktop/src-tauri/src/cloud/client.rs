// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Requests to the Vaultime server the player runs. Every change to the
//! account carries a signature of the account key over a challenge the
//! server handed out once, the request's path and its body.

use std::io::Read;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use ed25519_dalek::{Signer, SigningKey};
use log::warn;
use reqwest::blocking::{Client, RequestBuilder, Response};
use reqwest::header::CONTENT_TYPE;
use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::backup::remote::{USER_AGENT, checked_base_url};
use crate::cloud::certificate::{self, Refused, Seen};
use crate::constants::{
    CLOUD_ANSWER_MAX_BYTES, CLOUD_IDLE_CONNECTION_TIMEOUT, CLOUD_LEAST_TRANSFER_BYTES_PER_SEC,
    CLOUD_REQUEST_TIMEOUT,
};
use crate::error::{PinnedBy, Result, VaultimeError};
use crate::hex;

/// Header of a signed request. Same as `SIGNATURE_HEADER` in the API.
const SIGNATURE_HEADER: &str = "vaultime-signature";
/// Error code of the server when another install now writes as this PC.
const WRITER_MOVED: &str = "writer_moved";
/// The code of a backup the server refuses as too soon after the last.
pub(crate) const TOO_SOON: &str = "too_soon";
/// The code of a change of keys whose current password is wrong.
const WRONG_PASSWORD: &str = "wrong_password";

/// The client of the server this device reached last, with the checks it
/// made for it, so the next requests there reuse its connections and the
/// thread it runs them on.
struct Reused {
    address: String,
    pin: Option<(String, PinnedBy)>,
    http: Client,
    refused: Refused,
}

static REUSED: Mutex<Option<Reused>> = Mutex::new(None);

/// A server at one address.
pub struct Server {
    http: Client,
    refused: Refused,
    address: String,
    /// The certificate a code pinned for these requests, if one did.
    code_pin: Option<String>,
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

impl Server {
    pub fn new(address: &str) -> Result<Self> {
        Self::with_pin(address, None)
    }

    /// The server at `address`, trusting the certificate of `pin` for these
    /// requests only, else the one the player trusted for the address.
    pub fn with_pin(address: &str, pin: Option<String>) -> Result<Self> {
        let address = checked_base_url(address)?;
        let code_pin = pin.clone();
        let pin = certificate::pin_for(&address, pin)?;
        let mut last = REUSED.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(kept) = last
            .as_ref()
            .filter(|kept| kept.address == address && kept.pin == pin)
        {
            return Ok(Self {
                http: kept.http.clone(),
                refused: kept.refused.clone(),
                address,
                code_pin,
            });
        }
        let (tls, refused) = certificate::tls_with(pin.clone())?;
        let server = Self {
            code_pin,
            ..Self::with_tls(address, tls, refused)?
        };
        let before = last.replace(Reused {
            address: server.address.clone(),
            pin,
            http: server.http.clone(),
            refused: server.refused.clone(),
        });
        // The client before waits for its thread when it goes, so it goes
        // without holding the others up.
        drop(last);
        drop(before);
        Ok(server)
    }

    /// The server at `address` on connections of its own, so its first
    /// request makes a handshake and its checks see the certificate the
    /// server shows now, not one an open connection still holds.
    pub fn unshared(address: &str) -> Result<Self> {
        let address = checked_base_url(address)?;
        let (tls, refused) = certificate::tls_with(certificate::pin_for(&address, None)?)?;
        Self::with_tls(address, tls, refused)
    }

    /// The certificate the checks for this server let through last.
    pub fn seen(&self) -> Option<Seen> {
        self.refused.seen()
    }

    fn with_tls(address: String, tls: rustls::ClientConfig, refused: Refused) -> Result<Self> {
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

    /// Sends a change the server makes once, telling apart an answer that
    /// got lost, after which the change may have gone through.
    pub fn send_once<T: DeserializeOwned>(&self, request: RequestBuilder) -> Result<Once<T>> {
        let response = match request.send() {
            Ok(response) => response,
            // Nothing left this device before a connection stood.
            Err(error) if error.is_connect() => {
                return Err(self.refused.explain(unreachable(error)));
            }
            Err(error) => return Ok(Once::Lost(unreachable(error))),
        };
        // A proxy that gave up waiting for the server, which may have made it.
        if matches!(
            response.status(),
            StatusCode::BAD_GATEWAY | StatusCode::GATEWAY_TIMEOUT
        ) {
            return Ok(Once::Lost(Refusal::of(response).into_error()));
        }
        if !response.status().is_success() {
            return Ok(Once::Answered(Err(Refusal::of(response))));
        }
        Ok(match read(response) {
            Ok(answer) => Once::Answered(Ok(answer)),
            Err(error) => Once::Lost(error),
        })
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

    /// Sends `body` signed by `signer` over `challenge`, as an account change.
    pub fn signed<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        body: Option<&impl Serialize>,
        signature: (&str, &SigningKey),
    ) -> Result<Answer<T>> {
        self.send(self.signed_request(method, path, token, body, signature)?)
    }

    /// The request `signed` sends.
    pub fn signed_request(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        body: Option<&impl Serialize>,
        (challenge, signer): (&str, &SigningKey),
    ) -> Result<RequestBuilder> {
        let bytes = match body {
            Some(body) => serde_json::to_vec(body).map_err(|error| {
                VaultimeError::Cloud(format!("failed to write a request: {error}"))
            })?,
            None => Vec::new(),
        };
        let signature = change_signature(signer, challenge, method.as_str(), path, &bytes);
        let mut request = self
            .request(method, path, token)
            .header(SIGNATURE_HEADER, signature);
        if body.is_some() {
            request = request
                .timeout(body_wait(bytes.len()))
                .header(CONTENT_TYPE, "application/json")
                .body(bytes);
        }
        Ok(request)
    }

    /// Sends a body the new keys of an account sign under `label`, as a
    /// sign-up or the move of an account of 0.7 does, which the server
    /// makes once.
    pub fn self_signed<T: DeserializeOwned>(
        &self,
        path: &str,
        token: Option<&str>,
        body: &impl Serialize,
        (label, signer): (&str, &SigningKey),
    ) -> Result<Once<T>> {
        let bytes = serde_json::to_vec(body)
            .map_err(|error| VaultimeError::Cloud(format!("failed to write a request: {error}")))?;
        let request = self
            .request(Method::POST, path, token)
            .timeout(body_wait(bytes.len()))
            .header(SIGNATURE_HEADER, body_signature(signer, label, &bytes))
            .header(CONTENT_TYPE, "application/json")
            .body(bytes);
        self.send_once(request)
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

    use super::super::fake::serve;
    use super::*;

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

    #[test]
    fn change_signed_as_server_checks() {
        let (address, handed) = serve(vec![("204 No Content", String::new())]);
        let server = Server::new(&format!("{address}/")).unwrap();
        let signer = SigningKey::from_bytes(&[4; 32]);
        let body = json!({ "sign_out_others": true });
        let answer: Answer<Value> = server
            .signed(
                Method::POST,
                "/v2/account/password",
                Some("token"),
                Some(&body),
                ("ab12", &signer),
            )
            .unwrap();
        assert_eq!(answer.unwrap(), Value::Null);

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
        signer
            .verifying_key()
            .verify(message.as_bytes(), &signature)
            .unwrap();
    }

    #[test]
    fn signed_path_skips_server_prefix() {
        let (address, handed) = serve(vec![("200 OK", "{}".into())]);
        // A proxy that serves the API below /vaultime hands the server /v2/...
        let server = Server::new(&format!("{address}/vaultime")).unwrap();
        let signer = SigningKey::from_bytes(&[4; 32]);
        let _: Answer<Value> = server
            .signed(
                Method::DELETE,
                "/v2/devices/7",
                Some("token"),
                None::<&Value>,
                ("c1", &signer),
            )
            .unwrap();
        let sent = &handed.join().unwrap()[0];
        assert!(
            sent.head.starts_with("DELETE /vaultime/v2/devices/7 "),
            "{}",
            sent.head
        );
        assert_eq!(
            sent.header("vaultime-signature").unwrap(),
            change_signature(&signer, "c1", "DELETE", "/v2/devices/7", b"")
        );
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
        let _: Once<Value> = Server::new(&address)
            .unwrap()
            .self_signed(
                "/v2/auth/signup",
                None,
                &body,
                ("vaultime signup v1", &signer),
            )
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
