// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The checks of a cloud server's certificate: the system's own, and for a
//! server at home with a certificate of its own, the one certificate the
//! player trusted by its fingerprint, or on a phone that joined through a
//! PC, the authority the PC trusts for it. A refused certificate of an
//! unknown issuer is kept, so the page can show its fingerprint and ask,
//! as is why the checks refused one that no fingerprint lets through, so
//! the page says what to do, and the certificate the checks let through
//! with its chain, which a QR code passes on.

use std::iter;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::verify_server_cert_signed_by_trust_anchor;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::ParsedCertificate;
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
};
use sha2::{Digest, Sha256};

use super::anchor::{self, Anchor};
use crate::backup::remote::checked_base_url;
use crate::backup::server::typed_address;
use crate::error::{PinnedBy, Result, VaultimeError};
use crate::secure_storage;

/// What the page says of a certificate that ran out.
const RAN_OUT: &str = concat!(
    "this server's certificate has run out. Renew it on the server, or check the date and time of this ",
    device!(),
    "."
);
/// What the page says of a certificate that is not valid yet.
const NOT_YET_VALID: &str = concat!(
    "this server's certificate is not valid yet. Check the date and time of this ",
    device!(),
    "."
);
/// What the page says of a certificate for another name than the address.
const NAMES_ANOTHER: &str = "this server's certificate names another server. Check the address, or give the server a certificate for it.";
/// What the page says once the authority a phone keeps for its server ran
/// out, which only a new code replaces.
const AUTHORITY_RAN_OUT: &str = concat!(
    "the authority this ",
    device!(),
    " trusts for this server has run out. Renew it, then sign out and scan a new code from your computer."
);
/// What the page says of a certificate the checks refuse for another rule.
const BROKEN: &str = concat!(
    "this server's certificate does not pass the checks of this ",
    device!(),
    ". Give the server a new certificate."
);

/// Why the checks refused a certificate that no fingerprint lets through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Problem {
    RanOut,
    NotYetValid,
    NamesAnother,
    /// The authority a phone keeps for the server ran out.
    AuthorityRanOut,
    /// It breaks another rule, as one that was revoked.
    Broken,
}

impl Problem {
    /// Why `error` refused a certificate, if it refused one.
    fn of(error: &rustls::Error) -> Option<Self> {
        let rustls::Error::InvalidCertificate(error) = error else {
            return None;
        };
        Some(match error {
            CertificateError::Expired | CertificateError::ExpiredContext { .. } => Self::RanOut,
            CertificateError::NotValidYet | CertificateError::NotValidYetContext { .. } => {
                Self::NotYetValid
            }
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. } => {
                Self::NamesAnother
            }
            _ => Self::Broken,
        })
    }

    fn message(self) -> &'static str {
        match self {
            Self::RanOut => RAN_OUT,
            Self::NotYetValid => NOT_YET_VALID,
            Self::NamesAnother => NAMES_ANOTHER,
            Self::AuthorityRanOut => AUTHORITY_RAN_OUT,
            Self::Broken => BROKEN,
        }
    }
}

/// The certificate the checks of one client refused, for the error of the
/// request that failed, and the one they let through last.
#[derive(Clone, Debug, Default)]
pub struct Refused {
    fingerprint: Arc<Mutex<Option<String>>>,
    /// Why they refused one that no fingerprint lets through.
    problem: Arc<Mutex<Option<Problem>>>,
    seen: Arc<Mutex<Option<Seen>>>,
    /// Where the certificate or the authority came from that the checks
    /// trusted beyond the system's, if any.
    pinned: Option<PinnedBy>,
}

/// A certificate the checks let through.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub fingerprint: String,
    /// Whether no authority the system knows vouches for it, so it counts
    /// by its fingerprint alone, as a server's own certificate, or by the
    /// authority a phone keeps.
    pub own: bool,
    /// The chain the server showed, the certificate first, in which a PC
    /// finds the authority it ends in and a phone checks the one its grant
    /// names.
    pub chain: Vec<CertificateDer<'static>>,
}

