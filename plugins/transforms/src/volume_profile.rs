//! The volume profile, written as a [`Node`] that updates incrementally.

use achart_core::{
    Change, Column, ColumnMeta, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input,
    Node, NodeError, Schema, SentEnd, changes_from_row, first_changed_row,
};
use alloc::format;
use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Ordering;
use core::iter;
use core::ops::Range;

use crate::f64_column::F64Column;

/// How much volume traded in each row of prices, the data behind a volume profile chart.
///
/// The rows are `row_size` tall and start at multiples of it, so a row size of 0.5 gives rows
/// from 100 to 100.5, from 100.5 to 101, and so on. Each bar spreads its volume evenly over its
/// range from low to high, so a row gets the share of the range it covers. A bar whose low and
/// high are in the same row puts all its volume there.
///
/// The input needs a time key and `f64` columns `high`, `low` and `volume`. The output is keyed
/// by price instead of time: `low` is where a row starts, `high` where it ends, and `volume` is
/// the volume traded in it. The rows run from the lowest low to the highest high, evenly
/// spaced, with a volume of 0 where no bar reached. Each column has the metadata of the input
/// column's [`derived`](achart_core::ColumnMeta::derived) values, since row edges fall between
/// ticks and a bar's volume is split.
///
/// Bars it can't place are left out, so one bad bar from a feed doesn't stop the profile: a
/// missing, NaN or infinite price or volume, a negative volume, a high below the low, or a price
/// more than 2^53 rows from 0.
///
/// A profile has at most 10,000 rows. If the prices span more rows than that, the rows grow to
/// 2, 5, 10, 20, 50 and so on times `row_size`, the first of those that fits, and still start
/// at multiples of their size. A profile of a small row size keeps working as prices spread out
/// rather than failing, with rows that are coarser than asked for.
///
/// Each append adds only the new bars' shares to the rows they cover, and an update of the last
/// bar restores the exact row volumes saved before that bar was added and adds its new shares,
/// avoiding floating-point subtraction drift. When the row size has to grow or shrink across a
/// coarsening step, or a revise edits bars before the last, it rebuilds from the input so every
/// row stays the left-to-right sum in bar order, matching a reset to the bit. Only the rows
/// that changed go out downstream.
///
/// ```
/// use achart_core::{Graph, NodeDescription};
/// use achart_transforms::VolumeProfile;
///
/// let mut graph = Graph::new();
/// let profile = VolumeProfile::new(0.5).unwrap();
/// // A host describes its nodes, so a replay or an undo can build them again.
/// let description = NodeDescription {
///     kind: "volume profile".to_owned(),
///     settings: Vec::new(),
///     settings_version: 1,
/// };
/// graph.add_node(Box::new(profile), description);
/// ```
#[derive(Clone, Debug)]
pub struct VolumeProfile {
    /// The height of a row, in price. Positive and finite.
    row_size: f64,
    /// How many rows the input had after the last update, 0 before the first.
    input_rows: usize,
    /// The profile built from rows `0..input_rows` of the input, or `None` when no bar in it
    /// could be placed.
    profile: Option<Profile>,
}

impl VolumeProfile {
    /// A profile with rows `row_size` tall.
    ///
    /// `None` unless `row_size` is positive and finite.
    #[must_use]
    pub fn new(row_size: f64) -> Option<Self> {
        (row_size.is_finite() && row_size > 0.0).then_some(Self {
            row_size,
            input_rows: 0,
            profile: None,
        })
    }

    /// Rebuilds the profile from scratch and sends it as a reset.
    fn reset(
        &mut self,
        columns: &InputColumns<'_>,
        meta: [ColumnMeta; 3],
    ) -> Result<Change, NodeError> {
        let profile = build_profile(self.row_size, columns)?;
        let dataset = match &profile {
            Some(profile) => profile.output_all(meta)?,
            None => build_dataset(self.row_size, 0, Vec::new(), meta)?,
        };
        self.input_rows = columns.len;
        self.profile = profile;
        Ok(Change::Reset(dataset))
    }

