//! Numbers as text, for values and for axis ticks.

use alloc::format;
use alloc::string::String;

use achart_core::{ColumnMeta, Precision, Unit};

use super::{Grouping, Locale};
use crate::decimal::{format_scientific, round_decimal_digits};
use crate::scale::leading_exponent;

/// How to write a column's numbers: its precision and unit from [`ColumnMeta`], and whether
/// large numbers are shortened.
///
/// [`Locale::number`] writes values with it, and the numeric scales' `ticks` label their ticks
/// with it.
///
/// | Precision | `1234.5678` in US English |
/// |-----------|---------------------------|
/// | [`Precision::Auto`] | `1,234.568`: up to 7 significant digits and 9 decimals, without trailing zeros |
/// | [`Precision::Decimals`]`(2)` | `1,234.57` |
/// | [`Precision::Step`]`(0.25)` | `1,234.57`: as many decimals as the step has, and the value isn't rounded to the step |
///
/// `Auto` stops at 7 significant digits because a computed value, such as an average, has
/// about 16 significant digits and rarely ends early. 119.591203469 shows as `119.5912`.
/// 0.000123456789 would need 10 decimals for 7 digits, so the 9-decimal cap makes it
/// `0.000123457`. Seven digits
/// still write a quoted price in full, such as 43,251.37 or 1.08625. The whole part always
/// shows every digit, so 12,345,678.9 is `12,345,679`.
///
/// A step's decimals are those of [`Precision::fixed_decimals`]. Decimals past the ones the
/// `f64` needs to read back are zeros: 0.1 with 20 decimals is `0.10000000000000000000`.
///
/// [`min_decimals`](Self::min_decimals) raises the decimals of every precision, which a
/// chart uses so a value it reads out never shows fewer decimals than its axis.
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
    /// The fewest decimals to show, whatever the precision: `Auto` with 2 shows 1.5 as `1.50`.
    /// A chart sets it to its axis's [`tick_decimals`](crate::YScale::tick_decimals), so the
    /// legend never shows a value with fewer decimals than the axis beside it. Compact values
    /// from a thousand up and axis ticks don't use it.
    pub min_decimals: u8,
}

