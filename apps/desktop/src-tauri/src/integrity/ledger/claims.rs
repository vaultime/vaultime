// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! A device's proof that it is the device it names when it pairs or joins
//! by a QR code: signatures over one exchange by the ledger keys it holds.
//! Public keys travel in every backup, so a device that only offers the keys
//! another one uses cannot take its place, while the device itself signs
//! with a key the other side already trusts for its id.

use std::collections::HashSet;
use std::hash::BuildHasher;

use serde::{Deserialize, Serialize};

use super::checks::signed_by;
use super::identity;
use crate::constants::MAX_LEDGER_KEYS_PER_PC;
use crate::error::Result;
use crate::hex;

/// The keys a device names to another or to a server: the one it signs
/// with, then the others of `keys` in a fixed order, as many as a server
/// keeps for a PC, so what carries them fits its caps.
pub fn named_keys(current: &str, keys: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut others: Vec<String> = keys
        .into_iter()
        .filter(|key| !key.eq_ignore_ascii_case(current))
        .collect();
    others.sort();
    others.truncate(MAX_LEDGER_KEYS_PER_PC - 1);
    let mut named = vec![current.to_owned()];
    named.extend(others);
    named
}

/// A signature of one ledger key over a claim.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proof {
    pub key: String,
    pub signature: String,
}

/// The side a claim is made from, so the proof of one never stands for the
/// other in the same exchange.
#[derive(Clone, Copy, Debug)]
pub enum Side {
    Host,
    Guest,
    Pc,
    Phone,
}

impl Side {
    fn label(self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Guest => "guest",
            Self::Pc => "pc",
            Self::Phone => "phone",
        }
    }
}

/// What a device signs to claim, from `side` of the exchange `exchange`,
/// that it is `device_id` with `keys`.
fn message(side: Side, device_id: &str, keys: &[String], exchange: &[u8]) -> String {
    let mut keys = keys.to_vec();
    keys.sort();
    format!(
        "vaultime claim v1\n{}\n{device_id}\n{}\n{}",
        side.label(),
        hex::encode(exchange),
        keys.join(",")
    )
}

/// This device's proofs of its claim, by its key and every earlier key it
/// keeps. The keys of a PC it took over have no private half here. None
/// while its key is not kept where the next start finds it, see
/// `waiting::ensure_shareable`, as the other device would trust it.
pub fn prove(side: Side, device_id: &str, keys: &[String], exchange: &[u8]) -> Result<Vec<Proof>> {
    super::waiting::ensure_shareable()?;
    Ok(
        identity::sign_all(message(side, device_id, keys, exchange).as_bytes())?
            .into_iter()
            .map(|(key, signature)| Proof { key, signature })
            .collect(),
    )
}

/// How the claim of a device to its id stands here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// This device trusts no key for the id, so the player vouches for it
    /// by letting it in.
    New,
    /// A key this device trusts for the id signed the claim.
    Proven,
    /// This device trusts keys for the id and none of them signed, so it
    /// may pair, while its keys count only once the player confirms them.
    Unproven,
}

impl Standing {
    /// Whether the keys the device offers may be trusted for its id.
    pub fn trusts(self) -> bool {
        self != Self::Unproven
    }
}