    /// Applies changes that touch only the end of the input (appends, or an update of the last
    /// bar with optional appends after it) without re-reading earlier bars unless the coarsening
    /// factor changes.
    fn update_tail(
        &mut self,
        columns: &InputColumns<'_>,
        edit: TailEdit,
        meta: [ColumnMeta; 3],
    ) -> Result<Vec<Change>, NodeError> {
        let tail_start = match edit {
            TailEdit::Append => self.input_rows,
            TailEdit::ReplaceLast => self.input_rows.saturating_sub(1),
        };
        let tail = collect_tail(columns, tail_start, self.row_size);
        let kept_base = match (&self.profile, edit) {
            (None, TailEdit::Append | TailEdit::ReplaceLast) => None,
            (Some(profile), TailEdit::Append) => Some(profile.base),
            (Some(profile), TailEdit::ReplaceLast) => profile.closed_base,
        };
        let Some(new_base) = merge_range(kept_base, tail.base) else {
            return self.clear_profile(columns.len, meta);
        };
        let scaled = scale_range(self.row_size, new_base)?;
        let new_closed_base = merge_range(kept_base, tail.closed_base);
        match &mut self.profile {
            None => {
                let profile = build_profile_from_tail(new_closed_base, tail, scaled);
                let dataset = profile.output_all(meta)?;
                self.input_rows = columns.len;
                self.profile = Some(profile);
                Ok(vec![Change::Append(dataset)])
            }
            Some(profile) if profile.rows_per_row != scaled.rows_per_row => {
                self.rebuild_and_diff(columns, meta)
            }
            Some(profile) => {
                let old = OldOutput {
                    row_size: profile.grown_row_size,
                    grown: profile.grown,
                    len: profile.volumes.len(),
                };
                let dirty = profile.apply_tail(edit, tail, new_closed_base, scaled);
                let changes = same_scale_changes(profile, old, dirty, meta)?;
                self.input_rows = columns.len;
                Ok(changes)
            }
        }
    }

    /// Drops the current profile when no placeable bars remain.
    fn clear_profile(
        &mut self,
        input_rows: usize,
        meta: [ColumnMeta; 3],
    ) -> Result<Vec<Change>, NodeError> {
        let old_len = self.profile.as_ref().map_or(0, |old| old.volumes.len());
        let changes = if old_len == 0 {
            Vec::new()
        } else {
            vec![Change::Revise {
                rows: 0..old_len,
                with: build_dataset(self.row_size, 0, Vec::new(), meta)?,
            }]
        };
        self.input_rows = input_rows;
        self.profile = None;
        Ok(changes)
    }

    /// Rebuilds the profile over every input bar and sends only the rows that differ from the
    /// last output.
    fn rebuild_and_diff(
        &mut self,
        columns: &InputColumns<'_>,
        meta: [ColumnMeta; 3],
    ) -> Result<Vec<Change>, NodeError> {
        let new_profile = build_profile(self.row_size, columns)?;
        let changes = changes_between(
            self.row_size,
            self.profile.as_ref(),
            new_profile.as_ref(),
            meta,
        )?;
        self.input_rows = columns.len;
        self.profile = new_profile;
        Ok(changes)
    }
}

impl Node for VolumeProfile {
    fn inputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: COLUMNS
                .map(|name| ColumnSpec::new(name, ColumnType::F64))
                .to_vec(),
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        }]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: COLUMNS
                .map(|name| ColumnSpec::new(name, ColumnType::F64))
                .to_vec(),
            key: Some(ColumnType::F64),
            tags: Vec::new(),
        }]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [input] = inputs else {
            return Err(NodeError {
                message: format!("a volume profile has one input, got {}", inputs.len()),
            });
        };
        let columns = InputColumns::read(input.dataset)?;
        let meta = columns.meta();
        let first_changed = if context.starting_over() {
            None
        } else {
            first_changed_row(self.input_rows, input.changes)
        };
        let Some(first_row) = first_changed else {
            return Ok(vec![vec![self.reset(&columns, meta)?]]);
        };
        let changes = if first_row == self.input_rows {
            if columns.len == self.input_rows {
                Vec::new()
            } else {
                self.update_tail(&columns, TailEdit::Append, meta)?
            }
        } else if self.input_rows.checked_sub(1) == Some(first_row)
            && columns.len >= self.input_rows
        {
            self.update_tail(&columns, TailEdit::ReplaceLast, meta)?
        } else {
            self.rebuild_and_diff(&columns, meta)?
        };
        Ok(vec![changes])
    }
}