impl Refused {
    /// The certificate the checks let through last, if any.
    pub fn seen(&self) -> Option<Seen> {
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn saw(&self, fingerprint: String, own: bool, chain: Vec<CertificateDer<'static>>) {
        *self.seen.lock().unwrap_or_else(PoisonError::into_inner) = Some(Seen {
            fingerprint,
            own,
            chain,
        });
    }

    fn refuse(&self, fingerprint: String) {
        *self
            .fingerprint
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(fingerprint);
    }

    fn fail(&self, problem: Option<Problem>) {
        if problem.is_some() {
            *self.problem.lock().unwrap_or_else(PoisonError::into_inner) = problem;
        }
    }

    /// The error for a request that failed: the certificate it refused, when
    /// it was one of an unknown issuer, why it refused one that no
    /// fingerprint lets through, else `otherwise`.
    pub fn explain(&self, otherwise: VaultimeError) -> VaultimeError {
        let refused = self
            .fingerprint
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let problem = self
            .problem
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        match (refused, problem) {
            (Some(fingerprint), _) => VaultimeError::UntrustedCertificate {
                fingerprint,
                pinned: self.pinned,
            },
            (None, Some(problem)) => VaultimeError::Cloud(problem.message().into()),
            (None, None) => otherwise,
        }
    }
}

/// TLS for the server at `address`, a checked base address, with the
/// certificate of `pin`, as a QR code passes it on before the player trusts
/// it for good, else the one the player trusted for the address, if any.
pub fn tls_for(address: &str, pin: Option<String>) -> Result<(ClientConfig, Refused)> {
    tls_with(pin_for(address, pin)?, None)
}

/// The certificate the checks for `address` trust by its fingerprint, with
/// where it came from: `pin` from a QR code, else the one the player trusted
/// for the address. A store that cannot be read fails with its error, as
/// the system's checks alone would refuse a server's own certificate as if
/// nobody had trusted it.
pub fn pin_for(address: &str, pin: Option<String>) -> Result<Option<(String, PinnedBy)>> {
    Ok(match pin {
        Some(pin) => Some((pin, PinnedBy::Code)),
        None => {
            secure_storage::load_server_certificate(address)?.map(|pin| (pin, PinnedBy::ThisDevice))
        }
    })
}

/// The system's checks and the cryptography they use.
type System = (Arc<CryptoProvider>, Arc<dyn ServerCertVerifier>);

#[cfg(test)]
thread_local! {
    /// An authority the system's checks of this test thread trust, as a
    /// home authority a player put in the system's store.
    static AUTHORITY: std::cell::RefCell<Option<CertificateDer<'static>>> =
        const { std::cell::RefCell::new(None) };
}

/// Makes the system's checks of this test thread trust `authority` too.
#[cfg(test)]
pub fn trust_authority(authority: Option<CertificateDer<'static>>) {
    AUTHORITY.set(authority);
}

/// The authority the system's checks of this test thread trust too, if any.
#[cfg(test)]
pub fn trusted_authority() -> Option<CertificateDer<'static>> {
    AUTHORITY.with_borrow(Clone::clone)
}

/// The cryptography the checks use.
pub(super) fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

/// The system's checks, made once, as on Linux they read and parse every
/// root certificate of the system.
fn system() -> Result<System> {
    static SYSTEM: OnceLock<System> = OnceLock::new();
    #[cfg(test)]
    if let Some(authority) = trusted_authority() {
        let provider = provider();
        let mut roots = RootCertStore::empty();
        roots.add(authority).map_err(|error| failed(&error))?;
        let verifier = rustls::client::WebPkiServerVerifier::builder_with_provider(
            Arc::new(roots),
            Arc::clone(&provider),
        )
        .build()
        .map_err(|error| VaultimeError::Cloud(error.to_string()))?;
        return Ok((provider, verifier));
    }
    if let Some(system) = SYSTEM.get() {
        return Ok(system.clone());
    }
    let provider = provider();
    let verifier = rustls_platform_verifier::Verifier::new(Arc::clone(&provider))
        .map_err(|error| failed(&error))?;
    Ok(SYSTEM
        .get_or_init(|| (provider, Arc::new(verifier) as Arc<dyn ServerCertVerifier>))
        .clone())
}

