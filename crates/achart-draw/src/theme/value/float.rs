//! Finite decimal parsing for theme values without pulling `core::num::dec2flt`'s 5 KB table
//! into the lite `.wasm` (#527).

use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Ordering;

/// Exact powers of ten in `f64` (`10^0` through `10^22`).
const EXACT_POWERS: [f64; 23] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
    1e17, 1e18, 1e19, 1e20, 1e21, 1e22,
];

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
    let mut scanned = scan_decimal(text.as_bytes())?;
    while scanned.digits.last() == Some(&0) && !scanned.sticky {
        scanned.digits.pop();
        scanned.exp10 = scanned.exp10.saturating_add(1);
    }
    let signed = |mag: f64| if scanned.negative { -mag } else { mag };
    if scanned.digits.is_empty() {
        return Some(signed(0.0));
    }
    if let Some(mag) = fast_decimal(&scanned) {
        return Some(signed(mag));
    }
    let leading_exp = scanned
        .exp10
        .saturating_add(i64::try_from(scanned.digits.len()).ok()? - 1);
    if leading_exp > 309 {
        return None;
    }
    if leading_exp < -325 {
        return Some(signed(0.0));
    }
    let exp10 = i32::try_from(scanned.exp10).ok()?;
    let mag = exact_decimal_to_f64(&scanned.digits, exp10, scanned.sticky);
    mag.is_finite().then_some(signed(mag))
}

fn scan_decimal(bytes: &[u8]) -> Option<Scanned> {
    let (negative, mut pos) = match bytes.first() {
        Some(b'+') => (false, 1),
        Some(b'-') => (true, 1),
        Some(_) => (false, 0),
        None => return None,
    };
    let mut digits = Vec::new();
    let mut saw_digit = false;
    let mut saw_dot = false;
    let mut sticky = false;
    let mut exp10: i64 = 0;

    while let Some(&byte) = bytes.get(pos) {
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
    if let Some(b'e' | b'E') = bytes.get(pos) {
        let parsed = parse_exponent(bytes.get(pos + 1..)?)?;
        exp10 = exp10.saturating_add(parsed);
    } else if pos != bytes.len() {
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
            .min(1_000_000);
    }
    Some(if negative { -value } else { value })
}

/// Fast path: <= 15 digits fit exactly in an `f64`, and |exp10| <= 22 is an exact power of 10,
/// so one multiplication or division rounds once.
fn fast_decimal(scanned: &Scanned) -> Option<f64> {
    if scanned.sticky || scanned.digits.len() > 15 || !(-22..=22).contains(&scanned.exp10) {
        return None;
    }
    let mut mantissa: u64 = 0;
    for &digit in &scanned.digits {
        mantissa = mantissa * 10 + u64::from(digit);
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "at most 15 decimal digits (< 10^15 < 2^53) convert to f64 without loss"
    )]
    let mantissa_f = mantissa as f64;
    let power = EXACT_POWERS
        .get(usize::try_from(scanned.exp10.unsigned_abs()).ok()?)
        .copied()?;
    Some(if scanned.exp10 < 0 {
        mantissa_f / power
    } else {
        mantissa_f * power
    })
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
    let mut den = BigUint::from_u64(1);
    if exp10 >= 0 {
        num.mul_pow5(exp10.unsigned_abs());
    } else {
        den.mul_pow5(exp10.unsigned_abs());
    }

    let mut e2 = num.bit_len() - den.bit_len() + shift;
    if cmp_shifted(&num, &den, shift - e2) == Ordering::Less {
        e2 -= 1;
    }
    if e2 > 1024 {
        return f64::INFINITY;
    }
    if e2 < -1076 {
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
        q >>= 1;
        q_shift += 1;
    }
    if q_shift == -1074 && q < (1_u64 << 52) {
        return f64::from_bits(q);
    }
    let biased = q_shift + 52 + 1023;
    if biased >= 2047 {
        return f64::INFINITY;
    }
    let bits = (u64::try_from(biased).unwrap_or(2047) << 52) | (q & ((1_u64 << 52) - 1));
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
#[derive(Clone, PartialEq, Eq)]
struct BigUint {
    limbs: Vec<u32>,
}

impl BigUint {
    fn from_u64(value: u64) -> Self {
        let mut limbs = Vec::new();
        if value != 0 {
            #[expect(clippy::cast_possible_truncation, reason = "low 32 bits of limb")]
            limbs.push(value as u32);
            let hi = (value >> 32) as u32;
            if hi != 0 {
                limbs.push(hi);
            }
        }
        Self { limbs }
    }

    fn from_decimal(digits: &[u8]) -> Self {
        let mut value = Self::from_u64(0);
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
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
    }

    fn bit_len(&self) -> i32 {
        let Some(&top) = self.limbs.last() else {
            return 0;
        };
        let top_bits = 32 - top.leading_zeros();
        let lower_bits = (self.limbs.len() - 1) * 32;
        i32::try_from(lower_bits + usize::try_from(top_bits).unwrap_or(0)).unwrap_or(i32::MAX)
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

    fn mul_pow5(&mut self, mut exp: u32) {
        // 5^13 = 1,220,703,125 fits in a u32, reducing passes by 13x.
        while exp >= 13 {
            self.mul_u32(1_220_703_125);
            exp -= 13;
        }
        while exp > 0 {
            self.mul_u32(5);
            exp -= 1;
        }
    }

    fn shl_assign(&mut self, bits: u32) {
        if self.limbs.is_empty() || bits == 0 {
            return;
        }
        let word_shift = usize::try_from(bits / 32).unwrap_or(0);
        let bit_shift = bits % 32;
        if bit_shift != 0 {
            let mut carry: u32 = 0;
            for limb in &mut self.limbs {
                let next = *limb >> (32 - bit_shift);
                *limb = (*limb << bit_shift) | carry;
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
        let diff = self.bit_len() - den.bit_len();
        if diff < 0 {
            return (0, self.clone());
        }
        let mut rem = self.clone();
        let mut shifted_den = den.clone();
        shifted_den.shl_assign(diff.unsigned_abs());
        let mut q: u64 = 0;
        for bit in (0..=diff.unsigned_abs()).rev() {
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
            *limb = (*limb >> 1) | (carry << 31);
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
    use alloc::string::ToString;

    use super::parse_finite_f64;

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
