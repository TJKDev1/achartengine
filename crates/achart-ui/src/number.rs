//! A number field's text: shown with as many decimals as its step, and read back.
//!
//! Every plugin that links achart-ui links this module, through the number field's input
//! handling, whether it shows a number field or not. So it writes and reads decimals with
//! integer arithmetic: `format!("{value:.2}")` and `str::parse::<f64>` would link core's float
//! formatting and parsing, which #732 measured at 16.7 KB of the app's gzipped shell. The text
//! is the same as theirs, to the digit.

use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// The most decimals a number field shows.
const MAX_DECIMALS: usize = 10;

/// Powers of ten up to 10^22, the largest that an `f64` holds exactly.
const POWERS_OF_TEN: [f64; 23] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
    1e17, 1e18, 1e19, 1e20, 1e21, 1e22,
];

/// 2^53: every whole number up to it is an exact `f64`.
const EXACT_WHOLE: u64 = 1 << 53;

/// `value` with as many decimals as `step` has: `14` for a step of 1, `0.25` for a step of
/// 0.05.
pub(crate) fn format(value: f64, step: f64) -> String {
    fixed(value, decimals(step))
}

/// `value` moved by `by`, a step up or a step down, rounded to the step's decimals and kept
/// within the limits. It is kept within them after rounding, since rounding can carry a value
/// past a limit that has more decimals than the step.
pub(crate) fn stepped(value: f64, by: f64, (min, max): (f64, f64)) -> f64 {
    within(rounded(value + by, by), min, max)
}

/// The number `text` holds, rounded to the step's decimals and then kept within the limits,
/// or `None` if it holds no finite number.
///
/// It reads what `str::parse::<f64>` reads, with `.` as the decimal point whatever the
/// locale, and an optional sign and exponent: `-1.5`, `.5`, `2.`, `1e3`. A number too large for
/// an `f64` is `None`.
pub(crate) fn parse(text: &str, step: f64, (min, max): (f64, f64)) -> Option<f64> {
    let value = read(text.trim()).filter(|value| value.is_finite())?;
    Some(within(rounded(value, step), min, max))
}

/// `value` kept from `min` to `max`, with `max` winning when the limits cross: the `f64` twin of
/// [`crate::within`].
fn within(value: f64, min: f64, max: f64) -> f64 {
    value.max(min).min(max)
}

/// `value` written with `decimals` decimals, as `format!("{value:.decimals$}")` writes it: the
/// exact value rounded half to even, a `-` on every negative value, even one that rounds to
/// zero, and `NaN`, `inf` and `-inf` as Rust names them. `decimals` is at most
/// [`MAX_DECIMALS`], here and in the helpers below.
fn fixed(value: f64, decimals: usize) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    let sign = if value.is_sign_negative() { "-" } else { "" };
    if value.is_infinite() {
        return format!("{sign}inf");
    }
    let digits = scaled(value, decimals)
        .map_or_else(|| large_digits(value, decimals), |whole| whole.to_string());
    let digits = format!("{digits:0>width$}", width = decimals + 1);
    let (whole, fraction) = digits.split_at(digits.len() - decimals);
    if decimals == 0 {
        format!("{sign}{whole}")
    } else {
        format!("{sign}{whole}.{fraction}")
    }
}

/// `value`'s magnitude times 10^`decimals`, rounded to a whole number with ties to even, or
/// `None` when it may not fit a `u128`.
///
/// A finite `f64` is exactly `mantissa × 2^exponent`, with the mantissa below 2^53. Times
/// 10^10 that is below 2^87, so the scaled mantissa fits a `u128`, and the power of two is a
/// shift whose bits shifted out decide the rounding.
fn scaled(value: f64, decimals: usize) -> Option<u128> {
    let (mantissa, exponent) = mantissa_and_exponent(value);
    let scaled = u128::from(mantissa) * 10_u128.pow(u32::try_from(decimals).ok()?);
    if exponent >= 0 {
        // Below 2^87, so a shift of up to 40 stays below 2^127.
        return (exponent <= 40).then(|| scaled << exponent);
    }
    let shift = exponent.unsigned_abs();
    if shift >= 128 {
        // Below 2^87, so less than half of 2^127: it rounds to 0.
        return Some(0);
    }
    let whole = scaled >> shift;
    let rest = scaled - (whole << shift);
    let half = 1_u128 << (shift - 1);
    let up = rest > half || (rest == half && whole % 2 == 1);
    Some(whole + u128::from(up))
}

