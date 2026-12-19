//! Dates and times of day as text.

use alloc::format;
use alloc::string::String;

use achart_core::calendar::{Date, date_from_days};

use super::{Clock, DateOrder, Locale};
use crate::zone::NANOS_PER_SECOND;

/// Which parts of a time a label shows. The examples are in US English.
///
/// Time ticks choose them by their step, and an app chooses them for a tooltip, often by the
/// bars' interval.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeParts {
    /// `2026`
    Year,
    /// `Mar 2026`, with the locale's [`month_names`](Locale::month_names). A locale whose
    /// [`date_order`](Locale::date_order) puts the year first gets the year and the month's
    /// number instead, in its date separator and padding: `2026-03` in ISO 8601.
    Month,
    /// `Mar`, from the locale's [`month_names`](Locale::month_names), in every date order.
    MonthName,
    /// `Mar 15`, or `15 Mar` in a locale whose [`date_order`](Locale::date_order) puts the day
    /// first. A locale that puts the year first gets the month's and day's numbers instead, in
    /// its date separator and padding: `03-15` in ISO 8601.
    MonthAndDay,
    /// `3/15/2026`
    Date,
    /// The time of day: `2:30 PM`.
    Clock(ClockPrecision),
    /// The date, a space and the time of day: `3/15/2026 2:30 PM`.
    DateAndClock(ClockPrecision),
}

impl TimeParts {
    /// Whether the label shows a time of day.
    pub(super) const fn shows_clock(self) -> bool {
        match self {
            Self::Year | Self::Month | Self::MonthName | Self::MonthAndDay | Self::Date => false,
            Self::Clock(_) | Self::DateAndClock(_) => true,
        }
    }
}

/// The finest unit a time of day shows. The examples use a 24-hour clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockPrecision {
    /// `14:30`
    Minute,
    /// `14:30:15`
    Second,
    /// `14:30:15.250`, with the locale's decimal separator.
    Millisecond,
    /// `14:30:15.250125`
    Microsecond,
    /// `14:30:15.250125375`
    Nanosecond,
}

const MINUTE: i64 = 60 * NANOS_PER_SECOND;
const HOUR: i64 = 60 * MINUTE;

/// The time `time_of_day` nanoseconds after the start of the day `days` days after
/// 1970-01-01, showing `parts`.
pub(super) fn write(locale: &Locale, days: i64, time_of_day: i64, parts: TimeParts) -> String {
    let date = date_from_days(days);
    match parts {
        TimeParts::Year => format!("{:04}", date.year),
        TimeParts::Month => month_text(locale, date),
        TimeParts::MonthName => month_name(locale, date).into(),
        TimeParts::MonthAndDay => month_and_day_text(locale, date),
        TimeParts::Date => date_text(locale, date),
        TimeParts::Clock(precision) => clock_text(locale, time_of_day, precision),
        TimeParts::DateAndClock(precision) => format!(
            "{} {}",
            date_text(locale, date),
            clock_text(locale, time_of_day, precision)
        ),
    }
}

/// A UTC offset as `+05:45` or `-05:00`, with seconds when it has any, as some offsets from
/// before 1970 do: `+00:19:32`.
///
/// The separator is always `:`, as in ISO 8601, since a locale's `.` would read as decimals
/// after a time such as `14.30.15.250`.
pub(super) fn offset_text(locale: &Locale, offset_seconds: i32) -> String {
    let sign = if offset_seconds < 0 {
        locale.minus_sign
    } else {
        '+'
    };
    let total = offset_seconds.unsigned_abs();
    let (hours, minutes, seconds) = (total / 3600, total / 60 % 60, total % 60);
    let hours_and_minutes = format!("{sign}{hours:02}:{minutes:02}");
    match seconds {
        0 => hours_and_minutes,
        _ => format!("{hours_and_minutes}:{seconds:02}"),
    }
}

/// The month and year of `date`: in a locale that writes the year first, the year and the
/// month's number in the locale's separator and padding, and otherwise the month's name and
/// the year.
fn month_text(locale: &Locale, date: Date) -> String {
    match locale.date_order {
        DateOrder::YearMonthDay => {
            let month = if locale.pad_day_and_month {
                format!("{:02}", date.month)
            } else {
                format!("{}", date.month)
            };
            format!("{:04}{}{month}", date.year, locale.date_separator)
        }
        DateOrder::MonthDayYear | DateOrder::DayMonthYear => {
            format!("{} {:04}", month_name(locale, date), date.year)
        }
    }
}

