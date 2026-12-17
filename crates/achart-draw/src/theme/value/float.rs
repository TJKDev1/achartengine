//! Finite decimal parsing for theme values without pulling `core::num::dec2flt`'s 5 KB table
//! into the lite `.wasm` (#527).

use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Ordering;

/// An exact `f64` halfway tie has at most 768 significant decimal digits (`5^-1075`); any digit
/// past 770 only adds a sticky bit.
const MAX_SIG_DIGITS: usize = 770;

/// Parsed decimal digits and exponent before conversion to `f64`.
struct Scanned {
    negative: bool,
    digits: Vec<u8>,
    exp10: i64,
    sticky: bool,
}

/// Parses a finite decimal `text` (`[+-]?digits(.digits)?([eE][+-]?digits)?`) with single
/// IEEE-754 round-to-nearest-even. Refuses `inf`, `NaN`, non-ASCII and values that overflow.
pub(super) fn parse_finite_f64(text: &str) -> Option<f64> {
    let scanned = scan_decimal(text.as_bytes())?;
    let signed = |mag: f64| if scanned.negative { -mag } else { mag };
    if scanned.digits.is_empty() {
        return Some(signed(0.0));
    }
    // `value` lies in `[10^(leading_exp - 1), 10^leading_exp)`.
    let leading_exp = scanned
        .exp10
        .saturating_add(i64::try_from(scanned.digits.len()).ok()?);
    if leading_exp >= 310 {
        return None;
    }
    if leading_exp <= -325 {
        return Some(signed(0.0));
    }
    let exp10 = i32::try_from(scanned.exp10).ok()?;
    let mag = exact_decimal_to_f64(&scanned.digits, exp10, scanned.sticky);
    mag.is_finite().then_some(signed(mag))
}

fn scan_decimal(bytes: &[u8]) -> Option<Scanned> {
    let (negative, rest) = match bytes.first() {
        Some(b'+') => (false, bytes.get(1..).unwrap_or_default()),
        Some(b'-') => (true, bytes.get(1..).unwrap_or_default()),
        Some(_) => (false, bytes),
        None => return None,
    };
    let mut digits = Vec::new();
    let mut saw_digit = false;
    let mut saw_dot = false;
    let mut sticky = false;
    let mut exp10: i64 = 0;
    let mut pos = 0;

    for &byte in rest {
        if byte.is_ascii_digit() {
            saw_digit = true;
            push_digit(byte - b'0', saw_dot, &mut digits, &mut exp10, &mut sticky);
            pos += 1;
        } else if byte == b'.' && !saw_dot {
            saw_dot = true;
            pos += 1;
        } else {
            break;
        }
    }
    if !saw_digit {
        return None;
    }
    if let Some(b'e' | b'E') = rest.get(pos) {
        let parsed = parse_exponent(rest.get(pos + 1..)?)?;
        exp10 = exp10.saturating_add(parsed);
    } else if pos != rest.len() {
        return None;
    }
    Some(Scanned {
        negative,
        digits,
        exp10,
        sticky,
    })
}

fn push_digit(digit: u8, saw_dot: bool, digits: &mut Vec<u8>, exp10: &mut i64, sticky: &mut bool) {
    if digits.is_empty() && digit == 0 {
        if saw_dot {
            *exp10 -= 1;
        }
    } else if digits.len() < MAX_SIG_DIGITS {
        digits.push(digit);
        if saw_dot {
            *exp10 -= 1;
        }
    } else {
        if digit != 0 {
            *sticky = true;
        }
        if !saw_dot {
            *exp10 += 1;
        }
    }
}

fn parse_exponent(bytes: &[u8]) -> Option<i64> {
    let (negative, rest) = match bytes.first() {
        Some(b'+') => (false, bytes.get(1..)?),
        Some(b'-') => (true, bytes.get(1..)?),
        _ => (false, bytes),
    };
    if rest.is_empty() {
        return None;
    }
    let mut value: i64 = 0;
    for &byte in rest {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value
            .saturating_mul(10)
            .saturating_add(i64::from(byte - b'0'))
            .min(1_000_000_000_000);
    }
    Some(if negative { -value } else { value })
}

