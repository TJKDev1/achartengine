//! Adding a plugin's node to a chart, with its series in the price pane or a new pane, as one
//! undo group (ADR 0065, ADR 0075).

use achart_chart::ChartView;
use achart_core::{AbandonError, ChartId, Graph, OutputPort, Placement, Walked};
use achart_view::{Chart, PaneLayout};

use super::{Relaid, WindowKey, Windows, record};
use crate::{AddToChart, AddToChartError, AddedToChart, Host, PaneChoice, YourDefaults};

impl Windows {
    /// Adds a compute plugin's node and a series for each of its columns to a chart, as one undo
    /// step.
    ///
    /// The palette's Add step makes this call (ADR 0075). The step's label is `Add` and the
    /// plugin's name, such as `Add SMA`. Each `f64` column of the node's outputs gets a series of
    /// kind `add.series`, and `add.pane` chooses whether they go over the price or on a new pane.
    ///
    /// - The chart owns the node and its series, so closing the chart removes them.
    /// - The node's settings are what its stack resolves to with the input values as its own
    ///   layer on top (ADR 0062). If it is the workspace's first node of the plugin, the
    ///   workspace first takes its copy of `add.your_defaults`, in the same group.
    /// - The first series of its kind takes its defaults from the host's preferences.
    ///   Each output column overrides the stack's `column` setting.
    /// - Each of the node's inputs is wired to the first output whose schema satisfies the
    ///   input's, in the order the graph lists the chart's series and then each series' inputs.
    ///   A moving average that reads `close` takes the source the candles read.
    /// - [`PaneChoice::Price`] places the series on the pane and axis of the first series that
    ///   reads what the node's first input reads, and [`PaneChoice::New`] on a new pane at the
    ///   bottom, which the window's layout gets in the same group.
    ///
    /// An undo takes back the node, its wires, its series and the new pane together; the app
    /// passes the walked app edits through [`walked`](Self::walked) as for any other undo. A
    /// redo puts them back with the same ids.
    ///
    /// # Errors
    ///
    /// [`AddToChartError::UnknownPlugin`] or [`AddToChartError::UnknownSeries`] if the plugin or
    /// series kind isn't loaded, [`AddToChartError::NoSuchChart`] if no open window shows the
    /// chart, [`AddToChartError::Invalid`] if an input value doesn't fit an input field of the
    /// plugin's schema, [`AddToChartError::NotStarted`] if the node doesn't start,
    /// [`AddToChartError::NoInputFits`] if no series on the chart can feed one of its inputs,
    /// [`AddToChartError::InvalidSeries`] if a series setting doesn't fit the series kind's,
    /// [`AddToChartError::NothingToDraw`] if its outputs have no `f64` column, and the graph's
    /// or the layout's refusals. Nothing changes then: the checks run before the first edit, and
    /// a refusal after it abandons the group, except with [`AddToChartError::NotTakenBack`].
    /// `NoInputFits` is checked after the node starts, because a plugin declares its inputs in
    /// its answer to Init, so that refusal starts the plugin and drops it.
    pub fn add_to_chart(
        &mut self,
        host: &mut Host,
        add: &AddToChart<'_>,
    ) -> Result<AddedToChart, AddToChartError> {
        let saved = host.saved_defaults(add.series);
        self.add_to_chart_with_series_defaults(host, add, saved.as_your_defaults())
    }

    /// Adds as [`add_to_chart`](Self::add_to_chart) does, with `series_defaults` for the
    /// output series and [`AddToChart::your_defaults`] for the compute plugin. Each kind
    /// keeps its workspace copy once taken, even if the copy was empty.
    ///
    /// # Errors
    ///
    /// As [`add_to_chart`](Self::add_to_chart).
    pub fn add_to_chart_with_series_defaults(
        &mut self,
        host: &mut Host,
        add: &AddToChart<'_>,
        series_defaults: YourDefaults<'_>,
    ) -> Result<AddedToChart, AddToChartError> {
        let key = self
            .window_of(host.graph(), add.chart)
            .ok_or(AddToChartError::NoSuchChart(add.chart))?;
        let started = host.start_chart_add(add, series_defaults)?;
        let window = self
            .open
            .get(&key)
            .ok_or(AddToChartError::NoSuchChart(add.chart))?;
        let before = window.layout.clone();
        let mut after = before.clone();
        let chart = after
            .as_mut()
            .and_then(|layout| layout.chart_mut(add.chart))
            .ok_or(AddToChartError::NoSuchChart(add.chart))?;
        let placement = match add.pane {
            PaneChoice::Price => {
                { price_placement(host.graph(), add.chart, started.first_wire(), &chart.panes) }
                    .ok_or(AddToChartError::NoSuchChart(add.chart))?
            }
            PaneChoice::New => new_pane(add.chart, chart)?,
        };
        host.graph_mut()
            .begin_group_with_label(started.label.clone());
        let added = match host.make_chart_add(started, add, placement) {
            Ok(added) => added,
            Err(error) => return Err(abandon(host, error)),
        };
        if add.pane == PaneChoice::New {
            record(
                host.graph_mut(),
                &[Relaid::new(key, before, after.as_ref())],
            );
        }
        host.graph_mut().end_group();
        if add.pane == PaneChoice::New
            && let Some(window) = self.open.get_mut(&key)
        {
            window.layout = after;
        }
        Ok(added)
    }