/// The month and day of `date`: numbers in a locale that writes the year first, and otherwise
/// the month's name and the day in the locale's order.
fn month_and_day_text(locale: &Locale, date: Date) -> String {
    let mut out = String::with_capacity(8);
    match locale.date_order {
        DateOrder::YearMonthDay => {
            let width = if locale.pad_day_and_month { 2 } else { 1 };
            push_int(&mut out, date.month, width);
            out.push(locale.date_separator);
            push_int(&mut out, date.day, width);
        }
        DateOrder::MonthDayYear => {
            out.push_str(month_name(locale, date));
            out.push(' ');
            push_int(&mut out, date.day, 1);
        }
        DateOrder::DayMonthYear => {
            push_int(&mut out, date.day, 1);
            out.push(' ');
            out.push_str(month_name(locale, date));
        }
    }
    out
}

/// The locale's short name for `date`'s month.
fn month_name(locale: &Locale, date: Date) -> &str {
    let index = usize::try_from(date.month - 1).unwrap_or(0);
    locale.month_names.get(index).map_or("", String::as_str)
}

/// `date` in the locale's order, separator and padding.
fn date_text(locale: &Locale, date: Date) -> String {
    let mut out = String::with_capacity(12);
    let sep = locale.date_separator;
    let width = if locale.pad_day_and_month { 2 } else { 1 };
    match locale.date_order {
        DateOrder::YearMonthDay => {
            push_int(&mut out, date.year, 4);
            out.push(sep);
            push_int(&mut out, date.month, width);
            out.push(sep);
            push_int(&mut out, date.day, width);
        }
        DateOrder::MonthDayYear => {
            push_int(&mut out, date.month, width);
            out.push(sep);
            push_int(&mut out, date.day, width);
            out.push(sep);
            push_int(&mut out, date.year, 4);
        }
        DateOrder::DayMonthYear => {
            push_int(&mut out, date.day, width);
            out.push(sep);
            push_int(&mut out, date.month, width);
            out.push(sep);
            push_int(&mut out, date.year, 4);
        }
    }
    out
}

fn push_int(out: &mut String, value: i64, width: usize) {
    let mut digits = [b'0'; 20];
    let mut len = 0;
    let mut rem = value.unsigned_abs();
    for slot in &mut digits {
        *slot = b'0' + u8::try_from(rem % 10).unwrap_or(0);
        len += 1;
        rem /= 10;
        if rem == 0 {
            break;
        }
    }
    let sign_len = usize::from(value < 0);
    if value < 0 {
        out.push('-');
    }
    for _ in (len + sign_len)..width {
        out.push('0');
    }
    for &byte in digits.get(..len).unwrap_or_default().iter().rev() {
        out.push(char::from(byte));
    }
}

/// The time of day `time_of_day` nanoseconds after midnight, down to `precision`.
fn clock_text(locale: &Locale, time_of_day: i64, precision: ClockPrecision) -> String {
    let hour = time_of_day / HOUR;
    let minute = time_of_day / MINUTE % 60;
    let second = time_of_day / NANOS_PER_SECOND % 60;
    let nanos = time_of_day % NANOS_PER_SECOND;
    let separator = locale.time_separator;
    let mut text = match locale.clock {
        Clock::TwentyFourHour => format!("{hour:02}{separator}{minute:02}"),
        // Hour 0 is 12 AM and hour 12 is 12 PM.
        Clock::TwelveHour { .. } => format!("{}{separator}{minute:02}", (hour + 11) % 12 + 1),
    };
    if precision != ClockPrecision::Minute {
        text = format!("{text}{separator}{second:02}");
    }
    let fraction = match precision {
        ClockPrecision::Minute | ClockPrecision::Second => None,
        ClockPrecision::Millisecond => Some(format!("{:03}", nanos / 1_000_000)),
        ClockPrecision::Microsecond => Some(format!("{:06}", nanos / 1_000)),
        ClockPrecision::Nanosecond => Some(format!("{nanos:09}")),
    };
    if let Some(fraction) = fraction {
        text.push(locale.decimal_separator);
        text.push_str(&fraction);
    }
    if let Clock::TwelveHour { am, pm } = &locale.clock {
        text.push(' ');
        text.push_str(if hour < 12 { am } else { pm });
    }
    text
}

#[cfg(test)]
mod tests;
