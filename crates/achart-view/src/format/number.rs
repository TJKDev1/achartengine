//! Numbers as text, for values and for axis ticks.

use alloc::format;
use alloc::string::String;

use achart_core::{ColumnMeta, Precision, Unit};

use super::{Grouping, Locale};

/// How to write a column's numbers: its precision and unit from [`ColumnMeta`], and whether
/// large numbers are shortened.
///
/// [`Locale::number`] writes values with it, and the numeric scales' `ticks` label their ticks
/// with it.
///
/// | Precision | `1234.5678` in US English |
/// |-----------|---------------------------|
/// | [`Precision::Auto`] | `1,234.5678`: as many decimals as the value needs, up to 9 |
/// | [`Precision::Decimals`]`(2)` | `1,234.57` |
/// | [`Precision::Step`]`(0.25)` | `1,234.57`: as many decimals as the step has |
///
/// Decimals round to the nearest digit, and a value exactly halfway between two goes to the
/// even one: 0.125 with two decimals is `0.12`. Most decimals have no exact `f64`, so 1.005 is
/// stored a hair below and shows as `1.00`. A negative value that rounds to zero shows without
/// its minus sign.
///
/// Values from 10¹⁵ up, and values with [`Precision::Auto`] so small that nine decimals show
/// only zeros, are written as `1.5e15` and `1.5e-12`. With [`Notation::Compact`], values from a
/// thousand up are written in thousands, millions, billions or trillions instead, whatever
/// the precision.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NumberFormat {
    /// How many decimals to show.
    pub precision: Precision,
    /// What to show after the number: [`Unit::Percent`] adds the locale's
    /// [`percent_sign`](Locale::percent_sign), and [`Unit::Label`] a space and the label. Axis
    /// ticks show the percent sign but not a label, which the app shows once by the axis.
    pub unit: Unit,
    /// Whether to shorten large numbers.
    pub notation: Notation,
}

impl NumberFormat {
    /// The format for a column with metadata `meta`, in standard notation.
    #[must_use]
    pub fn of(meta: &ColumnMeta) -> Self {
        Self {
            precision: meta.precision,
            unit: meta.unit.clone(),
            notation: Notation::Standard,
        }
    }
}

/// Whether large numbers are written in full or shortened.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Notation {
    /// Every digit of the whole part: `1,234,567`.
    #[default]
    Standard,
    /// Values from a thousand up as thousands, millions, billions or trillions with the
    /// locale's [`compact_suffixes`](Locale::compact_suffixes): `1.2M`, with at most one
    /// decimal and no trailing zero, so a million is `1M`. A value that rounds up to the next
    /// suffix takes it: 999,960 is `1M`. Smaller values are written as in `Standard`.
    Compact,
}

/// The most decimals [`Precision::Auto`] shows, and an axis before it switches to `1e-12`.
const MAX_DECIMALS: usize = 9;
/// Values at least this large are written as `1e15`, since their last digits aren't exact.
const SCIENTIFIC_FROM: f64 = 1e15;
/// Values from this one up are shortened in compact notation.
const COMPACT_FROM: f64 = 1e3;
/// What each compact suffix divides by, smallest first, and its power of ten.
const COMPACT_POWERS: [(f64, i32); 4] = [(1e3, 3), (1e6, 6), (1e9, 9), (1e12, 12)];

/// `value`, which must be finite, written as `format` says.
pub(super) fn write(locale: &Locale, value: f64, format: &NumberFormat) -> String {
    let number = if format.notation == Notation::Compact && value.abs() >= COMPACT_FROM {
        compact(locale, value)
    } else {
        standard(locale, value, format.precision)
    };
    match &format.unit {
        Unit::None => number,
        Unit::Percent => format!("{number}{}", locale.percent_sign),
        Unit::Label(label) => format!("{number} {label}"),
    }
}

/// The label of a tick at `value` on an axis whose steps are multiples of 10^`exponent`.
///
/// It has as many decimals as the step needs, or as `format`'s precision gives if that is
/// more, so an axis in steps of 0.5 reads `1.0`, `1.5`, `2.0`. Labels that would need more
/// than nine decimals, and values from 10¹⁵ up, are written as `1e-12`. With
/// [`Notation::Compact`], a tick from a thousand up has as many decimals as the step needs
/// after shortening: steps of 500,000 read `500K`, `1.0M`, `1.5M`.
pub(crate) fn axis_label(
    locale: &Locale,
    format: &NumberFormat,
    value: f64,
    exponent: i32,
) -> String {
    let number = if format.notation == Notation::Compact && value.abs() >= COMPACT_FROM {
        compact_tick(locale, value, exponent)
    } else {
        let step_decimals = usize::try_from(exponent.saturating_neg()).unwrap_or(0);
        standard_tick(locale, value, step_decimals.max(decimals(format.precision)))
    };
    match format.unit {
        Unit::Percent => format!("{number}{}", locale.percent_sign),
        Unit::None | Unit::Label(_) => number,
    }
}

/// `value` with the decimals `precision` gives, without a unit.
fn standard(locale: &Locale, value: f64, precision: Precision) -> String {
    if value.abs() >= SCIENTIFIC_FROM {
        return scientific(locale, value);
    }
    match precision {
        Precision::Auto => auto(locale, value),
        Precision::Decimals(_) | Precision::Step(_) => fixed(locale, value, decimals(precision)),
    }
}

