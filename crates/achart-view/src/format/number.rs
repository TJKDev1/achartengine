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
/// | [`Precision::Step`]`(0.25)` | `1,234.57`: as many decimals as the step has, and the value isn't rounded to the step |
///
/// A step's decimals are the fewest, up to 9, that write it to within a rounding error, so a
/// step computed as 0.1 × 3 has one. Decimals past the ones the `f64` needs to read back are
/// zeros: 0.1 with 20 decimals is `0.10000000000000000000`.
///
/// Decimals round to the nearest digit, and a value exactly halfway between two rounds away
/// from zero: 0.125 with two decimals is `0.13`, and -2.5 with none is `-3`. The rounding is
/// on the exact value of the `f64`, which for most decimals is a hair off: 1.005 is stored a
/// hair below and shows as `1.00`, and 0.115 a hair above and shows as `0.12`. A negative
/// value that rounds to zero shows without its minus sign.
///
/// Values that round to 10¹⁵ or more, and values with [`Precision::Auto`] so small that nine
/// decimals show only zeros, are written as `1.5e15` and `1.5e-12`. With
/// [`Notation::Compact`], values that round to a thousand or more are written in thousands,
/// millions, billions or trillions instead, whatever the precision.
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
    /// Values that round to a thousand or more as thousands, millions, billions or trillions
    /// with the locale's [`compact_suffixes`](Locale::compact_suffixes): `1.2M`.
    ///
    /// A value takes the suffix that fits it, with at most one decimal and no trailing zero,
    /// so a million is `1M`. A value that rounds up to the next suffix takes it: 999,960 is
    /// `1M`, and 999.6 with no decimals is `1K`. Smaller values are written as in `Standard`.
    ///
    /// The ticks of an axis share one suffix and one number of decimals instead, chosen from
    /// the largest tick and the step: steps of 500 from 999,000 to 1,001,000 read `999.0K`,
    /// `999.5K`, `1,000.0K`, `1,000.5K` and `1,001.0K`.
    Compact,
}

/// The most decimals [`Precision::Auto`] shows, a step gives, and an axis shows before it
/// switches to `1e-12`.
const MAX_DECIMALS: usize = 9;
/// Values that round to more whole digits than this, 10¹⁵ and up, are written as `1e15`, since
/// their last digits aren't exact.
const MAX_WHOLE_DIGITS: usize = 15;
/// Compact notation shortens values that round to more whole digits than this.
const MAX_COMPACT_WHOLE_DIGITS: usize = 3;
/// What each compact suffix divides by, smallest first, and its power of ten.
const COMPACT_POWERS: [(f64, i32); 4] = [(1e3, 3), (1e6, 6), (1e9, 9), (1e12, 12)];

/// `value`, which must be finite, written as `format` says.
pub(super) fn write(locale: &Locale, value: f64, format: &NumberFormat) -> String {
    let number = match format.notation {
        Notation::Standard => standard(locale, value, format.precision),
        Notation::Compact => compact_or_standard(locale, value, format.precision),
    };
    match &format.unit {
        Unit::None => number,
        Unit::Percent => format!("{number}{}", locale.percent_sign),
        Unit::Label(label) => format!("{number} {label}"),
    }
}

/// The labels of one axis's ticks, which share a notation and a number of decimals.
pub(crate) struct TickLabels<'a> {
    locale: &'a Locale,
    percent: bool,
    notation: TickNotation,
}

/// How an axis writes its ticks.
#[derive(Clone, Copy)]
enum TickNotation {
    /// Every digit of the whole part and `decimals` decimals, or `1e-12` past
    /// [`MAX_DECIMALS`].
    Standard { decimals: usize },
    /// Shortened with the suffix of `COMPACT_POWERS[tier]` and `decimals` decimals.
    Compact { tier: usize, decimals: usize },
}

