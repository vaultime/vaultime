// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The authority a server's chain of certificates ends in, which a phone
//! keeps for the one server it joined through a PC that trusts it, so it
//! follows the certificates the authority renews, as one at home may every
//! few hours. The PC finds it among its system's roots once its own checks
//! let the chain through, and hands it to the phone with the account key.
//! The phone keeps it where its own checks refuse the chain and it vouches
//! for the chain the PC saw, and trusts it for that server alone. Only its
//! key and the end of its own certificate go along: a chain names the
//! authority as one of its issuers, and only a signature by the authority's
//! key gets it through. The phone's sign-in record names the key by its
//! pin, and an entry of its own keeps it. The limits a root sets on names
//! stay with the PC, which checks the server's name against them, as the
//! phone takes a chain for that one name alone.
//!
//! A root the list of the system's roots lacks, as it may one a Windows
//! policy or a Mac profile adds, one that ran out and a key past
//! `AUTHORITY_KEY_MAX_BYTES` leave none. The phone's check leaves the key
//! usage of an intermediate aside, as only the authority's key makes one
//! that may sign, and asks for no revocation for an authority its system
//! does not list, as an authority at home publishes no list as a rule.
//! `rsa_8192` keeps a chain of a key of RSA of 8192 bits for the tests, as
//! making one takes seconds.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::NaiveDate;
use reqwest::Url;
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, Der, ServerName, TrustAnchor, UnixTime};
use rustls::{CertificateError, RootCertStore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::constants::AUTHORITY_KEY_MAX_BYTES;

/// Bytes of the pin of an authority's key, a SHA-256 digest, fixed by its
/// format.
pub const PIN_BYTES: usize = 32;

/// An authority as a phone keeps it: the public key info its certificates
/// are signed with, as webpki holds it, and the end of its own certificate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Written", into = "Written")]
pub struct Anchor {
    key: Vec<u8>,
    /// The last second its certificate is valid, since 1970.
    until: u64,
}

/// An authority as a grant and the sign-in record write it, its key in
/// base64url without padding.
#[derive(Serialize, Deserialize)]
struct Written {
    key: String,
    until: u64,
}

impl TryFrom<Written> for Anchor {
    type Error = String;

    fn try_from(written: Written) -> Result<Self, Self::Error> {
        let decode = |text: &str| {
            URL_SAFE_NO_PAD
                .decode(text)
                .map_err(|error| format!("an authority that does not read: {error}"))
        };
        Ok(Self {
            key: decode(&written.key)?,
            until: written.until,
        })
    }
}

impl From<Anchor> for Written {
    fn from(anchor: Anchor) -> Self {
        Self {
            key: URL_SAFE_NO_PAD.encode(&anchor.key),
            until: anchor.until,
        }
    }
}

impl Anchor {
    /// The root certificate `root` as webpki trusts it, with the authority
    /// a phone keeps of it, if it reads as one.
    fn of<'a>(root: &'a CertificateDer<'_>) -> Option<(TrustAnchor<'a>, Self)> {
        let trusted = webpki::anchor_from_trusted_cert(root).ok()?;
        let anchor = Self {
            key: trusted.subject_public_key_info.to_vec(),
            until: not_after(root)?,
        };
        Some((trusted, anchor))
    }

    /// The authority of the public key info `der`, whole as DER writes it,
    /// whose own certificate is valid until `until`, if `der` reads as one
    /// such value and nothing more.
    pub fn of_der(der: &[u8], until: u64) -> Option<Self> {
        let (key, rest) = tagged(der, SEQUENCE)?;
        rest.is_empty().then(|| Self {
            key: key.to_vec(),
            until,
        })
    }

    /// Its public key info whole as DER writes it, as the entry of the
    /// credential store beside a phone's sign-in record keeps it.
    pub fn der(&self) -> Vec<u8> {
        [header(SEQUENCE, self.key.len()), self.key.clone()].concat()
    }

    /// SHA-256 of its whole public key info, which names it in a phone's
    /// sign-in record.
    pub fn pin(&self) -> [u8; PIN_BYTES] {
        Sha256::digest(self.der()).into()
    }

    /// The last second its certificate is valid, since 1970.
    pub fn until(&self) -> u64 {
        self.until
    }

    /// Whether its key is one a phone keeps, as large as one of RSA of
    /// 8192 bits at most, so a PC hands it over.
    pub fn fits(&self) -> bool {
        self.key.len() <= AUTHORITY_KEY_MAX_BYTES
    }

    /// Whether its own certificate ran out by `now`.
    pub fn ran_out(&self, now: UnixTime) -> bool {
        now.as_secs() > self.until
    }

    /// Checks the certificate `end_entity` a server showed with
    /// `intermediates` for `name` at `now`, with this authority as the only
    /// one, as webpki checks a chain with the roots of a system, until its
    /// own certificate runs out. Each issuer the chain names is tried in
    /// turn as the authority's name, as a server may send a copy of the
    /// root that another authority signed along, and a chain that reaches
    /// its key but breaks a rule is refused for that rule, never as one of
    /// another issuer. Like webpki it leaves the key usage of an
    /// intermediate aside, as only the authority's key makes one that may
    /// sign, and like Android's checks for an authority their system does
    /// not list it asks for no revocation.
    pub fn check(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        now: UnixTime,
        provider: &Arc<CryptoProvider>,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if self.ran_out(now) {
            return Err(CertificateError::ExpiredContext {
                time: now,
                not_after: UnixTime::since_unix_epoch(Duration::from_secs(self.until)),
            }
            .into());
        }
        let mut refused: Option<rustls::Error> = None;
        for subject in issuers(end_entity, intermediates) {
            let anchor = TrustAnchor {
                subject: Der::from(subject),
                subject_public_key_info: Der::from(self.key.clone()),
                name_constraints: None,
            };
            match verify(anchor, end_entity, intermediates, name, now, provider) {
                Ok(verified) => return Ok(verified),
                // A refusal for a rule the chain breaks says more than one
                // as a chain of another authority.
                Err(error) => {
                    let says_more =
                        |kept: &rustls::Error| another_issuer(kept) && !another_issuer(&error);
                    if refused.as_ref().is_none_or(says_more) {
                        refused = Some(error);
                    }
                }
            }
        }
        Err(refused.unwrap_or_else(|| CertificateError::UnknownIssuer.into()))
    }

    /// Whether it vouches now for `chain`, the certificates the server at
    /// `address` showed, its own first.
    pub fn vouches(&self, address: &str, chain: &[CertificateDer<'_>]) -> bool {
        let (Some(name), Some((end_entity, intermediates))) =
            (server_name(address), chain.split_first())
        else {
            return false;
        };
        let provider = super::certificate::provider();
        self.check(end_entity, intermediates, &name, UnixTime::now(), &provider)
            .is_ok()
    }
}

/// Whether `error` refused a chain as one that does not end in the
/// authority, as one of an authority set up anew, which asks as a changed
/// certificate does, unlike one that ends there but expired or names
/// another server.
pub fn another_issuer(error: &rustls::Error) -> bool {
    matches!(
        error,
        rustls::Error::InvalidCertificate(
            CertificateError::UnknownIssuer
                | CertificateError::BadSignature
                | CertificateError::UnsupportedSignatureAlgorithmContext { .. }
                | CertificateError::UnsupportedSignatureAlgorithmForPublicKeyContext { .. }
        )
    )
}

/// Each issuer the certificates of a chain name, the server's own first,
/// which the authority the chain ends in may go by: the issuer of its last
/// certificate, or of one before it where the server sends a copy of the
/// root that another authority signed along.
fn issuers(end_entity: &CertificateDer<'_>, intermediates: &[CertificateDer<'_>]) -> Vec<Vec<u8>> {
    let mut issuers: Vec<Vec<u8>> = Vec::new();
    for cert in std::iter::once(end_entity).chain(intermediates) {
        let Ok(cert) = webpki::EndEntityCert::try_from(cert) else {
            continue;
        };
        if !issuers.iter().any(|known| known == cert.issuer()) {
            issuers.push(cert.issuer().to_vec());
        }
    }
    issuers
}