/// Exact single-rounded conversion of `digits * 10^exp10` (with optional nonzero trailing digits
/// when `sticky` is true) to the nearest IEEE-754 `f64`.
fn exact_decimal_to_f64(digits: &[u8], exp10: i32, sticky: bool) -> f64 {
    let mut num = BigUint::from_decimal(digits);
    let mut shift = exp10;
    if sticky {
        num.shl_assign(1);
        num.add_u32(1);
        shift -= 1;
    }
    let mut den = BigUint::from_u32(1);
    if exp10 >= 0 {
        num.mul_pow5(exp10.unsigned_abs());
    } else {
        den.mul_pow5(exp10.unsigned_abs());
    }

    let mut e2 = i32::try_from(num.bit_len()).unwrap_or(0)
        - i32::try_from(den.bit_len()).unwrap_or(0)
        + shift;
    if cmp_shifted(&num, &den, shift - e2) == Ordering::Less {
        e2 -= 1;
    }
    if e2 >= 1025 {
        return f64::INFINITY;
    }
    if e2 <= -1077 {
        return 0.0;
    }

    let mut q_shift = (e2 - 52).max(-1074);
    let s = shift - q_shift;
    if s >= 0 {
        num.shl_assign(s.unsigned_abs());
    } else {
        den.shl_assign(s.unsigned_abs());
    }

    let (mut q, mut rem) = num.div_rem_u64(&den);
    rem.shl_assign(1);
    match rem.cmp(&den) {
        Ordering::Greater => q += 1,
        Ordering::Equal if q & 1 == 1 => q += 1,
        Ordering::Less | Ordering::Equal => {}
    }

    if q == 0 {
        return 0.0;
    }
    if q == (1_u64 << 53) {
        q_shift += 1;
    } else if q < (1_u64 << 52) {
        return f64::from_bits(q);
    }
    let biased = q_shift + 52 + 1023;
    if biased >= 2047 {
        return f64::INFINITY;
    }
    let bits = (u64::try_from(biased).unwrap_or(2047) << 52) + (q & ((1_u64 << 52) - 1));
    f64::from_bits(bits)
}

/// Compares `num * 2^shift` against `den`.
fn cmp_shifted(num: &BigUint, den: &BigUint, shift: i32) -> Ordering {
    if shift >= 0 {
        let mut lhs = num.clone();
        lhs.shl_assign(shift.unsigned_abs());
        lhs.cmp(den)
    } else {
        let mut rhs = den.clone();
        rhs.shl_assign(shift.unsigned_abs());
        num.cmp(&rhs)
    }
}

/// Little-endian base-`2^32` unsigned integer for exact decimal-to-binary rounding.
/// Kept separate from `achart-view`'s `BigUint` because crate layering prevents sharing it.
#[derive(Clone, PartialEq, Eq)]
struct BigUint {
    limbs: Vec<u32>,
}

impl BigUint {
    fn from_u32(value: u32) -> Self {
        let mut limbs = Vec::new();
        if value != 0 {
            limbs.push(value);
        }
        Self { limbs }
    }

    fn from_decimal(digits: &[u8]) -> Self {
        let mut value = Self::from_u32(0);
        for chunk in digits.chunks(9) {
            let mut pow: u32 = 1;
            let mut part: u32 = 0;
            for &digit in chunk {
                pow *= 10;
                part = part * 10 + u32::from(digit);
            }
            value.mul_u32(pow);
            value.add_u32(part);
        }
        value
    }

    fn trim(&mut self) {
        while let Some(&0) = self.limbs.last() {
            self.limbs.pop();
        }
    }

    fn bit_len(&self) -> u32 {
        let Some(&top) = self.limbs.last() else {
            return 0;
        };
        let top_bits = 32 - top.leading_zeros();
        let lower_bits = u32::try_from(self.limbs.len() - 1).unwrap_or(0) * 32;
        lower_bits + top_bits
    }