impl<'a> TickLabels<'a> {
    /// Labels for ticks in multiples of 10^`exponent`, the largest of which has magnitude
    /// `largest`.
    ///
    /// They have as many decimals as the step needs, or as `format`'s precision gives if that
    /// is more, so an axis in steps of 0.5 reads `1.0`, `1.5`, `2.0`. Labels that would need
    /// more than nine decimals, and values from 10¹⁵ up, are written as `1e-12`.
    ///
    /// With [`Notation::Compact`], every tick takes the suffix of the largest power at or
    /// below `largest` that leaves the step at most one decimal: steps of 500,000 read `0.5M`,
    /// `1.0M`, `1.5M`. An axis whose step would need more decimals, such as 1,000 to 1,001 in
    /// steps of 0.2, is written in standard notation.
    pub(crate) fn new(
        locale: &'a Locale,
        format: &NumberFormat,
        largest: f64,
        exponent: i32,
    ) -> Self {
        let compact = match format.notation {
            Notation::Standard => None,
            Notation::Compact => axis_tier(largest, exponent),
        };
        let notation = if let Some((tier, power_exponent)) = compact {
            TickNotation::Compact {
                tier,
                // Dividing by 10^power_exponent turns a step of 10^exponent into
                // 10^(exponent - power_exponent).
                decimals: usize::try_from(power_exponent.saturating_sub(exponent)).unwrap_or(0),
            }
        } else {
            let step_decimals = usize::try_from(exponent.saturating_neg()).unwrap_or(0);
            TickNotation::Standard {
                decimals: step_decimals.max(decimals(format.precision).min(MAX_DECIMALS)),
            }
        };
        Self {
            locale,
            percent: format.unit == Unit::Percent,
            notation,
        }
    }

    /// The label of the tick at `value`, with a percent sign if the unit is a percentage. A
    /// [`Unit::Label`] isn't shown: the app shows it once by the axis.
    pub(crate) fn label(&self, value: f64) -> String {
        let number = match self.notation {
            TickNotation::Standard { decimals } => standard_tick(self.locale, value, decimals),
            TickNotation::Compact { tier, decimals } => {
                compact_in(self.locale, value, tier, decimals)
            }
        };
        if self.percent {
            format!("{number}{}", self.locale.percent_sign)
        } else {
            number
        }
    }
}

/// The index into [`COMPACT_POWERS`] and the exponent of the largest power at or below
/// `largest` that leaves a step of 10^`exponent` at most one decimal, if there is one.
fn axis_tier(largest: f64, exponent: i32) -> Option<(usize, i32)> {
    let tier = COMPACT_POWERS
        .iter()
        .rposition(|&(power, power_exponent)| {
            largest >= power && power_exponent <= exponent.saturating_add(1)
        })?;
    COMPACT_POWERS
        .get(tier)
        .map(|&(_, power_exponent)| (tier, power_exponent))
}

/// `value` with the decimals `precision` gives, without a unit.
fn standard(locale: &Locale, value: f64, precision: Precision) -> String {
    match unsigned(value.abs(), precision) {
        Some(number) if whole_digits(&number) <= MAX_WHOLE_DIGITS => {
            digits(locale, value.is_sign_negative(), &number)
        }
        Some(_) | None => scientific(locale, value),
    }
}

/// `value` shortened if it rounds to a thousand or more, and in standard notation otherwise.
/// The test is on the rounded value, so 999.6 with no decimals is `1K` rather than `1,000`.
fn compact_or_standard(locale: &Locale, value: f64, precision: Precision) -> String {
    match unsigned(value.abs(), precision) {
        Some(number) if whole_digits(&number) <= MAX_COMPACT_WHOLE_DIGITS => {
            digits(locale, value.is_sign_negative(), &number)
        }
        Some(_) => compact(locale, value),
        None => scientific(locale, value),
    }
}

/// `abs` with the decimals `precision` gives, as digits and a `.`, or `None` if
/// [`Precision::Auto`] would show only zeros for a value that isn't zero.
fn unsigned(abs: f64, precision: Precision) -> Option<String> {
    match precision {
        Precision::Auto => {
            let rounded = rounded(abs, MAX_DECIMALS);
            let trimmed = trim_zero_decimals(&rounded);
            if trimmed == "0" && abs > 0.0 {
                None
            } else {
                Some(String::from(trimmed))
            }
        }
        Precision::Decimals(_) | Precision::Step(_) => Some(rounded(abs, decimals(precision))),
    }
}

