//! A compute plugin for `achart-host-wasmtime`'s tests: `achart-sources`' [`RandomWalk`], built
//! for wasm32 with `achart-sdk`. It draws every price from the node's random numbers, so the
//! tests can check that a plugin draws the numbers a native node would.
//!
//! The settings are `start`, the first price, and `volatility`, both `f64`s, and `bars`, how
//! many bars each update makes, 1 if unset. With more than one, the plugin makes them in one go
//! and sends them as one append, so a benchmark measures a source that appends 1,000 rows in one
//! Update (ADR 0070).

use achart_sdk::Settings;
use achart_sdk::core::{
    Change, Column, ColumnValues, Context, Dataset, Input, Node, NodeError, Rng, Schema, Timestamp,
};
use achart_sdk::settings_schema::{Field, Group, SettingsSchema};
use achart_sources::{RandomWalk, bars_schema};

/// The walk the settings describe.
fn random_walk(settings: &Settings) -> Result<Walk, String> {
    let (start, volatility) = (settings.f64("start")?, settings.f64("volatility")?);
    let walk = RandomWalk::new(start, volatility)
        .ok_or("the start must be positive and the volatility in [0, 1)")?;
    // Settings saved before `bars` existed have none, and mean one bar an update.
    let bars = match settings.get("bars") {
        None => 1,
        Some(_) => u32::try_from(settings.int("bars")?)
            .ok()
            .filter(|&bars| bars > 0)
            .ok_or("bars must be from 1 to u32::MAX")?,
    };
    Ok(if bars == 1 {
        Walk::Native(walk)
    } else {
        Walk::Batch(Batch {
            volatility,
            last_close: start,
            bars,
            history: Columns::default(),
        })
    })
}

/// The walk's settings (ADR 0040). [`RandomWalk::new`] takes any positive start and a
/// volatility below 1, which closed ranges can't say, so the schema asks for a start from 0.01
/// to a million and a volatility up to 0.99.
const SETTINGS: SettingsSchema = SettingsSchema {
    groups: &[Group {
        label: "Walk",
        fields: &[
            Field::f64("start", "Start", 100.0, 0.01..=1_000_000.0, 1.0),
            Field::f64("volatility", "Volatility", 0.01, 0.0..=0.99, 0.01),
            Field::int("bars", "Bars an update", 1, 1..=100_000, 1),
        ],
    }],
};

/// The walk: the native one, which makes one bar an update, or a batch of bars an update.
#[derive(Debug)]
enum Walk {
    Native(RandomWalk),
    Batch(Batch),
}

impl Node for Walk {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![bars_schema()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        match self {
            Self::Native(walk) => walk.update(context, inputs),
            Self::Batch(batch) => batch.update(context),
        }
    }
}

/// A walk that makes `bars` bars in each update, one nanosecond apart, from the same random
/// numbers in the same order as [`RandomWalk`] makes them one at a time, and sends them as one
/// change.
///
/// An update at step time `t` makes the bars at `t * bars` to `t * bars + bars - 1`, so the
/// times of later steps follow on.
#[derive(Debug)]
struct Batch {
    volatility: f64,
    last_close: f64,
    bars: u32,
    /// Every bar so far, which a step that starts over sends again.
    history: Columns,
}

impl Batch {
    fn update(&mut self, context: &mut Context<'_>) -> Result<Vec<Vec<Change>>, NodeError> {
        let first = context
            .now()
            .0
            .checked_mul(i64::from(self.bars))
            .ok_or_else(|| error("the bars' times overflow"))?;
        // As in `RandomWalk`, an update at or before the last bar's time fails.
        if let Some(last) = self.history.times.last()
            && first <= last.0
        {
            return Err(error(&format!(
                "new bars need times after the last one ({}), got {first}",
                last.0
            )));
        }
        let mut made = Columns::default();
        for bar in 0..i64::from(self.bars) {
            self.next_bar(Timestamp(first + bar), context.rng(), &mut made)?;
        }
        self.history.extend(&made);
        let change = if context.starting_over() {
            Change::Reset(self.history.clone().into_dataset()?)
        } else {
            Change::Append(made.into_dataset()?)
        };
        Ok(vec![vec![change]])
    }

    /// Makes the bar at `time` into `made`, as [`RandomWalk`] makes one: it opens at the last
    /// close and draws its close, high, low and volume in that order.
    fn next_bar(
        &mut self,
        time: Timestamp,
        rng: &mut Rng,
        made: &mut Columns,
    ) -> Result<(), NodeError> {
        let volatility = self.volatility;
        let open = self.last_close;
        let close = open * (1.0 + volatility * (2.0 * rng.next_f64() - 1.0));
        let high = open.max(close) * (1.0 + volatility * rng.next_f64() / 2.0);
        let low = open.min(close) * (1.0 - volatility * rng.next_f64() / 2.0);
        let volume = 500.0 + 1000.0 * rng.next_f64();
        if !high.is_finite() {
            return Err(error("the price overflowed"));
        }
        self.last_close = close;
        made.push(time, [open, high, low, close, volume]);
        Ok(())
    }
}

/// Bars in columns: the times, and the open, high, low, close and volume.
#[derive(Clone, Debug, Default)]
struct Columns {
    times: Vec<Timestamp>,
    prices: [Vec<f64>; 5],
}

impl Columns {
    fn push(&mut self, time: Timestamp, prices: [f64; 5]) {
        self.times.push(time);
        for (column, price) in self.prices.iter_mut().zip(prices) {
            column.push(price);
        }
    }

    fn extend(&mut self, more: &Self) {
        self.times.extend_from_slice(&more.times);
        for (column, more) in self.prices.iter_mut().zip(&more.prices) {
            column.extend_from_slice(more);
        }
    }

    /// The bars as a dataset of [`bars_schema`].
    fn into_dataset(self) -> Result<Dataset, NodeError> {
        let [open, high, low, close, volume] = self.prices;
        let columns = vec![
            Column::new("time", ColumnValues::Timestamp(self.times)),
            Column::new("open", ColumnValues::F64(open)),
            Column::new("high", ColumnValues::F64(high)),
            Column::new("low", ColumnValues::F64(low)),
            Column::new("close", ColumnValues::F64(close)),
            Column::new("volume", ColumnValues::F64(volume)),
        ];
        Dataset::new(columns, Some("time"))
            .map_err(|failed| error(&format!("the bars aren't a dataset: {failed}")))
    }
}

fn error(message: &str) -> NodeError {
    NodeError {
        message: message.into(),
    }
}

achart_sdk::compute_plugin!(random_walk, id = "test.random-walk", settings = SETTINGS);

#[cfg(test)]
mod tests;
