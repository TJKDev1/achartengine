//! Where a chart's data comes from, as the shell's View names it, the timeframes it offers and how
//! a source is connected (ADR 0064).

use achart_abi::shell::ChartSource;
use achart_abi::{ConnectionState, Settings, SettingsCodec as _};
use achart_core::{ChartId, Edge, NodeId, PaneId};
use achart_host::settings_schema::{Field, SettingsSchema};

use super::Host;
use super::legend_title::applies;

impl Host {
    /// How `node` is connected to where its data comes from, as its plugin last reported it with
    /// [`HostRequest::ConnectionState`](achart_abi::HostRequest::ConnectionState). It can be any
    /// node, whether or not a chart shows it.
    ///
    /// `None` if the node isn't there or isn't running, or if its plugin hasn't reported since the
    /// node was built, as one that is no source never does. So `None` says nothing about a
    /// connection, and isn't the same as [`Offline`](ConnectionState::Offline).
    ///
    /// The host doesn't check the report. A source can say that it is
    /// [`Connected`](ConnectionState::Connected) while no price comes, and one whose plugin
    /// [stopped](achart_host::Logs::stopped) keeps its last report. An app that needs a price that
    /// is up to date looks at the price's time too.
    #[must_use]
    pub fn connection_state(&self, node: NodeId) -> Option<ConnectionState> {
        let linked = self.links.get(&node)?;
        linked.is_alive().then(|| linked.link.connection())?
    }

    /// The source node of the series in pane `pane` of `chart` that the readout reads: the first
    /// whose legend has a value, as `ChartView::readout` picks it, or the first of the pane
    /// before any has bound. The source is the node the series' main input reads, followed up
    /// to a node with no forward input, as [`upstream_source`](Self::upstream_source) says. `None`
    /// if the pane shows no series or its main input reads no node.
    pub(crate) fn source_node(&self, chart: ChartId, pane: PaneId) -> Option<NodeId> {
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
        Some(self.upstream_source(series.inputs.first()?.node))
    }

    /// What the View says of [`source_node`](Self::source_node).
    ///
    /// The name is its plugin's display name, or the node's kind when the plugin isn't loaded,
    /// and the connection is its [`connection_state`](Self::connection_state).
    pub(crate) fn chart_source(&self, chart: ChartId, pane: PaneId) -> Option<ChartSource> {
        let node = self.source_node(chart, pane)?;
        let kind = &self.graph.description(node)?.kind;
        let name = self
            .plugins
            .get(kind)
            .map_or(kind.as_str(), |loaded| loaded.manifest.display_name());
        Some(ChartSource {
            name: name.to_owned(),
            connection: self.connection_state(node),
            timeframes: self
                .timed_schema(node)
                .into_iter()
                .flat_map(|(schema, _)| schema.timeframes())
                .map(str::to_owned)
                .collect(),
        })
    }

    /// The settings schema of `node` and the setting that picks its timeframe, if it is a source
    /// whose schema marks one ([`SettingsSchema::timeframe_field`]) and its settings meet that
    /// one's `when`. A node with inputs isn't a source, though nothing may feed it.
    pub(in crate::host) fn timed_schema(&self, node: NodeId) -> Option<(&SettingsSchema, &Field)> {
        if !self.graph.inputs(node)?.is_empty() {
            return None;
        }
        let description = self.graph.description(node)?;
        let schema = self.schema_of(&description.kind).ok()?;
        let field = schema.timeframe_field()?;
        let read = field.when.is_none()
            || Settings::decode(&description.settings)
                .is_ok_and(|settings| applies(field, &settings));
        read.then_some((schema, field))
    }

    /// Follows inputs from `node` up to a node with no forward input, taking at each node the
    /// lowest-numbered input port that has a forward connection (ADR 0064). Feedback edges are skipped, since they lead back down the graph
    /// (ADR 0042), and the forward edges have no cycle, so the walk ends; it takes at most one
    /// step a node anyway, so a cycle a bug let in ends it too instead of hanging the frame.
    fn upstream_source(&self, mut node: NodeId) -> NodeId {
        for _ in 0..self.graph.descriptions().count() {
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
        node
    }
}

#[cfg(test)]
mod tests;