/// The label of an axis tick with `decimals` decimals.
fn standard_tick(locale: &Locale, value: f64, decimals: usize) -> String {
    if decimals > MAX_DECIMALS {
        return if value == 0.0 {
            String::from("0")
        } else {
            scientific(locale, value)
        };
    }
    let number = rounded(value.abs(), decimals);
    if whole_digits(&number) <= MAX_WHOLE_DIGITS {
        digits(locale, value.is_sign_negative(), &number)
    } else {
        scientific(locale, value)
    }
}

/// `value` in thousands, millions, billions or trillions, with at most one decimal. Its
/// magnitude must round to a thousand or more.
fn compact(locale: &Locale, value: f64) -> String {
    let abs = value.abs();
    let mut tier = COMPACT_POWERS
        .iter()
        .rposition(|&(power, _)| abs >= power)
        .unwrap_or(0);
    // Rounding can carry 999.96 thousand up to 1000.0, which is a million.
    if whole_digits(&scaled(abs, tier, 1)) > MAX_COMPACT_WHOLE_DIGITS
        && tier + 1 < COMPACT_POWERS.len()
    {
        tier += 1;
    }
    let number = digits(
        locale,
        value.is_sign_negative(),
        trim_zero_decimals(&scaled(abs, tier, 1)),
    );
    format!("{number}{}", compact_suffix(locale, tier))
}

/// `value` in the unit of `COMPACT_POWERS[tier]` with `decimals` decimals, and its suffix.
fn compact_in(locale: &Locale, value: f64, tier: usize, decimals: usize) -> String {
    let number = digits(
        locale,
        value.is_sign_negative(),
        &scaled(value.abs(), tier, decimals),
    );
    format!("{number}{}", compact_suffix(locale, tier))
}

/// `abs` divided by `COMPACT_POWERS[tier]`, with `decimals` decimals. It rounds `abs` itself,
/// because the quotient would round twice: 1150 / 1000 is the `f64` just below 1.15.
fn scaled(abs: f64, tier: usize, decimals: usize) -> String {
    let power_exponent = COMPACT_POWERS
        .get(tier)
        .map_or(0, |&(_, exponent)| exponent);
    let decimals_of_abs = to_i32(decimals).saturating_sub(power_exponent);
    with_point(&round_digits(abs, decimals_of_abs), decimals)
}

fn compact_suffix(locale: &Locale, tier: usize) -> &str {
    locale.compact_suffixes.get(tier).map_or("", String::as_str)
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

/// A number written without a sign, such as `1234.50`, in the locale's separators, with a
/// minus sign if `negative` and any digit isn't zero.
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
        Precision::Step(step) => step_decimals(step),
    }
}

/// The fewest decimals, up to [`MAX_DECIMALS`], that write `step`, which must be positive.
///
/// A step that comes from arithmetic is a hair off its decimal: 0.1 × 3 is
/// 0.30000000000000004, whose shortest form has 17 decimals. So `step × 10^d` counts as a
/// whole number when it is within a few rounding errors of one.
fn step_decimals(step: f64) -> usize {
    let mut scaled = step;
    for decimals in 0..MAX_DECIMALS {
        if (scaled - libm::round(scaled)).abs() <= scaled * 16.0 * f64::EPSILON {
            return decimals;
        }
        scaled *= 10.0;
    }
    MAX_DECIMALS
}

/// `abs`, which must be finite and not negative, rounded to `decimals` decimals, as digits and
/// a `.`.
fn rounded(abs: f64, decimals: usize) -> String {
    with_point(&round_digits(abs, to_i32(decimals)), decimals)
}

