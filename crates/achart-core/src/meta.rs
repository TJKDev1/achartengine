//! Column metadata: how to show a column's values, and what their licence allows (DESIGN §5,
//! ADR 0016).

use alloc::string::String;

/// How to show a column's values, and what may be done with them.
///
/// The default shows values as they come, with no unit, and allows every use. A column built
/// with [`Column::new`](crate::Column::new) has it.
///
/// Adding a variant to [`Precision`] or [`Unit`], or a rule to [`Licence`], breaks the API and
/// the ABI (ADR 0016).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ColumnMeta {
    /// How precisely to show the values. Only `f64` and `i64` columns take one other than
    /// [`Precision::Auto`].
    pub precision: Precision,
    /// What the values measure.
    pub unit: Unit,
    /// Which uses the source's data licence allows for the values.
    pub licence: Licence,
}

impl ColumnMeta {
    /// The metadata for values worked out from this column's values and in the same unit, such
    /// as a moving average of a price.
    ///
    /// The unit, the decimals and the licence stay. A step becomes [`Precision::Decimals`]
    /// with the step's decimals, so an average of prices on a tick size of 0.25 shows two
    /// decimals like the prices, though it falls between ticks.
    #[must_use]
    pub fn derived(&self) -> Self {
        let precision = match self.precision.fixed_decimals() {
            None => Precision::Auto,
            Some(decimals) => Precision::Decimals(decimals),
        };
        Self {
            precision,
            unit: self.unit.clone(),
            licence: self.licence,
        }
    }
}

/// How precisely to show a column's values.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Precision {
    /// As many as the value needs.
    #[default]
    Auto,
    /// A fixed number of decimals: `Decimals(1)` shows 0.1234 as `0.1`.
    Decimals(u8),
    /// Values are multiples of this step, in the column's own units, such as a price's tick
    /// size of 0.25. Shown with as many decimals as the step has.
    ///
    /// [`Dataset::new`](crate::Dataset::new) refuses a step that isn't finite and above 0, and
    /// on an `i64` column one that isn't a whole number.
    Step(f64),
}

/// The most decimals a [`Precision::Step`] gives.
const MAX_STEP_DECIMALS: u8 = 9;

impl Precision {
    /// The decimals every value shows: `None` for [`Auto`](Self::Auto), whose values show as
    /// many as each needs, and for a step the fewest, up to 9, that write it.
    ///
    /// A step that comes from arithmetic is a hair off its decimal: 0.1 × 3 is
    /// 0.30000000000000004, whose shortest form has 17 decimals. So `step × 10^d` counts as a
    /// whole number when it is within a few rounding errors of one, and that step has one
    /// decimal.
    #[must_use]
    pub fn fixed_decimals(self) -> Option<u8> {
        match self {
            Self::Auto => None,
            Self::Decimals(decimals) => Some(decimals),
            Self::Step(step) => Some(step_decimals(step)),
        }
    }
}

/// The fewest decimals, up to [`MAX_STEP_DECIMALS`], that write `step`, as described on
/// [`Precision::fixed_decimals`].
fn step_decimals(step: f64) -> u8 {
    // `Dataset::new` refuses a negative step, but one built by hand still has decimals.
    let mut scaled = step.abs();
    for decimals in 0..MAX_STEP_DECIMALS {
        // The distance to the nearest whole number, without `round`, which `core` lacks.
        let fraction = scaled % 1.0;
        if fraction.min(1.0 - fraction) <= scaled * 16.0 * f64::EPSILON {
            return decimals;
        }
        scaled *= 10.0;
    }
    MAX_STEP_DECIMALS
}

/// What a column's values measure.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Unit {
    /// Nothing to show after the number.
    #[default]
    None,
    /// The values are percentages, shown as they are with a `%`: 50.0 shows as `50%`, and an
    /// RSI from 0 to 100 uses it. Nothing multiplies the values.
    Percent,
    /// A label to show after the number, such as `USD`, `BTC` or `ms`.
    Label(String),
}

/// Which uses a data licence allows for a column's values, one rule per use (DESIGN §9).
///
/// Market data licences often allow showing a feed but not saving it or passing it on, and some
/// allow one of those and not the other. Nothing in the engine exports data yet; an
/// export will check [`Graph::licence`] for its use before it writes (#152). The host checks
/// `redistribute` against the node's [`Context::read_licence`] before each call that sends data
/// outside the app. Both checks count what the node has read as well as a dataset's own columns.
///
/// [`Graph::licence`]: crate::Graph::licence
/// [`Context::read_licence`]: crate::Context::read_licence
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Licence {
    /// Saving the values on the user's machine, to a file such as a CSV or to the clipboard.
    pub export: LicenceRule,
    /// Sending the values outside the app, to anyone or anywhere: a webhook, a network sink or
    /// a share.
    pub redistribute: LicenceRule,
}