/// TLS with the system's checks and, if any, the certificate of `pin`, with
/// where it came from, or the authority `anchor` a phone keeps for the
/// server.
pub fn tls_with(
    pin: Option<(String, PinnedBy)>,
    anchor: Option<&Anchor>,
) -> Result<(ClientConfig, Refused)> {
    #[cfg(target_os = "android")]
    if !crate::phone::android::certificate_checks_ready() {
        return Err(VaultimeError::Cloud(
            "the certificate checks of this device did not start, so it reaches no server".into(),
        ));
    }
    let (provider, system) = system()?;
    let refused = Refused {
        pinned: pin
            .as_ref()
            .map(|(_, by)| *by)
            .or(anchor.map(|_| PinnedBy::ThisDevice)),
        ..Refused::default()
    };
    let verifier = Pinned {
        system,
        provider: Arc::clone(&provider),
        pin: pin.map(|(pin, _)| pin),
        anchor: anchor.cloned(),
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
    colons(&Sha256::digest(cert.as_ref()))
}

/// Refuses `cert` once it ran out by `now`, as the system's checks would,
/// and one whose end does not read.
fn in_date(cert: &CertificateDer<'_>, now: UnixTime) -> std::result::Result<(), rustls::Error> {
    match anchor::not_after(cert) {
        Some(until) if now.as_secs() <= until => Ok(()),
        Some(until) => Err(rustls::Error::InvalidCertificate(
            CertificateError::ExpiredContext {
                time: now,
                not_after: UnixTime::since_unix_epoch(Duration::from_secs(until)),
            },
        )),
        None => Err(rustls::Error::InvalidCertificate(
            CertificateError::BadEncoding,
        )),
    }
}

/// The digest `digest` as a fingerprint writes it.
pub fn colons(digest: &[u8]) -> String {
    digest
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

#[derive(Debug)]
struct Pinned {
    system: Arc<dyn ServerCertVerifier>,
    provider: Arc<CryptoProvider>,
    pin: Option<String>,
    anchor: Option<Anchor>,
    refused: Refused,
}

impl Pinned {
    /// Whether `cert` would pass with itself as its only authority: signed
    /// by its own key and valid now. Its name stays aside, as the other
    /// systems refuse the issuer before they look at the name.
    fn vouches_for_itself(&self, cert: &CertificateDer<'_>, now: UnixTime) -> bool {
        let mut roots = RootCertStore::empty();
        let Ok(parsed) = ParsedCertificate::try_from(cert) else {
            return false;
        };
        roots.add(cert.clone()).is_ok()
            && verify_server_cert_signed_by_trust_anchor(
                &parsed,
                &roots,
                &[],
                now,
                self.provider.signature_verification_algorithms.all,
            )
            .is_ok()
    }

    /// Whether the system's checks `checked` refused `cert` only as no
    /// authority vouches for it, as for a server's own certificate. macOS
    /// says so only by a code of its own, which arrives as another refusal.
    fn unknown_issuer(
        &self,
        checked: &std::result::Result<ServerCertVerified, rustls::Error>,
        cert: &CertificateDer<'_>,
        now: UnixTime,
    ) -> bool {
        match checked {
            Err(rustls::Error::InvalidCertificate(CertificateError::UnknownIssuer)) => true,
            Err(rustls::Error::InvalidCertificate(CertificateError::Other(_))) => {
                self.vouches_for_itself(cert, now)
            }
            _ => false,
        }
    }
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let print = fingerprint(end_entity);
        let chain = || {
            iter::once(end_entity)
                .chain(intermediates)
                .map(|cert| cert.clone().into_owned())
                .collect()
        };
        let system = || {
            self.system.verify_server_cert(
                end_entity,
                intermediates,
                server_name,
                ocsp_response,
                now,
            )
        };
        let from_code = self.refused.pinned == Some(PinnedBy::Code);
        // The very certificate the player compared, or the PC that shows
        // the code saw, so no name or issuer needs to vouch for it. The
        // handshake still proves its key. A server's own never runs out,
        // while one a phone kept of a chain it saw may, which then stays
        // refused, so a key that leaked never outlives it.
        if self.pin.as_deref() == Some(print.as_str()) {
            if let Err(error) = in_date(end_entity, now) {
                self.refused.fail(Problem::of(&error));
                return Err(error);
            }
            // A phone keeps a code's certificate only where it needs it.
            let own = !from_code || self.unknown_issuer(&system(), end_entity, now);
            self.refused.saw(print, own, chain());
            return Ok(ServerCertVerified::assertion());
        }
        // While a phone joins, the server it reaches is the one its PC saw.
        if from_code {
            self.refused.refuse(print);
            return Err(rustls::Error::InvalidCertificate(
                CertificateError::ApplicationVerificationFailure,
            ));
        }
        let checked = system();
        if checked.is_ok() {
            self.refused.saw(print, false, chain());
            return checked;
        }
        // Only a certificate no authority vouches for, as a server's own
        // is, may be trusted by its fingerprint or by the authority a phone
        // keeps. An expired or misnamed one of a public server stays
        // refused.
        if !self.unknown_issuer(&checked, end_entity, now) {
            self.refused
                .fail(checked.as_ref().err().and_then(Problem::of));
            return checked;
        }
        // The authority a phone keeps for this server vouches for each
        // certificate it renews for the server's name.
        if let Some(anchor) = &self.anchor {
            match anchor.check(end_entity, intermediates, server_name, now, &self.provider) {
                Ok(verified) => {
                    self.refused.saw(print, true, chain());
                    return Ok(verified);
                }
                // One that ends in it but expired or names another server
                // stays refused, while one of another authority, as one set
                // up anew, asks as a changed certificate does.
                Err(error) if !anchor::another_issuer(&error) => {
                    let problem = if anchor.ran_out(now) {
                        Some(Problem::AuthorityRanOut)
                    } else {
                        Problem::of(&error)
                    };
                    self.refused.fail(problem);
                    return Err(error);
                }
                Err(_) => {}
            }
        }
        self.refused.refuse(print);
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

/// Trusts the certificate with `fingerprint` for the server at `address`,
/// as the player typed it, once they compared it with the one the server
/// shows: for a sign-in to it, which keeps what it trusts, and for the
/// address, which Connect reads.
pub fn trust(address: &str, fingerprint: &str) -> Result<()> {
    let address = checked_base_url(&typed_address(address))?;
    let fingerprint = fingerprint.trim().to_ascii_uppercase();
    let well_formed = fingerprint.len() == Sha256::output_size() * 3 - 1
        && fingerprint
            .split(':')
            .all(|pair| pair.len() == 2 && pair.chars().all(|digit| digit.is_ascii_hexdigit()));
    if !well_formed {
        return Err(VaultimeError::Invalid(
            "That is not a certificate's fingerprint.".into(),
        ));
    }
    crate::cloud::session::retrust(&address, &fingerprint)?;
    secure_storage::store_server_certificate(&address, &fingerprint)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use reqwest::Method;

    use super::*;
    use crate::backup::server;
    use crate::cloud::client::Server;
    use crate::cloud::fake::{
        TestAuthority, TestCertificate, issuer_params, serve_tls, serve_tls_for,
    };
    use crate::cloud::keys::AccountKey;
    use crate::cloud::session::Online;

    fn health() -> (&'static str, String) {
        let body = json!({ "service": "vaultime-api", "signups_open": true, "sign_in": 2 });
        ("200 OK", body.to_string())
    }

    /// The fingerprint the checks of the health check and of a signed in
    /// request refused, or none when both went through.
    fn refused(address: &str) -> [Option<String>; 2] {
        refused_with_pin(address).map(|refused| refused.map(|(fingerprint, _)| fingerprint))
    }

    /// The same with where the certificate trusted instead came from.
    fn refused_with_pin(address: &str) -> [Option<(String, Option<PinnedBy>)>; 2] {
        let refusal = |error: VaultimeError| match error {
            VaultimeError::UntrustedCertificate {
                fingerprint,
                pinned,
            } => Some((fingerprint, pinned)),
            other => panic!("expected the certificate to be refused, got {other:?}"),
        };
        let check = server::check(address).err().and_then(refusal);
        let api = Server::new(address).unwrap();
        let request = api.send::<serde_json::Value>(api.request(Method::GET, "/healthz", None));
        [check, request.err().and_then(refusal)]
    }

    #[test]
    fn own_certificate_vouches_while_valid() {
        // An expired self signed certificate vouches for nothing.
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let pinned = Pinned {
            system: Arc::new(
                rustls_platform_verifier::Verifier::new(Arc::clone(&provider)).unwrap(),
            ),
            provider,
            pin: None,
            anchor: None,
            refused: Refused::default(),
        };
        let now = UnixTime::now();
        let own = rcgen::generate_simple_self_signed(vec!["vaultime".to_owned()]).unwrap();
        assert!(pinned.vouches_for_itself(&CertificateDer::from(own.cert.der().to_vec()), now));

        let mut params = rcgen::CertificateParams::new(vec!["vaultime".to_owned()]).unwrap();
        params.not_before = rcgen::date_time_ymd(2019, 1, 1);
        params.not_after = rcgen::date_time_ymd(2020, 1, 1);
        let expired = params
            .self_signed(&rcgen::KeyPair::generate().unwrap())
            .unwrap();
        assert!(!pinned.vouches_for_itself(&CertificateDer::from(expired.der().to_vec()), now));
    }

    /// The messages of the health check's error and of a request's at
    /// `address`.
    fn messages(address: &str) -> [String; 2] {
        let check = server::check(address).unwrap_err();
        let api = Server::new(address).unwrap();
        let request = api
            .send::<serde_json::Value>(api.request(Method::GET, "/healthz", None))
            .unwrap_err();
        [check, request].map(|error| error.user_message())
    }

    #[test]
    fn says_why_certificate_refused() {
        let authority = TestAuthority::new();
        trust_authority(Some(authority.root()));
        let dated = |from: i32, until: i32| {
            let mut params = rcgen::CertificateParams::new(vec!["127.0.0.1".to_owned()]).unwrap();
            params.not_before = rcgen::date_time_ymd(from, 1, 1);
            params.not_after = rcgen::date_time_ymd(until, 1, 1);
            authority.sign(params)
        };
        for (certificate, says) in [
            (dated(2019, 2020), "has run out. Renew it"),
            (dated(2999, 3000), "is not valid yet"),
            (authority.leaf("localhost"), "names another server"),
        ] {
            // The server answers nothing, as each handshake fails.
            let (address, _) = serve_tls_for(certificate, |_| vec![health()]);
            for message in messages(&address) {
                assert!(message.contains(says), "{message}");
            }
        }
        trust_authority(None);
    }

    #[test]
    fn authority_says_why_refused() {
        // A phone whose own checks know none of these authorities.
        let provider = provider();
        let mut roots = RootCertStore::empty();
        roots.add(TestCertificate::signed().1).unwrap();
        let system: Arc<dyn ServerCertVerifier> =
            rustls::client::WebPkiServerVerifier::builder_with_provider(
                Arc::new(roots),
                Arc::clone(&provider),
            )
            .build()
            .unwrap();
        let message = |authority: &TestAuthority, leaf: &TestCertificate| {
            let pinned = Pinned {
                system: Arc::clone(&system),
                provider: Arc::clone(&provider),
                pin: None,
                anchor: Some(anchor::of_root(&authority.root())),
                refused: Refused {
                    pinned: Some(PinnedBy::ThisDevice),
                    ..Refused::default()
                },
            };
            let (end_entity, intermediates) = leaf.chain().split_first().unwrap();
            let name = ServerName::try_from("127.0.0.1").unwrap();
            pinned
                .verify_server_cert(end_entity, intermediates, &name, &[], UnixTime::now())
                .unwrap_err();
            let error = pinned
                .refused
                .explain(VaultimeError::Offline(String::new()));
            error.user_message()
        };
        let current = TestAuthority::new();
        let misnamed = message(&current, &current.leaf("localhost"));
        assert!(misnamed.contains("names another server"), "{misnamed}");
        let mut root = issuer_params("Test Root");
        root.not_before = rcgen::date_time_ymd(2019, 1, 1);
        root.not_after = rcgen::date_time_ymd(2020, 1, 1);
        let key = rcgen::KeyPair::generate().unwrap();
        let old = TestAuthority::of(root, key, issuer_params("Test Intermediate"));
        let ran_out = message(&old, &old.leaf("127.0.0.1"));
        assert!(ran_out.contains("scan a new code"), "{ran_out}");
    }

    #[test]
    fn pinned_certificate_runs_out() {
        // A server's own certificate never runs out, while the one a phone
        // kept of a chain it saw may.
        let (provider, system) = system().unwrap();
        let check = |cert: CertificateDer<'static>| {
            let pinned = Pinned {
                system: Arc::clone(&system),
                provider: Arc::clone(&provider),
                pin: Some(fingerprint(&cert)),
                anchor: None,
                refused: Refused {
                    pinned: Some(PinnedBy::ThisDevice),
                    ..Refused::default()
                },
            };
            let name = ServerName::try_from("127.0.0.1").unwrap();
            pinned
                .verify_server_cert(&cert, &[], &name, &[], UnixTime::now())
                .map(drop)
                .map_err(|_| {
                    let error = pinned
                        .refused
                        .explain(VaultimeError::Offline(String::new()));
                    error.user_message()
                })
        };
        let own = rcgen::generate_simple_self_signed(vec!["vaultime".to_owned()]).unwrap();
        check(CertificateDer::from(own.cert.der().to_vec())).unwrap();
        let mut params = rcgen::CertificateParams::new(vec!["vaultime".to_owned()]).unwrap();
        params.not_before = rcgen::date_time_ymd(2019, 1, 1);
        params.not_after = rcgen::date_time_ymd(2020, 1, 1);
        let ran_out = params
            .self_signed(&rcgen::KeyPair::generate().unwrap())
            .unwrap();
        let said = check(CertificateDer::from(ran_out.der().to_vec())).unwrap_err();
        assert!(said.contains("has run out. Renew it"), "{said}");
    }

    #[test]
    fn own_server_refused_until_trusted() {
        let (address, fingerprint, served) = serve_tls(vec![health(), health()]);
        let first = Some((fingerprint.clone(), None));
        assert_eq!(refused_with_pin(&address), [first.clone(), first]);
        // Another certificate's fingerprint changes nothing, and the server
        // shows a certificate that changed since.
        let (_, other, _) = serve_tls(Vec::new());
        trust(&address, &other).unwrap();
        let changed = Some((fingerprint.clone(), Some(PinnedBy::ThisDevice)));
        assert_eq!(refused_with_pin(&address), [changed.clone(), changed]);

        trust(&address, &fingerprint.to_ascii_lowercase()).unwrap();
        assert_eq!(refused(&address), [None, None]);
        assert_eq!(served.join().unwrap().len(), 2);
    }

    #[test]
    fn sign_in_keeps_its_certificate() {
        // The sign-in reaches its server by the certificate it trusts,
        // whatever the address trusts since, and one trusted anew while
        // signed in counts for both.
        let (address, fingerprint, served) = serve_tls(vec![health()]);
        crate::cloud::fake::signed_in(&address, "account-1", &AccountKey::new().unwrap());
        let health = |online: &Online| {
            online.call::<serde_json::Value>(Method::GET, "/healthz", None::<&()>)
        };
        let (_, other, _) = serve_tls(Vec::new());
        trust(&address, &other).unwrap();
        assert!(matches!(
            health(&Online::open().unwrap()),
            Err(VaultimeError::UntrustedCertificate {
                pinned: Some(PinnedBy::ThisDevice),
                ..
            })
        ));
        trust(&address, &fingerprint).unwrap();
        assert_eq!(
            secure_storage::load_server_certificate(&address).unwrap(),
            Some(fingerprint)
        );
        secure_storage::clear_server_certificate(&address).unwrap();
        health(&Online::open().unwrap()).unwrap();
        assert_eq!(served.join().unwrap().len(), 1);
    }

    #[test]
    fn unreadable_store_fails() {
        let (address, fingerprint, served) = serve_tls(vec![health()]);
        trust(&address, &fingerprint).unwrap();
        let store_error = |error: VaultimeError| {
            assert!(error.to_string().contains("secure storage"), "{error}");
        };
        secure_storage::fail_next(1, true);
        store_error(server::check(&address).unwrap_err());
        secure_storage::fail_next(1, true);
        store_error(Server::new(&address).err().unwrap());
        server::check(&address).unwrap();
        assert_eq!(served.join().unwrap().len(), 1);
    }

    #[test]
    fn certificate_trusted_only_at_address() {
        // Only at the address that showed it, never under another name.
        let (address, fingerprint, served) = serve_tls(vec![health(), health()]);
        // As the player typed it, without https.
        trust(address.trim_start_matches("https://"), &fingerprint).unwrap();
        let other_name = address.replace("127.0.0.1", "localhost");
        assert_eq!(
            refused(&other_name),
            [Some(fingerprint.clone()), Some(fingerprint.clone())]
        );
        assert_eq!(refused(&address), [None, None]);
        assert_eq!(served.join().unwrap().len(), 2);
    }

    #[test]
    fn bare_code_takes_trusted_certificate() {
        // A QR code that names no certificate takes the one trusted for its address.
        let (address, fingerprint, served) = serve_tls(vec![health(), health()]);
        let check = |pin: Option<&str>| {
            let api = Server::with_pin(&address, pin.map(str::to_owned)).unwrap();
            api.send::<serde_json::Value>(api.request(Method::GET, "/healthz", None))
                .map(|_| ())
        };
        assert!(check(None).is_err());
        trust(&address, &fingerprint).unwrap();
        assert!(check(None).is_ok());
        // The code's own certificate comes first, and a refusal names it as
        // the code's, never as one this device trusted.
        let (_, other, _) = serve_tls(Vec::new());
        assert!(matches!(
            check(Some(&other)),
            Err(VaultimeError::UntrustedCertificate {
                pinned: Some(PinnedBy::Code),
                ..
            })
        ));
        assert!(check(Some(&fingerprint)).is_ok());
        assert_eq!(served.join().unwrap().len(), 2);
    }

    #[test]
    fn background_request_never_asks() {
        let (address, fingerprint, served) = serve_tls(vec![health()]);
        trust(&address, &fingerprint).unwrap();
        // A new run, whose store stays locked to the background, would
        // otherwise go without the certificate and see it refused.
        secure_storage::forget_held();
        secure_storage::lock_quietly(true);
        assert!(matches!(
            secure_storage::quietly(|| Server::new(&address)),
            Err(VaultimeError::Locked(_))
        ));
        // Read once as the player asked, the background finds it.
        let api = Server::new(&address).unwrap();
        let quiet = secure_storage::quietly(|| Server::new(&address)).unwrap();
        assert!(
            quiet
                .send::<serde_json::Value>(quiet.request(Method::GET, "/healthz", None))
                .is_ok()
        );
        drop(api);
        secure_storage::lock_quietly(false);
        assert_eq!(served.join().unwrap().len(), 1);
    }

    #[test]
    #[ignore = "needs a running API with its own certificate, set VAULTIME_E2E_API and VAULTIME_E2E_FINGERPRINT"]
    fn logged_fingerprint_trusts_real_server() {
        let api = std::env::var("VAULTIME_E2E_API").unwrap();
        let logged = std::env::var("VAULTIME_E2E_FINGERPRINT").unwrap();
        assert_eq!(refused(&api), [Some(logged.clone()), Some(logged.clone())]);
        trust(&api, &logged).unwrap();
        assert_eq!(refused(&api), [None, None]);
    }

    #[test]
    fn only_a_fingerprint_is_trusted() {
        let pairs = |pair: &str, count| vec![pair; count].join(":");
        for wrong in [
            String::new(),
            "AB:CD".into(),
            pairs("AB", 33),
            pairs("ZZ", 32),
        ] {
            assert!(
                trust("https://192.168.1.20:8080", &wrong).is_err(),
                "{wrong}"
            );
        }
        assert!(trust("https://192.168.1.20:8080", &pairs("ab", 32)).is_ok());
    }
}
