// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: AGPL-3.0-or-later

//! https with a certificate of the server's own, for a server at home that
//! has no address a certificate authority would sign. The server makes it
//! once and keeps it with the backups, and players trust it once by its
//! fingerprint, which stays the same as long as the file does.

use std::io;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::serve::Listener;
use rustls::ServerConfig;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use sha2::{Digest, Sha256};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio::time::Interval;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;
use tracing::Level;

use crate::connections::{Tally, Watched, accept, flush_every, unanswered_ends};
use crate::constants::{
    CERTIFICATE_DIR, CERTIFICATE_FILE, CERTIFICATE_KEY_FILE, CERTIFICATE_NAME,
    LOG_REPEAT_INTERVAL_SECS, TLS_HANDSHAKE_TIMEOUT_SECS, TLS_IDLE_SECS,
};
use crate::error::AppError;

/// The server's certificate and what players compare.
pub struct OwnCertificate {
    pub config: Arc<ServerConfig>,
    /// SHA-256 of the certificate, as pairs of hex digits between colons.
    pub fingerprint: String,
}

/// Reads the certificate kept in `data_dir`, or makes one and keeps it.
pub fn own_certificate(data_dir: &Path) -> Result<OwnCertificate, AppError> {
    let dir = data_dir.join(CERTIFICATE_DIR);
    let cert_path = dir.join(CERTIFICATE_FILE);
    let key_path = dir.join(CERTIFICATE_KEY_FILE);
    if !cert_path.exists() || !key_path.exists() {
        make_certificate(&dir, &key_path, &cert_path)?;
    }
    let unreadable = |error: rustls::pki_types::pem::Error| {
        AppError::configuration(format!(
            "the certificate in {} cannot be read: {error}",
            dir.display()
        ))
    };
    let cert = CertificateDer::from_pem_file(&cert_path).map_err(unreadable)?;
    let key = PrivateKeyDer::from_pem_file(&key_path).map_err(unreadable)?;
    let fingerprint = fingerprint(&cert);
    let mut config =
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .and_then(|builder| {
                builder
                    .with_no_client_auth()
                    .with_single_cert(vec![cert], key)
            })
            .map_err(|error| {
                AppError::configuration(format!("the certificate cannot be used: {error}"))
            })?;
    // The server speaks HTTP/1.1 only, and a client told h2 would use it.
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(OwnCertificate {
        config: Arc::new(config),
        fingerprint,
    })
}

/// A self-signed certificate that never runs out, as players pin it by its
/// fingerprint and a new one would ask every device again.
fn make_certificate(dir: &Path, key_path: &Path, cert_path: &Path) -> Result<(), AppError> {
    let made = rcgen::generate_simple_self_signed(vec![CERTIFICATE_NAME.to_owned()])
        .map_err(|error| AppError::internal(format!("failed to make a certificate: {error}")))?;
    std::fs::create_dir_all(dir)?;
    write_private(key_path, made.signing_key.serialize_pem().as_bytes())?;
    std::fs::write(cert_path, made.cert.pem())?;
    Ok(())
}

#[cfg(unix)]
fn write_private(path: &Path, contents: &[u8]) -> io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?
        .write_all(contents)
}

#[cfg(not(unix))]
fn write_private(path: &Path, contents: &[u8]) -> io::Result<()> {
    std::fs::write(path, contents)
}

