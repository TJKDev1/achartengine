//! Exact decimal scaling and formatting on `f64` without `core::num::dec2flt` or `flt2dec`
//! tables in the lite `.wasm` (#527).

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Ordering;

/// Decomposes a finite positive `f64` into `(mantissa, exp2)` such that
/// `value == mantissa * 2^exp2`.
pub(crate) fn decompose_f64(value: f64) -> (u64, i32) {
    let bits = value.to_bits();
    let biased = i32::try_from((bits >> 52) & 0x7ff).unwrap_or(0);
    let frac = bits & ((1_u64 << 52) - 1);
    if biased == 0 {
        (frac, -1074)
    } else {
        (frac | (1_u64 << 52), biased - 1023 - 52)
    }
}

/// Computes `mantissa * 10^exponent` with a single IEEE-754 round-to-nearest-even.
pub(crate) fn scale_pow10(mantissa: f64, exponent: i32) -> f64 {
    if !mantissa.is_finite() || mantissa == 0.0 {
        return mantissa;
    }
    let negative = mantissa.is_sign_negative();
    let signed = |mag: f64| if negative { -mag } else { mag };
    if exponent > 400 {
        return signed(f64::INFINITY);
    }
    if exponent < -400 {
        return signed(0.0);
    }

    let (m, e2_in) = decompose_f64(mantissa.abs());
    let mut num = BigUint::from_u64(m);
    let mut den = BigUint::from_u64(1);
    if exponent >= 0 {
        num.mul_pow5(exponent.unsigned_abs());
    } else {
        den.mul_pow5(exponent.unsigned_abs());
    }
    let shift = e2_in + exponent;

    let mut e2 = num.bit_len() - den.bit_len() + shift;
    if cmp_shifted(&num, &den, shift - e2) == Ordering::Less {
        e2 -= 1;
    }
    if e2 > 1024 {
        return signed(f64::INFINITY);
    }
    if e2 < -1076 {
        return signed(0.0);
    }

    let q_shift = (e2 - 52).max(-1074);
    let s = shift - q_shift;
    if s >= 0 {
        num.shl_assign(s.unsigned_abs());
    } else {
        den.shl_assign(s.unsigned_abs());
    }

    let (q_big, mut rem) = num.div_rem(&den);
    let mut q = q_big.to_u64();
    rem.shl_assign(1);
    match rem.cmp(&den) {
        Ordering::Greater => q += 1,
        Ordering::Equal if q & 1 == 1 => q += 1,
        Ordering::Less | Ordering::Equal => {}
    }
    signed(assemble_f64(q, q_shift))
}

fn assemble_f64(mut q: u64, mut q_shift: i32) -> f64 {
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

/// State of Dragon4 digit extraction.
struct Dragon {
    r: BigUint,
    s: BigUint,
    m_plus: BigUint,
    m_minus: BigUint,
    even: bool,
}

/// Shortest decimal representation of a finite positive `abs`, as `(digits, exp10)` where
/// `digits` are ASCII digits `'0'..='9'` with no leading or trailing zeros and `abs` is the
/// nearest `f64` to `digits * 10^exp10` (Dragon4, Steele & White 1990).
pub(crate) fn shortest_digits(abs: f64) -> (Vec<u8>, i32) {
    let (m, e2) = decompose_f64(abs);
    let even = (m & 1) == 0;
    let low_boundary = m == (1_u64 << 52) && e2 > -1074;
    let shift: u32 = if low_boundary { 2 } else { 1 };

    let mut state = Dragon {
        r: BigUint::from_u64(m << shift),
        s: BigUint::from_u64(1_u64 << shift),
        m_plus: BigUint::from_u64(1_u64 << (shift - 1)),
        m_minus: BigUint::from_u64(1),
        even,
    };
    if e2 >= 0 {
        let up = e2.unsigned_abs();
        state.r.shl_assign(up);
        state.m_plus.shl_assign(up);
        state.m_minus.shl_assign(up);
    } else {
        state.s.shl_assign(e2.unsigned_abs());
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "log10 of a positive finite f64 lies within -324..309"
    )]
    let mut k = libm::floor(libm::log10(abs)) as i32 - 1;
    if k >= 0 {
        state.s.mul_pow10(k.unsigned_abs());
    } else {
        let up = k.unsigned_abs();
        state.r.mul_pow10(up);
        state.m_plus.mul_pow10(up);
        state.m_minus.mul_pow10(up);
    }
    while state.high_reached() {
        state.s.mul_u32(10);
        k += 1;
    }

    let mut digits = Vec::new();
    let exp10 = state.extract_digits(k, &mut digits);
    (digits, exp10)
}

