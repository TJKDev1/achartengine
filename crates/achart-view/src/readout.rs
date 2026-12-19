//! A value as a price header shows it: written as its column's format says, with how far it
//! moved since a reference: the previous session's close, a day before or the row before
//! (ADR 0064, ADR 0076).

use alloc::string::String;

use achart_core::Precision;
use achart_core::Unit;

use crate::{Locale, NumberFormat};

/// The decimals a change in percent shows: `+1.92%`.
const PERCENT_DECIMALS: u8 = 2;

/// A value and its change since a reference, each written in a locale, for a header that
/// styles the change apart from the value, as `96,631.9 +1,822.2 +1.92%`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Readout {
    /// The value, or the locale's [`missing`](Locale::missing) text when there is none.
    pub value: String,
    /// The change since the reference, or `None` when the value or the reference's is
    /// missing.
    pub change: Option<ReadoutChange>,
}

/// How far a value moved since a reference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadoutChange {
    /// The difference, with the value's decimals and a `+` when it rose: `+1,822.2`.
    pub amount: String,
    /// The difference as a percentage of the reference's value, with two decimals and a `+`
    /// when it rose: `+1.92%`. `None` when the reference's value is 0, since no percentage of
    /// it exists.
    pub percent: Option<String>,
    /// Whether the value rose, fell or stayed, which a header colours the change by.
    pub direction: ChangeDirection,
    /// What the change is measured from, which the shell labels in its own words.
    pub since: ChangeSince,
}

/// What a readout's change is measured from (ADR 0064).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeSince {
    /// The row before the one shown: the reference when neither of the others reaches.
    Bar,
    /// The previous session's close: the last row before the open of the shown row's session.
    /// Used when the chart has sessions.
    SessionClose,
    /// The last row at or before 24 hours before the shown row, for a market that is always
    /// open.
    Day,
}

/// Whether a value rose, fell or stayed since its reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeDirection {
    /// Above the reference's value.
    Up,
    /// Below the reference's value.
    Down,
    /// Equal to the reference's value.
    Flat,
}

impl Readout {
    /// The value of `(value, reference)` written in `locale` as `format` says, with its change
    /// since `reference`, whose kind `since` names.
    ///
    /// The change compares the two values as they are, so a rise too small for `format`'s
    /// decimals shows as `+0.00` and still goes [`Up`](ChangeDirection::Up).
    ///
    /// ```
    /// use achart_core::Precision;
    /// use achart_view::{ChangeDirection, ChangeSince, Locale, NumberFormat, Readout};
    ///
    /// let price = NumberFormat { precision: Precision::Decimals(1), ..NumberFormat::default() };
    /// let values = (Some(96_631.9), Some(94_809.7));
    /// let readout = Readout::new(&Locale::default(), values, ChangeSince::SessionClose, &price);
    /// assert_eq!(readout.value, "96,631.9");
    /// let change = readout.change.unwrap();
    /// assert_eq!((change.amount.as_str(), change.percent.as_deref()), ("+1,822.2", Some("+1.92%")));
    /// assert_eq!(change.direction, ChangeDirection::Up);
    /// ```
    #[must_use]
    pub fn new(
        locale: &Locale,
        (value, reference): (Option<f64>, Option<f64>),
        since: ChangeSince,
        format: &NumberFormat,
    ) -> Self {
        let finite = |value: Option<f64>| value.filter(|value| value.is_finite());
        let change = finite(value)
            .zip(finite(reference))
            .map(|(value, reference)| {
                ReadoutChange::new(locale, (value, reference), since, format)
            });
        Self {
            value: locale.number(value, format),
            change,
        }
    }
}

impl ReadoutChange {
    /// How far `value` moved from `reference`, both finite.
    fn new(
        locale: &Locale,
        (value, reference): (f64, f64),
        since: ChangeSince,
        format: &NumberFormat,
    ) -> Self {
        let amount = value - reference;
        let direction = if value > reference {
            ChangeDirection::Up
        } else if value < reference {
            ChangeDirection::Down
        } else {
            ChangeDirection::Flat
        };
        let percent_format = NumberFormat {
            precision: Precision::Decimals(PERCENT_DECIMALS),
            unit: Unit::Percent,
            ..NumberFormat::default()
        };
        // Divide by `reference.abs()`, so the percent has the amount's sign even when `reference`
        // is negative.
        let percent = (reference != 0.0).then(|| {
            signed(
                locale,
                amount / reference.abs() * 100.0,
                &percent_format,
                direction,
            )
        });
        Self {
            amount: signed(locale, amount, format, direction),
            percent,
            direction,
            since,
        }
    }
}

/// `value` written in `locale` as `format` says, with a `+` before it when it went `Up`. The
/// locale writes its own minus sign before a fall.
fn signed(
    locale: &Locale,
    value: f64,
    format: &NumberFormat,
    direction: ChangeDirection,
) -> String {
    let text = locale.number(Some(value), format);
    match direction {
        ChangeDirection::Up => alloc::format!("+{text}"),
        ChangeDirection::Down | ChangeDirection::Flat => text,
    }
}

#[cfg(test)]
mod tests;
