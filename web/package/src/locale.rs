//! The locale and time zone a page works out with `Intl` and `Date`, as plain values, turned into
//! the engine's (ADR 0019, ADR 0068).

use achart_core::Timestamp;
use achart_web::{Clock, DateOrder, Grouping, Locale, OffsetChange, ZoneOffsets, from_millis};

use crate::value::{counted, whole_number};

/// How many strings [`locale`] takes.
pub(crate) const LOCALE_FIELDS: usize = 27;

/// The locale that `fields` describe, in this order:
///
/// - the decimal separator, the group separator, and the grouping, `"none"`, `"thousands"` or
///   `"indian"`;
/// - the minus sign, the percent sign, and the suffixes of compact thousands, millions,
///   billions and trillions;
/// - what a missing value shows;
/// - the date order, `"ymd"`, `"mdy"` or `"dmy"`, the date separator and the time separator;
/// - the am and pm markers of a 12-hour clock, both empty for a 24-hour clock;
/// - the short names of the months from January to December.
///
/// The separators and the minus sign are one character each. Days and months below 10 get a
/// leading zero if `pad_day_and_month`.
///
/// # Errors
///
/// A message for the page if there aren't [`LOCALE_FIELDS`] fields or one doesn't fit.
pub(crate) fn locale(fields: Vec<String>, pad_day_and_month: bool) -> Result<Locale, String> {
    let found = fields.len();
    if found != LOCALE_FIELDS {
        return Err(format!("a locale has {LOCALE_FIELDS} fields, not {found}"));
    }
    let mut iter = fields.into_iter();
    let mut next = || iter.next().unwrap_or_default();
    let decimal_separator = one_char("decimal separator", &next())?;
    let group_separator = one_char("group separator", &next())?;
    let grouping = grouping_of(&next())?;
    let minus_sign = one_char("minus sign", &next())?;
    let percent_sign = next();
    let compact_suffixes = [next(), next(), next(), next()];
    let missing = next();
    let date_order = date_order_of(&next())?;
    let date_separator = one_char("date separator", &next())?;
    let time_separator = one_char("time separator", &next())?;
    let am = next();
    let pm = next();
    let month_names = core::array::from_fn(|_| next());
    Ok(Locale {
        decimal_separator,
        group_separator,
        grouping,
        minus_sign,
        percent_sign,
        compact_suffixes,
        missing,
        date_order,
        date_separator,
        pad_day_and_month,
        time_separator,
        clock: clock_of(am, pm),
        month_names,
    })
}

/// The zone whose UTC offset is `initial_seconds`, changing to `offsets[i]` seconds at
/// `times[i]`, milliseconds since the Unix epoch.
///
/// # Errors
///
/// A message for the page if `times` and `offsets` differ in length, a time isn't one the chart
/// can show, an offset isn't a whole number of seconds, or the zone refuses the offsets, as
/// [`ZoneOffsets::new`] does.
pub(crate) fn zone(
    initial_seconds: f64,
    times: &[f64],
    offsets: &[f64],
) -> Result<ZoneOffsets, String> {
    if times.len() != offsets.len() {
        return Err(format!(
            "a zone needs an offset for each time of change, not {} for {}",
            counted(offsets.len(), "offset"),
            counted(times.len(), "time")
        ));
    }
    let mut changes = Vec::with_capacity(times.len());
    for (&millis, &seconds) in times.iter().zip(offsets) {
        changes.push(OffsetChange {
            at: time_of(millis)?,
            offset_seconds: seconds_of(seconds)?,
        });
    }
    ZoneOffsets::new(seconds_of(initial_seconds)?, changes).map_err(|error| error.to_string())
}

/// The one character of `text`, the locale's `field`.
fn one_char(field: &str, text: &str) -> Result<char, String> {
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(only), None) => Ok(only),
        (None | Some(_), _) => Err(format!("a locale's {field} is one character, not `{text}`")),
    }
}

/// The grouping `name` names.
fn grouping_of(name: &str) -> Result<Grouping, String> {
    match name {
        "none" => Ok(Grouping::None),
        "thousands" => Ok(Grouping::Thousands),
        "indian" => Ok(Grouping::Indian),
        other => Err(format!(
            "a locale's grouping is `none`, `thousands` or `indian`, not `{other}`"
        )),
    }
}

/// The date order `name` names.
fn date_order_of(name: &str) -> Result<DateOrder, String> {
    match name {
        "ymd" => Ok(DateOrder::YearMonthDay),
        "mdy" => Ok(DateOrder::MonthDayYear),
        "dmy" => Ok(DateOrder::DayMonthYear),
        other => Err(format!(
            "a locale's date order is `ymd`, `mdy` or `dmy`, not `{other}`"
        )),
    }
}

/// A 12-hour clock with the markers `am` and `pm`, or a 24-hour clock if both are empty.
fn clock_of(am: String, pm: String) -> Clock {
    if am.is_empty() && pm.is_empty() {
        Clock::TwentyFourHour
    } else {
        Clock::TwelveHour { am, pm }
    }
}

/// The time `millis` milliseconds after the Unix epoch.
fn time_of(millis: f64) -> Result<Timestamp, String> {
    from_millis(millis)
        .ok_or_else(|| format!("{} isn't a time a zone can change at", js_number(millis)))
}

/// `seconds` as a UTC offset in whole seconds.
fn seconds_of(seconds: f64) -> Result<i32, String> {
    whole_number(seconds)
        .and_then(|whole| i32::try_from(whole).ok())
        .ok_or_else(|| {
            format!(
                "a UTC offset is a whole number of seconds, not {}",
                js_number(seconds)
            )
        })
}

/// Formats a JS `f64` for error messages without pulling `core::num::flt2dec` into the lite
/// `.wasm` (#527).
pub(crate) fn js_number(value: f64) -> String {
    if value.is_nan() {
        return String::from("NaN");
    }
    if value.is_infinite() {
        return String::from(if value.is_sign_negative() {
            "-inf"
        } else {
            "inf"
        });
    }
    let abs = value.abs();
    let sign = if value.is_sign_negative() && abs > 0.0 {
        "-"
    } else {
        ""
    };
    if abs.fract() == 0.0 && abs < 1e19 {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "checked finite non-negative integer below 1e19 (< u64::MAX)"
        )]
        let whole = abs as u64;
        return format!("{sign}{whole}");
    }
    if abs < 1e12 {
        let scaled = (abs * 1_000_000.0).round();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "abs < 1e12 so abs * 1e6 < 1e18 < u64::MAX"
        )]
        let units = scaled as u64;
        let whole = units / 1_000_000;
        let mut frac = units % 1_000_000;
        if frac == 0 {
            return format!("{sign}{whole}");
        }
        let mut out = format!("{sign}{whole}.");
        let mut scale = 100_000;
        while frac != 0 && scale > 0 {
            let digit = u8::try_from(frac / scale).unwrap_or(0);
            out.push(char::from(b'0' + digit));
            frac %= scale;
            scale /= 10;
        }
        return out;
    }
    format!("{sign}1e+19+")
}

#[cfg(test)]
mod tests;
