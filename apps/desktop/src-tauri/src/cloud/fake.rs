// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! A server on this PC for tests that answers requests in turn.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

/// How long the server waits for the next request, so a test whose code
/// sends fewer than it answers fails instead of hanging.
const NEXT_REQUEST_WAIT: Duration = Duration::from_secs(10);

/// The next connection, or None once none came in `NEXT_REQUEST_WAIT`.
fn next_connection(listener: &TcpListener) -> Option<TcpStream> {
    listener.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + NEXT_REQUEST_WAIT;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).unwrap();
                return Some(stream);
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return None;
                }
                thread::sleep(Duration::from_millis(1));
            }
            Err(error) => panic!("the test server could not take a connection: {error}"),
        }
    }
}

/// One request as the fake server got it.
pub struct Request {
    pub head: String,
    pub body: String,
}

impl Request {
    /// The value of header `name`, given in lowercase.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body).unwrap()
    }
}

/// A status line of `answers` that hangs up instead, as when an answer gets
/// lost.
pub const NO_ANSWER: &str = "";

/// Answers each request with the next of `answers`, a status line and a
/// body, and hands back the requests once all are answered. A status line
/// may carry header lines after it, as `409 Conflict\r\nRetry-After: 1`.
pub fn serve(answers: Vec<(&'static str, String)>) -> (String, thread::JoinHandle<Vec<Request>>) {
    serve_with(answers, |_| {})
}

/// Like `serve`, running `meanwhile` with the number of each request once it
/// came and before its answer goes, as for a change made while an answer is
/// on its way.
pub fn serve_with(
    answers: Vec<(&'static str, String)>,
    meanwhile: impl FnMut(usize) + Send + 'static,
) -> (String, thread::JoinHandle<Vec<Request>>) {
    answer(|_| bodies(answers), meanwhile)
}

/// Like `serve`, with bodies of any bytes, as a download.
pub fn serve_bytes(
    answers: Vec<(&'static str, Vec<u8>)>,
) -> (String, thread::JoinHandle<Vec<Request>>) {
    serve_bytes_with(answers, |_| {})
}

/// Like `serve_bytes`, running `meanwhile` as `serve_with` does.
pub fn serve_bytes_with(
    answers: Vec<(&'static str, Vec<u8>)>,
    meanwhile: impl FnMut(usize) + Send + 'static,
) -> (String, thread::JoinHandle<Vec<Request>>) {
    answer(|_| answers, meanwhile)
}

fn bodies(answers: Vec<(&'static str, String)>) -> Vec<(&'static str, Vec<u8>)> {
    answers
        .into_iter()
        .map(|(status, body)| (status, body.into_bytes()))
        .collect()
}

/// Like `serve`, answering each of `count` requests with what `answer`
/// makes of it and those before, as for an answer that names what an
/// earlier request sent.
pub fn serve_fn(
    count: usize,
    mut answer: impl FnMut(&[Request]) -> (&'static str, String) + Send + 'static,
) -> (String, thread::JoinHandle<Vec<Request>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let served = thread::spawn(move || {
        let mut requests = Vec::new();
        for _ in 0..count {
            let Some(mut stream) = next_connection(&listener) else {
                break;
            };
            requests.push(read_request(&mut stream));
            let (status, body) = answer(&requests);
            write_answer(&mut stream, status, body.as_bytes());
        }
        requests
    });
    (address, served)
}

/// Writes the answer `status` with `body`, or hangs up for `NO_ANSWER`.
fn write_answer(stream: &mut impl Write, status: &str, body: &[u8]) {
    if status != NO_ANSWER {
        write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .unwrap();
        stream.write_all(body).unwrap();
    }
}

fn answer(
    answers: impl FnOnce(&str) -> Vec<(&'static str, Vec<u8>)>,
    mut meanwhile: impl FnMut(usize) + Send + 'static,
) -> (String, thread::JoinHandle<Vec<Request>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let answers = answers(&address);
    let served = thread::spawn(move || {
        let mut requests = Vec::new();
        for (index, (status, body)) in answers.into_iter().enumerate() {
            let Some(mut stream) = next_connection(&listener) else {
                break;
            };
            requests.push(read_request(&mut stream));
            meanwhile(index);
            write_answer(&mut stream, status, &body);
        }
        requests
    });
    (address, served)
}

/// A certificate a test server shows, with its key.
pub struct TestCertificate {
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
    /// As `certificate::fingerprint` writes it.
    pub fingerprint: String,
}

impl TestCertificate {
    fn of(cert: &rcgen::Certificate, key: &rcgen::KeyPair) -> Self {
        let cert = cert.der().clone();
        Self {
            fingerprint: super::certificate::fingerprint(&cert),
            chain: vec![cert],
            key: PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
        }
    }

    /// A certificate of the server's own, as a server at home makes.
    pub fn own() -> Self {
        let made = rcgen::generate_simple_self_signed(vec!["vaultime".to_owned()]).unwrap();
        Self::of(&made.cert, &made.signing_key)
    }

    /// A certificate for this PC's address that an authority signed, which
    /// comes back too.
    pub fn signed() -> (Self, CertificateDer<'static>) {
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let authority =
            rcgen::CertifiedIssuer::self_signed(params, rcgen::KeyPair::generate().unwrap())
                .unwrap();
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = rcgen::CertificateParams::new(vec!["127.0.0.1".to_owned()])
            .unwrap()
            .signed_by(&key, &authority)
            .unwrap();
        (Self::of(&cert, &key), authority.der().clone())
    }

    /// The chain the server shows, the certificate first.
    pub fn chain(&self) -> &[CertificateDer<'static>] {
        &self.chain
    }

    /// The same, with `more` sent after its chain.
    pub fn sent_with(mut self, more: CertificateDer<'static>) -> Self {
        self.chain.push(more);
        self
    }
}

/// The parameters of a certificate named `name` that may sign others.
pub fn issuer_params(name: &str) -> rcgen::CertificateParams {
    let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    params.distinguished_name = rcgen::DistinguishedName::new();
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, name);
    params
}

/// An authority at home with an intermediate between its root and the
/// certificates it signs. Each one `new` makes has the same names, as an
/// authority set up anew does.
pub struct TestAuthority {
    root_params: rcgen::CertificateParams,
    root: rcgen::CertifiedIssuer<'static, rcgen::KeyPair>,
    intermediate: rcgen::CertifiedIssuer<'static, rcgen::KeyPair>,
}

impl TestAuthority {
    pub fn new() -> Self {
        Self::with_key(rcgen::KeyPair::generate().unwrap())
    }

    /// One whose root has `key`.
    pub fn with_key(key: rcgen::KeyPair) -> Self {
        Self::of(
            issuer_params("Test Root"),
            key,
            issuer_params("Test Intermediate"),
        )
    }

    /// One whose root of `root` has `key`, with an intermediate of
    /// `intermediate`.
    pub fn of(
        root: rcgen::CertificateParams,
        key: rcgen::KeyPair,
        intermediate: rcgen::CertificateParams,
    ) -> Self {
        let root_params = root.clone();
        let root = rcgen::CertifiedIssuer::self_signed(root, key).unwrap();
        let intermediate = rcgen::CertifiedIssuer::signed_by(
            intermediate,
            rcgen::KeyPair::generate().unwrap(),
            &root,
        )
        .unwrap();
        Self {
            root_params,
            root,
            intermediate,
        }
    }

    /// The root, as a system trusts it.
    pub fn root(&self) -> CertificateDer<'static> {
        self.root.der().clone()
    }

    /// The root with its name and key as the root of `other` signed it, as a
    /// server may send it along.
    pub fn root_signed_by(&self, other: &Self) -> CertificateDer<'static> {
        let key = rcgen::KeyPair::try_from(self.root.key().serialize_der().as_slice()).unwrap();
        rcgen::CertifiedIssuer::signed_by(self.root_params.clone(), key, &other.root)
            .unwrap()
            .der()
            .clone()
    }

    /// A new certificate of `params` below another intermediate of `below`,
    /// which the intermediate signed, sent with both.
    pub fn sign_below(
        &self,
        below: rcgen::CertificateParams,
        params: rcgen::CertificateParams,
    ) -> TestCertificate {
        let below = rcgen::CertifiedIssuer::signed_by(
            below,
            rcgen::KeyPair::generate().unwrap(),
            &self.intermediate,
        )
        .unwrap();
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = params.signed_by(&key, &below).unwrap();
        TestCertificate {
            chain: vec![
                cert.der().clone(),
                below.der().clone(),
                self.intermediate.der().clone(),
            ],
            ..TestCertificate::of(&cert, &key)
        }
    }

    /// A new certificate for `name` with a key of its own, as the authority
    /// renews them.
    pub fn leaf(&self, name: &str) -> TestCertificate {
        self.sign(rcgen::CertificateParams::new(vec![name.to_owned()]).unwrap())
    }

    /// A new certificate of `params` with a key of its own.
    pub fn sign(&self, params: rcgen::CertificateParams) -> TestCertificate {
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = params.signed_by(&key, &self.intermediate).unwrap();
        TestCertificate {
            chain: vec![cert.der().clone(), self.intermediate.der().clone()],
            ..TestCertificate::of(&cert, &key)
        }
    }
}

/// Like `serve`, over https with a self-signed certificate made for the
/// test, whose fingerprint comes back too. A connection whose handshake
/// fails, as when the client refuses the certificate, answers nothing.
pub fn serve_tls(
    answers: Vec<(&'static str, String)>,
) -> (String, String, thread::JoinHandle<Vec<Request>>) {
    let certificate = TestCertificate::own();
    let fingerprint = certificate.fingerprint.clone();
    let (address, served) = serve_tls_for(certificate, |_| answers);
    (address, fingerprint, served)
}

/// Like `serve_tls`, showing `certificate`, with the answers `answers`
/// makes of the server's address.
pub fn serve_tls_for(
    certificate: TestCertificate,
    answers: impl FnOnce(&str) -> Vec<(&'static str, String)>,
) -> (String, thread::JoinHandle<Vec<Request>>) {
    serve_tls_with(certificate, answers, |_| {})
}

/// Like `serve_tls_for`, running `meanwhile` with the number of each
/// request once it came and before its answer goes, as `serve_with` does.
pub fn serve_tls_with(
    certificate: TestCertificate,
    answers: impl FnOnce(&str) -> Vec<(&'static str, String)>,
    mut meanwhile: impl FnMut(usize) + Send + 'static,
) -> (String, thread::JoinHandle<Vec<Request>>) {
    let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(certificate.chain, certificate.key)
    .unwrap();
    // As the server's own, which speaks HTTP/1.1 only.
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("https://{}", listener.local_addr().unwrap());
    let answers = answers(&address);
    let served = thread::spawn(move || {
        let mut answers = answers.into_iter();
        let mut requests = Vec::new();
        let mut next = answers.next();
        while let Some((status, body)) = &next {
            let Some(stream) = next_connection(&listener) else {
                break;
            };
            let connection = rustls::ServerConnection::new(Arc::clone(&config)).unwrap();
            let mut tls = rustls::StreamOwned::new(connection, stream);
            let Some(request) = try_read_request(&mut tls) else {
                continue;
            };
            meanwhile(requests.len() + 1);
            write!(
                tls,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            tls.conn.send_close_notify();
            let _ = tls.flush();
            requests.push(request);
            next = answers.next();
        }
        requests
    });
    (address, served)
}

/// The request, or none when the connection ends before one came.
fn try_read_request(stream: &mut impl Read) -> Option<Request> {
    let mut bytes = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        let read = stream.read(&mut buffer).ok().filter(|read| *read > 0)?;
        bytes.extend_from_slice(&buffer[..read]);
        if let Some(request) = parse_request(&bytes) {
            return Some(request);
        }
    }
}

fn read_request(stream: &mut impl Read) -> Request {
    let mut bytes = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        let read = stream.read(&mut buffer).unwrap();
        bytes.extend_from_slice(&buffer[..read]);
        if let Some(request) = parse_request(&bytes) {
            return request;
        }
        assert!(read != 0, "the request ended early");
    }
}

/// The request in `bytes`, once its head and its body are all there.
fn parse_request(bytes: &[u8]) -> Option<Request> {
    let text = String::from_utf8_lossy(bytes);
    let end = text.find("\r\n\r\n")?;
    let head = text[..end].to_owned();
    let length = head
        .lines()
        .find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().unwrap())
        })
        .unwrap_or(0);
    (bytes.len() >= end + 4 + length).then(|| Request {
        head,
        body: String::from_utf8_lossy(&bytes[end + 4..end + 4 + length]).into_owned(),
    })
}

/// This device signed in to `account` with `key` on the server at
/// `address`, its token good for a while, so opening it asks nothing.
pub fn signed_in(
    address: &str,
    account: &str,
    key: &super::keys::AccountKey,
) -> super::session::Online {
    use chrono::{TimeDelta, Utc};

    let stored = super::session::Stored {
        server: address.into(),
        account_id: account.into(),
        username: "anna".into(),
        device_id: "this-row".into(),
        access_token: "access".into(),
        refresh_token: "refresh".into(),
        expires_at: Utc::now() + TimeDelta::minutes(15),
        refresh_expires_at: Utc::now() + TimeDelta::days(30),
    };
    super::session::keep_over(&stored, key).unwrap();
    super::session::Online::open().unwrap()
}