/// `abs`, which must be finite and not negative, rounded to a multiple of 10^-`decimals`, as
/// the digits of that multiple: 1.25 to one decimal is `13`, and 1250 to the hundred is `13`.
///
/// Halves round away from zero, as in spreadsheets and trading terminals. The rounding is on
/// the exact binary value of the `f64`, so only a value exactly halfway is a tie: 0.125 is
/// one and rounds to 0.13. 0.115 is stored as 0.11500000000000000499, above the tie, and
/// rounds to 0.12, and 1.005 is stored as 1.00499999999999989 and rounds to 1.00.
fn round_digits(abs: f64, decimals: i32) -> String {
    let text = exact_text(abs, decimals);
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    let all = format!("{whole}{fraction}");
    let keep = i64::try_from(whole.len())
        .unwrap_or(i64::MAX)
        .saturating_add(i64::from(decimals));
    // A cut before the first digit drops all of them, and the first dropped digit is then an
    // unwritten leading zero, so the value rounds to zero.
    let Ok(keep) = usize::try_from(keep) else {
        return String::from("0");
    };
    let Some((kept, dropped)) = all.split_at_checked(keep) else {
        return format!("{all}{}", "0".repeat(keep - all.len()));
    };
    if dropped.bytes().next().is_some_and(|digit| digit >= b'5') {
        increment(kept)
    } else {
        String::from(kept)
    }
}

/// `abs` written with every digit that can decide its rounding to `decimals` decimals.
fn exact_text(abs: f64, decimals: i32) -> String {
    // The fewest digits that read back as `abs`. When they fit in `decimals`, rounding
    // changes nothing, and padding them with zeros leaves out the binary noise: 0.1 with 20
    // decimals is 0.10000000000000000000, not 0.10000000000000000555.
    let shortest = format!("{abs}");
    if usize::try_from(decimals).is_ok_and(|decimals| fraction_digits(&shortest) <= decimals) {
        return shortest;
    }
    // Otherwise every digit of the exact value, which Rust writes exactly. Rounding to a
    // shorter length first could turn 0.12449 into 0.1245, and that into a tie.
    format!("{abs:.*}", exact_decimals(abs))
}

/// How many decimals `abs`'s exact value has, which is how many bits its binary fraction has:
/// 0.125 has three.
fn exact_decimals(abs: f64) -> usize {
    // A subnormal f64's lowest bit is 2^-1074. Scaling by a power of two is exact.
    (0..=1074_u16)
        .find(|&bits| libm::modf(libm::scalbn(abs, i32::from(bits))).0 == 0.0)
        .map_or(1074, usize::from)
}

/// The whole number `digits` plus one: `129` gives `130`, `99` gives `100`, and an empty
/// string gives `1`.
fn increment(digits: &str) -> String {
    let rest = digits.trim_end_matches('9');
    let zeros = "0".repeat(digits.len() - rest.len());
    let mut chars = rest.chars();
    match chars.next_back().and_then(|last| last.to_digit(10)) {
        // The digit before the nines isn't a 9, so it goes up by one without a carry.
        Some(last) => format!("{}{}{zeros}", chars.as_str(), last + 1),
        None => format!("1{zeros}"),
    }
}

/// The whole number `digits` divided by 10^`decimals`: `13` with one decimal is `1.3`, and
/// `5` with two is `0.05`.
fn with_point(digits: &str, decimals: usize) -> String {
    let digits = digits.trim_start_matches('0');
    let padded = format!("{digits:0>width$}", width = decimals + 1);
    let (whole, fraction) = padded
        .split_at_checked(padded.len() - decimals)
        .unwrap_or((&padded, ""));
    if fraction.is_empty() {
        String::from(whole)
    } else {
        format!("{whole}.{fraction}")
    }
}

/// How many digits the whole part of `number`, written as digits and a `.`, has, leaving out
/// leading zeros: `0.5` has none and `1000.0` has four.
fn whole_digits(number: &str) -> usize {
    number
        .split('.')
        .next()
        .map_or(0, |whole| whole.trim_start_matches('0').len())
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

/// `decimals` as an `i32`. Decimals come from a `u8` or [`MAX_DECIMALS`], so they fit.
fn to_i32(decimals: usize) -> i32 {
    i32::try_from(decimals).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests;