pub fn fingerprint(cert: &CertificateDer<'_>) -> String {
    Sha256::digest(cert.as_ref())
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// Takes connections and hands on those that finished their handshake.
/// Handshakes run side by side, so a client that never finishes one holds
/// up nobody, and each gets a limited time. One that fails is logged
/// without the client's address, as is a connection that ends later with
/// a request unanswered, each kind only so often. Clients reach this
/// listener directly, with no proxy that holds back the slow ones, so a
/// connection that stays idle is cut.
pub struct TlsListener {
    tcp: TcpListener,
    acceptor: TlsAcceptor,
    handshakes: JoinSet<Option<(TlsStream<TcpStream>, SocketAddr)>>,
    handshake: Duration,
    idle: Duration,
    noted: Arc<Noted>,
    /// See `Watched::ends`.
    ends: Arc<Tally>,
    /// When to say the counts of the tallies.
    flush: Interval,
}

/// The handshakes the log names, each kind only so often, as clients can
/// make them fail at will.
struct Noted {
    turned_down: Tally,
    failed: Tally,
    too_long: Tally,
}

impl Default for Noted {
    fn default() -> Self {
        Self {
            turned_down: Tally::new(
                Level::INFO,
                "a device turned the certificate down, as before its player trusts it",
            ),
            failed: Tally::new(Level::WARN, "a TLS handshake failed"),
            too_long: Tally::new(
                Level::WARN,
                "a TLS handshake took too long, so the server closed it",
            ),
        }
    }
}

impl TlsListener {
    pub fn new(tcp: TcpListener, config: Arc<ServerConfig>) -> Self {
        Self::with_limits(
            tcp,
            config,
            Duration::from_secs(TLS_HANDSHAKE_TIMEOUT_SECS),
            Duration::from_secs(TLS_IDLE_SECS),
        )
    }

    fn with_limits(
        tcp: TcpListener,
        config: Arc<ServerConfig>,
        handshake: Duration,
        idle: Duration,
    ) -> Self {
        Self {
            tcp,
            acceptor: TlsAcceptor::from(config),
            handshakes: JoinSet::new(),
            handshake,
            idle,
            noted: Arc::default(),
            ends: unanswered_ends(),
            flush: flush_every(Duration::from_secs(LOG_REPEAT_INTERVAL_SECS)),
        }
    }

    /// Says how many came of each kind of line the listener counts since the
    /// log last said it.
    fn flush_tallies(&self) {
        let noted = &self.noted;
        for tally in [
            &noted.turned_down,
            &noted.failed,
            &noted.too_long,
            &*self.ends,
        ] {
            tally.flush();
        }
    }
}

impl Listener for TlsListener {
    type Io = Watched<TlsStream<TcpStream>>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            tokio::select! {
                (stream, peer) = accept(&self.tcp) => {
                    let (acceptor, timeout) = (self.acceptor.clone(), self.handshake);
                    let noted = Arc::clone(&self.noted);
                    self.handshakes.spawn(async move {
                        match tokio::time::timeout(timeout, acceptor.accept(stream)).await {
                            Ok(Ok(stream)) => Some((stream, peer)),
                            Ok(Err(error)) if turned_down(&error) => {
                                noted.turned_down.note(Some(&error));
                                None
                            }
                            Ok(Err(error)) => {
                                noted.failed.note(Some(&error));
                                None
                            }
                            Err(_) => {
                                noted.too_long.note(None);
                                None
                            }
                        }
                    });
                }
                Some(done) = self.handshakes.join_next(), if !self.handshakes.is_empty() => {
                    if let Ok(Some((stream, peer))) = done {
                        let ends = Arc::clone(&self.ends);
                        return (Watched::idle_for(stream, self.idle, ends), peer);
                    }
                }
                _ = self.flush.tick() => self.flush_tallies(),
            }
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.tcp.local_addr()
    }
}

