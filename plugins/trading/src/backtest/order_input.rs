//! Reading a broker's orders inputs, row by row (ADR 0049, ADR 0105).

use achart_core::{Dataset, NodeError, Timestamp};

use super::book::{Asked, Exits, Instruction, Lifetime, OrderName, OrderRequest, Side, Source};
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
    /// Only of the orders placed by hand: whether the row names an order of the strategy's.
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
    /// places an order with no quantity or a quantity of 0. A row that replaces an order always
    /// asks for something, so whoever wrote it gets an answer.
    pub(super) fn instruction(&self, row: usize) -> Option<Instruction> {
        let time = *self.times.get(row)?;
        let id = self.ids.get(row)?;
        // The input of the order that the row cancels or replaces.
        let named_source = if is_set(self.strategy, row) {
            Source::Strategy
        } else {
            self.source
        };
        if let Some(time) = self.cancels.get(row) {
            return Some(Instruction::Cancel(OrderName {
                time,
                id,
                source: named_source,
            }));
        }
        let source = self.source;
        let asked = self.asked(row, OrderName { time, id, source });
        let replaces = self.replaces.and_then(|replaces| replaces.get(row));
        let replaces = replaces.map(|time| OrderName {
            time,
            id,
            source: named_source,
        });
        if asked.size.is_none() && replaces.is_none() {
            return None;
        }
        Some(match (self.request(row, asked), replaces) {
            (Some(new), Some(old)) => Instruction::Replace { old, new },
            (Some(new), None) => Instruction::Place(new),
            (None, replaces) => Instruction::Refuse {
                order: asked,
                replaces,
            },
        })
    }

    /// What the broker's answers repeat of the order called `name`, which row `row` asks for.
    fn asked(&self, row: usize, name: OrderName) -> Asked {
        let size = self.quantity.get(row);
        Asked {
            name,
            size: size.filter(|&size| Side::of(size).is_some()),
            limit: self.limit.get(row),
            stop: self.stop.get(row),
            closes: is_set(self.closes, row),
            of: None,
        }
    }

    /// The order that row `row` asks for, or `None` if a price of it isn't a finite number.
    fn request(&self, row: usize, asked: Asked) -> Option<OrderRequest> {
        let size = asked.size?;
        let prices = [Some(self.limit), Some(self.stop)];
        let exits = [self.stop_loss, self.take_profit];
        let is_bad = |price: F64Column<'_>| has_non_finite_value(price, row);
        if prices.into_iter().chain(exits).flatten().any(is_bad) {
            return None;
        }
        let [stop_loss, take_profit] = exits.map(|price| price.and_then(|price| price.get(row)));
        let until = self.until.get(row);
        Some(OrderRequest {
            limit: asked.limit,
            stop: asked.stop,
            lifetime: until.map_or(Lifetime::AtOnce, Lifetime::Until),
            closes: asked.closes,
            exits: Exits {
                stop_loss,
                take_profit,
            },
            ..OrderRequest::market(asked.name, size)?
        })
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
