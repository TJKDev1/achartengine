//! Column metadata: how to show a column's values, and whether they may leave the app
//! (DESIGN §5).

use alloc::string::String;

/// How to show a column's values, and what may be done with them.
///
/// The default shows values as they come, with no unit, and allows export. A column built with
/// [`Column::new`](crate::Column::new) has it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ColumnMeta {
    /// How many decimals to show. Only `f64` and `i64` columns use it.
    pub precision: Precision,
    /// What the values measure.
    pub unit: Unit,
    /// Whether the values may be exported or passed on outside the app.
    pub export: Export,
}

impl ColumnMeta {
    /// The metadata for values worked out from this column's values and in the same unit, such
    /// as a moving average of a price.
    ///
    /// The unit, the decimals and the export rule stay. A step becomes [`Precision::Auto`],
    /// because an average of prices on a tick size falls between ticks.
    #[must_use]
    pub fn derived(&self) -> Self {
        let precision = match self.precision {
            Precision::Auto | Precision::Step(_) => Precision::Auto,
            Precision::Decimals(decimals) => Precision::Decimals(decimals),
        };
        Self {
            precision,
            unit: self.unit.clone(),
            export: self.export,
        }
    }
}

/// How many decimals a column's values have.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Precision {
    /// As many as the value needs.
    #[default]
    Auto,
    /// A fixed number of decimals, counted in the number shown: `Decimals(1)` shows 0.1234 as
    /// `0.1`, and as `12.3%` in a [`Unit::Percent`] column.
    Decimals(u8),
    /// Values are multiples of this step, in the column's own units, such as a price's tick
    /// size of 0.25. Shown with as many decimals as the step has.
    ///
    /// [`Dataset::new`](crate::Dataset::new) refuses a step that isn't finite and above 0.
    Step(f64),
}

/// What a column's values measure.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Unit {
    /// Nothing to show after the number.
    #[default]
    None,
    /// The values are fractions, shown times 100 with a `%`: 0.05 shows as `5%`. A column that
    /// already holds percentages, such as an RSI from 0 to 100, uses `Label("%")` instead.
    Percent,
    /// A label to show after the number, such as `USD`, `BTC` or `ms`.
    Label(String),
}

/// Whether a column's values may leave the app, by export or through a sink, such as a CSV
/// file or a webhook (DESIGN §9).
///
/// Data licences often allow showing a feed but not passing it on. The flag says what the
/// source's licence allows; exports and sinks check it with [`Dataset::export`] before they
/// write a dataset.
///
/// [`Dataset::export`]: crate::Dataset::export
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Export {
    /// The values may be exported.
    #[default]
    Allowed,
    /// The values may only be shown: no export, and no redistribution.
    Forbidden,
}

#[cfg(test)]
mod tests {
    use super::{ColumnMeta, Export, Precision, Unit};
    use alloc::string::String;

    #[test]
    fn derived_values_keep_all_but_a_step() {
        let usd = Unit::Label(String::from("USD"));
        let cases = [
            (Precision::Auto, Precision::Auto),
            (Precision::Decimals(2), Precision::Decimals(2)),
            (Precision::Step(0.25), Precision::Auto),
        ];
        for (precision, expected) in cases {
            let meta = ColumnMeta {
                precision,
                unit: usd.clone(),
                export: Export::Forbidden,
            };
            assert_eq!(
                meta.derived(),
                ColumnMeta {
                    precision: expected,
                    unit: usd.clone(),
                    export: Export::Forbidden,
                },
                "{precision:?}"
            );
        }
    }
}