    fn add_u32(&mut self, mut carry: u32) {
        for limb in &mut self.limbs {
            let (sum, overflow) = limb.overflowing_add(carry);
            *limb = sum;
            carry = u32::from(overflow);
            if carry == 0 {
                return;
            }
        }
        if carry != 0 {
            self.limbs.push(carry);
        }
    }

    fn mul_u32(&mut self, factor: u32) {
        let mut carry: u64 = 0;
        for limb in &mut self.limbs {
            let prod = u64::from(*limb) * u64::from(factor) + carry;
            #[expect(clippy::cast_possible_truncation, reason = "low 32 bits of product")]
            {
                *limb = prod as u32;
            }
            carry = prod >> 32;
        }
        if carry != 0 {
            #[expect(clippy::cast_possible_truncation, reason = "carry fits in u32")]
            self.limbs.push(carry as u32);
        }
    }

    fn mul_pow5(&mut self, exp: u32) {
        for _ in 0..exp {
            self.mul_u32(5);
        }
    }

    fn shl_assign(&mut self, bits: u32) {
        if self.limbs.is_empty() {
            return;
        }
        let word_shift = usize::try_from(bits / 32).unwrap_or(0);
        let bit_shift = bits % 32;
        if bit_shift != 0 {
            let mut carry: u32 = 0;
            for limb in &mut self.limbs {
                let next = *limb >> (32 - bit_shift);
                *limb = (*limb << bit_shift) + carry;
                carry = next;
            }
            if carry != 0 {
                self.limbs.push(carry);
            }
        }
        if word_shift != 0 {
            let mut shifted = vec![0_u32; word_shift];
            shifted.extend_from_slice(&self.limbs);
            self.limbs = shifted;
        }
    }

    fn sub_assign(&mut self, other: &Self) {
        let mut borrow: u64 = 0;
        for (index, limb) in self.limbs.iter_mut().enumerate() {
            let rhs = u64::from(other.limbs.get(index).copied().unwrap_or(0));
            let lhs = u64::from(*limb);
            let sub = rhs + borrow;
            if lhs >= sub {
                #[expect(clippy::cast_possible_truncation, reason = "difference fits in u32")]
                {
                    *limb = (lhs - sub) as u32;
                }
                borrow = 0;
            } else {
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "borrowed difference fits in u32"
                )]
                {
                    *limb = ((1_u64 << 32) + lhs - sub) as u32;
                }
                borrow = 1;
            }
        }
        self.trim();
    }

    /// Computes `(self / den, self % den)` when the quotient is known to fit in `u64`.
    fn div_rem_u64(&self, den: &Self) -> (u64, Self) {
        let Some(diff) = self.bit_len().checked_sub(den.bit_len()) else {
            return (0, self.clone());
        };
        if diff >= 64 {
            return (0, self.clone());
        }
        let mut rem = self.clone();
        let mut shifted_den = den.clone();
        shifted_den.shl_assign(diff);
        let mut q: u64 = 0;
        for bit in (0..=diff).rev() {
            if rem.cmp(&shifted_den) != Ordering::Less {
                rem.sub_assign(&shifted_den);
                q |= 1_u64 << bit;
            }
            shifted_den.shr1();
        }
        (q, rem)
    }

    fn shr1(&mut self) {
        let mut carry: u32 = 0;
        for limb in self.limbs.iter_mut().rev() {
            let next = *limb & 1;
            *limb = (*limb >> 1) + (carry << 31);
            carry = next;
        }
        self.trim();
    }

    fn cmp(&self, other: &Self) -> Ordering {
        self.limbs
            .len()
            .cmp(&other.limbs.len())
            .then_with(|| self.limbs.iter().rev().cmp(other.limbs.iter().rev()))
    }
}

#[cfg(test)]
mod tests {
    use alloc::format;
    use alloc::string::ToString;

    use super::{BigUint, MAX_SIG_DIGITS, parse_finite_f64, scan_decimal};