impl NumberFormat {
    /// The format for a column with metadata `meta`, in standard notation.
    #[must_use]
    pub fn of(meta: &ColumnMeta) -> Self {
        Self {
            precision: meta.precision,
            unit: meta.unit.clone(),
            notation: Notation::Standard,
            min_decimals: 0,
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
/// The significant digits [`Precision::Auto`] shows, counting the whole part, which always
/// shows in full (see [`NumberFormat`]).
const AUTO_SIGNIFICANT_DIGITS: i32 = 7;
/// Values that round to more whole digits than this, 10¹⁵ and up, are written as `1e15`, since
/// their last digits aren't exact.
const MAX_WHOLE_DIGITS: usize = 15;
/// Compact notation shortens values that round to more whole digits than this.
const MAX_COMPACT_WHOLE_DIGITS: usize = 3;
/// What each compact suffix divides by, smallest first, and its power of ten.
const COMPACT_POWERS: [(f64, i32); 4] = [(1e3, 3), (1e6, 6), (1e9, 9), (1e12, 12)];

/// `value`, which must be finite, written as `format` says.
pub(super) fn write(locale: &Locale, value: f64, format: &NumberFormat) -> String {
    let decimals = Decimals {
        precision: format.precision,
        min: usize::from(format.min_decimals),
        significant: AUTO_SIGNIFICANT_DIGITS,
    };
    let number = match format.notation {
        Notation::Standard => standard(locale, value, decimals),
        Notation::Compact => compact_or_standard(locale, value, decimals),
    };
    match &format.unit {
        Unit::None => number,
        Unit::Percent => format!("{number}{}", locale.percent_sign),
        Unit::Label(label) => format!("{number} {label}"),
    }
}

/// `value`, which must be finite, as [`Locale::plain_number`] writes it.
pub(super) fn write_plain(locale: &Locale, value: f64) -> String {
    let decimals = Decimals {
        precision: Precision::Auto,
        min: 0,
        // Enough digits for nine decimals on any value.
        significant: i32::MAX,
    };
    standard(locale, value, decimals)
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
            TickNotation::Standard {
                decimals: standard_tick_decimals(format.precision, exponent),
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

/// The decimals of standard tick labels in multiples of 10^`exponent`: as many as the step
/// needs, or as `precision` gives, up to [`MAX_DECIMALS`], if that is more.
fn standard_tick_decimals(precision: Precision, exponent: i32) -> usize {
    let step_decimals = usize::try_from(exponent.saturating_neg()).unwrap_or(0);
    step_decimals.max(decimals(precision).min(MAX_DECIMALS))
}

/// The decimals of the labels [`TickLabels::new`] gives ticks in multiples of 10^`exponent`:
/// 0 for compact notation and for labels written as `1e-12`, whose decimals aren't the
/// value's.
pub(crate) fn tick_decimals(format: &NumberFormat, exponent: i32) -> u8 {
    match format.notation {
        Notation::Standard => {
            let decimals = standard_tick_decimals(format.precision, exponent);
            u8::try_from(decimals)
                .ok()
                .filter(|&decimals| usize::from(decimals) <= MAX_DECIMALS)
                .unwrap_or(0)
        }
        Notation::Compact => 0,
    }
}

/// The decimals to write a value with: its column's precision, and at least `min`.
#[derive(Clone, Copy)]
struct Decimals {
    precision: Precision,
    min: usize,
    /// The most significant digits [`Precision::Auto`] shows.
    significant: i32,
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

/// `value` with the decimals `decimals` gives, without a unit.
fn standard(locale: &Locale, value: f64, decimals: Decimals) -> String {
    match unsigned(value.abs(), decimals) {
        Some(number) if whole_digits(&number) <= MAX_WHOLE_DIGITS => {
            digits(locale, value.is_sign_negative(), &number)
        }
        Some(_) | None => scientific(locale, value),
    }
}

/// `value` shortened if it rounds to a thousand or more, and in standard notation otherwise.
/// The test is on the rounded value, so 999.6 with no decimals is `1K` rather than `1,000`.
fn compact_or_standard(locale: &Locale, value: f64, decimals: Decimals) -> String {
    match unsigned(value.abs(), decimals) {
        Some(number) if whole_digits(&number) <= MAX_COMPACT_WHOLE_DIGITS => {
            digits(locale, value.is_sign_negative(), &number)
        }
        Some(_) => compact(locale, value),
        None => scientific(locale, value),
    }
}

/// `abs` with the decimals `decimals` gives, as digits and a `.`, or `None` if
/// [`Precision::Auto`] would show only zeros for a value that isn't zero.
fn unsigned(abs: f64, decimals: Decimals) -> Option<String> {
    let Decimals {
        precision,
        min,
        significant,
    } = decimals;
    match precision {
        Precision::Auto => {
            let shown = auto_decimals(abs, significant).max(min);
            let rounded = rounded(abs, shown);
            let trimmed = trim_zero_decimals(&rounded, shown - min);
            if abs > 0.0 && !has_nonzero_digit(trimmed) {
                None
            } else {
                Some(String::from(trimmed))
            }
        }
        Precision::Decimals(_) | Precision::Step(_) => {
            Some(rounded(abs, self::decimals(precision).max(min)))
        }
    }
}

/// The decimals that write `abs`, which must be finite and not negative, to `significant`
/// digits, up to [`MAX_DECIMALS`]: with 7, 2 for 12345.678, 4 for 119.59, and none past the
/// whole part for 12345678.9.
fn auto_decimals(abs: f64, significant: i32) -> usize {
    if abs == 0.0 {
        return 0;
    }
    let wanted = significant
        .saturating_sub(1)
        .saturating_sub(leading_exponent(abs));
    usize::try_from(wanted).map_or(0, |wanted| wanted.min(MAX_DECIMALS))
}

/// Whether `number`, written as digits and a `.`, has a digit other than zero.
fn has_nonzero_digit(number: &str) -> bool {
    number.bytes().any(|byte| matches!(byte, b'1'..=b'9'))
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
        trim_zero_decimals(&scaled(abs, tier, 1), 1),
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
    let body = format_scientific(value.abs(), locale.decimal_separator);
    if value.is_sign_negative() {
        let mut text = String::with_capacity(body.len() + locale.minus_sign.len_utf8());
        text.push(locale.minus_sign);
        text.push_str(&body);
        text
    } else {
        body
    }
}

/// A number written without a sign, such as `1234.50`, in the locale's separators, with a
/// minus sign if `negative` and any digit isn't zero.
fn digits(locale: &Locale, negative: bool, number: &str) -> String {
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    let mut text = String::new();
    if negative && has_nonzero_digit(number) {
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
    precision.fixed_decimals().map_or(0, usize::from)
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
    round_decimal_digits(abs, decimals)
}

/// The whole number `digits` divided by 10^`decimals`: `13` with one decimal is `1.3`, and
/// `5` with two is `0.05`.
fn with_point(digits: &str, decimals: usize) -> String {
    let digits = digits.trim_start_matches('0');
    let width = decimals + 1;
    let pad = width.saturating_sub(digits.len());
    let mut out = String::with_capacity(digits.len() + pad + usize::from(decimals > 0));
    for _ in 0..pad {
        out.push('0');
    }
    out.push_str(digits);
    if decimals != 0 {
        out.insert(out.len() - decimals, '.');
    }
    out
}

/// How many digits the whole part of `number`, written as digits and a `.`, has, leaving out
/// leading zeros: `0.5` has none and `1000.0` has four.
fn whole_digits(number: &str) -> usize {
    number
        .split('.')
        .next()
        .map_or(0, |whole| whole.trim_start_matches('0').len())
}

/// `number` without up to `most` trailing zero decimals, which it must have as many decimals
/// as. With none left it ends in the `.`, which [`digits`] leaves out.
fn trim_zero_decimals(number: &str, most: usize) -> &str {
    let zeros = number
        .bytes()
        .rev()
        .take(most)
        .take_while(|&byte| byte == b'0')
        .count();
    number.get(..number.len() - zeros).unwrap_or(number)
}

/// `decimals` as an `i32`. Decimals come from a `u8` or [`MAX_DECIMALS`], so they fit.
fn to_i32(decimals: usize) -> i32 {
    i32::try_from(decimals).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests;
