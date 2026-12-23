//! The series the graph keeps for the host, and the changes queued for each (ADR 0065).
//!
//! Series change no output, but adding, changing, moving and removing one are host edits like
//! the others. The journal records them, so a replay ends with the same series in the same
//! order. The history takes them back, so one undo walks back through node, chart and series
//! edits in the order the user made them.
//!
//! The graph doesn't run a series. It queues for each the changes of the outputs it is bound
//! to, which the host takes with [`Graph::take_series_changes`] and feeds to the series'
//! plugin. The queues are the host's, outside the journal and the history: a replay or an undo
//! starts each series it adds from a reset.

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::mem;

use super::history::{AppEdit, InverseEdit};
use super::{Graph, OutputSlot};
use crate::change::Change;
use crate::chart::{ChartId, Owner};
use crate::dataset::Dataset;
use crate::graph::OutputPort;
use crate::journal::HostEdit;
use crate::layer::LayerScope;
use crate::series::{AxisId, MAX_SERIES_ID, PaneId, Placement, Series, SeriesError, SeriesId};

impl Graph {
    /// Adds `series` after the others, so the panes draw it on top, and returns its id, one
    /// above every id the graph has handed out or its history names. The first
    /// [take](Self::take_series_changes) is a reset of each input.
    ///
    /// # Errors
    ///
    /// [`SeriesError::NoSuchOwner`] if the graph doesn't have its owner,
    /// [`SeriesError::NoSuchChart`] if it doesn't have a placement's chart, and
    /// [`SeriesError::IdsExhausted`] if the next id isn't below [`MAX_SERIES_ID`].
    pub fn add_series(&mut self, series: Series) -> Result<SeriesId, SeriesError> {
        self.check_series(&series)?;
        let id = SeriesId(self.next_series);
        // With the series checked, only an id at the bound is refused: every series and every
        // id the history names is below the next id.
        if self.put_series(id, self.series.len(), series) {
            Ok(id)
        } else {
            Err(SeriesError::IdsExhausted)
        }
    }

    /// Gives series `id` the kind, settings, bound outputs, owner and placements of `series`.
    /// Setting what it has records nothing. A series whose bound outputs changed starts again
    /// from a reset of each input.
    ///
    /// # Errors
    ///
    /// [`SeriesError::NoSuchSeries`] if there is no such series, and the errors of
    /// [`add_series`](Self::add_series) for an owner or a chart the graph doesn't have.
    pub fn set_series(&mut self, id: SeriesId, series: Series) -> Result<(), SeriesError> {
        let at = self.series_at(id).ok_or(SeriesError::NoSuchSeries(id))?;
        self.check_series(&series)?;
        let Some(current) = self.series.get_mut(at) else {
            return Err(SeriesError::NoSuchSeries(id));
        };
        if current.series == series {
            return Ok(());
        }
        if current.series.inputs != series.inputs {
            current.queue = SeriesQueue::new(series.inputs.len());
        }
        let old = mem::replace(&mut current.series, series.clone());
        self.record_series_change(id, series, old);
        Ok(())
    }

    pub(super) fn update_series_settings(
        &mut self,
        version: u32,
        mut settings: impl FnMut(SeriesId) -> Option<Vec<u8>>,
    ) {
        let mut changes = Vec::new();
        for entry in &mut self.series {
            if let Some(bytes) = settings(entry.id) {
                let series = &mut entry.series;
                if series.settings_version != Some(version) || series.settings != bytes {
                    let old = series.clone();
                    series.settings = bytes;
                    series.settings_version = Some(version);
                    changes.push((entry.id, series.clone(), old));
                }
            }
        }
        for (id, series, old) in changes {
            self.record_series_change(id, series, old);
        }
    }

    fn record_series_change(&mut self, id: SeriesId, series: Series, old: Series) {
        self.record(
            HostEdit::SetSeries {
                id,
                series: Box::new(series),
            },
            vec![InverseEdit::SetSeries { id, series: old }],
        );
    }

