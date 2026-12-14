//! The standard chart's rows: one-minute bars from the random walk of `achart-sources`.

use achart_core::{Change, Column, ColumnValues, Context, Dataset, Rng, Timestamp};
use achart_sources::RandomWalk;

use crate::{Error, SEED};

/// One minute in nanoseconds, the time between two bars.
pub const MINUTE: i64 = 60_000_000_000;

/// When the first bar opens: 2026-01-05 00:00 UTC, a Monday.
pub const FIRST_BAR: Timestamp = Timestamp(1_767_571_200_000_000_000);

/// The price the walk starts at.
const START_PRICE: f64 = 100.0;

/// How far a bar's close may move from its open, as a share of the price.
const VOLATILITY: f64 = 0.002;

/// The time of bar `row`.
#[must_use]
pub fn bar_time(row: usize) -> Timestamp {
    let row = i64::try_from(row).unwrap_or(i64::MAX);
    Timestamp(FIRST_BAR.0.saturating_add(row.saturating_mul(MINUTE)))
}

/// A walk that makes bars from the scenarios' seed, as the graph's would.
///
/// The walk is updated outside a graph, with a [`Context`] of its own, so a million bars take
/// a million calls to the node and no graph steps.
#[derive(Clone, Debug)]
pub struct Walk {
    node: RandomWalk,
    rng: Rng,
    next_row: usize,
}

impl Walk {
    /// A walk whose first bar is at [`FIRST_BAR`].
    ///
    /// # Errors
    ///
    /// Never for these constants; the walk's constructor returns an `Option`.
    pub fn new() -> Result<Self, Error> {
        let node = RandomWalk::new(START_PRICE, VOLATILITY)
            .ok_or_else(|| Error::new("the walk's start price or volatility is out of range"))?;
        Ok(Self {
            node,
            rng: Rng::new(SEED),
            next_row: 0,
        })
    }

    /// The next `count` bars, as one dataset.
    ///
    /// # Errors
    ///
    /// If the walk fails, which it does only when its prices overflow, or `count` is 0.
    pub fn bars(&mut self, count: usize) -> Result<Dataset, Error> {
        let mut columns: Vec<Column> = Vec::new();
        for _ in 0..count {
            let bar = self.next_bar()?;
            if columns.is_empty() {
                columns = bar.columns().to_vec();
                continue;
            }
            for (column, value) in columns.iter_mut().zip(bar.columns()) {
                push_value(column, value)?;
            }
        }
        Dataset::new(columns, Some("time")).map_err(|error| Error::context("the bars", error))
    }

    /// The next bar, as a dataset of one row.
    ///
    /// # Errors
    ///
    /// If the walk fails.
    pub fn next_bar(&mut self) -> Result<Dataset, Error> {
        let time = bar_time(self.next_row);
        self.next_row += 1;
        let mut context = Context::new(time, &mut self.rng, false);
        let changes = achart_core::Node::update(&mut self.node, &mut context, &[])
            .map_err(|error| Error::context("the random walk", error))?;
        match changes.into_iter().flatten().next() {
            Some(Change::Append(bar)) => Ok(bar),
            Some(Change::Reset(_) | Change::UpdateLast(_) | Change::Revise { .. }) | None => {
                Err(Error::new("the random walk didn't append one bar"))
            }
        }
    }
}

/// `count` bars from a fresh [`Walk`].
///
/// # Errors
///
/// As [`Walk::bars`].
pub fn bars(count: usize) -> Result<Dataset, Error> {
    Walk::new()?.bars(count)
}

/// Adds the one value of `bar`'s column to `column`. Bars are built in columns, since a million
/// appends of one-row datasets would check the key a million times.
fn push_value(column: &mut Column, bar: &Column) -> Result<(), Error> {
    match (&mut column.values, &bar.values) {
        (ColumnValues::Timestamp(values), ColumnValues::Timestamp(value)) => {
            values.extend_from_slice(value);
        }
        (ColumnValues::F64(values), ColumnValues::F64(value)) => values.extend_from_slice(value),
        (
            ColumnValues::Timestamp(_)
            | ColumnValues::F64(_)
            | ColumnValues::I64(_)
            | ColumnValues::Str(_)
            | ColumnValues::Bool(_),
            _,
        ) => return Err(Error::new("a bar's column isn't a time or an f64")),
    }
    Ok(())
}
