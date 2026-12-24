//! Building a strategy's orders dataset, row by row (ADR 0049).

use achart_core::{Column, ColumnMeta, ColumnValues, Dataset, NodeError, Timestamp};
use alloc::vec;
use alloc::vec::Vec;

use crate::datasets::{keyed_by_time, optional_bool, optional_f64, optional_timestamp};
use crate::schemas::UNTIL_CANCELLED;

/// The id of every order the strategies in this crate place. Each places at most one order at
/// a time, so the time alone tells their orders apart.
pub(crate) const SOLE_ID: i64 = 0;

/// An order a strategy places, as one row of [`orders_schema`](crate::orders_schema).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct NewOrder {
    pub(crate) time: Timestamp,
    pub(crate) id: i64,
    pub(crate) quantity: f64,
    pub(crate) limit: Option<f64>,
    pub(crate) stop: Option<f64>,
    pub(crate) until: Option<Timestamp>,
}

impl NewOrder {
    /// A market order at `time` for one bar.
    pub(crate) fn market(time: Timestamp, quantity: f64) -> Self {
        Self {
            time,
            id: SOLE_ID,
            quantity,
            limit: None,
            stop: None,
            until: None,
        }
    }

    /// A limit order at `time` for one bar.
    pub(crate) fn limit_for_one_bar(time: Timestamp, quantity: f64, limit: f64) -> Self {
        Self {
            limit: Some(limit),
            ..Self::market(time, quantity)
        }
    }

    /// A limit order at `time` that rests until it fills or is cancelled.
    pub(crate) fn resting_limit(time: Timestamp, quantity: f64, limit: f64) -> Self {
        Self {
            until: Some(UNTIL_CANCELLED),
            ..Self::limit_for_one_bar(time, quantity, limit)
        }
    }

    /// A stop order at `time` that rests until it fills or is cancelled.
    pub(crate) fn resting_stop(time: Timestamp, quantity: f64, stop: f64) -> Self {
        Self {
            stop: Some(stop),
            until: Some(UNTIL_CANCELLED),
            ..Self::market(time, quantity)
        }
    }
}

/// The rows of an orders dataset, in time order: orders placed and orders cancelled.
#[derive(Debug, Default)]
pub(crate) struct OrderRows {
    times: Vec<Timestamp>,
    ids: Vec<i64>,
    quantities: Vec<Option<f64>>,
    limits: Vec<Option<f64>>,
    stops: Vec<Option<f64>>,
    until_times: Vec<Option<Timestamp>>,
    cancels: Vec<Option<Timestamp>>,
}

impl OrderRows {
    /// Adds a row that places `order`.
    pub(crate) fn place(&mut self, order: NewOrder) {
        self.times.push(order.time);
        self.ids.push(order.id);
        self.quantities.push(Some(order.quantity));
        self.limits.push(order.limit);
        self.stops.push(order.stop);
        self.until_times.push(order.until);
        self.cancels.push(None);
    }

    /// Adds a row at `time` that cancels the order placed at `order_time` with id [`SOLE_ID`].
    pub(crate) fn cancel(&mut self, time: Timestamp, order_time: Timestamp) {
        self.times.push(time);
        self.ids.push(SOLE_ID);
        self.quantities.push(None);
        self.limits.push(None);
        self.stops.push(None);
        self.until_times.push(None);
        self.cancels.push(Some(order_time));
    }

    /// The orders dataset, with `price_meta` on the limits and stops. The strategies here use none of
    /// the columns of ADR 0105, so those are missing in every row.
    ///
    /// # Errors
    ///
    /// When the rows are out of time order, which a strategy that walks its bars in order rules
    /// out.
    pub(crate) fn dataset(self, price_meta: &ColumnMeta) -> Result<Dataset, NodeError> {
        let rows = self.times.len();
        let no_prices = vec![None; rows];
        let no_times = vec![None; rows];
        let columns = vec![
            Column::new("time", ColumnValues::Timestamp(self.times)),
            Column::new("id", ColumnValues::I64(self.ids)),
            optional_f64("quantity", &self.quantities, ColumnMeta::default()),
            optional_f64("limit", &self.limits, price_meta.clone()),
            optional_f64("stop", &self.stops, price_meta.clone()),
            optional_timestamp("until", &self.until_times),
            optional_timestamp("cancels", &self.cancels),
            optional_bool("closes", &vec![None; rows]),
            optional_timestamp("replaces", &no_times),
            optional_f64("stop_loss", &no_prices, price_meta.clone()),
            optional_f64("take_profit", &no_prices, price_meta.clone()),
        ];
        keyed_by_time(columns, "orders")
    }
}