    #[test]
    fn parses_decimals_bit_identically_to_std() {
        let cases = [
            "0",
            "-0",
            "+0.0",
            ".5",
            "1.",
            "0.1",
            "0.3",
            "1.25",
            "-0.5",
            "+1e-3",
            "1e+3",
            "1.5E2",
            "1e22",
            "1e23",
            "1e30",
            "3e-30",
            "1e-308",
            "2.2250738585072014e-308",
            "2.225073858507201e-308",
            "1e-320",
            "5e-324",
            "2.4e-324",
            "2.5e-324",
            "1e-400",
            "1.7976931348623157e308",
            "0.12345678901234567890123456789",
            // Exact halfway ties to even (even stays, odd increments) and `q == 1 << 53` carry-out.
            "9007199254740993",
            "9007199254740995",
            "18014398509481983",
        ];
        for text in cases {
            let expected: f64 = text.parse().unwrap();
            let got = parse_finite_f64(text).unwrap();
            assert_eq!(got.to_bits(), expected.to_bits(), "{text}");
        }
        let max_text = f64::MAX.to_string();
        assert_eq!(
            parse_finite_f64(&max_text).map(f64::to_bits),
            Some(f64::MAX.to_bits()),
            "f64::MAX decimal form"
        );
    }

    #[test]
    fn sticky_digits_past_limit_preserve_tie_breaking_and_exponent() {
        // 771 significant digits: `1.000...001` rounds to `1.0` and exercises the sticky path.
        let frac_long = format!("1.{}1", "0".repeat(MAX_SIG_DIGITS - 1));
        assert_eq!(
            parse_finite_f64(&frac_long).map(f64::to_bits),
            Some(1.0_f64.to_bits()),
            "long fractional sticky value"
        );
        // 772 integer digits with trailing zero: verifies MAX_SIG_DIGITS cap, sticky flag,
        // and integer exponent accounting past the cap.
        let int_with_nonzero = format!("1{}5", "0".repeat(MAX_SIG_DIGITS - 1));
        let scanned = scan_decimal(int_with_nonzero.as_bytes()).unwrap();
        assert_eq!(scanned.digits.len(), MAX_SIG_DIGITS, "capped at limit");
        assert!(scanned.sticky, "nonzero digit past limit sets sticky");
        assert_eq!(scanned.exp10, 1, "integer overflow increments exp10");

        let int_with_zeros = format!("1{}00", "0".repeat(MAX_SIG_DIGITS - 1));
        let scanned_zero = scan_decimal(int_with_zeros.as_bytes()).unwrap();
        assert!(!scanned_zero.sticky, "trailing zeros past limit not sticky");
        assert_eq!(scanned_zero.exp10, 2, "two integer zeros add 2 to exp10");
    }

    #[test]
    fn big_uint_primitives_handle_bit_len_carries_and_division() {
        assert_eq!(BigUint::from_u32(0).bit_len(), 0, "zero bit_len");
        assert_eq!(BigUint::from_u32(1).bit_len(), 1, "one bit_len");
        let mut two_limbs = BigUint::from_u32(u32::MAX);
        two_limbs.add_u32(1);
        assert_eq!(two_limbs.bit_len(), 33, "carry across limb boundary");

        let mut zero = BigUint::from_u32(0);
        zero.shl_assign(64);
        assert_eq!(zero.bit_len(), 0, "shifting zero stays zero");

        let (q1, r1) = BigUint::from_u32(6).div_rem_u64(&BigUint::from_u32(4));
        assert_eq!((q1, r1.limbs.as_slice()), (1, &[2][..]), "diff == 0");
        let (q2, r2) = BigUint::from_u32(3).div_rem_u64(&BigUint::from_u32(4));
        assert_eq!((q2, r2.limbs.as_slice()), (0, &[3][..]), "diff < 0");
    }

    #[test]
    fn refuses_non_finite_and_malformed() {
        for text in [
            "",
            "+",
            "-",
            ".",
            ".e1",
            "1e",
            "1e+",
            "1e-",
            "1.2.3",
            "1e309",
            "1e999",
            "1e+2000000000000",
            "1.7976931348623159e308",
            "inf",
            "-inf",
            "NaN",
            "1_000",
            "0x10",
            "1a",
        ] {
            assert_eq!(parse_finite_f64(text), None, "{text}");
        }
    }
}