impl Licence {
    /// The licence that allows a use only if both allow it.
    #[must_use]
    pub fn and(self, other: Self) -> Self {
        Self {
            export: self.export.and(other.export),
            redistribute: self.redistribute.and(other.redistribute),
        }
    }
}

/// Whether a licence allows one use of the values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LicenceRule {
    /// The use is allowed.
    #[default]
    Allowed,
    /// The use is forbidden.
    Forbidden,
}

impl LicenceRule {
    /// `Allowed` only if both are.
    #[must_use]
    pub fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Allowed, Self::Allowed) => Self::Allowed,
            (Self::Forbidden, Self::Allowed | Self::Forbidden)
            | (Self::Allowed, Self::Forbidden) => Self::Forbidden,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ColumnMeta, Licence, LicenceRule, Precision, Unit};
    use alloc::string::String;

    const NO_EXPORT: Licence = Licence {
        export: LicenceRule::Forbidden,
        redistribute: LicenceRule::Allowed,
    };
    const NO_REDISTRIBUTION: Licence = Licence {
        export: LicenceRule::Allowed,
        redistribute: LicenceRule::Forbidden,
    };

    #[test]
    fn fixed_decimals_come_from_the_precision() {
        let cases = [
            (Precision::Auto, None),
            (Precision::Decimals(3), Some(3)),
            (Precision::Step(5.0), Some(0)),
            (Precision::Step(0.25), Some(2)),
            (Precision::Step(0.1 * 3.0), Some(1)),
            // 0.011 × 10 × 10 × 10 is a hair below 11.
            (Precision::Step(0.011), Some(3)),
            (Precision::Step(1e20), Some(0)),
            (Precision::Step(f64::NAN), Some(9)),
            (Precision::Step(-0.25), Some(2)),
            (Precision::Step(0.000_001), Some(6)),
            (Precision::Step(1e-12), Some(9)),
        ];
        for (precision, expected) in cases {
            assert_eq!(precision.fixed_decimals(), expected, "{precision:?}");
        }
    }

    #[test]
    fn derived_values_keep_a_step_as_its_decimals() {
        let usd = Unit::Label(String::from("USD"));
        let cases = [
            (Precision::Auto, Precision::Auto, NO_EXPORT),
            (
                Precision::Decimals(2),
                Precision::Decimals(2),
                NO_REDISTRIBUTION,
            ),
            (Precision::Step(0.25), Precision::Decimals(2), NO_EXPORT),
            (
                Precision::Step(5.0),
                Precision::Decimals(0),
                NO_REDISTRIBUTION,
            ),
        ];
        for (precision, expected, licence) in cases {
            let meta = ColumnMeta {
                precision,
                unit: usd.clone(),
                licence,
            };
            assert_eq!(
                meta.derived(),
                ColumnMeta {
                    precision: expected,
                    unit: usd.clone(),
                    licence,
                },
                "{precision:?}"
            );
        }
    }

    #[test]
    fn a_rule_allows_only_if_both_do() {
        use LicenceRule::{Allowed, Forbidden};
        let cases = [
            (Allowed, Allowed, Allowed),
            (Allowed, Forbidden, Forbidden),
            (Forbidden, Allowed, Forbidden),
            (Forbidden, Forbidden, Forbidden),
        ];
        for (a, b, expected) in cases {
            assert_eq!(a.and(b), expected, "{a:?} and {b:?}");
        }
    }

    #[test]
    fn licences_combine_rule_by_rule() {
        let both = Licence {
            export: LicenceRule::Forbidden,
            redistribute: LicenceRule::Forbidden,
        };
        let cases = [
            (Licence::default(), Licence::default(), Licence::default()),
            (NO_EXPORT, Licence::default(), NO_EXPORT),
            (Licence::default(), NO_REDISTRIBUTION, NO_REDISTRIBUTION),
            (NO_EXPORT, NO_REDISTRIBUTION, both),
        ];
        for (a, b, expected) in cases {
            assert_eq!(a.and(b), expected, "{a:?} and {b:?}");
        }
    }
}