/// Whether the client ended the handshake with an alert, as a device does
/// on each Connect before its player trusts the certificate, which is
/// expected and no failure of the server.
fn turned_down(error: &io::Error) -> bool {
    error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>())
        .is_some_and(|inner| matches!(inner, rustls::Error::AlertReceived(_)))
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use axum::Router;
    use axum::extract::ConnectInfo;
    use axum::routing::{get, post};
    use axum::serve::ListenerExt;
    use rustls::pki_types::ServerName;
    use rustls::{ClientConfig, RootCertStore};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_rustls::TlsConnector;

    use super::*;
    use crate::connections::tests::{capture_logs, text, until_logged};

    /// Serves `app` over https with the certificate kept in `dir`, with
    /// `limits` for the handshake and the idle time.
    async fn serve(dir: &Path, app: Router, limits: (Duration, Duration)) -> SocketAddr {
        let own = own_certificate(dir).unwrap();
        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = tcp.local_addr().unwrap();
        tokio::spawn(async move {
            let listener =
                TlsListener::with_limits(tcp, own.config, limits.0, limits.1).tap_io(|_| {});
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
        });
        address
    }

    /// Far beyond any test.
    const LONG: Duration = Duration::from_secs(60);
    /// A limit a test waits out.
    const SHORT: Duration = Duration::from_millis(300);
    /// How long a test waits for the server to close a connection.
    const CLOSE_WAIT: Duration = Duration::from_secs(10);

    /// A client of the certificate kept in `dir`, connected to `address`.
    async fn client(dir: &Path, address: SocketAddr) -> tokio_rustls::client::TlsStream<TcpStream> {
        let cert = CertificateDer::from_pem_file(dir.join(CERTIFICATE_DIR).join(CERTIFICATE_FILE))
            .unwrap();
        let mut roots = RootCertStore::empty();
        roots.add(cert).unwrap();
        let client =
            ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(roots)
                .with_no_client_auth();
        let stream = TcpStream::connect(address).await.unwrap();
        TlsConnector::from(Arc::new(client))
            .connect(ServerName::try_from(CERTIFICATE_NAME).unwrap(), stream)
            .await
            .unwrap()
    }

    /// Whether the server closed `stream` within `CLOSE_WAIT`.
    async fn closed(stream: &mut (impl AsyncReadExt + Unpin)) -> bool {
        let mut rest = Vec::new();
        tokio::time::timeout(CLOSE_WAIT, stream.read_to_end(&mut rest))
            .await
            .is_ok()
    }

    fn data_dir(name: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("vaultime-tls-{name}-{nanos}"))
    }

    #[test]
    fn the_certificate_is_made_once_and_kept() {
        let dir = data_dir("kept");
        let first = own_certificate(&dir).unwrap();
        let again = own_certificate(&dir).unwrap();
        assert_eq!(first.fingerprint, again.fingerprint);
        assert_eq!(first.fingerprint.len(), 32 * 3 - 1);
        assert!(first.fingerprint.split(':').all(|pair| {
            pair.len() == 2
                && pair
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase())
        }));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let key = dir.join(CERTIFICATE_DIR).join(CERTIFICATE_KEY_FILE);
            assert_eq!(
                std::fs::metadata(key).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn https_answers_with_the_client_address_while_a_handshake_stalls() {
        let dir = data_dir("serve");
        let own = own_certificate(&dir).unwrap();
        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = tcp.local_addr().unwrap();
        let app = Router::new().route(
            "/",
            get(|ConnectInfo(peer): ConnectInfo<SocketAddr>| async move { peer.ip().to_string() }),
        );
        tokio::spawn(async move {
            let listener = TlsListener::new(tcp, own.config).tap_io(|_| {});
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
        });

        // Connected but silent, as a client that never starts its handshake.
        let _stalled = TcpStream::connect(address).await.unwrap();

        let cert = CertificateDer::from_pem_file(dir.join(CERTIFICATE_DIR).join(CERTIFICATE_FILE))
            .unwrap();
        let mut roots = RootCertStore::empty();
        roots.add(cert).unwrap();
        let mut client =
            ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(roots)
                .with_no_client_auth();
        // As the app's client offers both.
        client.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        let stream = TcpStream::connect(address).await.unwrap();
        let mut tls = TlsConnector::from(Arc::new(client))
            .connect(ServerName::try_from(CERTIFICATE_NAME).unwrap(), stream)
            .await
            .unwrap();
        assert_eq!(tls.get_ref().1.alpn_protocol(), Some(&b"http/1.1"[..]));
        tls.write_all(b"GET / HTTP/1.1\r\nhost: vaultime\r\nconnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut answer = String::new();
        tls.read_to_string(&mut answer).await.unwrap();
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        assert!(answer.ends_with("127.0.0.1"), "{answer}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn failed_handshake_hides_address() {
        let (logged, _guard) = capture_logs();
        let dir = data_dir("failed");
        let app = Router::new().route("/", get(|| async { "ok" }));
        let address = serve(&dir, app, (LONG, LONG)).await;
        // Plain http where a handshake belongs.
        let mut stream = TcpStream::connect(address).await.unwrap();
        stream.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
        until_logged(&logged, "a TLS handshake failed").await;
        assert!(!text(&logged).contains("127.0.0.1"), "{}", text(&logged));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn repeated_failures_logged_once() {
        let (logged, _guard) = capture_logs();
        let dir = data_dir("repeated");
        let address = serve(&dir, Router::new(), (SHORT, LONG)).await;
        let mut silent = Vec::new();
        for _ in 0..2 {
            silent.push(TcpStream::connect(address).await.unwrap());
            // Plain http where a handshake belongs.
            let mut stream = TcpStream::connect(address).await.unwrap();
            stream.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
            assert!(closed(&mut stream).await);
        }
        // The server logs a handshake's end before it drops the connection,
        // and the test runs on the server's thread.
        for stream in &mut silent {
            assert!(closed(stream).await);
        }
        for line in ["a TLS handshake failed", "a TLS handshake took too long"] {
            assert_eq!(text(&logged).matches(line).count(), 1, "{}", text(&logged));
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_silent_handshake_is_cut() {
        let (logged, _guard) = capture_logs();
        let dir = data_dir("silent");
        let app = Router::new().route("/", get(|| async { "ok" }));
        let address = serve(&dir, app, (SHORT, LONG)).await;
        let mut silent = TcpStream::connect(address).await.unwrap();
        assert!(closed(&mut silent).await);
        until_logged(&logged, "a TLS handshake took too long").await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn an_idle_connection_is_cut() {
        let dir = data_dir("idle");
        let app = Router::new().route("/", get(|| async { "ok" }));
        let address = serve(&dir, app, (LONG, SHORT)).await;
        let mut tls = client(&dir, address).await;
        tls.write_all(b"GET / HTTP/1.1\r\nhost: vaultime\r\n\r\n")
            .await
            .unwrap();
        // The answer comes, and the connection then waits for the next request.
        let mut answer = vec![0_u8; 12];
        tls.read_exact(&mut answer).await.unwrap();
        assert_eq!(answer, b"HTTP/1.1 200");
        assert!(closed(&mut tls).await);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn slow_moving_request_kept() {
        let dir = data_dir("slow");
        let app = Router::new().route("/", post(|body: String| async move { body }));
        let address = serve(&dir, app, (LONG, SHORT)).await;
        let mut tls = client(&dir, address).await;
        // Each part comes within the idle time, all of them together after it.
        for part in [
            &b"POST / HTTP/1.1\r\n"[..],
            b"host: vaultime\r\n",
            b"connection: close\r\n",
            b"content-length: 2\r\n\r\n",
            b"ok",
        ] {
            tls.write_all(part).await.unwrap();
            tls.flush().await.unwrap();
            tokio::time::sleep(SHORT / 2).await;
        }
        let mut answer = String::new();
        tls.read_to_string(&mut answer).await.unwrap();
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        assert!(answer.ends_with("ok"), "{answer}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn refused_certificate_no_failure() {
        let (logged, _guard) = capture_logs();
        let dir = data_dir("untrusted");
        let app = Router::new().route("/", get(|| async { "ok" }));
        let address = serve(&dir, app, (LONG, LONG)).await;
        // A client that trusts no certificate, as a device before its player
        // compared the fingerprint.
        let client =
            ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(RootCertStore::empty())
                .with_no_client_auth();
        let connector = TlsConnector::from(Arc::new(client));
        // Each Connect refuses it again until the player trusts it.
        for _ in 0..2 {
            let stream = TcpStream::connect(address).await.unwrap();
            let refused = connector
                .connect(ServerName::try_from(CERTIFICATE_NAME).unwrap(), stream)
                .into_fallible()
                .await;
            let Err((_, mut stream)) = refused else {
                panic!("a client that trusts no certificate connected");
            };
            // The server notes the refusal before it closes the connection.
            assert!(closed(&mut stream).await);
        }
        let logged = text(&logged);
        assert_eq!(
            logged
                .matches("a device turned the certificate down")
                .count(),
            1,
            "{logged}"
        );
        assert!(!logged.contains("a TLS handshake failed"), "{logged}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
