//! Graph steps and dataset edits: the work behind every live tick and every load (ADR 0070).

use achart_core::{Change, Column, ColumnValues, Dataset};

use crate::Error;
use crate::rows::Walk;
use crate::standard::{Build, StandardGraph};

/// What a graph step sends through the standard chart's graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepKind {
    /// The source sends every bar again as a reset, as after a restart, and the SMA and the EMA
    /// work out every row.
    Full,
    /// The source sends a new version of its last bar, as a live tick does while the bar
    /// forms, and the SMA and the EMA work out what it changed.
    Incremental,
}

impl StepKind {
    /// The kind's name in benchmark ids.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Incremental => "incremental",
        }
    }
}

/// One step of the native standard chart's graph.
#[derive(Debug)]
pub struct GraphStep {
    chart: StandardGraph,
    kind: StepKind,
    /// The source's bars, which a full step sends again.
    bars: Dataset,
    /// Two versions of the last bar, which incremental steps send in turn, so the graph is the
    /// same after every second step.
    updates: [Dataset; 2],
    /// Which of `updates` the next incremental step sends.
    next: usize,
}

impl GraphStep {
    /// The native standard chart's graph with `rows` bars, stepped once.
    ///
    /// # Errors
    ///
    /// If the graph can't be built or stepped.
    pub fn new(kind: StepKind, rows: usize) -> Result<Self, Error> {
        let mut walk = Walk::new()?;
        let bars = walk.bars(rows)?;
        let last = rows.checked_sub(1).ok_or_else(|| Error::new("no bars"))?;
        let updates = [
            moved_to(&walk.next_bar()?, &bars, last)?,
            moved_to(&walk.next_bar()?, &bars, last)?,
        ];
        let chart = StandardGraph::with_bars(Build::Native, bars.clone())?;
        Ok(Self {
            chart,
            kind,
            bars,
            updates,
            next: 0,
        })
    }

    /// The hash of the graph's outputs, for checking that a run leaves the graph as one before.
    #[must_use]
    pub fn outputs_hash(&self) -> u64 {
        self.chart.graph.outputs_hash()
    }

    /// Queues the source's change and steps the graph. A full step's change is a copy of every
    /// bar, which is part of the step, as a source that starts over sends its whole history.
    ///
    /// # Errors
    ///
    /// If the step fails.
    pub fn run(&mut self) -> Result<(), Error> {
        let change = match self.kind {
            StepKind::Full => Change::Reset(self.bars.clone()),
            StepKind::Incremental => {
                let bar = self.updates.get(self.next).cloned();
                self.next = 1 - self.next;
                Change::UpdateLast(bar.ok_or_else(|| Error::new("no update"))?)
            }
        };
        self.chart.feed.push(change);
        self.chart.step()
    }
}

/// An edit of a dataset of bars, as the graph applies each change a node sends to the output's
/// dataset and to each consumer's copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    /// 1,000 appends of one bar each.
    Append,
    /// 1,000 new versions of the last bar, as a forming bar gets on every trade.
    UpdateLast,
    /// One revise that replaces the last 1,000 bars.
    Revise,
    /// One reset to as many other bars.
    Reset,
}

impl EditKind {
    /// Every one.
    pub const ALL: [Self; 4] = [Self::Append, Self::UpdateLast, Self::Revise, Self::Reset];

    /// The kind's name in benchmark ids.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Append => "append",
            Self::UpdateLast => "update_last",
            Self::Revise => "revise",
            Self::Reset => "reset",
        }
    }
}

/// How many bars an append, an update of the last bar or a revise edits.
const EDITED: usize = 1_000;

/// Changes applied to a dataset of bars.
///
/// An append can't be repeated on the same dataset, since its bars would then go back in time,
/// so [`prepare`](Self::prepare) takes the appended rows out again before each run. The
/// dataset's columns keep the room the appends took, as a live dataset's do, so a run measures
/// appends and not the copy into a larger allocation that a dataset with no room left makes.
#[derive(Clone, Debug)]
pub struct DatasetEdit {
    dataset: Dataset,
    changes: Vec<Change>,
    /// The rows the dataset starts each run with.
    rows: usize,
    /// The columns with no rows, which take the appended rows out.
    empty: Dataset,
}