    /// Takes series `id` out of the graph and returns it, or `None` if there is no such series.
    /// An undo puts it back in its place in the order.
    ///
    /// The [settings layers](Self::set_layer) scoped to the series go first, in order of key,
    /// in a group with the remove, so one undo puts the series back with its layers. Removing a
    /// chart or a window removes the series it owns this way too.
    pub fn remove_series(&mut self, id: SeriesId) -> Option<Series> {
        let scope = LayerScope::Series(id);
        if !self.has_layers_scoped(scope) {
            return self.remove_unlayered_series(id);
        }
        self.begin_group();
        self.remove_layers_scoped(scope);
        let series = self.remove_unlayered_series(id);
        self.end_group();
        series
    }

    /// Takes series `id` out of the graph as [`remove_series`](Self::remove_series) does, for
    /// it and for an undo or a replay of a remove. Returns `None`, changing nothing, if there
    /// is no such series or a settings layer is scoped to it.
    pub(super) fn remove_unlayered_series(&mut self, id: SeriesId) -> Option<Series> {
        if self.has_layers_scoped(LayerScope::Series(id)) {
            return None;
        }
        let at = self.series_at(id)?;
        let KeptSeries { series, .. } = self.series.remove(at);
        self.record(
            HostEdit::RemoveSeries { id },
            vec![InverseEdit::AddSeries {
                id,
                at,
                series: series.clone(),
            }],
        );
        Some(series)
    }

    /// Moves series `id` to position `to` in the order the panes draw the series, counting
    /// from 0 at the bottom, as when the user puts volume under the candles. Moving it to the
    /// position it has records nothing.
    ///
    /// # Errors
    ///
    /// [`SeriesError::NoSuchSeries`] if there is no such series, and
    /// [`SeriesError::NoSuchPosition`] if `to` isn't below the number of series.
    pub fn move_series(&mut self, id: SeriesId, to: usize) -> Result<(), SeriesError> {
        let from = self.series_at(id).ok_or(SeriesError::NoSuchSeries(id))?;
        if to >= self.series.len() {
            return Err(SeriesError::NoSuchPosition(to));
        }
        if from == to {
            return Ok(());
        }
        let moved = self.series.remove(from);
        self.series.insert(to, moved);
        self.record(
            HostEdit::MoveSeries { id, to },
            vec![InverseEdit::MoveSeries { id, to: from }],
        );
        Ok(())
    }

    /// Removes the drawings on pane `pane` of `chart`, takes the pane out of every series'
    /// placements, and records `edit`, the app's removal of the pane, in one group, so one undo
    /// puts the pane back with its drawings and the series placed in it (ADR 0065, #421).
    ///
    /// Panes are app state, so the app removes the pane from its layout and hands the graph the
    /// edit that takes it back. The graph removes each drawing on the pane in drawing order,
    /// then makes a [`set_series`](Self::set_series) for each series placed in the pane, in the
    /// graph's order, then records `edit`. A series keeps its other placements, and one with
    /// none left stays in the graph without being drawn.
    ///
    /// # Errors
    ///
    /// [`SeriesError::NoSuchChart`] if the graph doesn't have `chart`. Nothing is recorded then.
    pub fn remove_pane(
        &mut self,
        chart: ChartId,
        pane: PaneId,
        edit: AppEdit,
    ) -> Result<(), SeriesError> {
        if !self.charts.contains_key(&chart) {
            return Err(SeriesError::NoSuchChart(chart));
        }
        self.begin_group();
        self.remove_drawings_where(|drawing| {
            drawing.placement.chart == chart && drawing.placement.pane == pane
        });
        self.clear_placements(|placement| placement.chart == chart && placement.pane == pane);
        self.app_edit(edit);
        self.end_group();
        Ok(())
    }

