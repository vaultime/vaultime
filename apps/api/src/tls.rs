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

use crate::connections::{
    Caps, PerAddress, Slot, Tally, Watched, accept, flush_every, unanswered_ends,
};
use crate::constants::{
    CERTIFICATE_DIR, CERTIFICATE_FILE, CERTIFICATE_KEY_FILE, CERTIFICATE_NAME,
    LOG_REPEAT_INTERVAL_SECS, MAX_OPEN_CONNECTIONS, MAX_OPEN_CONNECTIONS_PER_ADDRESS,
    MAX_PENDING_TLS_HANDSHAKES, MAX_PENDING_TLS_HANDSHAKES_PER_ADDRESS, TLS_HANDSHAKE_TIMEOUT_SECS,
    TLS_IDLE_SECS,
};
use crate::error::AppError;
use crate::files::{sync_folder_now, write_whole};
use crate::limits::Ladder;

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
    let mut config = ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .and_then(|builder| {
        builder
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)
    })
    .map_err(|error| AppError::configuration(format!("the certificate cannot be used: {error}")))?;
    // The server speaks HTTP/1.1 only, and a client told h2 would use it.
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(OwnCertificate {
        config: Arc::new(config),
        fingerprint,
    })
}

/// A self-signed certificate that never runs out, as players pin it by its
/// fingerprint and a new one would ask every device again. Each file goes
/// in whole, the key first, so a power cut leaves both or the key alone,
/// which no player saw, and the next start makes both again.
fn make_certificate(dir: &Path, key_path: &Path, cert_path: &Path) -> Result<(), AppError> {
    let made = rcgen::generate_simple_self_signed(vec![CERTIFICATE_NAME.to_owned()])
        .map_err(|error| AppError::internal(format!("failed to make a certificate: {error}")))?;
    std::fs::create_dir_all(dir)?;
    dir.parent().map_or(Ok(()), sync_folder_now)?;
    write_whole(key_path, made.signing_key.serialize_pem().as_bytes(), true)?;
    write_whole(cert_path, made.cert.pem().as_bytes(), false)?;
    Ok(())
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
/// connection that stays idle is cut, and an address gets only so many
/// connections and handshakes at once. So do all of them together, where a
/// new connection closes another, see `PerAddress`.
pub struct TlsListener {
    tcp: TcpListener,
    acceptor: TlsAcceptor,
    handshakes: JoinSet<Option<(TlsStream<TcpStream>, SocketAddr, Slot)>>,
    handshake: Duration,
    idle: Duration,
    per_address: PerAddress,
    /// See `MAX_OPEN_CONNECTIONS_PER_ADDRESS` and
    /// `MAX_PENDING_TLS_HANDSHAKES_PER_ADDRESS`.
    caps: Caps,
    /// See `MAX_OPEN_CONNECTIONS` and `MAX_PENDING_TLS_HANDSHAKES`.
    all: Caps,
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
            per_address: PerAddress::default(),
            caps: Caps {
                connections: MAX_OPEN_CONNECTIONS_PER_ADDRESS,
                handshakes: MAX_PENDING_TLS_HANDSHAKES_PER_ADDRESS,
            },
            all: Caps {
                connections: MAX_OPEN_CONNECTIONS,
                handshakes: MAX_PENDING_TLS_HANDSHAKES,
            },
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
        self.per_address.flush();
    }
}