/// The most rows a profile may have. A 4K screen is 2160 pixels tall, so more rows than this
/// would be under a pixel each, and without a limit a small row size over prices far apart
/// would allocate without bound.
const MAX_ROWS: usize = 10_000;

/// The columns the input needs, and the columns of the output in order, whose first is its key.
const COLUMNS: [&str; 3] = ["low", "high", "volume"];

/// Which kind of end-of-series edit `update_tail` is applying.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TailEdit {
    /// New bars arrived after `input_rows`; every existing bar is unchanged.
    Append,
    /// The last existing bar (`input_rows - 1`) changed, with optional new bars after it.
    ReplaceLast,
}

/// Inclusive range of row numbers. `first <= last`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RowRange {
    first: i64,
    last: i64,
}

impl RowRange {
    /// The smallest range holding both `self` and `other`.
    fn union(self, other: Self) -> Self {
        Self {
            first: self.first.min(other.first),
            last: self.last.max(other.last),
        }
    }

    /// `self` widened to hold `row`.
    fn include(self, row: i64) -> Self {
        self.union(Self {
            first: row,
            last: row,
        })
    }

    /// The range divided into rows `rows_per_row` times as tall.
    const fn scaled(self, rows_per_row: i64) -> Self {
        Self {
            first: self.first.div_euclid(rows_per_row),
            last: self.last.div_euclid(rows_per_row),
        }
    }

    /// `row`'s position in `self`, clamped to `0..=len`.
    fn clamped_index(self, row: i64) -> usize {
        let clamped = row.clamp(self.first, self.last.saturating_add(1));
        usize::try_from(clamped - self.first).unwrap_or(0)
    }

    /// Whether `row` falls inside `self`.
    const fn contains(self, row: i64) -> bool {
        row >= self.first && row <= self.last
    }
}

/// One bar of the input as the rows it covers in asked-for row units.
#[derive(Clone, Copy, Debug)]
struct BarRows {
    /// The first and last row it covers. `first <= last`.
    first: i64,
    last: i64,
    low: f64,
    high: f64,
    volume: f64,
}

impl BarRows {
    const fn span(self) -> RowRange {
        RowRange {
            first: self.first,
            last: self.last,
        }
    }
}

/// The `low`, `high` and `volume` columns of the input.
struct InputColumns<'a> {
    lows: F64Column<'a>,
    highs: F64Column<'a>,
    volumes: F64Column<'a>,
    len: usize,
}

impl<'a> InputColumns<'a> {
    fn read(input: &'a Dataset) -> Result<Self, NodeError> {
        Ok(Self {
            lows: F64Column::read(input, "low")?,
            highs: F64Column::read(input, "high")?,
            volumes: F64Column::read(input, "volume")?,
            len: input.row_count(),
        })
    }

    fn meta(&self) -> [ColumnMeta; 3] {
        [self.lows, self.highs, self.volumes].map(|column| column.meta().derived())
    }

    /// Input row `row` placed in rows `row_size` tall, or `None` if it is left out.
    fn bar(&self, row: usize, row_size: f64) -> Option<BarRows> {
        let low = self.lows.get(row)?;
        let high = self.highs.get(row)?;
        let volume = self.volumes.get(row)?;
        rows_of(row_size, low, high, volume)
    }
}

/// The bars parsed from the tail of the input.
struct TailBars {
    /// Each placeable bar in bar order, paired with whether it is the last row of the input.
    bars: Vec<(bool, BarRows)>,
    /// Span of all placeable bars in the tail, in asked-for rows.
    base: Option<RowRange>,
    /// Span of placeable bars in the tail before the last input row, in asked-for rows.
    closed_base: Option<RowRange>,
}

/// Chosen coarsening and output bounds for a base range.
#[derive(Clone, Copy, Debug)]
struct ScaledRange {
    rows_per_row: i64,
    grown_row_size: f64,
    base: RowRange,
    grown: RowRange,
    count: usize,
}