    /// The series placed in pane `pane` of `chart`, each with the axis that places it, in the
    /// order the pane draws them: the first at the bottom. A series placed in the pane twice,
    /// on two axes, comes once for each placement.
    pub fn series_in_pane(
        &self,
        chart: ChartId,
        pane: PaneId,
    ) -> impl Iterator<Item = (SeriesId, AxisId, &Series)> {
        SeriesInPane {
            series: &self.series,
            current: None,
            placements: &[],
            chart,
            pane,
        }
    }

    /// The scopes of the settings layers series `id` resolves from, the one that wins first:
    /// its own, then its owner's chain, a chart and the chart's window, or a window, then the
    /// workspace (ADR 0065). `None` if there is no such series.
    ///
    /// The graph doesn't resolve settings: the host reads the layers of each scope and, as for
    /// a node, adds the plugin's and the user's defaults below them and a chart's variants for
    /// its symbol and timeframe (ADR 0062). A series resolves by its owner alone, however many
    /// charts it is placed on.
    #[must_use]
    pub fn series_layer_scopes(&self, id: SeriesId) -> Option<Vec<LayerScope>> {
        let series = self.series(id)?;
        let mut scopes = vec![LayerScope::Series(id)];
        scopes.extend(LayerScope::owner_chain(series.owner, |chart| {
            self.charts.get(&chart).map(|kept| kept.window)
        }));
        Some(scopes)
    }

    /// Series `id`, if the graph has it.
    #[must_use]
    pub fn series(&self, id: SeriesId) -> Option<&Series> {
        self.series
            .iter()
            .find(|kept| kept.id == id)
            .map(|kept| &kept.series)
    }

    /// Every series with its id, in the order the panes draw them: the first at the bottom, so
    /// later ones cover it. That is the order of id unless [`move_series`](Self::move_series)
    /// moved one.
    pub fn series_in_order(&self) -> impl Iterator<Item = (SeriesId, &Series)> {
        self.series.iter().map(|kept| (kept.id, &kept.series))
    }

    /// The changes of series `id`'s bound outputs since the last take, one list per input, in
    /// the order of its inputs. `None` if there is no such series.
    ///
    /// An input's list is a reset of its output's whole dataset when the series is new, its
    /// bound outputs changed or [`reset_series`](Self::reset_series) asked for one. It is also
    /// a reset once more rows are queued than the output holds, so a series on a hidden chart
    /// costs at most a copy of its rows. It is empty for an output with no dataset, such as one of a removed node: the
    /// input has no rows, and its next list with rows is a reset.
    pub fn take_series_changes(&mut self, id: SeriesId) -> Option<Vec<Vec<Change>>> {
        let Self {
            series, outputs, ..
        } = self;
        let kept = series.iter_mut().find(|kept| kept.id == id)?;
        let count = kept.series.inputs.len().min(kept.queue.inputs.len());
        let mut taken = Vec::with_capacity(count);
        for (&input, queued) in kept.series.inputs.iter().zip(&mut kept.queue.inputs) {
            taken.push(queued.take(dataset_at(outputs, input)));
        }
        Some(taken)
    }

    /// Makes the next [take](Self::take_series_changes) of series `id` a reset of every input,
    /// as the host asks after a Feed failed and left the series' copies in a state it doesn't
    /// know. Returns `false` if there is no such series.
    pub fn reset_series(&mut self, id: SeriesId) -> bool {
        let Some(kept) = self.series.iter_mut().find(|kept| kept.id == id) else {
            return false;
        };
        kept.queue = SeriesQueue::new(kept.series.inputs.len());
        true
    }

