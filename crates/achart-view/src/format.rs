//! Numbers and times as text in the user's locale (ADR 0019).
//!
//! The engine bundles no locale data. The app fills a [`Locale`] from the OS, and
//! `Locale::default()` is US English, so a chart works without a host. Axis ticks, the
//! crosshair's labels and the app's own tooltips all format through it.

use alloc::string::String;

use achart_core::Timestamp;

use crate::zone::{ZoneOffsets, local_day_and_time};

mod number;
mod time;

pub use number::{Notation, NumberFormat};
pub(crate) use number::{TickLabels, tick_decimals};
pub use time::{ClockPrecision, TimeParts};

/// How the user's locale writes numbers, dates and times.
///
/// The fields are plain values the app reads from the OS. The default is US English:
/// `1,234.5`, `3/15/2026` and `2:30 PM`. A German user's locale would have `,` and `.` as the
/// separators, [`DateOrder::DayMonthYear`] with `.` and padded days and months, and a 24-hour
/// clock: `1.234,5`, `15.03.2026` and `14:30`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Locale {
    /// Between the whole part of a number and its decimals: `.` in `1.5`.
    pub decimal_separator: char,
    /// Between groups of digits in the whole part: `,` in `1,234`.
    pub group_separator: char,
    /// Which digits of the whole part [`group_separator`](Self::group_separator) splits.
    pub grouping: Grouping,
    /// Before a negative number: `-`, or `−` (U+2212) in locales that use the true minus.
    pub minus_sign: char,
    /// After a percentage: `%`, or `\u{a0}%` with a no-break space in locales that space it.
    pub percent_sign: String,
    /// After a compact number, for thousands, millions, billions and trillions: `K`, `M`, `B`
    /// and `T` in English. Include a leading space if the locale writes one.
    pub compact_suffixes: [String; 4],
    /// What to show for a missing value, or one that is NaN or infinite.
    pub missing: String,
    /// The order of a date's year, month and day.
    pub date_order: DateOrder,
    /// Between the parts of a date: `/` in `3/15/2026`.
    pub date_separator: char,
    /// Whether days and months below 10 get a leading zero: `03/05/2026` rather than
    /// `3/5/2026`.
    pub pad_day_and_month: bool,
    /// Between hours, minutes and seconds: `:` in `14:30`.
    pub time_separator: char,
    /// A 12- or 24-hour clock.
    pub clock: Clock,
    /// Short month names from January to December: `Mar` in `Mar 2026` and `Mar 15`. Time
    /// ticks on the first of a month show the name alone.
    pub month_names: [String; 12],
}

/// Which digits of a number's whole part are grouped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grouping {
    /// No grouping: `1234567`.
    None,
    /// Groups of three: `1,234,567`.
    Thousands,
    /// Three, then twos, as in India: `12,34,567`.
    Indian,
}

/// The order of a date's parts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateOrder {
    /// `2026-03-15`, as in ISO 8601, Chinese and Japanese.
    YearMonthDay,
    /// `3/15/2026`, as in the US.
    MonthDayYear,
    /// `15.03.2026`, as in most of Europe.
    DayMonthYear,
}

/// How a locale writes the hour.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Clock {
    /// Hours 00 to 23 with a leading zero: `09:30`, `14:30`.
    TwentyFourHour,
    /// Hours 1 to 12 without a leading zero, then a space and `am` or `pm`: `9:30 AM`,
    /// `12:00 PM` at noon and `12:00 AM` at midnight.
    TwelveHour {
        /// After times before noon.
        am: String,
        /// After times from noon.
        pm: String,
    },
}

impl Default for Locale {
    fn default() -> Self {
        Self {
            decimal_separator: '.',
            group_separator: ',',
            grouping: Grouping::Thousands,
            minus_sign: '-',
            percent_sign: String::from("%"),
            compact_suffixes: ["K", "M", "B", "T"].map(String::from),
            missing: String::from("—"),
            date_order: DateOrder::MonthDayYear,
            date_separator: '/',
            pad_day_and_month: false,
            time_separator: ':',
            clock: Clock::TwelveHour {
                am: String::from("AM"),
                pm: String::from("PM"),
            },
            month_names: [
                "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
            ]
            .map(String::from),
        }
    }
}

impl Locale {
    /// `value` written as `format` says, or [`missing`](Self::missing) if it is `None`, NaN
    /// or infinite.
    ///
    /// ```
    /// use achart_core::{ColumnMeta, Precision, Unit};
    /// use achart_view::{Locale, NumberFormat};
    ///
    /// let meta = ColumnMeta { precision: Precision::Step(0.25), ..ColumnMeta::default() };
    /// let price = NumberFormat::of(&meta);
    /// assert_eq!(Locale::default().number(Some(-1234.5), &price), "-1,234.50");
    /// ```
    ///
    /// See [`NumberFormat`] for the decimals each precision gives and for compact numbers.
    #[must_use]
    pub fn number(&self, value: Option<f64>, format: &NumberFormat) -> String {
        match value.filter(|value| value.is_finite()) {
            Some(value) => number::write(self, value, format),
            None => self.missing.clone(),
        }
    }

    /// `value` with as many decimals as it needs, up to 9, and no unit, or
    /// [`missing`](Self::missing) if it is `None`, NaN or infinite. Values from 10¹⁵ up, and
    /// values so small that nine decimals show only zeros, are written as `1.5e15` and
    /// `1.5e-12`.
    ///
    /// For a message that quotes a value as it was given, such as a setting out of its range.
    /// [`Precision::Auto`](achart_core::Precision::Auto) stops at 7 significant digits, which
    /// would round `1770000000000.5` to `1770000000001`.
    ///
    /// ```
    /// use achart_view::Locale;
    ///
    /// assert_eq!(Locale::default().plain_number(Some(1234.567_891)), "1,234.567891");
    /// ```
    #[must_use]
    pub fn plain_number(&self, value: Option<f64>) -> String {
        match value.filter(|value| value.is_finite()) {
            Some(value) => number::write_plain(self, value),
            None => self.missing.clone(),
        }
    }