/// Shape of the output sent on the previous update, for emitting a minimal diff.
#[derive(Clone, Copy, Debug)]
struct OldOutput {
    row_size: f64,
    grown: RowRange,
    len: usize,
}

/// Snapshot of the last input bar, so an update of the last bar restores the exact `f64`
/// volumes before it without subtracting. Subtracting an old share and adding a new one rounds
/// differently from summing afresh in bar order.
#[derive(Clone, Debug)]
struct LastBar {
    /// Its span in grown rows, or `None` if the last input bar was left out.
    grown: Option<RowRange>,
    /// Each row's volume in `grown` right before this bar's shares were added.
    volumes_before: Vec<f64>,
}

/// Non-empty volume profile built from the input rows seen so far.
#[derive(Clone, Debug)]
struct Profile {
    /// How many asked-for rows are merged into one output row.
    rows_per_row: i64,
    /// Height of one output row: `row_size * rows_per_row`. Positive and finite.
    grown_row_size: f64,
    /// Lowest `bar.first` and highest `bar.last` in asked-for rows over all placeable bars.
    base: RowRange,
    /// First and last output row numbers: `base.scaled(rows_per_row)`.
    grown: RowRange,
    /// Exact bar-order sum of volumes for `grown.first..=grown.last`.
    volumes: Vec<f64>,
    /// Lowest `bar.first` and highest `bar.last` in asked-for rows over every bar before the
    /// last (`0..input_rows - 1`), or `None` if none of them could be placed.
    closed_base: Option<RowRange>,
    /// The last input bar (`input_rows - 1`) and the row volumes before it was added.
    last_bar: LastBar,
}

impl Profile {
    /// Applies a same-scale tail edit in place, returning the range of rows inside the old
    /// bounds whose volume bits changed.
    fn apply_tail(
        &mut self,
        edit: TailEdit,
        tail: TailBars,
        closed_base: Option<RowRange>,
        scaled: ScaledRange,
    ) -> Option<RowRange> {
        let old_grown = self.grown;
        let replaced_last = match edit {
            TailEdit::Append => None,
            TailEdit::ReplaceLast => self.undo_last_bar(),
        };
        resize_volumes(&mut self.volumes, old_grown, scaled.grown, scaled.count);
        self.base = scaled.base;
        self.grown = scaled.grown;
        self.closed_base = closed_base;
        let mut dirty = None;
        let mut tracker = DirtyTrack {
            dirty: &mut dirty,
            skip: replaced_last.as_ref().map(|(span, _)| *span),
        };
        let mut last_grown = None;
        let mut volumes_before = Vec::new();
        for (is_last, bar) in tail.bars {
            let span = bar.span().scaled(self.rows_per_row);
            if is_last {
                last_grown = Some(span);
                volumes_before = slice_range(&self.volumes, self.grown, span);
            }
            add_bar_shares(
                &mut self.volumes,
                self.grown,
                self.grown_row_size,
                PlacedBar { bar, span },
                Some(&mut tracker),
            );
        }
        if let Some((span, old_volumes)) = replaced_last {
            mark_changed_rows(&self.volumes, self.grown, span, &old_volumes, &mut dirty);
        }
        self.last_bar = LastBar {
            grown: last_grown,
            volumes_before,
        };
        dirty
    }

    /// Restores the exact volumes from before the last bar was added, returning the last bar's
    /// span and the volumes it had just contributed.
    fn undo_last_bar(&mut self) -> Option<(RowRange, Vec<f64>)> {
        let span = self.last_bar.grown?;
        let old_volumes = slice_range(&self.volumes, self.grown, span);
        let start = self.grown.clamped_index(span.first);
        let end = start.saturating_add(self.last_bar.volumes_before.len());
        if let Some(target) = self.volumes.get_mut(start..end) {
            target.copy_from_slice(&self.last_bar.volumes_before);
        }
        Some((span, old_volumes))
    }

    /// The full output dataset for this profile.
    fn output_all(&self, meta: [ColumnMeta; 3]) -> Result<Dataset, NodeError> {
        build_dataset(
            self.grown_row_size,
            self.grown.first,
            self.volumes.clone(),
            meta,
        )
    }