/// Checks the certificate `end_entity` a server showed with `intermediates`
/// for `name` at `now` with `anchor` as the only authority, as webpki checks
/// a chain with the roots of a system.
fn verify(
    anchor: TrustAnchor<'static>,
    end_entity: &CertificateDer<'_>,
    intermediates: &[CertificateDer<'_>],
    name: &ServerName<'_>,
    now: UnixTime,
    provider: &Arc<CryptoProvider>,
) -> Result<ServerCertVerified, rustls::Error> {
    let roots = RootCertStore {
        roots: vec![anchor],
    };
    WebPkiServerVerifier::builder_with_provider(Arc::new(roots), Arc::clone(provider))
        .build()
        .map_err(|error| rustls::Error::General(error.to_string()))?
        .verify_server_cert(end_entity, intermediates, name, &[], now)
}

/// The name the checks hold the certificate of the server at `address` to,
/// as a connection there names it.
fn server_name(address: &str) -> Option<ServerName<'static>> {
    let url = Url::parse(address).ok()?;
    let host = url.host_str()?;
    let host = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    ServerName::try_from(host.to_owned()).ok()
}

/// The authority among the roots of this PC's system that vouches for
/// `chain`, the certificates the server at `address` showed, its own first,
/// once the checks of this PC let them through. Each root is tried alone,
/// with the limits it sets on names, and one that ran out or whose key is
/// larger than a phone keeps stays out. None where no root does, as
/// for a server's own certificate, or where the list of the system's roots
/// lacks it, as it may one a Windows policy or a Mac profile adds.
pub fn find(address: &str, chain: &[CertificateDer<'_>]) -> Option<Anchor> {
    among(address, chain, &system_roots(), UnixTime::now())
}

fn among(
    address: &str,
    chain: &[CertificateDer<'_>],
    roots: &[CertificateDer<'_>],
    now: UnixTime,
) -> Option<Anchor> {
    let name = server_name(address)?;
    let (end_entity, intermediates) = chain.split_first()?;
    let named = issuers(end_entity, intermediates);
    let provider = super::certificate::provider();
    roots
        .iter()
        .filter_map(Anchor::of)
        .find_map(|(trusted, anchor)| {
            let usable = named.iter().any(|subject| **subject == *trusted.subject)
                && anchor.fits()
                && !anchor.ran_out(now);
            let vouches = usable
                && verify(
                    trusted.to_owned(),
                    end_entity,
                    intermediates,
                    &name,
                    now,
                    &provider,
                )
                .is_ok();
            vouches.then_some(anchor)
        })
}

/// The roots this PC's system trusts.
#[cfg(all(desktop, not(test)))]
fn system_roots() -> Vec<CertificateDer<'static>> {
    let found = rustls_native_certs::load_native_certs();
    for error in &found.errors {
        log::warn!("a root certificate of the system did not read: {error}");
    }
    found.certs
}

/// A phone opens no link, so it finds no authority.
#[cfg(all(not(desktop), not(test)))]
fn system_roots() -> Vec<CertificateDer<'static>> {
    Vec::new()
}

/// The authority the system's checks of this test thread trust, as a home
/// authority a player put in the system's store, and no root of this PC.
#[cfg(test)]
fn system_roots() -> Vec<CertificateDer<'static>> {
    super::certificate::trusted_authority()
        .into_iter()
        .collect()
}

