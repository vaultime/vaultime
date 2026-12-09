// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! The codes a host shows to pair: a QR code for a phone's camera, with the
//! host's addresses, its key and a one-time secret, and a code to type, for
//! a PC or a phone without a camera, whose 130 bits stand in for the key
//! and the secret.

use std::collections::HashMap;
use std::net::SocketAddr;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hkdf::Hkdf;
use reqwest::Url;
use sha2::Sha256;

use super::wire::{KEY_BYTES, Key};
use crate::constants::{PAIRING_CODE_ADDRESSES, PAIRING_CODE_GROUP_CHARS, PAIRING_TYPED_SYMBOLS};
use crate::error::{Result, VaultimeError};

/// The start of a pairing's QR code, with the version of the exchange.
const SCHEME: &str = "vaultime-pair";
const VERSION: &str = "1";
/// Crockford's base32, which leaves out letters that look like digits.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const SYMBOL_BITS: u32 = 5;
const TYPED_INFO: &[u8] = b"vaultime pair typed v1";

/// What a pairing's QR code holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanCode {
    /// The host's addresses at home with its port.
    pub addresses: Vec<SocketAddr>,
    /// The host's static key.
    pub host: Key,
    /// The one-time secret only the camera carries.
    pub secret: Key,
}

impl ScanCode {
    /// The text of the QR code.
    pub fn text(&self) -> String {
        let mut url = Url::parse(&format!("{SCHEME}:{VERSION}")).expect("a fixed address");
        url.query_pairs_mut()
            .append_pair(
                "a",
                &self
                    .addresses
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(","),
            )
            .append_pair("k", &URL_SAFE_NO_PAD.encode(self.host))
            .append_pair("x", &URL_SAFE_NO_PAD.encode(self.secret));
        url.into()
    }

    /// The code a camera read, or none for any other text.
    pub fn parse(text: &str) -> Option<Self> {
        let url = Url::parse(text.trim()).ok()?;
        if url.scheme() != SCHEME || url.path() != VERSION {
            return None;
        }
        let pairs: HashMap<String, String> = url.query_pairs().into_owned().collect();
        let addresses: Vec<SocketAddr> = pairs
            .get("a")?
            .split(',')
            .map(str::parse)
            .collect::<std::result::Result<_, _>>()
            .ok()?;
        if addresses.is_empty()
            || addresses.len() > PAIRING_CODE_ADDRESSES
            || !addresses.iter().all(at_home)
        {
            return None;
        }
        Some(Self {
            addresses,
            host: key_of(pairs.get("k")?)?,
            secret: key_of(pairs.get("x")?)?,
        })
    }
}

fn key_of(text: &str) -> Option<Key> {
    URL_SAFE_NO_PAD.decode(text).ok()?.try_into().ok()
}

/// A code to type: its symbols, without the check character.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypedCode(String);

impl TypedCode {
    /// A new code from fresh random bits.
    pub fn new() -> Result<Self> {
        let mut bytes = [0; PAIRING_TYPED_SYMBOLS];
        getrandom::fill(&mut bytes).map_err(|error| {
            VaultimeError::Invalid(format!("no randomness for a code: {error}"))
        })?;
        Ok(Self(
            bytes
                .iter()
                .map(|byte| char::from(ALPHABET[usize::from(byte >> (u8::BITS - SYMBOL_BITS))]))
                .collect(),
        ))
    }

    /// The code as the player typed it, in any case, with spaces or dashes,
    /// and with O, I and L read as the digits they look like. None when it
    /// has the wrong length or its check character does not match.
    pub fn parse(typed: &str) -> Option<Self> {
        let mut symbols = String::new();
        for typed in typed.chars().filter(|typed| !matches!(typed, ' ' | '-')) {
            let symbol = match typed.to_ascii_uppercase() {
                'O' => '0',
                'I' | 'L' => '1',
                symbol => symbol,
            };
            if !ALPHABET.contains(&u8::try_from(symbol).ok()?) {
                return None;
            }
            symbols.push(symbol);
        }
        let check = symbols.pop()?;
        (symbols.len() == PAIRING_TYPED_SYMBOLS && check == check_of(&symbols))
            .then_some(Self(symbols))
    }