    /// The output dataset for row positions `indices`.
    fn output_slice(
        &self,
        indices: Range<usize>,
        meta: [ColumnMeta; 3],
    ) -> Result<Dataset, NodeError> {
        let volumes = self
            .volumes
            .get(indices.clone())
            .unwrap_or_default()
            .to_vec();
        let offset = i64::try_from(indices.start).unwrap_or(0);
        build_dataset(
            self.grown_row_size,
            self.grown.first.saturating_add(offset),
            volumes,
            meta,
        )
    }

    /// Volume of output row `row`, or `0.0` if out of range.
    fn volume_at(&self, row: i64) -> f64 {
        self.volumes
            .get(self.grown.clamped_index(row))
            .copied()
            .unwrap_or(0.0)
    }
}

/// Parses rows `start..columns.len` of `columns`.
fn collect_tail(columns: &InputColumns<'_>, start: usize, row_size: f64) -> TailBars {
    let last_index = columns.len.checked_sub(1);
    let mut bars = Vec::with_capacity(columns.len.saturating_sub(start));
    let mut base = None;
    let mut closed_base = None;
    for row in start..columns.len {
        let Some(bar) = columns.bar(row, row_size) else {
            continue;
        };
        let span = bar.span();
        let is_last = Some(row) == last_index;
        base = merge_range(base, Some(span));
        if !is_last {
            closed_base = merge_range(closed_base, Some(span));
        }
        bars.push((is_last, bar));
    }
    TailBars {
        bars,
        base,
        closed_base,
    }
}

/// Builds a profile from every row of `columns`, or `None` if no bar can be placed.
fn build_profile(row_size: f64, columns: &InputColumns<'_>) -> Result<Option<Profile>, NodeError> {
    let tail = collect_tail(columns, 0, row_size);
    let Some(base) = tail.base else {
        return Ok(None);
    };
    let scaled = scale_range(row_size, base)?;
    Ok(Some(build_profile_from_tail(
        tail.closed_base,
        tail,
        scaled,
    )))
}

/// Builds a profile from already-parsed bars in bar order, saving the volumes before the last
/// bar.
fn build_profile_from_tail(
    closed_base: Option<RowRange>,
    tail: TailBars,
    scaled: ScaledRange,
) -> Profile {
    let mut volumes = vec![0.0; scaled.count];
    let mut last_grown = None;
    let mut volumes_before = Vec::new();
    for (is_last, bar) in tail.bars {
        let span = bar.span().scaled(scaled.rows_per_row);
        if is_last {
            last_grown = Some(span);
            volumes_before = slice_range(&volumes, scaled.grown, span);
        }
        add_bar_shares(
            &mut volumes,
            scaled.grown,
            scaled.grown_row_size,
            PlacedBar { bar, span },
            None,
        );
    }
    Profile {
        rows_per_row: scaled.rows_per_row,
        grown_row_size: scaled.grown_row_size,
        base: scaled.base,
        grown: scaled.grown,
        volumes,
        closed_base,
        last_bar: LastBar {
            grown: last_grown,
            volumes_before,
        },
    }
}

/// Picks the coarsening factor and grown row bounds for `base`.
fn scale_range(row_size: f64, base: RowRange) -> Result<ScaledRange, NodeError> {
    let (rows_per_row, count) = rows_per_row(base.first, base.last).ok_or_else(|| NodeError {
        message: format!(
            "couldn't fit prices from row {} to row {} into rows",
            base.first, base.last
        ),
    })?;
    // `base` spans finite prices, so `rows_per_row <= ~2.5 * (2 * f64::MAX / row_size) / MAX_ROWS`
    // and `row_size * rows_per_row` stays positive and finite.
    let grown_row_size = row_size * row_as_f64(rows_per_row);
    Ok(ScaledRange {
        rows_per_row,
        grown_row_size,
        base,
        grown: base.scaled(rows_per_row),
        count,
    })
}