/// Tag of a DER sequence, fixed by its format.
const SEQUENCE: u8 = 0x30;
/// Tag of a DER integer, fixed by its format.
const INTEGER: u8 = 0x02;
/// Tag of a certificate's version, fixed by RFC 5280.
const VERSION: u8 = 0xA0;
/// Tag of a DER time with a year of two digits, fixed by its format.
const UTC_TIME: u8 = 0x17;
/// Tag of a DER time with a year of four digits, fixed by its format.
const GENERALIZED_TIME: u8 = 0x18;
/// The bit of a DER length that says how many bytes of length follow.
const LONG_LENGTH: u8 = 0x80;

/// The last second the certificate `der` is valid, since 1970, as its
/// validity names it, if it reads as RFC 5280 writes one.
pub(super) fn not_after(der: &[u8]) -> Option<u64> {
    let (certificate, _) = tagged(der, SEQUENCE)?;
    let (signed, _) = tagged(certificate, SEQUENCE)?;
    // The version may be left out.
    let rest = tagged(signed, VERSION).map_or(signed, |(_, rest)| rest);
    let (_, rest) = tagged(rest, INTEGER)?;
    // The algorithm it is signed with and its issuer.
    let (_, rest) = tagged(rest, SEQUENCE)?;
    let (_, rest) = tagged(rest, SEQUENCE)?;
    let (validity, _) = tagged(rest, SEQUENCE)?;
    let (_, _, rest) = value(validity)?;
    let (tag, end, _) = value(rest)?;
    seconds(tag, end)
}