/// How a claim with `proofs` stands against `known`, the keys this device
/// trusts for the id, `None` for one seen without keys.
pub fn standing<H: BuildHasher>(
    known: Option<&HashSet<String, H>>,
    side: Side,
    device_id: &str,
    keys: &[String],
    exchange: &[u8],
    proofs: &[Proof],
) -> Standing {
    let Some(known) = known.filter(|known| !known.is_empty()) else {
        return Standing::New;
    };
    let claim = message(side, device_id, keys, exchange);
    if proofs
        .iter()
        .any(|proof| known.contains(&proof.key) && signed_by(&proof.key, &claim, &proof.signature))
    {
        Standing::Proven
    } else {
        Standing::Unproven
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_trusted_key_proves_claim() {
        let pc = identity::test_pc("pc-claims");
        identity::act_as(Some(&pc));
        let key = hex::encode(pc.0.verifying_key().as_bytes());
        let keys = vec![key.clone()];
        let proofs = prove(Side::Guest, "pc-claims", &keys, b"exchange").unwrap();
        let known = HashSet::from([key.clone()]);
        let stands = |known: Option<&HashSet<String>>, side, id: &str, exchange: &[u8]| {
            standing(known, side, id, &keys, exchange, &proofs)
        };
        assert_eq!(
            stands(Some(&known), Side::Guest, "pc-claims", b"exchange"),
            Standing::Proven
        );
        // Another exchange, the other side or another id proves nothing.
        for (side, id, exchange) in [
            (Side::Guest, "pc-claims", b"another".as_slice()),
            (Side::Host, "pc-claims", b"exchange"),
            (Side::Guest, "pc-other", b"exchange"),
        ] {
            assert_eq!(stands(Some(&known), side, id, exchange), Standing::Unproven);
        }
        // A key the device offers but nobody trusted proves nothing.
        let other = HashSet::from(["ab".repeat(32)]);
        assert_eq!(
            stands(Some(&other), Side::Guest, "pc-claims", b"exchange"),
            Standing::Unproven
        );
        assert!(!Standing::Unproven.trusts());
        // An id this device trusts no key for needs the player alone.
        assert_eq!(
            stands(Some(&HashSet::new()), Side::Guest, "pc-claims", b"x"),
            Standing::New
        );
        assert_eq!(stands(None, Side::Guest, "pc-claims", b"x"), Standing::New);
        identity::act_as(None);
    }

    #[test]
    fn proofs_come_from_held_keys() {
        use super::super::loading::load_key;
        let dir = crate::test_support::scratch("claims-keys");
        std::fs::create_dir_all(&dir).unwrap();
        load_key(&dir, "pc-keys").unwrap();
        // How the claim stands with a device that trusts `known`, and how
        // many keys signed it.
        let claim = |known: &str| {
            let keys: Vec<String> = identity::own_keys().unwrap().into_iter().collect();
            let proofs = prove(Side::Host, "pc-keys", &keys, b"exchange").unwrap();
            let known = HashSet::from([known.to_owned()]);
            let stands = standing(
                Some(&known),
                Side::Host,
                "pc-keys",
                &keys,
                b"exchange",
                &proofs,
            );
            (stands, proofs.len())
        };
        // A first start's key proves it before and once the ledger began.
        let first = identity::key_id().unwrap();
        assert_eq!(claim(&first), (Standing::Proven, 1));
        identity::note_began().unwrap();
        assert_eq!(claim(&first), (Standing::Proven, 1));
        // Under a new key, as after a restore or a changed ledger, the kept
        // key still proves it to a device that trusts only that one.
        let mut step = identity::NewKey::begin().unwrap();
        step.write_files(&dir).unwrap();
        step.keep();
        let second = identity::key_id().unwrap();
        assert_eq!(claim(&first), (Standing::Proven, 2));
        assert_eq!(claim(&second), (Standing::Proven, 2));
        // A new run reads the kept key from the store.
        crate::secure_storage::forget_held();
        load_key(&dir, "pc-keys").unwrap();
        assert_eq!(claim(&first), (Standing::Proven, 2));
        // A step that went down kept the new key too, which signs once.
        identity::with_identity(|pc| pc.earlier.push(pc.current.clone())).unwrap();
        assert_eq!(claim(&second), (Standing::Proven, 2));
        // A key counted as own without its seed, as one taken over or found
        // only in a ledger, is offered but proves nothing.
        let seedless = hex::encode(identity::test_pc("taken").0.verifying_key().as_bytes());
        identity::add_own_keys(&HashSet::from([seedless.clone()])).unwrap();
        assert!(identity::own_keys().unwrap().contains(&seedless));
        assert_eq!(claim(&seedless), (Standing::Unproven, 2));
        identity::act_as(None);
    }
}