/// Changes that turn `old` into `new` after a full rebuild.
fn changes_between(
    row_size: f64,
    old: Option<&Profile>,
    new: Option<&Profile>,
    meta: [ColumnMeta; 3],
) -> Result<Vec<Change>, NodeError> {
    match (old, new) {
        (None, None) => Ok(Vec::new()),
        (None, Some(new)) => Ok(vec![Change::Append(new.output_all(meta)?)]),
        (Some(old), None) => Ok(vec![Change::Revise {
            rows: 0..old.volumes.len(),
            with: build_dataset(row_size, 0, Vec::new(), meta)?,
        }]),
        (Some(old), Some(new)) if old.rows_per_row != new.rows_per_row => {
            let end = sent_end_of(old.grown_row_size, old.grown);
            Ok(changes_from_row(
                0,
                old.volumes.len(),
                new.output_all(meta)?,
                end,
            ))
        }
        (Some(old), Some(new)) => {
            let dirty = diff_overlap(old, new);
            let old_out = OldOutput {
                row_size: old.grown_row_size,
                grown: old.grown,
                len: old.volumes.len(),
            };
            same_scale_changes(new, old_out, dirty, meta)
        }
    }
}

/// Changes that turn `old` into `new` when both share the same `rows_per_row`, sending only the
/// span from the lowest to the highest changed row.
fn same_scale_changes(
    new: &Profile,
    old: OldOutput,
    dirty: Option<RowRange>,
    meta: [ColumnMeta; 3],
) -> Result<Vec<Change>, NodeError> {
    let Some(diff) = range_diff(old.grown, new.grown, dirty) else {
        return Ok(Vec::new());
    };
    let old_start = old.grown.clamped_index(diff.first);
    let old_end = old.grown.clamped_index(diff.last.saturating_add(1));
    let new_start = new.grown.clamped_index(diff.first);
    let new_end = new.grown.clamped_index(diff.last.saturating_add(1));
    let with = new.output_slice(new_start..new_end, meta)?;
    if old_end == old.len {
        let end = sent_end_of(old.row_size, old.grown);
        Ok(changes_from_row(old_start, old.len, with, end))
    } else {
        Ok(vec![Change::Revise {
            rows: old_start..old_end,
            with,
        }])
    }
}

/// Smallest row range covering `dirty` and any rows added or removed at either end of `old` vs
/// `new`.
fn range_diff(old: RowRange, new: RowRange, mut diff: Option<RowRange>) -> Option<RowRange> {
    if old.first != new.first {
        diff = merge_range(
            diff,
            Some(RowRange {
                first: old.first.min(new.first),
                last: old.first.max(new.first) - 1,
            }),
        );
    }
    if old.last != new.last {
        diff = merge_range(
            diff,
            Some(RowRange {
                first: old.last.min(new.last) + 1,
                last: old.last.max(new.last),
            }),
        );
    }
    diff
}

/// Range of rows in `old.grown ∩ new.grown` whose volume bits differ.
fn diff_overlap(old: &Profile, new: &Profile) -> Option<RowRange> {
    let first = old.grown.first.max(new.grown.first);
    let last = old.grown.last.min(new.grown.last);
    let mut dirty = None;
    for row in first..=last {
        if old.volume_at(row).to_bits() != new.volume_at(row).to_bits() {
            include_row(&mut dirty, row);
        }
    }
    dirty
}

/// Where an output covering `grown` with rows `row_size` tall ends.
fn sent_end_of(row_size: f64, grown: RowRange) -> Option<SentEnd> {
    let last_key = row_start(row_size, grown.last);
    let last_bits = last_key.to_bits();
    let count = (grown.first..=grown.last)
        .rev()
        .take_while(|&row| row_start(row_size, row).to_bits() == last_bits)
        .count();
    let dataset = Dataset::new(
        vec![Column::new("low", ColumnValues::F64(vec![last_key; count]))],
        Some("low"),
    )
    .ok()?;
    SentEnd::of(&dataset)
}

/// A bar paired with its span in grown row coordinates.
#[derive(Clone, Copy, Debug)]
struct PlacedBar {
    bar: BarRows,
    span: RowRange,
}

/// Tracks rows whose volume bits changed during a tail update, skipping rows checked against
/// their pre-undo snapshot afterwards.
struct DirtyTrack<'a> {
    dirty: &'a mut Option<RowRange>,
    skip: Option<RowRange>,
}

