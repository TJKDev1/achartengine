//! The list of open orders as the broker sends it.

use achart_core::{Column, ColumnMeta, ColumnValues, Dataset, NodeError, Timestamp};
use alloc::vec;
use alloc::vec::Vec;

use super::book::{Exits, OrderName, Source, WorkingOrder, same_bits};
use crate::datasets::{keyed_by_time, optional_bool, optional_f64, optional_timestamp};

/// One open order: every column of its row that can change.
///
/// [`same_bits`](Self::same_bits) and [`dataset`] both take it apart field by field, so neither
/// compiles without a column that the other knows.
#[derive(Clone, Copy, Debug)]
pub(super) struct OpenRow {
    pub(super) name: OrderName,
    remaining: f64,
    filled: f64,
    limit: Option<f64>,
    stop: Option<f64>,
    until: Option<Timestamp>,
    closes: bool,
    exits: Exits,
    of: Option<Timestamp>,
}

impl OpenRow {
    pub(super) fn of(order: &WorkingOrder) -> Self {
        Self {
            name: order.name,
            remaining: order.quantity,
            filled: order.filled,
            limit: order.limit,
            stop: order.stop,
            until: order.until(),
            closes: order.closes,
            exits: order.exits,
            of: order.roots.of,
        }
    }

    /// Whether both rows are the same, with the same IEEE-754 float bits.
    pub(super) fn same_bits(&self, other: &Self) -> bool {
        let Self {
            name,
            remaining,
            filled,
            limit,
            stop,
            until,
            closes,
            exits: Exits {
                stop_loss,
                take_profit,
            },
            of,
        } = *self;

        name == other.name
            && remaining.to_bits() == other.remaining.to_bits()
            && filled.to_bits() == other.filled.to_bits()
            && same_bits(limit, other.limit)
            && same_bits(stop, other.stop)
            && until == other.until
            && closes == other.closes
            && same_bits(stop_loss, other.exits.stop_loss)
            && same_bits(take_profit, other.exits.take_profit)
            && of == other.of
    }
}

/// Builds the open orders dataset for `rows`, sorted by name, with these metadata for the
/// quantities and the prices.
pub(super) fn dataset(
    rows: &[OpenRow],
    quantity_meta: ColumnMeta,
    price_meta: &ColumnMeta,
) -> Result<Dataset, NodeError> {
    let mut times = Vec::with_capacity(rows.len());
    let mut by_strategy = Vec::with_capacity(rows.len());
    let mut ids = Vec::with_capacity(rows.len());
    let mut sizes = Vec::with_capacity(rows.len());
    let mut filled_sizes = Vec::with_capacity(rows.len());
    let (mut limits, mut stops) = (Vec::new(), Vec::new());
    let (mut ends, mut closing) = (Vec::new(), Vec::new());
    let (mut stop_losses, mut take_profits) = (Vec::new(), Vec::new());
    let mut opened_by = Vec::new();
    for row in rows {
        let OpenRow {
            name,
            remaining,
            filled,
            limit,
            stop,
            until,
            closes,
            exits,
            of,
        } = *row;
        times.push(name.time);
        by_strategy.push(name.source == Source::Strategy);
        ids.push(name.id);
        sizes.push(remaining);
        filled_sizes.push(filled);
        limits.push(limit);
        stops.push(stop);
        ends.push(until);
        closing.push(closes);
        stop_losses.push(exits.stop_loss);
        take_profits.push(exits.take_profit);
        opened_by.push(of);
    }
    // A backtest has no exchange that could hold an order in the broker's place, and no app that
    // could stop running.
    let kept: Vec<Option<bool>> = opened_by.iter().map(|of| of.map(|_| false)).collect();
    let columns = vec![
        Column::new("time", ColumnValues::Timestamp(times)),
        Column::new("strategy", ColumnValues::Bool(by_strategy)),
        Column::new("id", ColumnValues::I64(ids)),
        Column::new("remaining", ColumnValues::F64(sizes)).with_meta(quantity_meta.clone()),
        Column::new("filled", ColumnValues::F64(filled_sizes)).with_meta(quantity_meta),
        optional_f64("limit", &limits, price_meta.clone()),
        optional_f64("stop", &stops, price_meta.clone()),
        optional_timestamp("until", &ends),
        Column::new("closes", ColumnValues::Bool(closing)),
        optional_f64("stop_loss", &stop_losses, price_meta.clone()),
        optional_f64("take_profit", &take_profits, price_meta.clone()),
        optional_timestamp("of", &opened_by),
        optional_bool("kept", &kept),
    ];
    keyed_by_time(columns, "open orders")
}
