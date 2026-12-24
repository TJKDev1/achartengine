//! The list of open orders as the broker sends it.

use achart_core::{Column, ColumnMeta, ColumnValues, Dataset, NodeError, Timestamp};
use alloc::vec;
use alloc::vec::Vec;

use super::book::{OrderName, Source, WorkingOrder};
use crate::datasets::{keyed_by_time, optional_bool, optional_f64, optional_timestamp};

/// One open order: every column of its row that can change.
///
/// [`same_bits`](Self::same_bits) and [`dataset`] both take it apart field by field, so neither
/// compiles without a column that the other knows.
#[derive(Clone, Copy, Debug)]
pub(super) struct OpenRow {
    pub(super) name: OrderName,
    remaining: f64,
    limit: Option<f64>,
    stop: Option<f64>,
    until: Option<Timestamp>,
    closes: bool,
}

impl OpenRow {
    pub(super) fn of(order: &WorkingOrder) -> Self {
        Self {
            name: order.name,
            remaining: order.quantity,
            limit: order.limit,
            stop: order.stop,
            until: order.until(),
            closes: order.closes,
        }
    }

    /// Whether both rows are the same, with the same IEEE-754 float bits.
    pub(super) fn same_bits(&self, other: &Self) -> bool {
        let Self {
            name,
            remaining,
            limit,
            stop,
            until,
            closes,
        } = *self;
        let bits = |price: Option<f64>| price.map(f64::to_bits);
        name == other.name
            && remaining.to_bits() == other.remaining.to_bits()
            && bits(limit) == bits(other.limit)
            && bits(stop) == bits(other.stop)
            && until == other.until
            && closes == other.closes
    }
}

/// Builds the open orders dataset for `rows`, sorted by name, with these metadata for the quantities
/// and the prices.
pub(super) fn dataset(
    rows: &[OpenRow],
    quantity_meta: ColumnMeta,
    price_meta: &ColumnMeta,
) -> Result<Dataset, NodeError> {
    let mut times = Vec::with_capacity(rows.len());
    let mut by_strategy = Vec::with_capacity(rows.len());
    let mut ids = Vec::with_capacity(rows.len());
    let mut sizes = Vec::with_capacity(rows.len());
    let (mut limits, mut stops) = (Vec::new(), Vec::new());
    let (mut ends, mut closing) = (Vec::new(), Vec::new());
    for row in rows {
        let OpenRow {
            name,
            remaining,
            limit,
            stop,
            until,
            closes,
        } = *row;
        times.push(name.time);
        by_strategy.push(name.source == Source::Strategy);
        ids.push(name.id);
        sizes.push(remaining);
        limits.push(limit);
        stops.push(stop);
        ends.push(until);
        closing.push(closes);
    }
    let no_prices = vec![None; rows.len()];
    let columns = vec![
        Column::new("time", ColumnValues::Timestamp(times)),
        Column::new("strategy", ColumnValues::Bool(by_strategy)),
        Column::new("id", ColumnValues::I64(ids)),
        Column::new("remaining", ColumnValues::F64(sizes)).with_meta(quantity_meta),
        optional_f64("limit", &limits, price_meta.clone()),
        optional_f64("stop", &stops, price_meta.clone()),
        optional_timestamp("until", &ends),
        Column::new("closes", ColumnValues::Bool(closing)),
        optional_f64("stop_loss", &no_prices, price_meta.clone()),
        optional_f64("take_profit", &no_prices, price_meta.clone()),
        optional_timestamp("of", &vec![None; rows.len()]),
        optional_bool("kept", &vec![None; rows.len()]),
    ];
    keyed_by_time(columns, "open orders")
}