/// Adds `placed`'s shares into `volumes` (which covers `grown`).
///
/// When `track` is `Some`, any row not in `track.skip` whose volume bits change is included in
/// `track.dirty`. Shares are non-negative and volumes start at `+0.0`, so additions never return
/// a changed row to its earlier bit pattern.
fn add_bar_shares(
    volumes: &mut [f64],
    grown: RowRange,
    row_size: f64,
    placed: PlacedBar,
    mut track: Option<&mut DirtyTrack<'_>>,
) {
    for (row, share) in shares(row_size, placed.bar, placed.span) {
        let index = grown.clamped_index(row);
        if let Some(volume) = volumes.get_mut(index) {
            let prev = *volume;
            *volume += share;
            if let Some(track) = track.as_deref_mut()
                && volume.to_bits() != prev.to_bits()
                && !track.skip.is_some_and(|skip| skip.contains(row))
            {
                include_row(track.dirty, row);
            }
        }
    }
}

/// Marks rows in `span ∩ grown` whose volume bits differ from `old_volumes`.
fn mark_changed_rows(
    volumes: &[f64],
    grown: RowRange,
    span: RowRange,
    old_volumes: &[f64],
    dirty: &mut Option<RowRange>,
) {
    for (row, &old) in (span.first..=span.last).zip(old_volumes) {
        if grown.contains(row)
            && volumes
                .get(grown.clamped_index(row))
                .is_some_and(|&new| new.to_bits() != old.to_bits())
        {
            include_row(dirty, row);
        }
    }
}

/// Resizes `volumes` from covering `old` to covering `new` (of length `new_len`), preserving
/// every row in their overlap and filling newly added rows with `0.0`.
fn resize_volumes(volumes: &mut Vec<f64>, old: RowRange, new: RowRange, new_len: usize) {
    match new.first.cmp(&old.first) {
        Ordering::Greater => {
            let drop_left = old.clamped_index(new.first);
            volumes.drain(..drop_left);
        }
        Ordering::Less => {
            let keep = old.clamped_index(new.last.saturating_add(1));
            volumes.truncate(keep);
            let pad_left = new.clamped_index(old.first);
            volumes.splice(0..0, iter::repeat_n(0.0, pad_left));
        }
        Ordering::Equal => {}
    }
    volumes.resize(new_len, 0.0);
}

/// Copies the entries of `volumes` (covering `grown`) for `span`.
fn slice_range(volumes: &[f64], grown: RowRange, span: RowRange) -> Vec<f64> {
    let start = grown.clamped_index(span.first);
    let end = grown.clamped_index(span.last.saturating_add(1));
    volumes.get(start..end).unwrap_or_default().to_vec()
}

/// The smallest range holding both `a` and `b`, if either is `Some`.
fn merge_range(a: Option<RowRange>, b: Option<RowRange>) -> Option<RowRange> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.union(b)),
        (a, b) => a.or(b),
    }
}

/// Widens `range` to hold `row`.
fn include_row(range: &mut Option<RowRange>, row: i64) {
    *range = Some(match *range {
        Some(existing) => existing.include(row),
        None => RowRange {
            first: row,
            last: row,
        },
    });
}

/// The bar `(low, high, volume)` as the rows it covers in rows `row_size` tall, or `None` if it
/// is left out.
fn rows_of(row_size: f64, low: f64, high: f64, volume: f64) -> Option<BarRows> {
    let placeable = low.is_finite() && high.is_finite() && volume.is_finite();
    if !placeable || high < low || volume < 0.0 {
        return None;
    }
    let first = floor(low / row_size)?;
    // A high exactly on a line ends in the row under that line, hence the `- 1`. Dividing by
    // `row_size` can round a high that is barely above its low down past the low's line, which
    // would put `last` before `first`, so `max` holds it at `first`.
    let last = ceil(high / row_size)?.saturating_sub(1).max(first);
    Some(BarRows {
        first,
        last,
        low,
        high,
        volume,
    })
}

/// Where row `row` starts when rows are `row_size` tall.
fn row_start(row_size: f64, row: i64) -> f64 {
    row_as_f64(row) * row_size
}

