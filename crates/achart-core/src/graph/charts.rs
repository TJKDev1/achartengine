//! The charts and windows the graph keeps for the host, and the owner of each node (ADR 0062).
//!
//! Like drawings, they change no output, but adding, changing and removing them are host edits.
//! The journal records them, so a replay ends with the same charts, windows and owners, and the
//! history takes them back in the order the user made them, with the node and drawing edits.
//! Removing a chart or a window removes the nodes and series it owns in the same group, and
//! removing a chart removes the drawings on it and takes it out of the placements of the other
//! series.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::history::InverseEdit;
use super::table::SortedMap;
use super::{Graph, Node, NodeId};
use crate::chart::{
    AddOwnedError, ChartError, ChartId, ChartState, MAX_CHART_ID, MAX_WINDOW_ID, Owner, OwnerError,
    WindowId,
};
use crate::description::{NodeDescription, NodeFactory};
use crate::journal::HostEdit;
use crate::layer::LayerScope;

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

    /// Removes window `id`, every chart in it with the drawings on them, every node and series
    /// it or its charts own and every settings layer scoped to any of them, as one undo step.
    /// Returns `false` if there is no such window.
    ///
    /// A node that a chart in another window still [draws](Self::charts_drawing) passes to that
    /// chart, as in [`remove_chart`](Self::remove_chart).
    ///
    /// A window with charts, nodes, series or layers is removed in a group: the journal records the
    /// removes of the window's series in the graph's order and then of each chart's, so a node goes
    /// with its owner once no series reads it (ADR 0098), then a [`set_series`](Self::set_series)
    /// of each other series placed on one of the charts. Then come the remove of each chart in
    /// order of id, as [`remove_chart`](Self::remove_chart) does it, the removes of the window's
    /// nodes in order of id, then of its layers in order of key, then the remove of the window. An
    /// undo puts each window, chart and node back before its layers, the window before its charts,
    /// and each chart before its nodes and series.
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
        let nodes = self.owned_by(Owner::Window(id));
        let mut series = self.series_owned_by(Owner::Window(id));
        for &chart in &charts {
            series.extend(self.series_owned_by(Owner::Chart(chart)));
        }
        let scope = LayerScope::Window(id);
        if charts.is_empty()
            && nodes.is_empty()
            && series.is_empty()
            && !self.has_layers_scoped(scope)
        {
            return self.remove_empty_window(id);
        }
        self.begin_group();
        for series in series {
            self.remove_series(series);
        }
        // Before the first chart goes, so none of its nodes passes to one that goes next.
        self.clear_placements(|placement| charts.contains(&placement.chart));
        for chart in charts {
            self.remove_chart(chart);
        }
        for node in nodes {
            self.pass_on_or_remove(node);
        }
        self.remove_layers_scoped(scope);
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

    /// Removes chart `id`, every drawing on it, every node and series it owns and every
    /// settings layer scoped to it or its nodes, and takes it out of the placements of every
    /// other series, as one undo step. Returns what the graph kept of the chart, or `None` if
    /// there is no such chart.
    ///
    /// A node it owns that another chart still [draws](Self::charts_drawing), such as the source
    /// of a split chart, stays with its layers and passes to the first of those charts (#958).
    ///
    /// A chart that has drawings, owns nodes or series, has series placed on it or has layers is
    /// removed in a group: the journal records the remove of each drawing on it in drawing order,
    /// then of each series it owns, then a [`set_series`](Self::set_series) of each other series
    /// placed on it, both in the graph's order, then the remove or the new owner of each node it
    /// owns in order of id, then the remove of each of the chart's layers in order of key, then the
    /// remove of the chart. An undo puts the chart back first, then its layers and nodes, the
    /// placements on it, the series it owned and its drawings.
    pub fn remove_chart(&mut self, id: ChartId) -> Option<ChartState> {
        let nodes = self.owned_by(Owner::Chart(id));
        let scope = LayerScope::Chart(id);
        if !self.charts.contains_key(&id)
            || (nodes.is_empty()
                && !self.chart_has_series(id)
                && !self.chart_has_drawings(id)
                && !self.has_layers_scoped(scope))
        {
            return self.remove_unowning_chart(id);
        }
        self.begin_group();
        self.remove_drawings_where(|drawing| drawing.placement.chart == id);
        self.clear_chart_from_series(id);
        for node in nodes {
            self.pass_on_or_remove(node);
        }
        self.remove_layers_scoped(scope);
        let chart = self.remove_unowning_chart(id);
        self.end_group();
        chart
    }

    /// The charts that draw `node`: those with a series placed on them that reads one of its
    /// outputs, directly or through other nodes. They are in order of their window's id and then
    /// of their own.
    #[must_use]
    pub fn charts_drawing(&self, node: NodeId) -> Vec<ChartId> {
        self.charts_drawing_without(node, None)
    }

    /// The nodes that `node` feeds, directly or through other nodes, by forward and feedback
    /// connections alike. A view wire ([`connect_view`](Self::connect_view)) doesn't count, since
    /// what a panel shows now decides nothing about the user's nodes.
    #[must_use]
    pub fn fed_by(&self, node: NodeId) -> Vec<NodeId> {
        self.fed_without(node, None)
    }

    /// The nodes that `node` feeds other than through `without`.
    fn fed_without(&self, node: NodeId, without: Option<NodeId>) -> Vec<NodeId> {
        let mut fed = Vec::new();
        let mut waiting = vec![node];
        while let Some(next) = waiting.pop() {
            let wires = self.connections(next).into_iter();
            let readers = wires
                .filter(|wire| wire.from.node == next && wire.edge.is_users())
                .map(|wire| wire.to.node)
                .filter(|&reader| Some(reader) != without);
            for reader in readers {
                // Feedback leads back to nodes already seen.
                if !fed.contains(&reader) {
                    fed.push(reader);
                    waiting.push(reader);
                }
            }
        }
        fed
    }

    /// Gives `node` to the first chart that draws it, or removes it if none does, once what owned
    /// it draws nothing any more.
    fn pass_on_or_remove(&mut self, node: NodeId) {
        match self.charts_drawing(node).first() {
            Some(&chart) => {
                self.put_owner(node, Some(Owner::Chart(chart)));
            }
            None => {
                self.remove(node);
            }
        }
    }

    /// The charts that draw `node` other than through `without`, as
    /// [`charts_drawing`](Self::charts_drawing) lists them.
    fn charts_drawing_without(&self, node: NodeId, without: Option<NodeId>) -> Vec<ChartId> {
        let mut fed = self.fed_without(node, without);
        fed.push(node);
        let mut charts: Vec<(WindowId, ChartId)> = self
            .series_in_order()
            .filter(|(_, series)| series.inputs.iter().any(|port| fed.contains(&port.node)))
            .flat_map(|(_, series)| &series.placements)
            .filter_map(|placement| {
                let chart = self.charts.get(&placement.chart)?;
                Some((chart.window, placement.chart))
            })
            .collect();
        charts.sort_unstable();
        charts.dedup();
        charts.into_iter().map(|(_, chart)| chart).collect()
    }

    /// Adds `node`, which the host built from `description`, as
    /// [`add_node`](Self::add_node) does, with `owner` as its owner. The add and the owner are
    /// one undo step.
    ///
    /// # Errors
    ///
    /// [`OwnerError::NoSuchOwner`] if the graph doesn't have the owner, and
    /// [`OwnerError::Nested`] if it is a node that another node owns. The graph is left
    /// unchanged.
    pub fn add_owned(
        &mut self,
        node: Box<dyn Node>,
        description: NodeDescription,
        owner: Owner,
    ) -> Result<NodeId, OwnerError> {
        self.check_owner(None, owner)?;
        self.begin_group();
        let id = self.add_node(node, description);
        self.put_owner(id, Some(owner));
        self.end_group();
        Ok(id)
    }

    /// Builds a node from `description` with `factory`, and adds it with `owner` as its owner
    /// like [`add_owned`](Self::add_owned).
    ///
    /// # Errors
    ///
    /// [`AddOwnedError::Owner`] as [`add_owned`](Self::add_owned) refuses the owner, and
    /// [`AddOwnedError::Build`] with what the factory reports. The graph is left unchanged.
    pub fn add_described_owned(
        &mut self,
        description: NodeDescription,
        owner: Owner,
        factory: &mut dyn NodeFactory,
    ) -> Result<NodeId, AddOwnedError> {
        self.check_owner(None, owner)
            .map_err(AddOwnedError::Owner)?;
        let node = factory
            .build(NodeId(self.nodes.len()), &description)
            .map_err(AddOwnedError::Build)?;
        self.add_owned(node, description, owner)
            .map_err(AddOwnedError::Owner)
    }

    /// Gives `node` the owner `owner`, or none, as when a panel moves to another window.
    /// Setting the owner it has records nothing.
    ///
    /// # Errors
    ///
    /// [`OwnerError::NoSuchNode`] if there is no such node, [`OwnerError::NoSuchOwner`] if the
    /// graph doesn't have the owner, and [`OwnerError::Nested`] if that would nest owners: a
    /// node that a node owns can't own nodes.
    pub fn set_owner(&mut self, node: NodeId, owner: Option<Owner>) -> Result<(), OwnerError> {
        if !self.exists(node) {
            return Err(OwnerError::NoSuchNode(node));
        }
        if let Some(owner) = owner {
            self.check_owner(Some(node), owner)?;
        }
        self.put_owner(node, owner);
        Ok(())
    }

    /// Whether `owner` may own `node`, or a new node for `None`.
    fn check_owner(&self, node: Option<NodeId>, owner: Owner) -> Result<(), OwnerError> {
        // `has_owner` also accepts a removed node, for the sources of an unbuilt panel.
        let is_there = match owner {
            Owner::Node(owning) => self.exists(owning),
            Owner::Chart(_) | Owner::Window(_) => self.has_owner(owner),
        };
        if !is_there {
            return Err(OwnerError::NoSuchOwner(owner));
        }
        match self.nested_by(node, owner) {
            Some(nested) => Err(OwnerError::Nested(nested)),
            None => Ok(()),
        }
    }

    /// The node that would both own one and be owned by one if `owner` owned `node`, or a new
    /// node for `None`.
    pub(super) fn nested_by(&self, node: Option<NodeId>, owner: Owner) -> Option<NodeId> {
        let Owner::Node(owning) = owner else {
            return None;
        };
        if node == Some(owning) || matches!(self.owner(owning), Some(Owner::Node(_))) {
            return Some(owning);
        }
        node.filter(|&node| !self.owned_by(Owner::Node(node)).is_empty())
    }

    /// Lets go of `owned`, the nodes `node` owns, before it is removed: gives each that
    /// something else still reads to its next owner, and removes the others.
    pub(super) fn release_owned(&mut self, node: NodeId, owned: &[NodeId]) {
        let kept = self.kept_sources(node, owned);
        for &source in owned {
            match kept.get(&source) {
                Some(&next_owner) => {
                    self.put_owner(source, next_owner);
                }
                None => {
                    self.remove(source);
                }
            }
        }
    }

    /// Those of `owned` that something still reads once `node`, which owns them, is removed,
    /// each with its next owner: the first node that reads it, or the node that owns that one, or
    /// else the first chart that draws it, or none if only series on no chart read it.
    fn kept_sources(&self, node: NodeId, owned: &[NodeId]) -> SortedMap<NodeId, Option<Owner>> {
        let mut kept = SortedMap::default();
        self.keep_for_readers(node, owned, &mut kept);
        // Only now, since a source that a node reads as well gets an owner.
        for &source in owned {
            if !kept.contains_key(&source) && self.has_series_reading(source) {
                let chart = self.charts_drawing_without(source, Some(node));
                let chart = chart.first().copied();
                kept.insert(source, chart.map(Owner::Chart));
            }
        }
        self.keep_for_readers(node, owned, &mut kept);
        kept
    }

    /// Adds to `kept` those of `owned` that a node other than `node` reads, unless the reader is
    /// itself one of `owned` that isn't kept.
    fn keep_for_readers(
        &self,
        node: NodeId,
        owned: &[NodeId],
        kept: &mut SortedMap<NodeId, Option<Owner>>,
    ) {
        // One of them may feed another that is kept, so look again until nothing is added. Each
        // round but the last adds one, so there are at most as many as sources.
        for _ in owned {
            let mut added = false;
            for &source in owned {
                if !kept.contains_key(&source)
                    && let Some((_, next_owner)) = self.kept_for_reader(source, node, owned, kept)
                {
                    kept.insert(source, next_owner);
                    added = true;
                }
            }
            if !added {
                return;
            }
        }
    }

    /// `source` with its next owner, through the first node that keeps it, if one does. A view wire
    /// keeps nothing, so what a panel shows now doesn't change what the user's edit does.
    fn kept_for_reader(
        &self,
        source: NodeId,
        node: NodeId,
        owned: &[NodeId],
        kept: &SortedMap<NodeId, Option<Owner>>,
    ) -> Option<(NodeId, Option<Owner>)> {
        self.connections(source)
            .iter()
            .filter(|wire| wire.from.node == source && wire.to.node != node && wire.edge.is_users())
            .map(|wire| wire.to.node)
            .find_map(|reader| {
                if owned.contains(&reader) {
                    return kept.get(&reader).map(|&owner| (source, owner));
                }
                let next = match self.owner(reader) {
                    Some(by_node @ Owner::Node(_)) => by_node,
                    Some(Owner::Chart(_) | Owner::Window(_)) | None => Owner::Node(reader),
                };
                Some((source, Some(next)))
            })
    }

    /// `node`'s owner, or `None` if it has none or there is no such node.
    #[must_use]
    pub fn owner(&self, node: NodeId) -> Option<Owner> {
        self.owners.get(&node).copied()
    }

    /// The nodes `owner` owns, in order of id.
    #[must_use]
    pub fn owned_by(&self, owner: Owner) -> Vec<NodeId> {
        self.owners
            .iter()
            .filter(|&(_, &owns)| owns == owner)
            .map(|(&node, _)| node)
            .collect()
    }

    /// Gives `node` the owner `owner` and records the edit unless nothing changed, for
    /// [`set_owner`](Self::set_owner) and for an undo or a replay. Returns `false`, changing
    /// nothing, if there is no such node or the graph doesn't have the owner.
    pub(super) fn put_owner(&mut self, node: NodeId, owner: Option<Owner>) -> bool {
        if !self.exists(node) || owner.is_some_and(|owner| !self.has_owner(owner)) {
            return false;
        }
        let old = match owner {
            Some(owner) => {
                self.remove_in_group = Some(Self::remove_in_group);
                self.owners.insert(node, owner)
            }
            None => self.owners.remove(&node),
        };
        if old != owner {
            self.record(
                HostEdit::SetOwner { node, owner },
                vec![InverseEdit::SetOwner { node, owner: old }],
            );
        }
        true
    }

    /// Whether the graph has the chart or window `owner`, or handed out the id of the node. A
    /// panel whose plugin isn't loaded keeps its sources: the host holds the panel's description
    /// and puts it back under its id (ADR 0098).
    pub(super) fn has_owner(&self, owner: Owner) -> bool {
        match owner {
            Owner::Chart(chart) => self.charts.contains_key(&chart),
            Owner::Window(window) => self.windows.contains(&window),
            Owner::Node(node) => self.exists(node) || self.is_removed(node),
        }
    }

    /// Removes chart `id` and records the edit, for [`remove_chart`](Self::remove_chart) and
    /// for an undo or a replay of a remove. Returns `None`, changing nothing, if there is no
    /// such chart, it owns a node or a series, a series or a drawing is on it or it has a
    /// layer.
    pub(super) fn remove_unowning_chart(&mut self, id: ChartId) -> Option<ChartState> {
        if self.owners.values().any(|&owner| owner == Owner::Chart(id))
            || self.chart_has_series(id)
            || self.chart_has_drawings(id)
            || self.has_layers_scoped(LayerScope::Chart(id))
        {
            return None;
        }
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
    /// `false`, changing nothing, if there is no such window, or a chart, a node or a series it
    /// owns or a layer scoped to it is still there.
    pub(super) fn remove_empty_window(&mut self, id: WindowId) -> bool {
        if self.charts.values().any(|chart| chart.window == id)
            || self
                .owners
                .values()
                .any(|&owner| owner == Owner::Window(id))
            || self.has_layers_scoped(LayerScope::Window(id))
            || !self.series_owned_by(Owner::Window(id)).is_empty()
            || !self.windows.remove(&id)
        {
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