impl Dragon {
    fn high_reached(&self) -> bool {
        let mut sum = self.r.clone();
        sum.add_assign(&self.m_plus);
        match sum.cmp(&self.s) {
            Ordering::Greater => true,
            Ordering::Equal => self.even,
            Ordering::Less => false,
        }
    }

    fn extract_digits(&mut self, mut k: i32, digits: &mut Vec<u8>) -> i32 {
        loop {
            k -= 1;
            self.r.mul_u32(10);
            self.m_plus.mul_u32(10);
            self.m_minus.mul_u32(10);
            let mut digit: u8 = 0;
            while self.r.cmp(&self.s) != Ordering::Less {
                self.r.sub_assign(&self.s);
                digit += 1;
            }
            let low = match self.r.cmp(&self.m_minus) {
                Ordering::Less => true,
                Ordering::Equal => self.even,
                Ordering::Greater => false,
            };
            let high = self.high_reached();
            match (low, high) {
                (false, false) => digits.push(b'0' + digit),
                (true, false) => {
                    digits.push(b'0' + digit);
                    return k;
                }
                (false, true) => {
                    digits.push(b'0' + digit + 1);
                    return k;
                }
                (true, true) => {
                    self.r.shl_assign(1);
                    let round_up = match self.r.cmp(&self.s) {
                        Ordering::Greater => true,
                        Ordering::Equal => (digit & 1) == 1,
                        Ordering::Less => false,
                    };
                    digits.push(b'0' + digit + u8::from(round_up));
                    return k;
                }
            }
        }
    }
}

/// Formats a finite positive `abs` in shortest scientific notation, using `decimal_separator`.
pub(crate) fn format_scientific(abs: f64, decimal_separator: char) -> String {
    if abs == 0.0 {
        return String::from("0e0");
    }
    let (digits, exp10) = shortest_digits(abs);
    let lead_exp = exp10 + i32::try_from(digits.len()).unwrap_or(1) - 1;
    let mut out = String::with_capacity(digits.len() + 8);
    if let Some((&first, rest)) = digits.split_first() {
        out.push(char::from(first));
        if !rest.is_empty() {
            out.push(decimal_separator);
            for &byte in rest {
                out.push(char::from(byte));
            }
        }
    }
    out.push('e');
    if lead_exp < 0 {
        out.push('-');
    }
    push_u32(&mut out, lead_exp.unsigned_abs());
    out
}

/// Finite non-negative `abs` rounded to a multiple of `10^-decimals`, as the digits of that
/// multiple. Ties on the exact binary value round away from zero; decimals past the shortest
/// decimal representation pad with zeros instead of exposing binary noise.
pub(crate) fn round_decimal_digits(abs: f64, decimals: i32) -> String {
    if abs == 0.0 {
        return String::from("0");
    }
    let (digits, exp10) = shortest_digits(abs);
    if decimals >= 0 && -exp10 <= decimals {
        let zeros = usize::try_from(i64::from(decimals) + i64::from(exp10)).unwrap_or(0);
        let mut out = String::with_capacity(digits.len() + zeros);
        for byte in digits {
            out.push(char::from(byte));
        }
        for _ in 0..zeros {
            out.push('0');
        }
        return out;
    }

    let leading_exp = i64::from(exp10) + i64::try_from(digits.len()).unwrap_or(1) - 1;
    if leading_exp + i64::from(decimals) < -1 {
        return String::from("0");
    }

    let (m, e2) = decompose_f64(abs);
    let mut num = BigUint::from_u64(m);
    let mut den = BigUint::from_u64(1);
    if decimals >= 0 {
        num.mul_pow5(decimals.unsigned_abs());
    } else {
        den.mul_pow5(decimals.unsigned_abs());
    }
    let shift = e2 + decimals;
    if shift >= 0 {
        num.shl_assign(shift.unsigned_abs());
    } else {
        den.shl_assign(shift.unsigned_abs());
    }

    let (mut q, mut rem) = num.div_rem(&den);
    rem.shl_assign(1);
    if rem.cmp(&den) != Ordering::Less {
        q.add_u32(1);
    }
    q.to_decimal_string()
}