/// Each row in `span` that `bar` covers, with the part of its volume that goes there.
fn shares(row_size: f64, bar: BarRows, span: RowRange) -> impl Iterator<Item = (i64, f64)> {
    let range = bar.high - bar.low;
    (span.first..=span.last).map(move |row| {
        // A bar inside one row may have no range to divide by.
        if span.first == span.last {
            return (row, bar.volume);
        }
        let top = bar.high.min(row_start(row_size, row + 1));
        let bottom = bar.low.max(row_start(row_size, row));
        // Rounding can leave a sliver of a row slightly below zero.
        (row, bar.volume * ((top - bottom) / range).max(0.0))
    })
}

/// The output dataset: one row per entry of `volumes`, the first being row `first`.
///
/// `meta` holds the metadata of `low`, `high` and `volume`, in that order.
fn build_dataset(
    row_size: f64,
    first: i64,
    volumes: Vec<f64>,
    meta: [ColumnMeta; 3],
) -> Result<Dataset, NodeError> {
    let [low_meta, high_meta, volume_meta] = meta;
    // The names and order must match `COLUMNS`, and the first is the key.
    let rows = (first..).take(volumes.len());
    let lows = rows.clone().map(|row| row_start(row_size, row)).collect();
    let highs = rows.map(|row| row_start(row_size, row + 1)).collect();
    Dataset::new(
        vec![
            Column::new("low", ColumnValues::F64(lows)).with_meta(low_meta),
            Column::new("high", ColumnValues::F64(highs)).with_meta(high_meta),
            Column::new("volume", ColumnValues::F64(volumes)).with_meta(volume_meta),
        ],
        Some("low"),
    )
    .map_err(|error| NodeError {
        message: format!("couldn't build the volume profile: {error}"),
    })
}

/// How many rows run from `first` to `last`, or `None` if that is more than [`MAX_ROWS`].
fn row_count(first: i64, last: i64) -> Option<usize> {
    let count = usize::try_from(last.checked_sub(first)?.checked_add(1)?).ok()?;
    (count <= MAX_ROWS).then_some(count)
}

/// How many rows to merge into one so that rows `first` to `last` fit in [`MAX_ROWS`]: the
/// first of 1, 2, 5, 10, 20, 50 and so on that does, with the resulting row count. `None` only
/// if it would overflow an `i64`.
fn rows_per_row(first: i64, last: i64) -> Option<(i64, usize)> {
    let mut tens: i64 = 1;
    loop {
        for step in [1, 2, 5] {
            let merged = tens.checked_mul(step)?;
            if let Some(count) = row_count(first.div_euclid(merged), last.div_euclid(merged)) {
                return Some((merged, count));
            }
        }
        tens = tens.checked_mul(10)?;
    }
}

/// The largest row number that converts to `f64` and back exactly (2^53).
pub(crate) const LARGEST_ROW: f64 = 9_007_199_254_740_992.0;

/// `x` rounded down to a whole number, or `None` if it is NaN or beyond ±[`LARGEST_ROW`].
///
/// The crate is `no_std`, where `f64::floor` isn't available, so this rounds with casts.
#[expect(
    clippy::cast_possible_truncation,
    reason = "`x` is checked to be within ±2^53, which fits in an i64"
)]
fn floor(x: f64) -> Option<i64> {
    if x.is_nan() || x.abs() > LARGEST_ROW {
        return None;
    }
    // A cast rounds towards zero, which is down for positive numbers but up for negative ones.
    let truncated = x as i64;
    Some(if row_as_f64(truncated) > x {
        truncated - 1
    } else {
        truncated
    })
}

/// `x` rounded up to a whole number, under the same limits as [`floor`].
fn ceil(x: f64) -> Option<i64> {
    floor(-x).map(|row| -row)
}

/// A row number as an `f64`, exact within ±[`LARGEST_ROW`].
#[expect(
    clippy::cast_precision_loss,
    reason = "row numbers come from `floor`, which keeps them within ±2^53, where f64 is exact"
)]
const fn row_as_f64(row: i64) -> f64 {
    row as f64
}

#[cfg(test)]
mod tests;