impl DatasetEdit {
    /// A dataset of `rows` bars and the changes of `kind` to it.
    ///
    /// # Errors
    ///
    /// If the bars can't be made, or `rows` is below the 1,000 bars a revise replaces.
    pub fn new(kind: EditKind, rows: usize) -> Result<Self, Error> {
        let mut walk = Walk::new()?;
        let dataset = walk.bars(rows)?;
        let changes = match kind {
            EditKind::Append => (0..EDITED)
                .map(|_| walk.next_bar().map(Change::Append))
                .collect::<Result<_, _>>()?,
            EditKind::UpdateLast => updated_last_bars(&dataset, &mut walk)?,
            EditKind::Revise => {
                let start = rows
                    .checked_sub(EDITED)
                    .ok_or_else(|| Error::new("too few rows to revise"))?;
                let with = revised(&dataset, start, &mut walk)?;
                vec![Change::Revise {
                    rows: start..rows,
                    with,
                }]
            }
            EditKind::Reset => vec![Change::Reset(walk.bars(rows)?)],
        };
        let empty = dataset
            .copy_rows(0..0)
            .ok_or_else(|| Error::new("no columns"))?;
        let mut edit = Self {
            dataset,
            changes,
            rows,
            empty,
        };
        // The first run grows the columns, which later runs don't.
        edit.run()?;
        edit.prepare()?;
        Ok(edit)
    }

    /// Takes out the rows an append added, so the next run starts from the same rows. The
    /// other edits leave the rows as many as they were.
    ///
    /// # Errors
    ///
    /// Never; the dataset's edits return a `Result`.
    pub fn prepare(&mut self) -> Result<(), Error> {
        let rows = self.dataset.row_count();
        if rows > self.rows {
            self.dataset
                .replace(self.rows..rows, &self.empty)
                .map_err(|error| Error::context("taking the appended rows out", error))?;
        }
        Ok(())
    }

    /// Applies every change. Returns the dataset's rows afterwards.
    ///
    /// # Errors
    ///
    /// If a change doesn't fit the dataset.
    pub fn run(&mut self) -> Result<usize, Error> {
        for change in &self.changes {
            change
                .apply(&mut self.dataset)
                .map_err(|error| Error::context("applying a change", error))?;
        }
        Ok(self.dataset.row_count())
    }
}

/// New versions of the last bar of `dataset`, each a bar from `walk` moved to its time.
fn updated_last_bars(dataset: &Dataset, walk: &mut Walk) -> Result<Vec<Change>, Error> {
    let last = dataset
        .row_count()
        .checked_sub(1)
        .ok_or_else(|| Error::new("no bar to update"))?;
    (0..EDITED)
        .map(|_| moved_to(&walk.next_bar()?, dataset, last).map(Change::UpdateLast))
        .collect()
}

/// Bars from `walk` at the times of `dataset`'s rows from `start` on.
fn revised(dataset: &Dataset, start: usize, walk: &mut Walk) -> Result<Dataset, Error> {
    let mut with = moved_to(&walk.next_bar()?, dataset, start)?;
    for row in start + 1..dataset.row_count() {
        let bar = moved_to(&walk.next_bar()?, dataset, row)?;
        with.append(&bar)
            .map_err(|error| Error::context("revised bars", error))?;
    }
    Ok(with)
}

/// `bar` with the time of `row` of `dataset`.
pub(crate) fn moved_to(bar: &Dataset, dataset: &Dataset, row: usize) -> Result<Dataset, Error> {
    let time = achart_series::rows::time_key(dataset)
        .ok()
        .and_then(|times| times.get(row).copied())
        .ok_or_else(|| Error::new("no such row"))?;
    let columns = bar
        .columns()
        .iter()
        .map(|column| match column.values {
            ColumnValues::Timestamp(_) => Column {
                values: ColumnValues::Timestamp(vec![time]),
                ..column.clone()
            },
            ColumnValues::F64(_)
            | ColumnValues::I64(_)
            | ColumnValues::Str(_)
            | ColumnValues::Bool(_) => column.clone(),
        })
        .collect();
    Dataset::new(columns, Some("time")).map_err(|error| Error::context("moved bar", error))
}
