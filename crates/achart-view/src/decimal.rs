//! Exact decimal scaling and formatting on `f64` without `core::num::dec2flt` or `flt2dec`
//! tables in the lite `.wasm` (#527).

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

    let (mut q, mut rem) = num.div_rem_u64(&den);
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

    pub(crate) fn div_rem_u64(&self, den: &Self) -> (u64, Self) {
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

    pub(crate) fn cmp(&self, other: &Self) -> Ordering {
        self.limbs
            .len()
            .cmp(&other.limbs.len())
            .then_with(|| self.limbs.iter().rev().cmp(other.limbs.iter().rev()))
    }
}
