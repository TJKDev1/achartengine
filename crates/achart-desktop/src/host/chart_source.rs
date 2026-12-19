//! Where a chart's data comes from, as the shell's View names it (ADR 0064).

use achart_abi::shell::ChartSource;
use achart_core::{ChartId, Edge, NodeId, PaneId};

use super::Host;

impl Host {
    /// The source of the series in pane `pane` of `chart` that the readout reads: the first
    /// whose legend has a value, as `ChartView::readout` picks it, or the first of the pane
    /// before any has bound. The source is the node the series' main input reads, followed up
    /// each node's first input to a node with none. `None` if the pane shows no series or its
    /// main input reads no node.
    ///
    /// The name is its plugin's display name, or the node's kind when the plugin isn't loaded,
    /// and the connection is the node's latest report (ADR 0064).
    pub(crate) fn chart_source(&self, chart: ChartId, pane: PaneId) -> Option<ChartSource> {
        let has_legend = |id| {
            self.series
                .bound(id)
                .is_some_and(|bound| !bound.legend.is_empty())
        };
        let mut placed = self.graph.series_in_pane(chart, pane);
        let first = placed.next()?;
        let (_, _, series) = core::iter::once(first)
            .chain(placed)
            .find(|&(id, _, _)| has_legend(id))
            .unwrap_or(first);
        let node = self.upstream_source(series.inputs.first()?.node);
        let kind = &self.graph.description(node)?.kind;
        let name = self
            .plugins
            .get(kind)
            .map_or(kind.as_str(), |loaded| loaded.manifest.display_name());
        let connection = self
            .links
            .get(&node)
            .filter(|linked| linked.is_alive())
            .and_then(|linked| linked.link.connection());
        Some(ChartSource {
            name: name.to_owned(),
            connection,
        })
    }

    /// Follows first inputs from `node` up to a node with no inputs. Feedback edges are
    /// skipped, since they lead back down the graph (ADR 0042), and the forward edges have no
    /// cycle, so the walk ends.
    fn upstream_source(&self, mut node: NodeId) -> NodeId {
        loop {
            let first_input = self
                .graph
                .connections(node)
                .into_iter()
                .filter(|wire| wire.to.node == node && wire.edge == Edge::Forward)
                .min_by_key(|wire| wire.to.port);
            match first_input {
                Some(wire) => node = wire.from.node,
                None => return node,
            }
        }
    }
}
