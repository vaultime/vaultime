// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The checks of a cloud server's certificate, the system's own. A refused
//! certificate of an unknown issuer is kept, so the page can show its
//! fingerprint.

use std::sync::{Arc, Mutex, PoisonError};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, SignatureScheme};
use sha2::{Digest, Sha256};

use crate::error::{Result, VaultimeError};

/// The certificate the checks of one client refused, for the error of the
/// request that failed.
#[derive(Clone, Debug, Default)]
pub struct Refused(Arc<Mutex<Option<String>>>);

impl Refused {
    /// The error for a request that failed: the certificate it refused, when
    /// it was one of an unknown issuer, else `otherwise`.
    pub fn explain(&self, otherwise: VaultimeError) -> VaultimeError {
        match self.0.lock().unwrap_or_else(PoisonError::into_inner).take() {
            Some(fingerprint) => VaultimeError::UntrustedCertificate(fingerprint),
            None => otherwise,
        }
    }
}

/// TLS for a cloud server, with the system's checks.
pub fn tls() -> Result<(ClientConfig, Refused)> {
    #[cfg(target_os = "android")]
    if !crate::phone::android::certificate_checks_ready() {
        return Err(VaultimeError::Cloud(
            "the certificate checks of this device did not start, so it reaches no server".into(),
        ));
    }
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let system = rustls_platform_verifier::Verifier::new(Arc::clone(&provider))
        .map_err(|error| failed(&error))?;
    let refused = Refused::default();
    let verifier = Checked {
        system,
        refused: refused.clone(),
    };
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| failed(&error))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    // What reqwest offers with a setup of its own, so a server behind a
    // proxy that speaks h2 still gets it.
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok((config, refused))
}

fn failed(error: &rustls::Error) -> VaultimeError {
    VaultimeError::Cloud(format!("failed to set up the certificate checks: {error}"))
}

/// SHA-256 of a certificate, as pairs of hex digits between colons. Same as
/// `fingerprint` in the server's `tls.rs`, which logs it.
pub fn fingerprint(cert: &CertificateDer<'_>) -> String {
    Sha256::digest(cert.as_ref())
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

#[derive(Debug)]
struct Checked {
    system: rustls_platform_verifier::Verifier,
    refused: Refused,
}

impl ServerCertVerifier for Checked {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let checked = self.system.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        );
        // A certificate no authority vouches for, as a server's own is. An
        // expired or misnamed one of a public server is no such case.
        if let Err(rustls::Error::InvalidCertificate(CertificateError::UnknownIssuer)) = checked {
            *self
                .refused
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(fingerprint(end_entity));
        }
        checked
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        self.system.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        self.system.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.system.supported_verify_schemes()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use reqwest::Method;

    use super::*;
    use crate::backup::server;
    use crate::cloud::client::Server;
    use crate::cloud::fake::serve_tls;

    fn health() -> (&'static str, String) {
        let body = json!({ "service": "vaultime-api", "signups_open": true, "sign_in": 2 });
        ("200 OK", body.to_string())
    }

    /// The fingerprint the checks of the health check and of a signed in
    /// request refused, or none when both went through.
    fn refused(address: &str) -> [Option<String>; 2] {
        let refusal = |error: VaultimeError| match error {
            VaultimeError::UntrustedCertificate(fingerprint) => Some(fingerprint),
            other => panic!("expected the certificate to be refused, got {other:?}"),
        };
        let check = server::check(address).err().and_then(refusal);
        let api = Server::new(address).unwrap();
        let request = api.send::<serde_json::Value>(api.request(Method::GET, "/healthz", None));
        [check, request.err().and_then(refusal)]
    }

    #[test]
    fn a_server_of_its_own_is_refused_by_its_fingerprint() {
        // It waits for a request that never comes through.
        let (address, fingerprint, _) = serve_tls(vec![health()]);
        assert_eq!(
            refused(&address),
            [Some(fingerprint.clone()), Some(fingerprint)]
        );
    }
}
