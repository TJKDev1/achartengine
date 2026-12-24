//! Reading a broker's orders inputs, row by row (ADR 0049, ADR 0105).

use achart_core::{Dataset, NodeError, Timestamp};

use super::book::{Instruction, Lifetime, OrderName, Side, Source, WorkingOrder};
use crate::datasets::{
    F64Column, OptionalColumn, f64_column, optional_bool_column, optional_i64_column,
    optional_timestamp_column, time_key,
};

/// One of the two orders inputs, column by column. The columns that an older strategy doesn't have
/// are `None`.
pub(super) struct Orders<'a> {
    source: Source,
    pub(super) times: &'a [Timestamp],
    ids: OptionalColumn<'a, i64>,
    pub(super) quantity: F64Column<'a>,
    limit: F64Column<'a>,
    stop: F64Column<'a>,
    until: OptionalColumn<'a, Timestamp>,
    cancels: OptionalColumn<'a, Timestamp>,
    closes: Option<OptionalColumn<'a, bool>>,
    replaces: Option<OptionalColumn<'a, Timestamp>>,
    stop_loss: Option<F64Column<'a>>,
    take_profit: Option<F64Column<'a>>,
    /// Only of the orders placed by hand: whether `cancels` names an order of the strategy's.
    strategy: Option<OptionalColumn<'a, bool>>,
}

impl<'a> Orders<'a> {
    /// Reads the orders that `input` has from `source`.
    ///
    /// # Errors
    ///
    /// When a column that every orders dataset has is missing, or one that a strategy may leave out
    /// holds something else.
    pub(super) fn read(input: &'a Dataset, source: Source) -> Result<Self, NodeError> {
        let what = match source {
            Source::Strategy => "orders",
            Source::Hand => "orders placed by hand",
        };
        let has = |name: &str| input.column(name).is_some();
        let flags = |name| has(name).then(|| optional_bool_column(input, name, what));
        let times = |name| has(name).then(|| optional_timestamp_column(input, name, what));
        let prices = |name| has(name).then(|| f64_column(input, name, what));
        Ok(Self {
            source,
            times: time_key(input, what)?,
            ids: optional_i64_column(input, "id", what)?,
            quantity: f64_column(input, "quantity", what)?,
            limit: f64_column(input, "limit", what)?,
            stop: f64_column(input, "stop", what)?,
            until: optional_timestamp_column(input, "until", what)?,
            cancels: optional_timestamp_column(input, "cancels", what)?,
            closes: flags("closes").transpose()?,
            replaces: times("replaces").transpose()?,
            stop_loss: prices("stop_loss").transpose()?,
            take_profit: prices("take_profit").transpose()?,
            strategy: match source {
                Source::Strategy => None,
                Source::Hand => flags("strategy").transpose()?,
            },
        })
    }

    /// What row `row` asks of the broker, or `None` if it asks nothing: it has no id, or it
    /// places an order with no quantity or a quantity of 0.
    pub(super) fn instruction(&self, row: usize) -> Option<Instruction> {
        let time = *self.times.get(row)?;
        let id = self.ids.get(row)?;
        let names_strategys = is_set(self.strategy, row);
        if let Some(time) = self.cancels.get(row) {
            let source = if names_strategys {
                Source::Strategy
            } else {
                self.source
            };
            return Some(Instruction::Cancel(OrderName { time, id, source }));
        }
        let quantity = self.quantity.get(row)?;
        let side = Side::of(quantity)?;
        let source = self.source;
        let name = OrderName { time, id, source };
        if has_non_finite_value(self.limit, row) || has_non_finite_value(self.stop, row) {
            return Some(Instruction::Refuse(name));
        }
        // This broker makes no stops or targets yet, and an order without the one it asked for could
        // leave a position with no stop.
        let asks_for = |price: Option<F64Column<'_>>| price.is_some_and(|p| p.has_value(row));
        if asks_for(self.stop_loss) || asks_for(self.take_profit) {
            return Some(Instruction::Refuse(name));
        }
        let lifetime = self
            .until
            .get(row)
            .map_or(Lifetime::OneBar, Lifetime::Until);
        let order = WorkingOrder {
            name,
            quantity,
            side,
            limit: self.limit.get(row),
            stop: self.stop.get(row),
            lifetime,
            closes: is_set(self.closes, row),
            stop_reached: false,
            answered: false,
            filled: None,
        };
        let Some(time) = self.replaces.and_then(|replaces| replaces.get(row)) else {
            return Some(Instruction::Place(order));
        };
        if names_strategys {
            // The strategy would place its own order again.
            return Some(Instruction::Refuse(name));
        }
        let old = OrderName { time, id, source };
        Some(Instruction::Replace { old, order })
    }
}

/// Whether `column` is there and `true` at `row`.
fn is_set(column: Option<OptionalColumn<'_, bool>>, row: usize) -> bool {
    column.and_then(|column| column.get(row)) == Some(true)
}

/// Whether `column` has a value at `row` that isn't a finite number.
fn has_non_finite_value(column: F64Column<'_>, row: usize) -> bool {
    column.has_value(row) && column.get(row).is_none()
}
