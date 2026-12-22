//! Asking the sources of the charts in the windows for older rows, once a chart shows times
//! before its first row (ADR 0100).

use std::collections::BTreeMap;

use achart_chart::ChartView;
use achart_core::{Graph, NodeId, Timestamp};
use achart_view::{Chart, ChartId, ChartRange};

use super::Windows;
use crate::Host;
use crate::host::Shown;

impl Windows {
    /// Asks the sources of every chart that shows times before their first row for older rows.
    /// Returns whether it asked any. The rows arrive in a later [`Host::step`].
    ///
    /// [`receive`](Self::receive) runs this, so only an app that calls
    /// [`receive_deferred`](Self::receive_deferred) runs it itself, on each delivery. Running it
    /// more often asks for nothing twice: a source gets one request at a time, and none once it
    /// has no more rows, fails, or holds [`MAX_LOADED_ROWS`](crate::MAX_LOADED_ROWS) (ADR 0100).
    /// Charts that share a source share its requests, whichever window they are in.
    ///
    /// A chart that follows its newest rows asks for none before its first draw, since the width
    /// of its plot says how many rows it shows.
    pub fn load_older_rows(&mut self, host: &mut Host) -> bool {
        // A range picked for the rows of another symbol would ask the new one for the wrong times.
        self.reset_stale_ranges(host.graph());
        let mut shown_of: BTreeMap<NodeId, Shown> = BTreeMap::new();
        for window in self.open.values() {
            for (&id, view) in &window.views {
                let Some(chart) = window.chart(id) else {
                    continue;
                };
                let Some(from) = shown_from(host.graph(), view, (id, chart)) else {
                    continue;
                };
                for source in sources_of_chart(host, id) {
                    let shown = shown_of.entry(source).or_insert_with(|| Shown {
                        from,
                        ranges: BTreeMap::new(),
                    });
                    shown.from = shown.from.min(from);
                    shown.ranges.insert(id, chart.range);
                }
            }
        }
        let mut asked = false;
        for (source, shown) in shown_of {
            asked |= host.ask_for_older(source, shown);
        }
        asked
    }
}

/// The sources that the series on the chart `id` read from, some of them more than once.
fn sources_of_chart(host: &Host, id: ChartId) -> impl Iterator<Item = NodeId> {
    host.graph()
        .series_in_order()
        .filter(move |(_, series)| series.placements.iter().any(|place| place.chart == id))
        .flat_map(|(series, _)| host.sources_of(series))
}

/// The earliest time that `chart`, with its id and drawn by `view`, shows. `None` if it always
/// shows every row, or follows the newest ones and wasn't drawn yet.
fn shown_from(
    graph: &Graph,
    view: &ChartView,
    (id, chart): (ChartId, &Chart),
) -> Option<Timestamp> {
    match chart.range {
        ChartRange::All => None,
        ChartRange::Fixed(viewport) => Some(viewport.start()),
        ChartRange::Latest(_) => {
            let viewport = view.viewport(graph, (id, chart), view.last_area()?)?;
            Some(viewport.start())
        }
    }
}

#[cfg(test)]
mod tests;