/// The magnitude of a finite `value` as `(mantissa, exponent)`, worth `mantissa × 2^exponent`.
fn mantissa_and_exponent(value: f64) -> (u64, i32) {
    const FRACTION_BITS: u64 = (1 << 52) - 1;
    let bits = value.to_bits();
    let fraction = bits & FRACTION_BITS;
    // The exponent field has 11 bits, so the cast loses nothing.
    let biased = ((bits >> 52) & 0x7ff) as i32;
    if biased == 0 {
        (fraction, -1074)
    } else {
        // The bias is 1023, and the 52 fraction bits make the mantissa a whole number.
        (fraction + (1 << 52), biased - 1023 - 52)
    }
}

/// The base of [`large_digits`]' limbs: nine decimal digits each.
const BASE: u64 = 1_000_000_000;

/// The decimal digits of `value` × 10^`decimals` for a `value` of 2^93 or more, too large for
/// [`scaled`]. It works in base-10^9 limbs.
fn large_digits(value: f64, decimals: usize) -> String {
    let (mantissa, exponent) = mantissa_and_exponent(value);
    // Least significant first, each below BASE. The mantissa is at least 2^52, so the top limb
    // isn't 0, and multiplying keeps it so.
    let mut limbs = Vec::from([mantissa % BASE, mantissa / BASE]);
    // A limb times 2^29 plus a carry stays below 2^64.
    let shift = exponent.unsigned_abs();
    for _ in 0..shift / 29 {
        multiply(&mut limbs, 1 << 29);
    }
    multiply(&mut limbs, 1 << (shift % 29));
    multiply(&mut limbs, 10_u64.pow(u32::try_from(decimals).unwrap_or(0)));
    let Some((top, rest)) = limbs.split_last() else {
        return String::new();
    };
    let rest = rest.iter().rev().map(|limb| format!("{limb:09}"));
    core::iter::once(top.to_string()).chain(rest).collect()
}

/// Multiplies base-10^9 `limbs` by `by`, at most 10^10: a limb times it plus the carry stays
/// below 2^64.
fn multiply(limbs: &mut Vec<u64>, by: u64) {
    let mut carry = 0;
    for limb in limbs.iter_mut() {
        let product = *limb * by + carry;
        *limb = product % BASE;
        carry = product / BASE;
    }
    // The carry is below 2^64 / 10^9, so it adds at most two limbs.
    if carry > 0 {
        limbs.push(carry % BASE);
    }
    if carry / BASE > 0 {
        limbs.push(carry / BASE);
    }
}

/// `value` rounded to the step's decimals, so steps of 0.1 give 0.3 rather than
/// 0.30000000000000004: the `f64` nearest to the text [`format`] writes.
fn rounded(value: f64, step: f64) -> f64 {
    rounded_to(value, decimals(step))
}

/// How many decimals `step` has as Rust writes it, at most [`MAX_DECIMALS`].
///
/// Rust writes the fewest digits that read back as the same `f64`, so this is the fewest
/// decimals that round to `step` again.
fn decimals(step: f64) -> usize {
    if !step.is_finite() {
        return 0;
    }
    (0..MAX_DECIMALS)
        .find(|&decimals| rounded_to(step, decimals).to_bits() == step.to_bits())
        .unwrap_or(MAX_DECIMALS)
}