    /// The code with its check character, in groups, as the page shows it.
    pub fn shown(&self) -> String {
        let mut whole = self.0.clone();
        whole.push(check_of(&self.0));
        whole
            .as_bytes()
            .chunks(PAIRING_CODE_GROUP_CHARS)
            .map(|group| String::from_utf8_lossy(group).into_owned())
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// A secret both sides take from the code for `info` alone, as the sync
    /// folder's handshake does.
    pub fn derive(&self, info: &[u8]) -> Key {
        let mut secret = [0; KEY_BYTES];
        Hkdf::<Sha256>::new(None, self.0.as_bytes())
            .expand(info, &mut secret)
            .expect("32 bytes is a valid length");
        secret
    }

    /// The secret both sides take from the code for the handshake.
    pub fn psk(&self) -> Key {
        let mut psk = [0; KEY_BYTES];
        Hkdf::<Sha256>::new(None, self.0.as_bytes())
            .expand(TYPED_INFO, &mut psk)
            .expect("32 bytes is a valid length");
        psk
    }
}

/// The polynomial x^5 + x^2 + 1, whose root generates every nonzero symbol
/// of GF(32), so 31 places in a row each weigh a symbol differently.
const FIELD_POLYNOMIAL: u8 = 0b10_0101;
/// The places a check tells apart, as the root repeats after that many.
const FIELD_ORDER: usize = 31;
// The symbols and the check character all weigh differently.
const _: () = assert!(PAIRING_TYPED_SYMBOLS < FIELD_ORDER);

/// The product of two symbols in GF(32).
fn field_product(mut left: u8, mut right: u8) -> u8 {
    let mut product = 0;
    while right != 0 {
        if right & 1 != 0 {
            product ^= left;
        }
        right >>= 1;
        left <<= 1;
        if left & (1 << SYMBOL_BITS) != 0 {
            left ^= FIELD_POLYNOMIAL;
        }
    }
    product
}

/// The root of the field to the power `place`.
fn root_power(place: usize) -> u8 {
    (0..place % FIELD_ORDER).fold(1, |power, _| field_product(power, 2))
}

/// The check character of `symbols`: the one that makes the sum of every
/// symbol weighed by the root to the power of its place zero, the check
/// last. A wrong symbol anywhere or two symbols that swapped places always
/// change that sum, so every such typo fails before any dial.
fn check_of(symbols: &str) -> char {
    let sum = symbols
        .bytes()
        .enumerate()
        .filter_map(|(place, symbol)| {
            let value = ALPHABET.iter().position(|known| *known == symbol)?;
            Some(field_product(root_power(place), value as u8))
        })
        .fold(0, |sum, weighed| sum ^ weighed);
    // The check weighs the root to the power of its place, whose inverse is
    // the power that completes the order.
    let inverse = root_power(FIELD_ORDER - symbols.len() % FIELD_ORDER);
    char::from(ALPHABET[usize::from(field_product(inverse, sum))])
}

/// The pairing code in a camera frame of grey bytes, `width` a row, as its
/// text, none while the frame shows no code.
pub fn read_frame(width: usize, luma: &[u8]) -> Result<Option<String>> {
    let texts = crate::cloud::link::texts_in_frame(width, luma)?;
    if let Some(text) = texts.iter().find(|text| ScanCode::parse(text).is_some()) {
        return Ok(Some(text.clone()));
    }
    if texts
        .iter()
        .any(|text| crate::cloud::link::is_link_code(text))
    {
        return Err(VaultimeError::Invalid(
            "That code adds a phone to a cloud account. Scan it on the Cloud page, which shows once Use cloud backup is on under Settings, Cloud backup.".into(),
        ));
    }
    if texts.is_empty() {
        Ok(None)
    } else {
        Err(VaultimeError::Invalid(
            "That is no code of Vaultime.".into(),
        ))
    }
}

/// The address a player typed for a host, with its port.
pub fn typed_address(typed: &str) -> Option<SocketAddr> {
    typed.trim().parse().ok().filter(at_home)
}

/// Whether `address` is a private one, as a host shows only those, so a
/// code never sends a device to one anywhere else.
fn at_home(address: &SocketAddr) -> bool {
    match address.ip() {
        std::net::IpAddr::V4(address) => address.is_private(),
        std::net::IpAddr::V6(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_sends_a_device_only_to_an_address_at_home() {
        let code = |address: &str| ScanCode {
            addresses: vec![address.parse().unwrap()],
            host: [7; KEY_BYTES],
            secret: [9; KEY_BYTES],
        };
        assert!(ScanCode::parse(&code("172.20.1.4:45123").text()).is_some());
        for away in ["203.0.113.7:45123", "127.0.0.1:45123", "[fd00::1]:45123"] {
            assert!(ScanCode::parse(&code(away).text()).is_none(), "{away}");
            assert!(typed_address(away).is_none(), "{away}");
        }
        assert!(typed_address(" 192.168.1.20:41234 ").is_some());
    }

    #[test]
    fn a_scan_code_reads_back_and_other_codes_do_not() {
        let code = ScanCode {
            addresses: vec![
                "192.168.1.20:45123".parse().unwrap(),
                "10.0.0.5:45123".parse().unwrap(),
            ],
            host: [7; KEY_BYTES],
            secret: [9; KEY_BYTES],
        };
        let text = code.text();
        assert!(text.starts_with("vaultime-pair:1?a=192.168.1.20%3A45123%2C10.0.0.5%3A45123&k="));
        assert_eq!(ScanCode::parse(&text), Some(code.clone()));
        assert_eq!(ScanCode::parse(&format!(" {text}\n")), Some(code));
        let five = "vaultime-pair:1?a=10.0.0.1:1,10.0.0.2:1,10.0.0.3:1,10.0.0.4:1,10.0.0.5:1";
        for other in [
            "vaultime-link:1?s=https://example.org",
            "vaultime-pair:2?a=10.0.0.1:1&k=AA&x=AA",
            "vaultime-pair:1?a=&k=AA&x=AA",
            "vaultime-pair:1?a=nas:1&k=AA&x=AA",
            &format!(
                "{five}&k={k}&x={k}",
                k = URL_SAFE_NO_PAD.encode([1; KEY_BYTES])
            ),
            "https://vaultime.org",
        ] {
            assert_eq!(ScanCode::parse(other), None, "{other}");
        }
    }

    #[test]
    fn a_typed_code_reads_back_as_people_type_it() {
        let code = TypedCode::new().unwrap();
        let shown = code.shown();
        assert_eq!(shown.replace(' ', "").len(), PAIRING_TYPED_SYMBOLS + 1);
        assert_eq!(TypedCode::parse(&shown), Some(code.clone()));
        assert_eq!(
            TypedCode::parse(&shown.to_lowercase().replace(' ', "-")),
            Some(code.clone())
        );
        let looks_alike = shown.replace('0', "o").replace('1', "l");
        assert_eq!(TypedCode::parse(&looks_alike), Some(code.clone()));
        assert_eq!(TypedCode::parse(&shown).unwrap().psk(), code.psk());
        assert_ne!(code.psk(), TypedCode::new().unwrap().psk());
    }

    #[test]
    fn a_typo_in_a_typed_code_fails_before_any_dial() {
        for code in [
            TypedCode("0123456789ABCDEFGHJKMNPQRS".into()),
            TypedCode::new().unwrap(),
        ] {
            let shown = code.shown();
            assert_eq!(TypedCode::parse(&shown), Some(code));
            let whole: Vec<char> = shown.replace(' ', "").chars().collect();
            let parses = |chars: &[char]| TypedCode::parse(&chars.iter().collect::<String>());
            // Every other symbol at every place, the check character too.
            for place in 0..whole.len() {
                for symbol in ALPHABET.iter().map(|symbol| char::from(*symbol)) {
                    let mut chars = whole.clone();
                    chars[place] = symbol;
                    assert_eq!(
                        parses(&chars).is_some(),
                        symbol == whole[place],
                        "{symbol} at {place} in {shown}"
                    );
                }
            }
            // Two different symbols that swapped places, wherever they are.
            for first in 0..whole.len() {
                for second in first + 1..whole.len() {
                    let mut chars = whole.clone();
                    chars.swap(first, second);
                    if chars != whole {
                        assert_eq!(parses(&chars), None, "{first} and {second} in {shown}");
                    }
                }
            }
        }
        let shown = TypedCode::new().unwrap().shown();
        assert_eq!(TypedCode::parse(&shown[..shown.len() - 2]), None);
        assert_eq!(TypedCode::parse(&format!("{shown}U")), None);
        assert_eq!(
            typed_address(" 192.168.1.20:45123 "),
            Some("192.168.1.20:45123".parse().unwrap())
        );
        assert_eq!(typed_address("192.168.1.20"), None);
    }
}