    /// Puts `series` in the graph as `id` at position `at` and records the edit, for
    /// [`add_series`](Self::add_series), a load, and an undo or a replay of an add. Returns
    /// `false`, changing nothing, if `id` is taken or isn't below [`MAX_SERIES_ID`], `at` is
    /// past the end, or the graph doesn't have the series' owner or a placement's chart.
    pub(super) fn put_series(&mut self, id: SeriesId, at: usize, series: Series) -> bool {
        if id.0 >= MAX_SERIES_ID
            || at > self.series.len()
            || self.series_at(id).is_some()
            || self.check_series(&series).is_err()
        {
            return false;
        }
        self.reserve_series(id);
        let queue = SeriesQueue::new(series.inputs.len());
        let kept = KeptSeries {
            id,
            series: series.clone(),
            queue,
        };
        self.series.insert(at, kept);
        self.record(
            HostEdit::AddSeries {
                id,
                at,
                series: Box::new(series),
            },
            vec![InverseEdit::RemoveSeries { id }],
        );
        true
    }

    /// Removes the series `chart` owns, and takes `chart` out of the placements of the others,
    /// for a removal of the chart.
    pub(super) fn clear_chart_from_series(&mut self, chart: ChartId) {
        for id in self.series_owned_by(Owner::Chart(chart)) {
            self.remove_series(id);
        }
        self.clear_placements(|placement| placement.chart == chart);
    }

    /// Drops the placements `cleared` picks from every series with
    /// [`set_series`](Self::set_series), in the graph's order.
    pub(super) fn clear_placements(&mut self, cleared: impl Fn(&Placement) -> bool) {
        let mut placed: Vec<(SeriesId, Series)> = Vec::new();
        for kept in &self.series {
            if kept.series.placements.iter().any(&cleared) {
                placed.push((kept.id, kept.series.clone()));
            }
        }
        for (id, mut series) in placed {
            series.placements.retain(|placement| !cleared(placement));
            // Can't fail: the series is there, and so are its owner and its other charts.
            let _kept = self.set_series(id, series);
        }
    }

    /// The series `owner` owns, in the order the panes draw them.
    pub(super) fn series_owned_by(&self, owner: Owner) -> Vec<SeriesId> {
        self.series
            .iter()
            .filter(|kept| kept.series.owner == Some(owner))
            .map(|kept| kept.id)
            .collect()
    }

    /// Whether a series reads an output of `node`.
    pub(super) fn has_series_reading(&self, node: super::NodeId) -> bool {
        self.series
            .iter()
            .any(|kept| kept.series.inputs.iter().any(|input| input.node == node))
    }

    /// Whether a series is owned by `chart` or placed on it.
    pub(super) fn chart_has_series(&self, chart: ChartId) -> bool {
        self.series.iter().any(|kept| {
            kept.series.owner == Some(Owner::Chart(chart)) || kept.series.is_placed_on(chart)
        })
    }

    /// Stops handing out `id` and the ids below it to new series.
    pub(super) fn reserve_series(&mut self, id: SeriesId) {
        self.next_series = self.next_series.max(id.0.saturating_add(1));
    }

    /// Series `id`'s position in the order, or `None` if there is no such series.
    fn series_at(&self, id: SeriesId) -> Option<usize> {
        self.series.iter().position(|kept| kept.id == id)
    }

    /// Checks that the graph has `series`' owner and each of its placements' charts.
    fn check_series(&self, series: &Series) -> Result<(), SeriesError> {
        // Only a chart or a window can own a series (ADR 0098).
        if let Some(owner) = series.owner
            && (matches!(owner, Owner::Node(_)) || !self.has_owner(owner))
        {
            return Err(SeriesError::NoSuchOwner(owner));
        }
        match series
            .placements
            .iter()
            .find(|placement| !self.charts.contains_key(&placement.chart))
        {
            Some(placement) => Err(SeriesError::NoSuchChart(placement.chart)),
            None => Ok(()),
        }
    }

    /// Queues `change`, which `output` just made, for each series input bound to it.
    pub(super) fn queue_for_series(&mut self, output: OutputPort, change: &Change) {
        let held = self.output(output).map_or(0, Dataset::row_count);
        for kept in &mut self.series {
            for (&input, queued) in kept.series.inputs.iter().zip(&mut kept.queue.inputs) {
                if input == output {
                    queued.push(change, held);
                }
            }
        }
    }
}