/// The `f64` nearest to `value` written with `decimals` decimals.
///
/// The decimal is `whole / 10^decimals`. While `whole` is at most 2^53 both it and the power of
/// ten are exact `f64`s, and one division rounds their quotient to the nearest `f64`, as reading
/// the text would. Past 2^53 the gap between neighbouring `f64`s is wider than a step of the
/// last decimal, so rounding to it moves `value` by less than half that gap, and the nearest
/// `f64` is `value` itself.
fn rounded_to(value: f64, decimals: usize) -> f64 {
    if !value.is_finite() {
        return value;
    }
    let Some(whole) = scaled(value, decimals).and_then(|whole| u64::try_from(whole).ok()) else {
        return value;
    };
    if whole > EXACT_WHOLE {
        return value;
    }
    let power = POWERS_OF_TEN.get(decimals).copied().unwrap_or(1.0);
    #[expect(
        clippy::cast_precision_loss,
        reason = "whole is at most 2^53, which an f64 holds exactly"
    )]
    let magnitude = whole as f64 / power;
    if value.is_sign_negative() {
        -magnitude
    } else {
        magnitude
    }
}

/// The most significant digits [`Decimal::digits`] keeps: 19 fit a `u64`.
const MAX_DIGITS: usize = 19;

/// The largest decimal exponent [`exact`] takes: 5^27 is below 2^63.
const MAX_EXACT_EXPONENT: u32 = 27;

/// A decimal number read from text: `digits × 10^exponent`, with `digits` holding the first
/// [`MAX_DIGITS`] significant digits.
struct Decimal {
    negative: bool,
    digits: u64,
    exponent: i64,
    /// Whether nonzero significant digits past those were dropped.
    cut: bool,
}

/// The `f64` that `text` holds, as `str::parse::<f64>` reads it, or `None` if it isn't a
/// number. Infinity and NaN, which only lead [`parse`] to `None`, aren't read.
///
/// The `f64` is the nearest to the text's value whenever the text has at most 19 significant
/// digits and its decimal exponent, counted from the last digit, is within ±27: anything a
/// person types, or pastes from a program's output. Past that it is within 4 units in the last
/// place.
fn read(text: &str) -> Option<f64> {
    let decimal = read_decimal(text)?;
    let exact = if decimal.cut {
        None
    } else {
        exact(decimal.digits, decimal.exponent)
    };
    let magnitude = exact.unwrap_or_else(|| approximate(decimal.digits, decimal.exponent));
    Some(if decimal.negative {
        -magnitude
    } else {
        magnitude
    })
}

/// The sign, digits and exponent of `text`, which is `[+-]digits[.digits][e[+-]digits]` with a
/// digit on at least one side of the point.
fn read_decimal(text: &str) -> Option<Decimal> {
    let (negative, unsigned) = split_sign(text)?;
    let (number, exponent) = match unsigned.find(['e', 'E']) {
        Some(at) => (unsigned.get(..at)?, read_exponent(unsigned.get(at + 1..)?)?),
        None => (unsigned, 0),
    };
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    if (whole.is_empty() && fraction.is_empty()) || !all_digits(whole) || !all_digits(fraction) {
        return None;
    }
    let mut decimal = Decimal {
        negative,
        digits: 0,
        exponent,
        cut: false,
    };
    let mut kept = 0;
    let whole_digits = whole.bytes().map(|digit| (digit, Part::Whole));
    let fraction_digits = fraction.bytes().map(|digit| (digit, Part::Fraction));
    for (digit, part) in whole_digits.chain(fraction_digits) {
        let digit = u64::from(digit - b'0');
        if kept == MAX_DIGITS {
            decimal.cut |= digit != 0;
            // A whole digit dropped still makes the number ten times larger.
            if part == Part::Whole {
                decimal.exponent += 1;
            }
            continue;
        }
        // Leading zeros aren't significant.
        if decimal.digits > 0 || digit != 0 {
            decimal.digits = decimal.digits * 10 + digit;
            kept += 1;
        }
        // The digits are read as a whole number, so each fraction digit read is a tenth.
        if part == Part::Fraction {
            decimal.exponent -= 1;
        }
    }
    Some(decimal)
}

/// Which side of the decimal point a digit is on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Whole,
    Fraction,
}