/// `value` with as many decimals as it needs, up to [`MAX_DECIMALS`].
fn auto(locale: &Locale, value: f64) -> String {
    // Rust writes the fewest digits that read back as the same f64, never in `e` form.
    let shortest = format!("{}", value.abs());
    if fraction_digits(&shortest) <= MAX_DECIMALS {
        return digits(locale, value.is_sign_negative(), &shortest);
    }
    let rounded = format!("{:.MAX_DECIMALS$}", value.abs());
    let trimmed = trim_zero_decimals(&rounded);
    if trimmed == "0" {
        scientific(locale, value)
    } else {
        digits(locale, value.is_sign_negative(), trimmed)
    }
}

/// The label of an axis tick with `decimals` decimals.
fn standard_tick(locale: &Locale, value: f64, decimals: usize) -> String {
    if decimals <= MAX_DECIMALS && value.abs() < SCIENTIFIC_FROM {
        fixed(locale, value, decimals)
    } else if value == 0.0 {
        String::from("0")
    } else {
        scientific(locale, value)
    }
}

/// `value` in thousands, millions, billions or trillions, with at most one decimal. Its
/// magnitude must be at least [`COMPACT_FROM`].
fn compact(locale: &Locale, value: f64) -> String {
    let mut tier = compact_tier(value);
    let mut scaled = format!("{:.1}", value.abs() / compact_power(tier));
    // Rounding can carry 999.96 thousand up to 1000.0, which is a million.
    if scaled == "1000.0" && tier + 1 < COMPACT_POWERS.len() {
        tier += 1;
        scaled = format!("{:.1}", value.abs() / compact_power(tier));
    }
    let number = digits(
        locale,
        value.is_sign_negative(),
        trim_zero_decimals(&scaled),
    );
    format!("{number}{}", compact_suffix(locale, tier))
}

/// The compact label of an axis tick at `value`, whose magnitude must be at least
/// [`COMPACT_FROM`], on an axis in multiples of 10^`exponent`.
fn compact_tick(locale: &Locale, value: f64, exponent: i32) -> String {
    let tier = compact_tier(value);
    let (power, power_exponent) = COMPACT_POWERS.get(tier).copied().unwrap_or((1.0, 0));
    // Dividing by 10^power_exponent turns a step of 10^exponent into 10^(exponent -
    // power_exponent).
    let decimals = usize::try_from(power_exponent.saturating_sub(exponent)).unwrap_or(0);
    let number = fixed(locale, value / power, decimals);
    format!("{number}{}", compact_suffix(locale, tier))
}

/// The index into [`COMPACT_POWERS`] of the largest power at or below `value`'s magnitude.
fn compact_tier(value: f64) -> usize {
    COMPACT_POWERS
        .iter()
        .rposition(|&(power, _)| value.abs() >= power)
        .unwrap_or(0)
}

fn compact_power(tier: usize) -> f64 {
    COMPACT_POWERS.get(tier).map_or(1.0, |&(power, _)| power)
}

fn compact_suffix(locale: &Locale, tier: usize) -> &str {
    locale.compact_suffixes.get(tier).map_or("", String::as_str)
}

/// `value` rounded to `decimals` decimals.
fn fixed(locale: &Locale, value: f64, decimals: usize) -> String {
    digits(
        locale,
        value.is_sign_negative(),
        &format!("{:.decimals$}", value.abs()),
    )
}

/// `value` as `1.5e-12`, with the locale's decimal separator and minus sign.
fn scientific(locale: &Locale, value: f64) -> String {
    let mut text = String::new();
    if value.is_sign_negative() {
        text.push(locale.minus_sign);
    }
    for character in format!("{:e}", value.abs()).chars() {
        text.push(if character == '.' {
            locale.decimal_separator
        } else {
            character
        });
    }
    text
}

/// A number written by Rust without a sign, such as `1234.50`, in the locale's separators,
/// with a minus sign if `negative` and any digit isn't zero.
fn digits(locale: &Locale, negative: bool, number: &str) -> String {
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    let mut text = String::new();
    if negative && number.bytes().any(|byte| matches!(byte, b'1'..=b'9')) {
        text.push(locale.minus_sign);
    }
    for (index, digit) in whole.chars().enumerate() {
        let left = whole.len() - index;
        if index > 0 && starts_group(locale.grouping, left) {
            text.push(locale.group_separator);
        }
        text.push(digit);
    }
    if !fraction.is_empty() {
        text.push(locale.decimal_separator);
        text.push_str(fraction);
    }
    text
}

/// Whether a group separator goes before a digit that has `left` digits from it to the end of
/// the whole part, itself included.
const fn starts_group(grouping: Grouping, left: usize) -> bool {
    match grouping {
        Grouping::None => false,
        Grouping::Thousands => left.is_multiple_of(3),
        Grouping::Indian => left >= 3 && !left.is_multiple_of(2),
    }
}

/// The decimals `precision` asks for. [`Precision::Auto`] asks for none.
fn decimals(precision: Precision) -> usize {
    match precision {
        Precision::Auto => 0,
        Precision::Decimals(decimals) => usize::from(decimals),
        // Rust writes the step with the fewest digits that read back as it, so 0.1 is `0.1`
        // even though the f64 is a hair above.
        Precision::Step(step) => fraction_digits(&format!("{step}")),
    }
}

/// How many digits follow the `.` in a number Rust wrote.
fn fraction_digits(number: &str) -> usize {
    number
        .split_once('.')
        .map_or(0, |(_, fraction)| fraction.len())
}

/// `number` without trailing zero decimals, and without the `.` if none are left.
fn trim_zero_decimals(number: &str) -> &str {
    if number.contains('.') {
        number.trim_end_matches('0').trim_end_matches('.')
    } else {
        number
    }
}

#[cfg(test)]
mod tests;
