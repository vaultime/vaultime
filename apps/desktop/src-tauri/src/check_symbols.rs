// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

//! Check symbols for codes a player types in Crockford's base32. Each check
//! makes the sum of every symbol, weighed by a power of a root of GF(32) by
//! its place, zero. One check catches every wrong symbol and every two
//! symbols that swapped places, two catch any two wrong symbols.

/// Crockford's base32, which leaves out letters that look like digits.
pub const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
pub const SYMBOL_BITS: u32 = 5;
/// The polynomial x^5 + x^2 + 1, whose root generates every nonzero symbol
/// of GF(32), so 31 places in a row each weigh a symbol differently.
const FIELD_POLYNOMIAL: u8 = 0b10_0101;
/// The places checks tell apart, as the root repeats after that many.
pub const FIELD_ORDER: usize = 31;

/// The value of an upper case symbol of the alphabet.
pub fn value_of(symbol: u8) -> Option<u8> {
    ALPHABET
        .iter()
        .position(|known| *known == symbol)
        .and_then(|value| u8::try_from(value).ok())
}

/// The `N` check values that follow `values`, the values of a code's
/// symbols: check `r`, counted from 1, makes the sum over every place of
/// its value weighed by the root to the power `r` times the place zero.
pub fn checks<const N: usize>(values: &[u8]) -> [u8; N] {
    let first = values.len();
    assert!(first + N <= FIELD_ORDER, "a code too long for its checks");
    // The sums the checks have to cancel, and what each check adds to them.
    let mut sums = [0; N];
    let mut weights = [[0; N]; N];
    for (row, sum) in sums.iter_mut().enumerate() {
        let power = row + 1;
        *sum = values.iter().enumerate().fold(0, |sum, (place, value)| {
            sum ^ product(root_power(power * place), *value)
        });
        for (check, weight) in weights[row].iter_mut().enumerate() {
            *weight = root_power(power * (first + check));
        }
    }
    // Gaussian elimination, where adding and taking away are the same.
    for column in 0..N {
        let pivot = (column..N)
            .find(|row| weights[*row][column] != 0)
            .expect("the weights of distinct places are independent");
        weights.swap(column, pivot);
        sums.swap(column, pivot);
        let scale = inverse(weights[column][column]);
        for weight in &mut weights[column] {
            *weight = product(*weight, scale);
        }
        sums[column] = product(sums[column], scale);
        let (pivot_weights, pivot_sum) = (weights[column], sums[column]);
        for row in (0..N).filter(|row| *row != column) {
            let factor = weights[row][column];
            for (weight, pivot) in weights[row].iter_mut().zip(pivot_weights) {
                *weight ^= product(factor, pivot);
            }
            sums[row] ^= product(factor, pivot_sum);
        }
    }
    sums
}

/// The product of two symbols in GF(32).
fn product(mut left: u8, mut right: u8) -> u8 {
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

/// The root of the field to the power `exponent`.
fn root_power(exponent: usize) -> u8 {
    (0..exponent % FIELD_ORDER).fold(1, |power, _| product(power, 2))
}

/// The symbol that multiplies `value` to one, as every nonzero symbol to
/// the power of the field's order is one.
fn inverse(value: u8) -> u8 {
    (1..FIELD_ORDER).fold(1, |power, _| product(power, value))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether `values` followed by their checks sum to zero for each check.
    fn sums_vanish<const N: usize>(values: &[u8]) -> bool {
        let whole: Vec<u8> = values.iter().copied().chain(checks::<N>(values)).collect();
        (1..=N).all(|power| {
            whole.iter().enumerate().fold(0, |sum, (place, value)| {
                sum ^ product(root_power(power * place), *value)
            }) == 0
        })
    }

    #[test]
    fn checks_cancel_the_sums() {
        let values: Vec<u8> = (0..26).map(|place| (place * 7 + 3) % 32).collect();
        assert!(sums_vanish::<1>(&values));
        assert!(sums_vanish::<2>(&values));
        assert!(sums_vanish::<2>(&[0; 29]));
    }

    #[test]
    fn field_inverses_hold() {
        for value in 1..32 {
            assert_eq!(product(value, inverse(value)), 1, "{value}");
        }
        assert_eq!(root_power(FIELD_ORDER), 1);
        assert!((1..FIELD_ORDER).all(|exponent| root_power(exponent) != 1));
    }
}