/// A series the graph keeps, with its id and what is queued for it.
#[derive(Debug)]
pub(super) struct KeptSeries {
    id: SeriesId,
    series: Series,
    queue: SeriesQueue,
}

/// What is queued for each input of a series, in the order of its inputs.
#[derive(Debug)]
struct SeriesQueue {
    inputs: Vec<InputQueue>,
}

impl SeriesQueue {
    /// A queue for `inputs` inputs, whose next take is a reset of each.
    fn new(inputs: usize) -> Self {
        Self {
            inputs: vec![InputQueue::Reset; inputs],
        }
    }
}

/// What is queued for one input of a series.
#[derive(Clone, Debug)]
enum InputQueue {
    /// The next take is a reset of the output's whole dataset. A reset reads the dataset when
    /// it is taken, so the queue holds no rows.
    Reset,
    /// The changes since the last take, and how many rows they hold together.
    Changes { changes: Vec<Change>, rows: usize },
}

impl InputQueue {
    /// Queues `change`, after which the output holds `held` rows.
    ///
    /// A reset, or a change that brings the rows queued past `held`, turns the queue into a
    /// reset: past that point the changes cost more to send than the rows they lead to.
    fn push(&mut self, change: &Change, held: usize) {
        let Self::Changes { changes, rows } = self else {
            return;
        };
        let added = match change {
            Change::Reset(_) => {
                *self = Self::Reset;
                return;
            }
            Change::Append(appended) => appended.row_count(),
            Change::UpdateLast(_) => 1,
            Change::Revise { with, .. } => with.row_count(),
        };
        *rows = rows.saturating_add(added);
        if *rows > held {
            *self = Self::Reset;
        } else {
            changes.push(change.clone());
        }
    }

    /// Hands over what is queued for the input bound to `dataset`, and leaves the queue empty.
    /// With no dataset there are no rows to send, and nothing is taken: an output's next
    /// dataset comes as a reset, which turns the queue into one.
    fn take(&mut self, dataset: Option<&Dataset>) -> Vec<Change> {
        let Some(dataset) = dataset else {
            return Vec::new();
        };
        let empty = Self::Changes {
            changes: Vec::new(),
            rows: 0,
        };
        match mem::replace(self, empty) {
            Self::Reset => vec![Change::Reset(dataset.clone())],
            Self::Changes { changes, .. } => changes,
        }
    }
}

/// The dataset on `port` among `outputs`, the graph's datasets by node and port, as
/// [`Graph::output`] reads it.
fn dataset_at(outputs: &[Vec<Option<OutputSlot>>], port: OutputPort) -> Option<&Dataset> {
    outputs
        .get(port.node.0)?
        .get(port.port)?
        .as_ref()
        .map(|slot| &slot.dataset)
}

/// Iterator over the series placed in one pane of a chart, avoiding nested `FlatMap`/`Filter`
/// adapters in the lite `.wasm` (#527).
struct SeriesInPane<'a> {
    series: &'a [KeptSeries],
    current: Option<&'a KeptSeries>,
    placements: &'a [Placement],
    chart: ChartId,
    pane: PaneId,
}

impl<'a> Iterator for SeriesInPane<'a> {
    type Item = (SeriesId, AxisId, &'a Series);

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some((placement, rest)) = self.placements.split_first() {
                self.placements = rest;
                if placement.chart == self.chart
                    && placement.pane == self.pane
                    && let Some(kept) = self.current
                {
                    return Some((kept.id, placement.axis, &kept.series));
                }
                continue;
            }
            let (kept, rest) = self.series.split_first()?;
            self.series = rest;
            self.current = Some(kept);
            self.placements = &kept.series.placements;
        }
    }
}