impl Listener for TlsListener {
    type Io = Watched<TlsStream<TcpStream>>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            tokio::select! {
                (stream, peer) = accept(&self.tcp) => {
                    // Closed at once, so one address cannot hold the
                    // handshakes and file handles all of them share. Only a
                    // server with its own certificate takes https itself.
                    let ladder = Ladder::of(peer.ip(), true);
                    let Some(mut slot) = self.per_address.take(&ladder, self.caps, self.all) else {
                        continue;
                    };
                    let closed = slot.closed();
                    let (acceptor, timeout) = (self.acceptor.clone(), self.handshake);
                    let noted = Arc::clone(&self.noted);
                    self.handshakes.spawn(async move {
                        let shaking = tokio::time::timeout(timeout, acceptor.accept(stream));
                        let shook = tokio::select! {
                            shook = shaking => shook,
                            // Closed to make room for a new connection.
                            () = closed => return None,
                        };
                        match shook {
                            Ok(Ok(stream)) => {
                                slot.shook_hands();
                                Some((stream, peer, slot))
                            }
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
                    if let Ok(Some((stream, peer, slot))) = done {
                        let ends = Arc::clone(&self.ends);
                        return (Watched::idle_for(stream, self.idle, ends).holding(slot), peer);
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
    use std::future::pending;
    use std::time::{SystemTime, UNIX_EPOCH};

    use axum::Router;
    use axum::extract::ConnectInfo;
    use axum::routing::{get, post};
    use rustls::pki_types::ServerName;
    use rustls::{ClientConfig, RootCertStore};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_rustls::TlsConnector;

    use super::*;
    use crate::connections::tests::{capture_logs, text, until_logged};
    use crate::requests::tests::big_app;
    use axum::body::Body;

    use crate::requests::{self, Deadlines, Work};

    /// Serves `app` over https with the certificate kept in `dir`, with
    /// `limits` for the handshake and the idle time.
    async fn serve(dir: &Path, app: Router, limits: (Duration, Duration)) -> SocketAddr {
        let own = own_certificate(dir).unwrap();
        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = tcp.local_addr().unwrap();
        let listener = TlsListener::with_limits(tcp, own.config, limits.0, limits.1);
        let serving = requests::serve(listener, app, Deadlines::direct(), pending());
        tokio::spawn(serving);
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
        let stream = TcpStream::connect(address).await.unwrap();
        handshake(dir, stream).await.unwrap()
    }

    /// A handshake over `stream` with the certificate kept in `dir`.
    async fn handshake(
        dir: &Path,
        stream: TcpStream,
    ) -> io::Result<tokio_rustls::client::TlsStream<TcpStream>> {
        let cert = CertificateDer::from_pem_file(dir.join(CERTIFICATE_DIR).join(CERTIFICATE_FILE))
            .unwrap();
        let mut roots = RootCertStore::empty();
        roots.add(cert).unwrap();
        let client = ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
        TlsConnector::from(Arc::new(client))
            .connect(ServerName::try_from(CERTIFICATE_NAME).unwrap(), stream)
            .await
    }

    /// A connection to `address` from the loopback address `from`, which
    /// the server tells apart from 127.0.0.1. macOS answers on 127.0.0.1
    /// alone, so the tests try other addresses elsewhere.
    #[cfg(not(target_os = "macos"))]
    async fn connect_from(from: &str, address: SocketAddr) -> TcpStream {
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket
            .bind(SocketAddr::new(from.parse().unwrap(), 0))
            .unwrap();
        socket.connect(address).await.unwrap()
    }

    /// A connection over `stream` that got an answer, which the server
    /// gives only once it counts the connection as past its handshake.
    async fn answered(dir: &Path, stream: TcpStream) -> tokio_rustls::client::TlsStream<TcpStream> {
        let mut tls = handshake(dir, stream).await.unwrap();
        tls.write_all(b"GET / HTTP/1.1\r\nhost: vaultime\r\n\r\n")
            .await
            .unwrap();
        // The answer of the empty app ends with its headers.
        let mut answer = Vec::new();
        while !answer.ends_with(b"\r\n\r\n") {
            answer.push(tls.read_u8().await.unwrap());
        }
        tls
    }

    /// Serves `app` over https with the certificate kept in `dir`, with the
    /// listener's caps changed by `adjust`.
    async fn serve_capped(
        dir: &Path,
        app: Router,
        adjust: impl FnOnce(&mut TlsListener),
    ) -> SocketAddr {
        serve_capped_under(dir, app, Deadlines::direct(), adjust).await
    }

    /// The same under `deadlines`.
    async fn serve_capped_under(
        dir: &Path,
        app: Router,
        deadlines: Deadlines,
        adjust: impl FnOnce(&mut TlsListener),
    ) -> SocketAddr {
        let own = own_certificate(dir).unwrap();
        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = tcp.local_addr().unwrap();
        let mut listener = TlsListener::with_limits(tcp, own.config, LONG, LONG);
        adjust(&mut listener);
        tokio::spawn(requests::serve(listener, app, deadlines, pending()));
        address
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
    fn key_alone_makes_both_again() {
        let dir = data_dir("key-alone");
        let first = own_certificate(&dir).unwrap();
        // A power cut after the key went in whole, before the certificate.
        std::fs::remove_file(dir.join(CERTIFICATE_DIR).join(CERTIFICATE_FILE)).unwrap();
        let again = own_certificate(&dir).unwrap();
        assert_ne!(first.fingerprint, again.fingerprint);
        assert_eq!(
            own_certificate(&dir).unwrap().fingerprint,
            again.fingerprint
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn certificate_made_once_and_kept() {
        // Its fingerprint reads as uppercase hex pairs, and its key file is private.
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
    async fn full_closes_oldest_handshake() {
        let dir = data_dir("cap");
        let address =
            serve_capped(&dir, Router::new(), |listener| listener.all.handshakes = 1).await;
        // Connected but silent, it holds the one handshake the server works on.
        let mut stalled = TcpStream::connect(address).await.unwrap();
        tokio::time::timeout(CLOSE_WAIT, client(&dir, address))
            .await
            .unwrap();
        assert!(closed(&mut stalled).await);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Serves `app` with room for one connection of all addresses.
    async fn serve_one(dir: &Path, app: Router, deadlines: Deadlines) -> SocketAddr {
        serve_capped_under(dir, app, deadlines, |listener| {
            listener.all.connections = 1;
        })
        .await
    }

    #[tokio::test]
    async fn fresh_connection_closable() {
        let dir = data_dir("fresh");
        let address = serve_one(&dir, Router::new(), Deadlines::direct()).await;
        // Past its handshake, it never sends a request.
        let mut fresh = client(&dir, address).await;
        tokio::time::timeout(CLOSE_WAIT, client(&dir, address))
            .await
            .unwrap();
        assert!(closed(&mut fresh).await);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn keep_alive_closable() {
        let dir = data_dir("keep-alive");
        let address = serve_one(&dir, Router::new(), Deadlines::direct()).await;
        // Its answer came, and it waits for its next request.
        let mut kept = answered(&dir, TcpStream::connect(address).await.unwrap()).await;
        tokio::time::timeout(CLOSE_WAIT, client(&dir, address))
            .await
            .unwrap();
        assert!(closed(&mut kept).await);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn trickled_head_closable() {
        let dir = data_dir("trickle");
        let address = serve_one(&dir, Router::new(), Deadlines::direct()).await;
        let mut trickling = client(&dir, address).await;
        trickling
            .write_all(b"GET / HTTP/1.1\r\nhost: vault")
            .await
            .unwrap();
        trickling.flush().await.unwrap();
        tokio::time::timeout(CLOSE_WAIT, client(&dir, address))
            .await
            .unwrap();
        assert!(closed(&mut trickling).await);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn trickled_body_closable() {
        let dir = data_dir("trickled-body");
        let app = Router::new().route("/", post(|body: String| async move { body }));
        let address = serve_one(&dir, app, Deadlines::direct()).await;
        let mut trickling = client(&dir, address).await;
        trickling
            .write_all(b"POST / HTTP/1.1\r\nhost: vaultime\r\ncontent-length: 100\r\n\r\nhalf")
            .await
            .unwrap();
        trickling.flush().await.unwrap();
        tokio::time::timeout(CLOSE_WAIT, client(&dir, address))
            .await
            .unwrap();
        assert!(closed(&mut trickling).await);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn begun_upload_kept() {
        let dir = data_dir("begun");
        // Begins its work at once, as an upload once it holds its lock.
        let upload = |work: Work, body: Body| async move {
            assert!(work.begin());
            let body = axum::body::to_bytes(body, usize::MAX).await;
            body.map(|_| "ok").unwrap_or("cut")
        };
        let app = Router::new().route("/", post(upload));
        let address = serve_one(&dir, app, Deadlines::direct()).await;
        let mut uploading = client(&dir, address).await;
        uploading
            .write_all(b"POST / HTTP/1.1\r\nhost: vaultime\r\ncontent-length: 100\r\n\r\nhalf")
            .await
            .unwrap();
        uploading.flush().await.unwrap();
        tokio::time::sleep(SHORT).await;
        // A new connection is closed while the upload holds the one place.
        let turned_away = TcpStream::connect(address).await.unwrap();
        assert!(handshake(&dir, turned_away).await.is_err());
        uploading.write_all(&[b'x'; 96]).await.unwrap();
        uploading.flush().await.unwrap();
        let mut answer = [0_u8; 12];
        uploading.read_exact(&mut answer).await.unwrap();
        assert_eq!(&answer, b"HTTP/1.1 200");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn stalled_download_kept() {
        let dir = data_dir("stalled");
        let pause = SHORT * 3;
        let deadlines = Deadlines {
            pause,
            ..Deadlines::direct()
        };
        let address = serve_one(&dir, big_app(), deadlines).await;
        let mut download = client(&dir, address).await;
        download
            .write_all(b"GET /big HTTP/1.1\r\nhost: vaultime\r\n\r\n")
            .await
            .unwrap();
        // The answer began, and then its reader stopped reading.
        let mut began = [0_u8; 12];
        download.read_exact(&mut began).await.unwrap();
        let stalled = tokio::time::Instant::now();
        // A new connection is closed while the download holds the one place.
        let turned_away = TcpStream::connect(address).await.unwrap();
        assert!(handshake(&dir, turned_away).await.is_err());
        // Its deadline frees the place.
        tokio::time::timeout(CLOSE_WAIT, async {
            loop {
                let stream = TcpStream::connect(address).await.unwrap();
                if handshake(&dir, stream).await.is_ok() {
                    break;
                }
                tokio::time::sleep(SHORT / 10).await;
            }
        })
        .await
        .unwrap();
        assert!(stalled.elapsed() >= pause / 2, "freed before its deadline");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(not(target_os = "macos"))]
    #[tokio::test]
    async fn handshake_cap_spares_lone_address() {
        let dir = data_dir("busiest");
        let address =
            serve_capped(&dir, Router::new(), |listener| listener.all.handshakes = 3).await;
        // Connected but silent, each holds a handshake, the lone one longest.
        let mut lone = connect_from("127.0.0.2", address).await;
        let mut first = connect_from("127.0.0.3", address).await;
        let mut second = connect_from("127.0.0.3", address).await;
        let new = connect_from("127.0.0.4", address).await;
        tokio::time::timeout(CLOSE_WAIT, handshake(&dir, new))
            .await
            .unwrap()
            .unwrap();
        assert!(closed(&mut first).await);
        assert!(open(&mut lone).await);
        assert!(open(&mut second).await);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Whether `stream` stays open for a while.
    #[cfg(not(target_os = "macos"))]
    async fn open(stream: &mut TcpStream) -> bool {
        let mut byte = [0_u8; 1];
        tokio::time::timeout(SHORT, stream.read(&mut byte))
            .await
            .is_err()
    }

    /// An app whose `/upload` begins its work, as an upload does once it
    /// holds its account's lock, says so through `began` and reads its body,
    /// and whose `/download` sends a part, waits for `lock` and sends the
    /// rest.
    #[cfg(not(target_os = "macos"))]
    fn waiting_app(lock: Arc<tokio::sync::Mutex<()>>, began: Arc<tokio::sync::Notify>) -> Router {
        use axum::body::Bytes;
        use futures_util::StreamExt;
        let upload = move |work: Work, body: Body| async move {
            assert!(work.begin());
            began.notify_one();
            axum::body::to_bytes(body, usize::MAX)
                .await
                .unwrap()
                .len()
                .to_string()
        };
        let download = move || async move {
            let first = futures_util::stream::once(async { Bytes::from_static(b"first") });
            let rest = futures_util::stream::once(async move {
                let _download = lock.lock().await;
                Bytes::from_static(b"second")
            });
            let parts = first.chain(rest).map(Ok::<_, std::convert::Infallible>);
            axum::response::Response::builder()
                .header(axum::http::header::CONTENT_LENGTH, "firstsecond".len())
                .body(Body::from_stream(parts))
                .unwrap()
        };
        Router::new()
            .route("/", get(|| async { "ok" }))
            .route("/upload", post(upload))
            .route("/download", get(download))
    }

    #[cfg(not(target_os = "macos"))]
    #[tokio::test]
    async fn flood_spares_requests_in_flight() {
        const LENGTH: usize = 16;
        let dir = data_dir("flood");
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        let held = Arc::clone(&lock).lock_owned().await;
        let began = Arc::new(tokio::sync::Notify::new());
        let app = waiting_app(Arc::clone(&lock), Arc::clone(&began));
        let address = serve_capped(&dir, app, |listener| {
            listener.caps = Caps {
                connections: 2,
                handshakes: 1,
            };
            listener.all = Caps {
                connections: 4,
                handshakes: 2,
            };
        })
        .await;
        // An upload that holds its lock and waits for its body, and a
        // download under way.
        let stream = connect_from("127.0.0.2", address).await;
        let mut upload = handshake(&dir, stream).await.unwrap();
        let head = format!(
            "POST /upload HTTP/1.1\r\nhost: vaultime\r\nconnection: close\r\ncontent-length: {LENGTH}\r\n\r\n"
        );
        upload.write_all(head.as_bytes()).await.unwrap();
        began.notified().await;
        let stream = connect_from("127.0.0.3", address).await;
        let mut download = handshake(&dir, stream).await.unwrap();
        download
            .write_all(b"GET /download HTTP/1.1\r\nhost: vaultime\r\nconnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut began = Vec::new();
        while !began.ends_with(b"first") {
            began.push(download.read_u8().await.unwrap());
        }

        // A flood of one connection per address, each of which gets in.
        let mut flood = Vec::new();
        for last in 4..=11 {
            let from = format!("127.0.0.{last}");
            flood.push(answered(&dir, connect_from(&from, address).await).await);
        }
        // Then handshakes that never finish, each from an address of its own.
        let mut stalled = Vec::new();
        for from in ["127.0.0.12", "127.0.0.13"] {
            stalled.push(connect_from(from, address).await);
        }
        let probe = answered(&dir, connect_from("127.0.0.14", address).await).await;

        drop(held);
        upload.write_all(&[b'x'; LENGTH]).await.unwrap();
        let mut answer = String::new();
        upload.read_to_string(&mut answer).await.unwrap();
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        assert!(answer.ends_with(&LENGTH.to_string()), "{answer}");
        let mut rest = String::new();
        download.read_to_string(&mut rest).await.unwrap();
        assert_eq!(rest, "second");
        drop((flood, stalled, probe));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn handshakes_capped_per_address() {
        let dir = data_dir("address");
        let address =
            serve_capped(&dir, Router::new(), |listener| listener.caps.handshakes = 1).await;
        // Connected but silent, it holds the one handshake of its address.
        let _stalled = TcpStream::connect(address).await.unwrap();
        let mut turned_away = TcpStream::connect(address).await.unwrap();
        assert!(closed(&mut turned_away).await);
        #[cfg(not(target_os = "macos"))]
        handshake(&dir, connect_from("127.0.0.2", address).await)
            .await
            .unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn connections_capped_per_address() {
        let dir = data_dir("open");
        let address = serve_capped(&dir, Router::new(), |listener| {
            listener.caps.connections = 1
        })
        .await;
        let open = client(&dir, address).await;
        let turned_away = TcpStream::connect(address).await.unwrap();
        assert!(handshake(&dir, turned_away).await.is_err());
        #[cfg(not(target_os = "macos"))]
        handshake(&dir, connect_from("127.0.0.2", address).await)
            .await
            .unwrap();
        // The address gets its place back once its connection ends.
        drop(open);
        tokio::time::timeout(CLOSE_WAIT, async {
            loop {
                let stream = TcpStream::connect(address).await.unwrap();
                if handshake(&dir, stream).await.is_ok() {
                    break;
                }
                tokio::time::sleep(SHORT / 10).await;
            }
        })
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn https_answers_while_handshake_stalls() {
        // The answer names the client's address, over http/1.1.
        let dir = data_dir("serve");
        let own = own_certificate(&dir).unwrap();
        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = tcp.local_addr().unwrap();
        let app = Router::new().route(
            "/",
            get(|ConnectInfo(peer): ConnectInfo<SocketAddr>| async move { peer.ip().to_string() }),
        );
        let listener = TlsListener::new(tcp, own.config);
        tokio::spawn(requests::serve(
            listener,
            app,
            Deadlines::direct(),
            pending(),
        ));

        // Connected but silent, as a client that never starts its handshake.
        let _stalled = TcpStream::connect(address).await.unwrap();

        let cert = CertificateDer::from_pem_file(dir.join(CERTIFICATE_DIR).join(CERTIFICATE_FILE))
            .unwrap();
        let mut roots = RootCertStore::empty();
        roots.add(cert).unwrap();
        let mut client = ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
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
    async fn handshake_counts_flushed() {
        let (logged, _guard) = capture_logs();
        let dir = data_dir("flushed");
        let address = serve_capped(&dir, Router::new(), |listener| {
            listener.flush = flush_every(SHORT);
        })
        .await;
        // The first is said at once, the second only by the count.
        for _ in 0..2 {
            // Plain http where a handshake belongs.
            let mut stream = TcpStream::connect(address).await.unwrap();
            stream.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
            assert!(closed(&mut stream).await);
        }
        until_logged(
            &logged,
            "a TLS handshake failed, once more since the last such line",
        )
        .await;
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
        let client = ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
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