/// The DER value `input` starts with: its tag, its contents and what
/// follows it.
fn value(input: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let [tag, length, rest @ ..] = input else {
        return None;
    };
    let (length, rest) = if length & LONG_LENGTH == 0 {
        (usize::from(*length), rest)
    } else {
        let count = usize::from(length & !LONG_LENGTH);
        if count == 0 || count > size_of::<usize>() || rest.len() < count {
            return None;
        }
        let (bytes, rest) = rest.split_at(count);
        let length = bytes
            .iter()
            .fold(0, |length, byte| (length << 8) | usize::from(*byte));
        (length, rest)
    };
    let contents = rest.get(..length)?;
    Some((*tag, contents, &rest[length..]))
}

/// The contents of the DER value `input` starts with, if it has `tag`, and
/// what follows it.
fn tagged(input: &[u8], tag: u8) -> Option<(&[u8], &[u8])> {
    let (found, contents, rest) = value(input)?;
    (found == tag).then_some((contents, rest))
}

/// The tag and the length DER writes before contents of `length` bytes:
/// the length in one byte below `LONG_LENGTH`, else its bytes after one
/// that counts them.
fn header(tag: u8, length: usize) -> Vec<u8> {
    let bytes = length.to_be_bytes();
    let significant = &bytes[bytes.iter().take_while(|byte| **byte == 0).count()..];
    match significant {
        [] => vec![tag, 0],
        [short] if *short < LONG_LENGTH => vec![tag, *short],
        long => {
            let count = u8::try_from(long.len()).expect("the bytes of a usize");
            [&[tag, LONG_LENGTH | count], long].concat()
        }
    }
}

/// Seconds since 1970 of `time`, a DER time of `tag` as RFC 5280 writes it
/// in a certificate: in UTC and to the second.
fn seconds(tag: u8, time: &[u8]) -> Option<u64> {
    let digits = std::str::from_utf8(time.strip_suffix(b"Z")?).ok()?;
    if !digits.bytes().all(|digit| digit.is_ascii_digit()) {
        return None;
    }
    let number =
        |at: usize, length: usize| -> Option<u32> { digits.get(at..at + length)?.parse().ok() };
    let (year, rest) = match (tag, digits.len()) {
        // A year of two digits from 50 on is of the 1900s, as RFC 5280 says.
        (UTC_TIME, 12) => {
            let year = number(0, 2)?;
            (if year >= 50 { 1900 + year } else { 2000 + year }, 2)
        }
        (GENERALIZED_TIME, 14) => (number(0, 4)?, 4),
        _ => return None,
    };
    let field = |at: usize| number(rest + at, 2);
    let moment = NaiveDate::from_ymd_opt(i32::try_from(year).ok()?, field(0)?, field(2)?)?
        .and_hms_opt(field(4)?, field(6)?, field(8)?)?;
    u64::try_from(moment.and_utc().timestamp()).ok()
}

/// The authority of the root certificate `root`.
#[cfg(test)]
pub fn of_root(root: &CertificateDer<'_>) -> Anchor {
    Anchor::of(root).unwrap().1
}

/// An authority as large as a phone keeps.
#[cfg(test)]
pub fn largest() -> Anchor {
    // The end of 9999, the latest a certificate's validity names.
    let latest = NaiveDate::from_ymd_opt(9999, 12, 31)
        .and_then(|day| day.and_hms_opt(23, 59, 59))
        .unwrap();
    Anchor {
        key: vec![0xA5; AUTHORITY_KEY_MAX_BYTES],
        until: u64::try_from(latest.and_utc().timestamp()).unwrap(),
    }
}