    /// Adds as [`add_to_chart`](Self::add_to_chart) does, in an undo group it leaves open, for
    /// the palette's preview (ADR 0075). The group has the label the add's own would have.
    ///
    /// The app ends the group with [`Graph::end_group`], which makes the add one undo step, or
    /// takes it back with [`abandon_add`](Self::abandon_add). No other edit may go in the group
    /// while it's open.
    ///
    /// # Errors
    ///
    /// As [`add_to_chart`](Self::add_to_chart). The group is closed then, and nothing changed
    /// unless the error is [`AddToChartError::NotTakenBack`].
    pub(crate) fn begin_add(
        &mut self,
        host: &mut Host,
        add: &AddToChart<'_>,
    ) -> Result<AddedToChart, AddToChartError> {
        let label = host.add_label(add.plugin);
        host.graph_mut().begin_group_with_label(label);
        match self.add_to_chart(host, add) {
            Ok(added) => Ok(added),
            Err(error) => {
                // The add took its own edits back, or kept them with `NotTakenBack`, which
                // this group then holds as one step.
                host.graph_mut().end_group();
                Err(error)
            }
        }
    }

    /// Takes back the add of [`begin_add`](Self::begin_add), closes its group, and lays the
    /// windows out again as an undo does.
    ///
    /// The steps to redo that the add's first edit dropped stay dropped (#636).
    ///
    /// # Errors
    ///
    /// The [`AbandonError`] if the graph couldn't take the group back. The group ends then,
    /// with its edits made, as one undo step.
    pub(crate) fn abandon_add(&mut self, host: &mut Host) -> Result<(), AbandonError> {
        let walked = host.with_factory(|graph, factory| graph.abandon_group(factory))?;
        if let Walked::Step { app_edits, .. } = walked {
            // The group holds only the add, whose one app edit is its window's layout. No chart
            // comes back, so no view is asked for.
            let _others = self.walked(host.graph(), &app_edits, |_, _, _| ChartView::new());
        }
        Ok(())
    }

    /// The key of the open window that shows the graph's chart `chart`.
    fn window_of(&self, graph: &Graph, chart: ChartId) -> Option<WindowKey> {
        let key = WindowKey(graph.chart(chart)?.window.0);
        let shown = self.open.get(&key)?.layout.as_ref()?.chart(chart).is_some();
        shown.then_some(key)
    }
}

/// Where a series over the price of `chart` goes: the pane and axis of the chart's first series,
/// in the graph's order, that reads `feeding`, the output the node's first input reads, if its
/// axis is still in `panes`; or else the top pane and its first axis. Taking the series that
/// reads the same data, rather than the chart's first, keeps an overlay off an oscillator's pane
/// when the user reordered the series.
fn price_placement(
    graph: &Graph,
    chart: ChartId,
    feeding: Option<OutputPort>,
    panes: &PaneLayout,
) -> Option<Placement> {
    let reading = graph
        .series_in_order()
        .filter(|(_, series)| feeding.is_some_and(|output| series.inputs.contains(&output)))
        .flat_map(|(_, series)| &series.placements)
        .find(|at| at.chart == chart && panes.axis(at.axis).is_some());
    if let Some(&placement) = reading {
        return Some(placement);
    }
    let top = panes.panes().first()?;
    Some(Placement {
        chart,
        pane: top.id,
        axis: top.axes.first()?.id,
    })
}

/// Adds a pane at the bottom of `chart`, a quarter of its height, and returns where its series
/// go: on its one axis.
fn new_pane(id: ChartId, chart: &mut Chart) -> Result<Placement, AddToChartError> {
    let total: f64 = chart.panes.panes().iter().map(|pane| pane.height).sum();
    // A third of the others' total is a quarter of the new total.
    let (pane, axis) = chart
        .panes
        .add_pane(usize::MAX, total / 3.0)
        .map_err(AddToChartError::Pane)?;
    Ok(Placement {
        chart: id,
        pane,
        axis,
    })
}

/// Takes back the graph's open group after `error`, and returns it, or
/// [`AddToChartError::NotTakenBack`] if the group's edits stay.
fn abandon(host: &mut Host, error: AddToChartError) -> AddToChartError {
    // The layout's app edit is recorded after every edit that can fail, so none needs taking
    // back.
    match host.with_factory(|graph, factory| graph.abandon_group(factory)) {
        Ok(_walked) => error,
        Err(undo) => AddToChartError::NotTakenBack {
            edit: Box::new(error),
            undo: Box::new(undo),
        },
    }
}

#[cfg(test)]
mod tests;