/// Little-endian base-`2^32` unsigned integer for exact binary/decimal conversions.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct BigUint {
    limbs: Vec<u32>,
}

impl BigUint {
    pub(crate) fn from_u64(value: u64) -> Self {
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

    fn trim(&mut self) {
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
    }

    pub(crate) fn bit_len(&self) -> i32 {
        let Some(&top) = self.limbs.last() else {
            return 0;
        };
        let top_bits = 32 - top.leading_zeros();
        let lower_bits = (self.limbs.len() - 1) * 32;
        i32::try_from(lower_bits + usize::try_from(top_bits).unwrap_or(0)).unwrap_or(i32::MAX)
    }

    pub(crate) fn mul_u32(&mut self, factor: u32) {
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

    pub(crate) fn mul_pow5(&mut self, mut exp: u32) {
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

    pub(crate) fn mul_pow10(&mut self, exp: u32) {
        self.mul_pow5(exp);
        self.shl_assign(exp);
    }

    pub(crate) fn add_u32(&mut self, mut carry: u32) {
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

    pub(crate) fn add_assign(&mut self, other: &Self) {
        let len = self.limbs.len().max(other.limbs.len());
        self.limbs.resize(len, 0);
        let mut carry: u64 = 0;
        for (index, limb) in self.limbs.iter_mut().enumerate() {
            let rhs = u64::from(other.limbs.get(index).copied().unwrap_or(0));
            let sum = u64::from(*limb) + rhs + carry;
            #[expect(clippy::cast_possible_truncation, reason = "low 32 bits of sum")]
            {
                *limb = sum as u32;
            }
            carry = sum >> 32;
        }
        if carry != 0 {
            #[expect(clippy::cast_possible_truncation, reason = "carry is 1")]
            self.limbs.push(carry as u32);
        }
    }

    pub(crate) fn shl_assign(&mut self, bits: u32) {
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

    pub(crate) fn sub_assign(&mut self, other: &Self) {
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

    pub(crate) fn to_u64(&self) -> u64 {
        let lo = u64::from(self.limbs.first().copied().unwrap_or(0));
        let hi = u64::from(self.limbs.get(1).copied().unwrap_or(0));
        lo | (hi << 32)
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

    pub(crate) fn div_rem(&self, den: &Self) -> (Self, Self) {
        let diff = self.bit_len() - den.bit_len();
        if diff < 0 {
            return (Self::from_u64(0), self.clone());
        }
        let mut rem = self.clone();
        let mut shifted_den = den.clone();
        shifted_den.shl_assign(diff.unsigned_abs());
        let mut q = Self {
            limbs: vec![0_u32; usize::try_from(diff.unsigned_abs() / 32).unwrap_or(0) + 1],
        };
        for bit in (0..=diff.unsigned_abs()).rev() {
            if rem.cmp(&shifted_den) != Ordering::Less {
                rem.sub_assign(&shifted_den);
                let word = usize::try_from(bit / 32).unwrap_or(0);
                if let Some(limb) = q.limbs.get_mut(word) {
                    *limb |= 1_u32 << (bit % 32);
                }
            }
            shifted_den.shr1();
        }
        q.trim();
        (q, rem)
    }

    fn div_rem_u32(&mut self, divisor: u32) -> u32 {
        let div = u64::from(divisor);
        let mut rem: u64 = 0;
        for limb in self.limbs.iter_mut().rev() {
            let cur = (rem << 32) | u64::from(*limb);
            #[expect(clippy::cast_possible_truncation, reason = "quotient fits in u32")]
            {
                *limb = (cur / div) as u32;
            }
            rem = cur % div;
        }
        self.trim();
        #[expect(
            clippy::cast_possible_truncation,
            reason = "remainder < divisor <= u32::MAX"
        )]
        {
            rem as u32
        }
    }

    pub(crate) fn to_decimal_string(&self) -> String {
        if self.limbs.is_empty() {
            return String::from("0");
        }
        let mut copy = self.clone();
        let mut chunks = Vec::new();
        while !copy.limbs.is_empty() {
            chunks.push(copy.div_rem_u32(1_000_000_000));
        }
        let mut out = String::with_capacity(chunks.len() * 9);
        if let Some((&top, rest)) = chunks.split_last() {
            push_u32(&mut out, top);
            for &chunk in rest.iter().rev() {
                push_nine_digits(&mut out, chunk);
            }
        }
        out
    }

    pub(crate) fn cmp(&self, other: &Self) -> Ordering {
        self.limbs
            .len()
            .cmp(&other.limbs.len())
            .then_with(|| self.limbs.iter().rev().cmp(other.limbs.iter().rev()))
    }
}

fn push_u32(out: &mut String, mut value: u32) {
    let mut buf = [b'0'; 10];
    let mut len = 0;
    loop {
        if let Some(slot) = buf.get_mut(len) {
            *slot = b'0' + u8::try_from(value % 10).unwrap_or(0);
            len += 1;
        }
        value /= 10;
        if value == 0 {
            break;
        }
    }
    for &byte in buf.get(..len).unwrap_or_default().iter().rev() {
        out.push(char::from(byte));
    }
}

fn push_nine_digits(out: &mut String, mut value: u32) {
    let mut buf = [b'0'; 9];
    for slot in buf.iter_mut().rev() {
        *slot = b'0' + u8::try_from(value % 10).unwrap_or(0);
        value /= 10;
    }
    for byte in buf {
        out.push(char::from(byte));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortest_digits_match_ieee_boundaries_and_subnormals() {
        for &value in &[
            f64::MIN_POSITIVE,
            f64::from_bits(1),
            1e-300,
            0.1,
            0.2,
            0.3,
            0.115,
            1.005,
            1.0,
            2.0,
            4.0,
            1234.5678,
            1e15,
            1e23,
            f64::MAX,
        ] {
            let (digits, exp10) = shortest_digits(value);
            let text = alloc::format!(
                "{}e{exp10}",
                core::str::from_utf8(&digits).expect("ascii digits")
            );
            let parsed: f64 = text.parse().expect("valid decimal");
            assert_eq!(
                parsed.to_bits(),
                value.to_bits(),
                "round-trip failed for {value} -> {text}"
            );
        }
    }

    #[test]
    fn scientific_formats_zero_and_exponents() {
        assert_eq!(format_scientific(0.0, '.'), "0e0", "zero");
        assert_eq!(format_scientific(1.0, '.'), "1e0", "one");
        assert_eq!(format_scientific(1.5e15, ','), "1,5e15", "comma separator");
        assert_eq!(format_scientific(1.5e-12, '.'), "1.5e-12", "negative exp");
    }

    #[test]
    fn round_decimal_digits_handles_zeros_ties_and_large_numbers() {
        assert_eq!(round_decimal_digits(0.0, 2), "0", "zero");
        assert_eq!(round_decimal_digits(0.1, 4), "1000", "padded zeros");
        assert_eq!(round_decimal_digits(0.001, 1), "0", "below half");
        assert_eq!(round_decimal_digits(0.125, 2), "13", "half rounds up");
        assert_eq!(round_decimal_digits(1.005, 2), "100", "binary below half");
        assert_eq!(round_decimal_digits(0.115, 2), "12", "binary above half");
        assert_eq!(
            round_decimal_digits(123_456_789_012.0, 0),
            "123456789012",
            "multi-chunk integer"
        );
        assert_eq!(round_decimal_digits(150.0, -2), "2", "negative decimals");
    }

    #[test]
    fn scale_pow10_handles_extremes_and_subnormals() {
        assert_eq!(scale_pow10(0.0, 10).to_bits(), 0.0_f64.to_bits(), "zero");
        assert!(scale_pow10(f64::NAN, 2).is_nan(), "nan");
        assert_eq!(
            scale_pow10(-2.5, 500).to_bits(),
            f64::NEG_INFINITY.to_bits(),
            "overflow"
        );
        assert_eq!(
            scale_pow10(2.5, -500).to_bits(),
            0.0_f64.to_bits(),
            "underflow"
        );
        assert_eq!(
            scale_pow10(1.0, -324).to_bits(),
            0.0_f64.to_bits(),
            "subnormal underflow"
        );
        assert_eq!(
            scale_pow10(5.0, -324).to_bits(),
            1,
            "smallest positive subnormal"
        );
        assert_eq!(
            scale_pow10(1.25, 3).to_bits(),
            1250.0_f64.to_bits(),
            "exact scaling"
        );
    }
}
