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
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;
use tracing::{debug, warn};

use crate::constants::{
    ACCEPT_RETRY_MS, CERTIFICATE_DIR, CERTIFICATE_FILE, CERTIFICATE_KEY_FILE, CERTIFICATE_NAME,
    TLS_HANDSHAKE_TIMEOUT_SECS,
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
/// up nobody, and each gets a limited time.
pub struct TlsListener {
    tcp: TcpListener,
    acceptor: TlsAcceptor,
    handshakes: JoinSet<Option<(TlsStream<TcpStream>, SocketAddr)>>,
}

impl TlsListener {
    pub fn new(tcp: TcpListener, config: Arc<ServerConfig>) -> Self {
        Self {
            tcp,
            acceptor: TlsAcceptor::from(config),
            handshakes: JoinSet::new(),
        }
    }
}

impl Listener for TlsListener {
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            tokio::select! {
                accepted = self.tcp.accept() => match accepted {
                    Ok((stream, peer)) => {
                        let acceptor = self.acceptor.clone();
                        self.handshakes.spawn(async move {
                            let timeout = Duration::from_secs(TLS_HANDSHAKE_TIMEOUT_SECS);
                            match tokio::time::timeout(timeout, acceptor.accept(stream)).await {
                                Ok(Ok(stream)) => Some((stream, peer)),
                                Ok(Err(error)) => {
                                    debug!("handshake with {peer} failed: {error}");
                                    None
                                }
                                Err(_) => {
                                    debug!("handshake with {peer} took too long");
                                    None
                                }
                            }
                        });
                    }
                    // Like running out of file descriptors, which waiting may ease.
                    Err(error) => {
                        warn!("could not take a connection: {error}");
                        tokio::time::sleep(Duration::from_millis(ACCEPT_RETRY_MS)).await;
                    }
                },
                Some(done) = self.handshakes.join_next(), if !self.handshakes.is_empty() => {
                    if let Ok(Some(ready)) = done {
                        return ready;
                    }
                }
            }
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.tcp.local_addr()
    }
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use axum::Router;
    use axum::extract::ConnectInfo;
    use axum::routing::get;
    use axum::serve::ListenerExt;
    use rustls::pki_types::ServerName;
    use rustls::{ClientConfig, RootCertStore};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_rustls::TlsConnector;

    use super::*;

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
}