    /// `time` as local time in `zone`, showing `parts`.
    ///
    /// ```
    /// use achart_core::Timestamp;
    /// use achart_view::{ClockPrecision, Locale, TimeParts, ZoneOffsets};
    ///
    /// // 2026-03-15 14:30 UTC.
    /// let time = Timestamp(1_773_585_000_000_000_000);
    /// let parts = TimeParts::DateAndClock(ClockPrecision::Minute);
    /// assert_eq!(Locale::default().time(time, &ZoneOffsets::UTC, parts), "3/15/2026 2:30 PM");
    /// ```
    #[must_use]
    pub fn time(&self, time: Timestamp, zone: &ZoneOffsets, parts: TimeParts) -> String {
        let (days, time_of_day) = local_day_and_time(time, zone.offset_seconds_at(time));
        time::write(self, days, time_of_day, parts)
    }

    /// A UTC offset of `offset_seconds` as a status bar names a time zone by it: `UTC+02:00`,
    /// `UTC+05:45`, with the locale's [`minus_sign`](Self::minus_sign) west of UTC, and `UTC`
    /// alone for an offset of 0.
    ///
    /// ```
    /// use achart_view::Locale;
    ///
    /// let locale = Locale::default();
    /// assert_eq!(locale.utc_offset(7200), "UTC+02:00");
    /// assert_eq!(locale.utc_offset(-16_200), "UTC-04:30");
    /// assert_eq!(locale.utc_offset(0), "UTC");
    /// ```
    #[must_use]
    pub fn utc_offset(&self, offset_seconds: i32) -> String {
        match offset_seconds {
            0 => String::from("UTC"),
            _ => alloc::format!("UTC{}", time::offset_text(self, offset_seconds)),
        }
    }

    /// Like [`time`](Self::time), plus the UTC offset when `zone` shows this time of day twice.
    ///
    /// The offset tells apart two instants that the crosshair and tooltips would otherwise
    /// label the same, as when clocks go back. It is written `+02:00`, with the locale's
    /// [`minus_sign`](Self::minus_sign) and its seconds when it has any. Labels without a time of
    /// day never get one. The check is exact to the nanosecond, so a zone that changes partway
    /// through a minute, as some did before 1970, can give one minute's label with the offset
    /// and the same minute's label without it.
    ///
    /// ```
    /// use achart_core::Timestamp;
    /// use achart_view::{ClockPrecision, Locale, OffsetChange, TimeParts, ZoneOffsets};
    ///
    /// // Berlin goes from UTC+2 to UTC+1 at 2026-10-25 01:00 UTC, so 02:30 happens twice.
    /// let berlin = ZoneOffsets::new(
    ///     2 * 3600,
    ///     vec![OffsetChange { at: Timestamp(1_792_890_000_000_000_000), offset_seconds: 3600 }],
    /// )?;
    /// let parts = TimeParts::Clock(ClockPrecision::Minute);
    /// let first = Timestamp(1_792_888_200_000_000_000); // 00:30 UTC
    /// let second = Timestamp(1_792_891_800_000_000_000); // 01:30 UTC
    /// let locale = Locale::default();
    /// assert_eq!(locale.unambiguous_time(first, &berlin, parts), "2:30 AM +02:00");
    /// assert_eq!(locale.unambiguous_time(second, &berlin, parts), "2:30 AM +01:00");
    /// # Ok::<(), achart_view::ZoneError>(())
    /// ```
    #[must_use]
    pub fn unambiguous_time(
        &self,
        time: Timestamp,
        zone: &ZoneOffsets,
        parts: TimeParts,
    ) -> String {
        let mut text = self.time(time, zone, parts);
        if parts.shows_clock() && zone.local_time_repeats(time) {
            text.push(' ');
            text.push_str(&time::offset_text(self, zone.offset_seconds_at(time)));
        }
        text
    }
}

/// Locales for the view's tests.
#[cfg(test)]
pub(crate) mod testing {
    use super::{Clock, DateOrder, Grouping, Locale};
    use alloc::string::String;

    /// ISO 8601 dates and times, with numbers as Rust writes them: `1234.5`, `2026-03-15` and
    /// `14:30`.
    pub(crate) fn iso() -> Locale {
        Locale {
            grouping: Grouping::None,
            date_order: DateOrder::YearMonthDay,
            date_separator: '-',
            pad_day_and_month: true,
            clock: Clock::TwentyFourHour,
            ..Locale::default()
        }
    }

    /// German: `1.234,5`, `15.03.2026` and `14:30`.
    pub(crate) fn german() -> Locale {
        Locale {
            decimal_separator: ',',
            group_separator: '.',
            grouping: Grouping::Thousands,
            minus_sign: '-',
            percent_sign: String::from("\u{a0}%"),
            compact_suffixes: ["\u{a0}Tsd.", "\u{a0}Mio.", "\u{a0}Mrd.", "\u{a0}Bio."]
                .map(String::from),
            missing: String::from("k. A."),
            date_order: DateOrder::DayMonthYear,
            date_separator: '.',
            pad_day_and_month: true,
            time_separator: ':',
            clock: Clock::TwentyFourHour,
            month_names: [
                "Jan.", "Feb.", "März", "Apr.", "Mai", "Jun.", "Jul.", "Aug.", "Sept.", "Okt.",
                "Nov.", "Dez.",
            ]
            .map(String::from),
        }
    }
}