/// An authority whose root has a key of RSA of 8192 bits, the largest the
/// checks take, with its intermediate of P-256 and a certificate for
/// 127.0.0.1, all valid until the end of 9999: the root, and the chain a
/// server shows. They are kept as made once, as making such a key takes
/// seconds.
#[cfg(test)]
pub fn rsa_8192() -> (CertificateDer<'static>, Vec<CertificateDer<'static>>) {
    let der = |bytes: &'static [u8]| CertificateDer::from(bytes);
    (
        der(include_bytes!("testdata/rsa-8192-root.der")),
        vec![
            der(include_bytes!("testdata/rsa-8192-leaf.der")),
            der(include_bytes!("testdata/rsa-8192-intermediate.der")),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::fake::{TestAuthority, TestCertificate, issuer_params};

    const ADDRESS: &str = "https://127.0.0.1:8443";

    fn found(
        chain: &[CertificateDer<'static>],
        roots: &[CertificateDer<'static>],
    ) -> Option<Anchor> {
        among(ADDRESS, chain, roots, UnixTime::now())
    }

    #[test]
    fn finds_root_through_intermediate() {
        let authority = TestAuthority::new();
        let other = TestAuthority::new();
        let leaf = authority.leaf("127.0.0.1");
        assert_eq!(
            found(leaf.chain(), &[other.root(), authority.root()]),
            Some(of_root(&authority.root()))
        );
        // Also where the server sends a copy of the root that another
        // authority signed along.
        let crossed = leaf.sent_with(authority.root_signed_by(&elsewhere()));
        assert_eq!(
            found(crossed.chain(), &[authority.root()]),
            Some(of_root(&authority.root()))
        );
    }

    #[test]
    fn finds_no_root_elsewhere() {
        let authority = TestAuthority::new();
        let roots = [authority.root()];
        // A server's own certificate, a root this PC lacks, and a
        // certificate for another name.
        assert_eq!(found(TestCertificate::own().chain(), &roots), None);
        let unknown = TestAuthority::new().leaf("127.0.0.1");
        assert_eq!(found(unknown.chain(), &roots), None);
        assert_eq!(found(authority.leaf("localhost").chain(), &roots), None);
    }

    #[test]
    fn root_found_only_if_fits() {
        // Keys of P-384, of RSA of 2048 bits and of 8192, the largest.
        let p384 = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P384_SHA384).unwrap();
        let rsa =
            rcgen::KeyPair::generate_rsa_for(&rcgen::PKCS_RSA_SHA256, rcgen::RsaKeySize::_2048)
                .unwrap();
        for key in [p384, rsa] {
            let authority = TestAuthority::with_key(key);
            let anchor = of_root(&authority.root());
            assert!(anchor.fits());
            assert_eq!(
                found(authority.leaf("127.0.0.1").chain(), &[authority.root()]),
                Some(anchor)
            );
        }
        let (root, chain) = rsa_8192();
        let anchor = of_root(&root);
        // Its exponent, 65537, takes two bytes fewer than the largest.
        assert_eq!(anchor.key.len(), AUTHORITY_KEY_MAX_BYTES - 2);
        assert_eq!(found(&chain, &[root]), Some(anchor));
        // Only a key past the largest stays out.
        let past = Anchor {
            key: vec![0xA5; AUTHORITY_KEY_MAX_BYTES + 1],
            ..largest()
        };
        assert!(largest().fits());
        assert!(!past.fits());
    }

    #[test]
    fn key_info_written_whole() {
        use rcgen::PublicKeyData;

        // A length in one byte, as of P-256, and in more, as of RSA.
        let p256 = rcgen::KeyPair::generate().unwrap();
        let rsa =
            rcgen::KeyPair::generate_rsa_for(&rcgen::PKCS_RSA_SHA256, rcgen::RsaKeySize::_2048)
                .unwrap();
        for key in [p256, rsa] {
            let whole = key.subject_public_key_info();
            let anchor = of_root(&TestAuthority::with_key(key).root());
            assert_eq!(anchor.der(), whole);
            assert_eq!(
                anchor.pin(),
                <[u8; PIN_BYTES]>::from(Sha256::digest(&whole))
            );
            assert_eq!(Anchor::of_der(&whole, anchor.until), Some(anchor));
            // Cut short, or with more after it.
            assert_eq!(Anchor::of_der(&whole[..whole.len() - 1], 0), None);
            assert_eq!(Anchor::of_der(&[whole.as_slice(), &[0]].concat(), 0), None);
        }
        for length in [0, 1, 127, 128, 255, 256, AUTHORITY_KEY_MAX_BYTES] {
            let written = [header(SEQUENCE, length), vec![0; length]].concat();
            assert_eq!(
                tagged(&written, SEQUENCE),
                Some((&written[written.len() - length..], &[][..]))
            );
        }
    }

    #[test]
    fn checks_chain_by_authority() {
        let authority = TestAuthority::new();
        let anchor = of_root(&authority.root());
        let name = server_name(ADDRESS).unwrap();
        let provider = super::super::certificate::provider();
        let check = |leaf: &TestCertificate| {
            let (end_entity, intermediates) = leaf.chain().split_first().unwrap();
            anchor.check(end_entity, intermediates, &name, UnixTime::now(), &provider)
        };
        // Each certificate it renews, with a key of its own.
        check(&authority.leaf("127.0.0.1")).unwrap();
        check(&authority.leaf("127.0.0.1")).unwrap();
        // One of an authority set up anew under the same names, and a
        // server's own, ask as a changed certificate does.
        for other in [
            TestAuthority::new().leaf("127.0.0.1"),
            TestCertificate::own(),
        ] {
            let error = check(&other).unwrap_err();
            assert!(another_issuer(&error), "{error:?}");
        }
        // One for another name, and one that expired, stay refused.
        let mut expired = rcgen::CertificateParams::new(vec!["127.0.0.1".to_owned()]).unwrap();
        expired.not_before = rcgen::date_time_ymd(2019, 1, 1);
        expired.not_after = rcgen::date_time_ymd(2020, 1, 1);
        for wrong in [authority.leaf("localhost"), authority.sign(expired)] {
            let error = check(&wrong).unwrap_err();
            assert!(!another_issuer(&error), "{error:?}");
        }
    }

    /// An authority whose intermediate has `intermediate`.
    fn below(intermediate: rcgen::CertificateParams) -> TestAuthority {
        TestAuthority::of(
            issuer_params("Test Root"),
            rcgen::KeyPair::generate().unwrap(),
            intermediate,
        )
    }

    #[test]
    fn broken_rule_not_another_issuer() {
        // A chain that reaches the authority past an intermediate that
        // allows no other below it, or only addresses of 10.0.0.0/8.
        let mut short = issuer_params("Test Intermediate");
        short.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Constrained(0));
        let short = below(short);
        let too_deep = short.sign_below(
            issuer_params("Test Below"),
            rcgen::CertificateParams::new(vec!["127.0.0.1".to_owned()]).unwrap(),
        );
        let mut narrow = issuer_params("Test Intermediate");
        narrow.name_constraints = Some(rcgen::NameConstraints {
            permitted_subtrees: vec![rcgen::GeneralSubtree::IpAddress(
                rcgen::CidrSubnet::from_v4_prefix([10, 0, 0, 0], 8),
            )],
            excluded_subtrees: Vec::new(),
        });
        let narrow = below(narrow);
        let outside = narrow.leaf("127.0.0.1");
        for (authority, leaf) in [(&short, &too_deep), (&narrow, &outside)] {
            let error = checked(authority, leaf).unwrap_err();
            assert!(!another_issuer(&error), "{error:?}");
        }
        // The authority still vouches for a chain within those addresses.
        let anchor = of_root(&narrow.root());
        assert!(anchor.vouches("https://10.1.2.3:8443", narrow.leaf("10.1.2.3").chain()));
    }

    #[test]
    fn largest_takes_whole_room() {
        assert_eq!(largest().key.len(), AUTHORITY_KEY_MAX_BYTES);
        let written = serde_json::to_string(&largest()).unwrap();
        assert_eq!(serde_json::from_str::<Anchor>(&written).unwrap(), largest());
    }

    /// An authority of other names.
    fn elsewhere() -> TestAuthority {
        TestAuthority::of(
            issuer_params("Other Root"),
            rcgen::KeyPair::generate().unwrap(),
            issuer_params("Other Intermediate"),
        )
    }

    /// How the authority of `authority` checks `leaf` for this test's
    /// address now.
    fn checked(
        authority: &TestAuthority,
        leaf: &TestCertificate,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let (end_entity, intermediates) = leaf.chain().split_first().unwrap();
        of_root(&authority.root()).check(
            end_entity,
            intermediates,
            &server_name(ADDRESS).unwrap(),
            UnixTime::now(),
            &super::super::certificate::provider(),
        )
    }

    #[test]
    fn checks_past_crossed_root() {
        let authority = TestAuthority::new();
        checked(&authority, &authority.leaf("127.0.0.1")).unwrap();
        let crossed = authority
            .leaf("127.0.0.1")
            .sent_with(authority.root_signed_by(&elsewhere()));
        checked(&authority, &crossed).unwrap();
        // One of another authority under the same names stays out.
        checked(&authority, &TestAuthority::new().leaf("127.0.0.1")).unwrap_err();
    }

    #[test]
    fn name_constraints_stay_on_pc() {
        // A root of P-384 that vouches for addresses of 10.0.0.0/8 alone,
        // which fits as its key does.
        let mut root = issuer_params("Test Root");
        root.name_constraints = Some(rcgen::NameConstraints {
            permitted_subtrees: vec![rcgen::GeneralSubtree::IpAddress(
                rcgen::CidrSubnet::from_v4_prefix([10, 0, 0, 0], 8),
            )],
            excluded_subtrees: Vec::new(),
        });
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P384_SHA384).unwrap();
        let authority = TestAuthority::of(root, key, issuer_params("Test Intermediate"));
        let roots = [authority.root()];
        let inside = authority.leaf("10.1.2.3");
        assert_eq!(
            among(
                "https://10.1.2.3:8443",
                inside.chain(),
                &roots,
                UnixTime::now()
            ),
            Some(of_root(&authority.root()))
        );
        assert_eq!(found(authority.leaf("127.0.0.1").chain(), &roots), None);
    }

    #[test]
    fn root_that_ran_out_refused() {
        let mut root = issuer_params("Test Root");
        root.not_before = rcgen::date_time_ymd(2019, 1, 1);
        root.not_after = rcgen::date_time_ymd(2020, 1, 1);
        let key = rcgen::KeyPair::generate().unwrap();
        let authority = TestAuthority::of(root, key, issuer_params("Test Intermediate"));
        let leaf = authority.leaf("127.0.0.1");
        assert_eq!(found(leaf.chain(), &[authority.root()]), None);
        let error = checked(&authority, &leaf).unwrap_err();
        assert!(
            matches!(
                error,
                rustls::Error::InvalidCertificate(CertificateError::ExpiredContext { .. })
            ),
            "{error:?}"
        );
    }

    #[test]
    fn reads_end_of_root() {
        // A year of two digits until 2049, of four from 2050 on.
        for (year, month, day) in [(1999, 12, 31), (2049, 12, 31), (2050, 1, 1), (9999, 12, 31)] {
            let mut params = issuer_params("Test Root");
            params.not_after = rcgen::date_time_ymd(year, month, day);
            let key = rcgen::KeyPair::generate().unwrap();
            let root = rcgen::CertifiedIssuer::self_signed(params, key).unwrap();
            let end = NaiveDate::from_ymd_opt(year, month.into(), day.into())
                .and_then(|day| day.and_hms_opt(0, 0, 0))
                .unwrap();
            assert_eq!(
                not_after(root.der()),
                Some(u64::try_from(end.and_utc().timestamp()).unwrap())
            );
        }
        // Cut short, or with a length past its end.
        let root = TestAuthority::new().root();
        assert_eq!(not_after(&root[..root.len() / 2]), None);
        assert_eq!(not_after(&[SEQUENCE, 0x84, 0xFF, 0xFF, 0xFF, 0xFF]), None);
        assert_eq!(seconds(UTC_TIME, b"491231235959"), None);
        assert_eq!(seconds(GENERALIZED_TIME, b"491231235959Z"), None);
        assert_eq!(seconds(UTC_TIME, b"4912312359+9Z"), None);
    }
}
