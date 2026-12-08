// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Sizes that files padded with zeros up to them tell little about what
//! they hold, for the cloud and the sync folder alike.

/// `len` rounded up so that only the top bits of its length show, at most
/// about 12 % above it and less the longer it is: under 3.2 % from 64 KiB.
/// Padmé, from "Reducing Metadata Leakage from Encrypted Files and
/// Communication with PURBs" (Nikitin and others, 2019). None past what a
/// file can hold.
pub(crate) fn padme(len: u64) -> Option<u64> {
    if len < 2 {
        return Some(len);
    }
    let exponent = len.ilog2();
    let cleared = exponent.saturating_sub(exponent.ilog2() + 1);
    let mask = (1_u64 << cleared) - 1;
    Some(len.checked_add(mask)? & !mask)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padme_keeps_top_bits() {
        assert_eq!(
            (padme(0), padme(16), padme(17)),
            (Some(0), Some(16), Some(18))
        );
        assert_eq!(padme(64 * 1024 + 1), Some(64 * 1024 + 2048));
        for len in [100_u64, 65_537, 1_000_003, 16_500_000, 49_300_000] {
            let padded = padme(len).unwrap();
            assert_eq!(padme(padded), Some(padded), "a padded size pads to itself");
            assert!(
                padded >= len && (len < 64 * 1024 || (padded - len) * 1000 < len * 32),
                "{len}"
            );
        }
        assert_eq!(padme(u64::MAX), None);
    }
}
