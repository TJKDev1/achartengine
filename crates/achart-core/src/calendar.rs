//! Conversion between days since the Unix epoch and calendar dates, in UTC.
//!
//! The algorithms are Howard Hinnant's `days_from_civil` and `civil_from_days`
//! (<https://howardhinnant.github.io/date_algorithms.html>). They use the proleptic Gregorian
//! calendar and only integer arithmetic, so they give the same answer on every platform.
//!
//! [`Timestamp::from_date`](crate::Timestamp::from_date) uses them, and so do the time scale's
//! ticks and labels in `achart-view`. The functions work for dates far outside the years a
//! `Timestamp` covers, which a tick past the last timestamp needs.

/// A calendar date in the proleptic Gregorian calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Date {
    /// The year, which may be 0 or negative: year 0 is 1 BC.
    pub year: i64,
    /// 1 to 12.
    pub month: i64,
    /// 1 to 31.
    pub day: i64,
}

/// Nanoseconds in a day. Timestamps ignore leap seconds, as Unix time does.
pub const NANOS_PER_DAY: i64 = 86_400 * 1_000_000_000;

// The calendar repeats every 400 years, which are 146,097 days.
const DAYS_PER_ERA: i64 = 146_097;
// Days from 0000-03-01 to 1970-01-01. The algorithms count from March so that the leap day
// falls at the end of their year.
const EPOCH_SHIFT: i64 = 719_468;

/// Days since 1970-01-01 of a date.
///
/// The month must be 1 to 12; a day past the end of its month rolls into the next month. Years
/// beyond about ±2×10¹⁶ overflow, which is far past any timestamp.
#[must_use]
pub fn days_from_date(date: Date) -> i64 {
    let year = if date.month <= 2 {
        date.year - 1
    } else {
        date.year
    };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_from_march = (date.month + 9) % 12;
    let day_of_year = (153 * month_from_march + 2) / 5 + date.day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * DAYS_PER_ERA + day_of_era - EPOCH_SHIFT
}

/// The date `days` days after 1970-01-01.
///
/// `days` must be at most `i64::MAX - 719_468`, because the arithmetic counts from March of
/// year 0.
#[must_use]
pub fn date_from_days(days: i64) -> Date {
    let days = days + EPOCH_SHIFT;
    let era = days.div_euclid(DAYS_PER_ERA);
    let day_of_era = days - era * DAYS_PER_ERA;
    // 1460, 36,524 and 146,096 correct for the leap days of the 4-, 100- and 400-year cycles
    // (Hinnant's `civil_from_days`).
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = if month_from_march < 10 {
        month_from_march + 3
    } else {
        month_from_march - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    Date { year, month, day }
}

#[cfg(test)]
mod tests {
    use super::{Date, date_from_days, days_from_date};

    #[test]
    fn known_dates() {
        let cases = [
            (0, (1970, 1, 1)),
            (-1, (1969, 12, 31)),
            (59, (1970, 3, 1)),
            (11_016, (2000, 2, 29)),
            (11_017, (2000, 3, 1)),
            (19_782, (2024, 2, 29)),
            (20_513, (2026, 3, 1)),
            // The first and last days a `Timestamp` can hold.
            (-106_752, (1677, 9, 21)),
            (106_751, (2262, 4, 11)),
        ];
        for (days, (year, month, day)) in cases {
            let date = Date { year, month, day };
            assert_eq!(days_from_date(date), days, "days of {date:?}");
            assert_eq!(date_from_days(days), date, "date of day {days}");
        }
    }

    #[test]
    fn every_day_a_timestamp_can_hold_round_trips() {
        let mut previous = date_from_days(-106_753);
        for days in -106_752..=106_751 {
            let date = date_from_days(days);
            assert_eq!(days_from_date(date), days, "round trip of day {days}");
            let next_day = date.day == previous.day + 1 && date.month == previous.month;
            let next_month = date.day == 1 && date.month == previous.month % 12 + 1;
            assert!(next_day || next_month, "{date:?} follows {previous:?}");
            previous = date;
        }
    }
}
