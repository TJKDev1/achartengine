//! The charts and windows the graph keeps for the host (ADR 0062).
//!
//! Like drawings, they change no output, but adding, changing and removing them are host edits.
//! The journal records them, so a replay ends with the same charts and windows, and the history
//! takes them back in the order the user made them, with the node and drawing edits.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::Graph;
use super::history::InverseEdit;
use crate::chart::{ChartError, ChartId, ChartState, MAX_CHART_ID, MAX_WINDOW_ID, WindowId};
use crate::journal::HostEdit;

impl Graph {
    /// Adds window `id`, which the host picks. Returns `false`, changing nothing, if the graph
    /// has it already or `id` isn't below [`MAX_WINDOW_ID`].
    pub fn add_window(&mut self, id: WindowId) -> bool {
        if id.0 >= MAX_WINDOW_ID || !self.windows.insert(id) {
            return false;
        }
        self.record(
            HostEdit::AddWindow { id },
            vec![InverseEdit::RemoveWindow { id }],
        );
        true
    }

    /// Removes window `id` and every chart in it, as one undo step. Returns `false` if there is
    /// no such window.
    ///
    /// A window with charts is removed in a group: the journal records a remove of each chart,
    /// in order of id, then the remove of the window, so an undo puts the window back before
    /// its charts.
    pub fn remove_window(&mut self, id: WindowId) -> bool {
        if !self.windows.contains(&id) {
            return false;
        }
        let charts: Vec<ChartId> = self
            .charts
            .iter()
            .filter(|(_, chart)| chart.window == id)
            .map(|(&chart, _)| chart)
            .collect();
        if charts.is_empty() {
            return self.remove_empty_window(id);
        }
        self.begin_group();
        for chart in charts {
            self.remove_chart(chart);
        }
        self.remove_empty_window(id);
        self.end_group();
        true
    }

    /// Whether the graph has window `id`.
    #[must_use]
    pub fn has_window(&self, id: WindowId) -> bool {
        self.windows.contains(&id)
    }

    /// Every window, in order of id.
    pub fn windows(&self) -> impl Iterator<Item = WindowId> {
        self.windows.iter().copied()
    }

    /// Adds `chart` and returns its id, one above every id the graph has handed out or its
    /// history names.
    ///
    /// # Errors
    ///
    /// [`ChartError::NoSuchWindow`] if the graph doesn't have the chart's window, and
    /// [`ChartError::IdsExhausted`] if the next id isn't below [`MAX_CHART_ID`].
    pub fn add_chart(&mut self, chart: ChartState) -> Result<ChartId, ChartError> {
        if !self.windows.contains(&chart.window) {
            return Err(ChartError::NoSuchWindow(chart.window));
        }
        let id = ChartId(self.next_chart);
        // With the window there, only an id at the bound is refused: every chart and every id
        // the history names is below the next id.
        if self.put_chart(id, chart) {
            Ok(id)
        } else {
            Err(ChartError::IdsExhausted)
        }
    }

    /// Shows `symbol` on chart `id`. Setting the symbol it has records nothing.
    ///
    /// # Errors
    ///
    /// [`ChartError::NoSuchChart`] if there is no such chart.
    pub fn set_chart_symbol(&mut self, id: ChartId, symbol: String) -> Result<(), ChartError> {
        let chart = self.chart(id).ok_or(ChartError::NoSuchChart(id))?;
        let changed = ChartState {
            symbol,
            ..chart.clone()
        };
        self.set_chart(id, changed)
    }

    /// Shows `timeframe` on chart `id`. Setting the timeframe it has records nothing.
    ///
    /// # Errors
    ///
    /// [`ChartError::NoSuchChart`] if there is no such chart.
    pub fn set_chart_timeframe(
        &mut self,
        id: ChartId,
        timeframe: String,
    ) -> Result<(), ChartError> {
        let chart = self.chart(id).ok_or(ChartError::NoSuchChart(id))?;
        let changed = ChartState {
            timeframe,
            ..chart.clone()
        };
        self.set_chart(id, changed)
    }