/// An exponent's `[+-]digits`, held at ±100,000, past which every `f64` is 0 or infinite.
fn read_exponent(text: &str) -> Option<i64> {
    let (negative, digits) = split_sign(text)?;
    if digits.is_empty() || !all_digits(digits) {
        return None;
    }
    let exponent = digits.bytes().fold(0_i64, |exponent, digit| {
        (exponent * 10 + i64::from(digit - b'0')).min(100_000)
    });
    Some(if negative { -exponent } else { exponent })
}

/// Whether `text` starts with `-`, and the rest after a `-` or `+`.
fn split_sign(text: &str) -> Option<(bool, &str)> {
    match text.as_bytes().first() {
        Some(b'-') => Some((true, text.get(1..)?)),
        Some(b'+') => Some((false, text.get(1..)?)),
        _ => Some((false, text)),
    }
}

/// Whether every character of `text` is an ASCII digit; an empty `text` is.
fn all_digits(text: &str) -> bool {
    text.bytes().all(|byte| byte.is_ascii_digit())
}

/// The `f64` nearest to `digits × 10^exponent`, or `None` when the exponent is past
/// ±[`MAX_EXACT_EXPONENT`].
///
/// 10^e is 5^e × 2^e, and a power of two only moves an `f64`'s exponent. So the digits are
/// multiplied by 5^e, or divided by it with bits to spare, in a `u128`, which converts to the
/// nearest `f64`; the power of two is then exact.
fn exact(digits: u64, exponent: i64) -> Option<f64> {
    if digits == 0 {
        return Some(0.0);
    }
    let power = u32::try_from(exponent.unsigned_abs())
        .ok()
        .filter(|&power| power <= MAX_EXACT_EXPONENT)?;
    let fives = 5_u128.pow(power);
    let power = i32::try_from(power).ok()?;
    if exponent >= 0 {
        // Below 2^64 × 2^63, so it fits.
        return Some(to_f64(u128::from(digits) * fives) * power_of_two(power));
    }
    // Shifted to the top of the u128, so the quotient keeps at least 64 bits, past the 53 an
    // f64 keeps. A remainder sets the lowest bit, which then only breaks a tie the right way.
    let shift = digits.leading_zeros() + 64;
    let scaled = u128::from(digits) << shift;
    let quotient = (scaled / fives) | u128::from(!scaled.is_multiple_of(fives));
    let shift = i32::try_from(shift).ok()?;
    Some(to_f64(quotient) * power_of_two(-power - shift))
}

/// The `f64` nearest to `whole`.
fn to_f64(whole: u128) -> f64 {
    #[expect(
        clippy::cast_precision_loss,
        reason = "the cast rounds to the nearest f64, which is the point"
    )]
    let nearest = whole as f64;
    nearest
}

/// 2^`exponent`, for an exponent from -1022 to 1023.
fn power_of_two(exponent: i32) -> f64 {
    let biased = u64::try_from(exponent + 1023).unwrap_or(0);
    f64::from_bits(biased << 52)
}

/// `digits × 10^exponent` within a few units in the last place: the digits as the nearest `f64`,
/// then the power of ten in steps of 10^22, each of which rounds once.
fn approximate(digits: u64, exponent: i64) -> f64 {
    let power_of_ten = |exponent: u64| {
        usize::try_from(exponent)
            .ok()
            .and_then(|exponent| POWERS_OF_TEN.get(exponent).copied())
            .unwrap_or(1.0)
    };
    // 19 digits and an exponent past ±350 leave the range of an f64 on either side.
    let exponent = exponent.clamp(-400, 400);
    let size = exponent.unsigned_abs();
    let steps = usize::try_from(size / 22).unwrap_or(0);
    let powers = core::iter::repeat_n(22, steps).chain([size % 22]);
    let mut magnitude = to_f64(u128::from(digits));
    for power in powers {
        if exponent < 0 {
            magnitude /= power_of_ten(power);
        } else {
            magnitude *= power_of_ten(power);
        }
    }
    magnitude
}

#[cfg(test)]
mod tests;