    /// Moves chart `id` to window `window`. The chart keeps its id. Moving it to the window it
    /// is in records nothing.
    ///
    /// The graph closes no window the chart leaves: a window may still hold panels, and the
    /// host removes one left empty in the same group as the move (ADR 0062).
    ///
    /// # Errors
    ///
    /// [`ChartError::NoSuchChart`] if there is no such chart, and
    /// [`ChartError::NoSuchWindow`] if there is no such window.
    pub fn move_chart(&mut self, id: ChartId, window: WindowId) -> Result<(), ChartError> {
        let chart = self.chart(id).ok_or(ChartError::NoSuchChart(id))?;
        let changed = ChartState {
            window,
            ..chart.clone()
        };
        self.set_chart(id, changed)
    }

    /// Removes chart `id` and returns what the graph kept of it, or `None` if there is no such
    /// chart.
    pub fn remove_chart(&mut self, id: ChartId) -> Option<ChartState> {
        let chart = self.charts.remove(&id)?;
        self.record(
            HostEdit::RemoveChart { id },
            vec![InverseEdit::AddChart {
                id,
                chart: chart.clone(),
            }],
        );
        Some(chart)
    }

    /// Chart `id`, if the graph has it.
    #[must_use]
    pub fn chart(&self, id: ChartId) -> Option<&ChartState> {
        self.charts.get(&id)
    }

    /// Every chart with its id, in order of id.
    pub fn charts(&self) -> impl Iterator<Item = (ChartId, &ChartState)> {
        self.charts.iter().map(|(&id, chart)| (id, chart))
    }

    /// Puts `chart` in the graph as `id` and records the edit, for
    /// [`add_chart`](Self::add_chart) and for an undo or a replay of an add. Returns `false`,
    /// changing nothing, if `id` is taken or isn't below [`MAX_CHART_ID`], or the graph doesn't
    /// have the chart's window.
    pub(super) fn put_chart(&mut self, id: ChartId, chart: ChartState) -> bool {
        if id.0 >= MAX_CHART_ID
            || self.charts.contains_key(&id)
            || !self.windows.contains(&chart.window)
        {
            return false;
        }
        self.reserve_chart(id);
        self.charts.insert(id, chart.clone());
        self.record(
            HostEdit::AddChart { id, chart },
            vec![InverseEdit::RemoveChart { id }],
        );
        true
    }

    /// Removes window `id` and records the edit, for
    /// [`remove_window`](Self::remove_window) and for an undo or a replay of a remove. Returns
    /// `false`, changing nothing, if there is no such window or a chart is still in it.
    pub(super) fn remove_empty_window(&mut self, id: WindowId) -> bool {
        if self.charts.values().any(|chart| chart.window == id) || !self.windows.remove(&id) {
            return false;
        }
        self.record(
            HostEdit::RemoveWindow { id },
            vec![InverseEdit::AddWindow { id }],
        );
        true
    }

    /// Gives chart `id` the state `chart`, and records the edit unless nothing changed.
    ///
    /// # Errors
    ///
    /// [`ChartError::NoSuchChart`] if there is no such chart, and
    /// [`ChartError::NoSuchWindow`] if the graph doesn't have `chart`'s window.
    pub(super) fn set_chart(&mut self, id: ChartId, chart: ChartState) -> Result<(), ChartError> {
        if !self.windows.contains(&chart.window) {
            return Err(ChartError::NoSuchWindow(chart.window));
        }
        let Some(kept) = self.charts.get_mut(&id) else {
            return Err(ChartError::NoSuchChart(id));
        };
        if *kept == chart {
            return Ok(());
        }
        let old = core::mem::replace(kept, chart.clone());
        self.record(
            HostEdit::SetChart { id, chart },
            vec![InverseEdit::SetChart { id, chart: old }],
        );
        Ok(())
    }

    /// Stops handing out `id` and the ids below it to new charts.
    pub(super) fn reserve_chart(&mut self, id: ChartId) {
        self.next_chart = self.next_chart.max(id.0.saturating_add(1));
    }
}
