//! Nodes that several charts draw: passing one on when its chart closes, and splitting a source
//! before an entry opens on one of its charts (ADR 0067, #958).

use std::collections::{BTreeMap, BTreeSet};

use achart_core::{
    ChartId, Connection, Edge, Graph, LayerScope, NodeId, OutputPort, Owner, Series, SeriesId,
    SettingsLayer,
};
use achart_host::{LayerValues, PresetId};

use super::{LayerTarget, Own, Pending, StackError, Subject, own_target};
use crate::Host;
use crate::host::factory::node_error;

impl Host {
    /// Makes `edit` and, in the same undo group, keeps the settings of every node whose owner it
    /// changed. Use it to remove a chart, a window or a panel, whose nodes may pass to a chart that
    /// still draws them.
    pub(crate) fn edit_keeping_settings<T>(&mut self, edit: impl FnOnce(&mut Graph) -> T) -> T {
        let owners: Vec<(NodeId, Option<Owner>)> = self
            .graph
            .descriptions()
            .map(|(node, _)| (node, self.graph.owner(node)))
            .collect();
        self.graph.begin_group();
        let made = edit(&mut self.graph);
        for (node, owner) in owners {
            if self.graph.owner(node) != owner {
                // Fails only if the values are too large for a layer. The node then keeps its old
                // layer, so its settings may change when it next resolves.
                let _kept = self.keep_values(Subject::Node(node));
            }
        }
        self.graph.end_group();
        made
    }

    /// Changes the own layer the graph holds for `subject`, if it holds one, so that the subject
    /// still resolves to the settings it has after its owner changed. One without a layer reads
    /// it from its description, which keeps them already. A layer that a newer version wrote, or
    /// that doesn't read, stays as it is.
    fn keep_values(&mut self, subject: Subject) -> Result<(), StackError> {
        let Ok((kind, owner)) = self.subject_of(subject, &Pending::default()) else {
            return Ok(());
        };
        let target = own_target(kind.clone(), subject);
        let key = target.key();
        let (Some(settings), Ok(schema)) = (self.settings_of(subject), self.schema_of(&kind))
        else {
            return Ok(());
        };
        if self.graph.layer(&key).is_none()
            || !matches!(
                self.layer_values(schema, &target),
                Some(LayerValues::Applied(_))
            )
        {
            return Ok(());
        }
        match self.own_layer(&kind, owner, Some(subject), settings)? {
            Own::Values { version, values } => {
                let layer = SettingsLayer {
                    scope: target.graph_scope(),
                    version,
                    values,
                };
                self.graph.set_layer(key, layer).map_err(StackError::Layer)
            }
            Own::Empty => {
                let _removed = self.graph.remove_layer(&key);
                Ok(())
            }
            Own::Nothing => Ok(()),
        }
    }

    /// Whether a chart that isn't one of `charts` draws `node`.
    pub(super) fn is_drawn_elsewhere(&self, node: NodeId, charts: &[ChartId]) -> bool {
        self.chart_elsewhere(node, charts).is_some()
    }

    /// The first chart that draws `node` and isn't one of `charts`.
    fn chart_elsewhere(&self, node: NodeId, charts: &[ChartId]) -> Option<ChartId> {
        let mut drawing = self.graph.charts_drawing(node).into_iter();
        drawing.find(|chart| !charts.contains(chart))
    }

    /// Whether `charts`, of which `chart` is the first, need a copy of `source` to change it, since
    /// another chart draws it or it belongs to something else.
    pub(super) fn needs_copy(&self, source: NodeId, chart: ChartId, charts: &[ChartId]) -> bool {
        let owner = self.graph.owner(source);
        self.is_drawn_elsewhere(source, charts)
            || owner.is_some_and(|owner| owner != Owner::Chart(chart))
    }

    /// A source that `charts`, of which `chart` is the first, can change without another chart
    /// seeing it, and the wires that no longer fit: `source` itself, or a copy that `chart` owns if
    /// they [need one](Self::needs_copy). The caller holds an undo group open.
    pub(super) fn source_apart(
        &mut self,
        source: NodeId,
        chart: ChartId,
        charts: &[ChartId],
    ) -> Result<(NodeId, Vec<Connection>), StackError> {
        if self.needs_copy(source, chart, charts) {
            self.split_source(source, chart, charts)
        } else {
            Ok((source, Vec::new()))
        }
    }

    /// Makes `chart` the owner of `source` if nothing owns it, which keeps its settings. The caller
    /// holds an undo group open.
    pub(super) fn claim_source(
        &mut self,
        source: NodeId,
        chart: ChartId,
    ) -> Result<(), StackError> {
        if self.graph.owner(source).is_some() {
            return Ok(());
        }
        self.graph
            .set_owner(source, Some(Owner::Chart(chart)))
            .map_err(StackError::Owner)?;
        self.keep_values(Subject::Node(source))
    }

    /// Gives `charts`, of which `chart` is the first, a copy of `source`, which another chart owns
    /// or draws too. Returns the copy and the wires that no longer fit. The caller holds an undo
    /// group open.
    ///
    /// A node that the source feeds reads the copy from then on if only `charts` draw it, or if one
    /// of them owns it and no chart draws it. The others stay with `source`. One of those that
    /// `charts` read too gets a copy of its own, and one that `charts` own passes to the first other
    /// chart that draws it. A series on both sides is split in two.
    pub(super) fn split_source(
        &mut self,
        source: NodeId,
        chart: ChartId,
        charts: &[ChartId],
    ) -> Result<(NodeId, Vec<Connection>), StackError> {
        // The app hears of the wires dropped before the split. `rewire_to_copies` mustn't take
        // them for its own and connect them again.
        let mut dropped = self.graph.take_dropped();
        let plan = self.plan_split(source, charts);
        let mut copies = BTreeMap::new();
        for &node in &plan.copied {
            let owner = self.owner_for_copy(node, charts, &copies);
            let copy = self.copy_node(node, owner.unwrap_or(Owner::Chart(chart)))?;
            copies.insert(node, copy);
        }
        dropped.extend(self.rewire_to_copies(&copies, &plan.reads_copy));
        self.split_series(&copies, chart, charts)?;
        for node in plan.passed {
            let Some(next) = self.chart_elsewhere(node, charts) else {
                // The source of a linked chart, which reads the copy now.
                self.graph.remove(node);
                continue;
            };
            self.graph
                .set_owner(node, Some(Owner::Chart(next)))
                .map_err(StackError::Owner)?;
            self.keep_values(Subject::Node(node))?;
        }
        // `copied` always holds the source, so this never fails.
        let source_copy = copies
            .get(&source)
            .copied()
            .ok_or(StackError::NoSuchSubject(Subject::Node(source)))?;
        Ok((source_copy, dropped))
    }

    /// Sorts `source` and the nodes it feeds by what a split for `charts` does with each.
    fn plan_split(&self, source: NodeId, charts: &[ChartId]) -> SplitPlan {
        let moves = |&node: &NodeId| {
            !self.is_drawn_elsewhere(node, charts)
                && (self.belongs_to(node, charts) || !self.graph.charts_drawing(node).is_empty())
        };
        let (reads_copy, mut staying): (Vec<NodeId>, Vec<NodeId>) =
            self.graph.fed_by(source).into_iter().partition(moves);
        staying.push(source);
        let mut read: Vec<NodeId> = self
            .graph
            .series_in_order()
            .filter(|(_, series)| is_on(series, charts))
            .flat_map(|(_, series)| series.inputs.iter().map(|port| port.node))
            .collect();
        read.extend(reads_copy.iter().flat_map(|&node| self.sources_into(node)));
        let mut copied = BTreeSet::from([source]);
        while let Some(node) = read.pop() {
            if staying.contains(&node) && copied.insert(node) {
                read.extend(self.sources_into(node));
            }
        }
        let owned_by_node = |node| matches!(self.graph.owner(node), Some(Owner::Node(_)));
        let mut copied: Vec<NodeId> = copied.into_iter().collect();
        // Owners first, so that the copy of an owner is there to own the copies of its nodes.
        copied.sort_by_key(|&node| owned_by_node(node));
        let passed = staying
            .into_iter()
            .filter(|&node| match self.graph.owner(node) {
                Some(Owner::Chart(chart)) => charts.contains(&chart),
                // It goes on with its owner, unless that moves away from it.
                Some(Owner::Node(owner)) => reads_copy.contains(&owner),
                Some(Owner::Window(_)) | None => false,
            })
            .collect();
        SplitPlan {
            reads_copy,
            copied,
            passed,
        }
    }

    /// The owner for a copy of `node`: `node`'s own if that belongs to `charts`, or the copy of it
    /// if it has one in `copies`. `None` if neither does.
    fn owner_for_copy(
        &self,
        node: NodeId,
        charts: &[ChartId],
        copies: &BTreeMap<NodeId, NodeId>,
    ) -> Option<Owner> {
        let owner = self.graph.owner(node)?;
        if let Owner::Node(owner) = owner
            && let Some(&copy) = copies.get(&owner)
        {
            return Some(Owner::Node(copy));
        }
        self.belongs_to(node, charts).then_some(owner)
    }

    /// Wires each copy as its original is, and the nodes in `reads_copy` to the copies in place of
    /// the originals. Returns the wires that no longer fit.
    fn rewire_to_copies(
        &mut self,
        copies: &BTreeMap<NodeId, NodeId>,
        reads_copy: &[NodeId],
    ) -> Vec<Connection> {
        let mut wires: Vec<Connection> = Vec::new();
        for (&node, &copy) in copies {
            wires.extend(self.input_wires(node).map(|wire| Connection {
                from: copied(copies, wire.from),
                to: copy.input(wire.to.port),
                ..wire
            }));
        }
        for &node in reads_copy {
            let read: Vec<Connection> = self
                .input_wires(node)
                .filter(|wire| copies.contains_key(&wire.from.node))
                .collect();
            for wire in read {
                self.graph.disconnect(wire.to);
                wires.push(Connection {
                    from: copied(copies, wire.from),
                    ..wire
                });
            }
        }
        wires.extend(self.graph.take_dropped());
        connect_all(&mut self.graph, wires)
    }

    /// Whether one of `charts` owns `node`, or the node that owns it.
    fn belongs_to(&self, node: NodeId, charts: &[ChartId]) -> bool {
        match self.graph.owner(node) {
            Some(Owner::Chart(chart)) => charts.contains(&chart),
            Some(Owner::Node(owner)) => self.belongs_to(owner, charts),
            Some(Owner::Window(_)) | None => false,
        }
    }

    /// The user's wires into `node`. A copy gets no view wire: the app connects it.
    fn input_wires(&self, node: NodeId) -> impl Iterator<Item = Connection> + use<> {
        let wires = self.graph.connections(node).into_iter();
        wires.filter(move |wire| wire.to.node == node && wire.edge.is_users())
    }

    fn sources_into(&self, node: NodeId) -> impl Iterator<Item = NodeId> + use<> {
        self.input_wires(node).map(|wire| wire.from.node)
    }

    /// Adds a node with the settings and the own layers of `node`, owned by `owner`.
    fn copy_node(&mut self, node: NodeId, owner: Owner) -> Result<NodeId, StackError> {
        let missing = StackError::NoSuchSubject(Subject::Node(node));
        let description = self.graph.description(node).ok_or(missing)?.clone();
        let copy = self
            .add_started(description, Some(owner), Vec::new())
            .map_err(|error| StackError::Build {
                node,
                error: node_error(error),
            })?;
        self.copy_own_layers(Subject::Node(node), Subject::Node(copy))?;
        Ok(copy)
    }

    /// Gives `copy` the own layers of `original`, and keeps the settings it has.
    fn copy_own_layers(&mut self, original: Subject, copy: Subject) -> Result<(), StackError> {
        let (plugin, _) = self.subject_of(original, &Pending::default())?;
        let [from, to] = [original, copy].map(|subject| own_target(plugin.clone(), subject));
        let layers: Vec<(Vec<u8>, SettingsLayer)> = self
            .graph
            .layers()
            .filter(|(_, layer)| layer.scope == from.graph_scope())
            .filter_map(|(key, layer)| {
                let layer = SettingsLayer {
                    scope: to.graph_scope(),
                    ..layer.clone()
                };
                Some((copied_key(key, &from, &to)?, layer))
            })
            .collect();
        for (key, layer) in layers {
            self.graph
                .set_layer(key, layer)
                .map_err(StackError::Layer)?;
        }
        self.keep_values(copy)
    }

    /// Makes the series of `charts` read the nodes in `copies` in place of the ones copied. One
    /// that is placed on another chart too keeps that placement, and a new series next to it
    /// takes the others.
    fn split_series(
        &mut self,
        copies: &BTreeMap<NodeId, NodeId>,
        chart: ChartId,
        charts: &[ChartId],
    ) -> Result<(), StackError> {
        let reading: Vec<(SeriesId, Series)> = self
            .graph
            .series_in_order()
            .filter(|(_, series)| {
                is_on(series, charts)
                    && series
                        .inputs
                        .iter()
                        .any(|port| copies.contains_key(&port.node))
            })
            .map(|(id, series)| (id, series.clone()))
            .collect();
        for (id, series) in reading {
            let (ours, theirs) = divided(&series, copies, chart, charts);
            let Some(theirs) = theirs else {
                self.graph
                    .set_series(id, ours)
                    .map_err(StackError::Series)?;
                continue;
            };
            self.graph
                .set_series(id, theirs)
                .map_err(StackError::Series)?;
            let new = self.graph.add_series(ours).map_err(StackError::Series)?;
            self.copy_own_layers(Subject::Series(id), Subject::Series(new))?;
            self.keep_values(Subject::Series(id))?;
            let at = self
                .graph
                .series_in_order()
                .position(|(kept, _)| kept == id);
            if let Some(at) = at {
                self.graph
                    .move_series(new, at + 1)
                    .map_err(StackError::Series)?;
            }
        }
        Ok(())
    }
}

/// What `charts` draw of `series`, reading the nodes in `copies`, and what is left of it for the
/// other charts it is placed on, if there are any. The part on `charts` belongs to one of them,
/// `chart` unless one owned it already.
fn divided(
    series: &Series,
    copies: &BTreeMap<NodeId, NodeId>,
    chart: ChartId,
    charts: &[ChartId],
) -> (Series, Option<Series>) {
    let (on_ours, on_theirs): (Vec<_>, Vec<_>) = series
        .placements
        .iter()
        .copied()
        .partition(|placement| charts.contains(&placement.chart));
    let other = on_theirs.first().map(|placement| placement.chart);
    let mut ours = Series {
        inputs: series
            .inputs
            .iter()
            .map(|&port| copied(copies, port))
            .collect(),
        placements: on_ours,
        ..series.clone()
    };
    let Some(other) = other else {
        return (ours, None);
    };
    let mut theirs = Series {
        placements: on_theirs,
        ..series.clone()
    };
    let is_ours = matches!(series.owner, Some(Owner::Chart(owner)) if charts.contains(&owner));
    if is_ours {
        theirs.owner = Some(Owner::Chart(other));
    } else {
        ours.owner = Some(Owner::Chart(chart));
    }
    (ours, Some(theirs))
}

/// What a split does with a source and the nodes it feeds.
struct SplitPlan {
    /// Those that read a copy from now on in place of the original.
    reads_copy: Vec<NodeId>,
    /// Those that get a copy, the source among them, with owners before the nodes they own.
    copied: Vec<NodeId>,
    /// Those that a chart of the split owns and that pass to another one.
    passed: Vec<NodeId>,
}

/// Whether `series` is on one of `charts`, or on no chart and owned by one of them.
fn is_on(series: &Series, charts: &[ChartId]) -> bool {
    if series.placements.is_empty() {
        return matches!(series.owner, Some(Owner::Chart(owner)) if charts.contains(&owner));
    }
    let mut placements = series.placements.iter();
    placements.any(|placement| charts.contains(&placement.chart))
}

/// `port` on the copy of its node, if it has one.
fn copied(copies: &BTreeMap<NodeId, NodeId>, port: OutputPort) -> OutputPort {
    copies
        .get(&port.node)
        .map_or(port, |copy| copy.output(port.port))
}

/// The key for the layer that the subject of `from` holds under `key`, on the subject of `to`.
fn copied_key(key: &[u8], from: &LayerTarget, to: &LayerTarget) -> Option<Vec<u8>> {
    if let (LayerScope::Node(node), LayerScope::Node(copy)) = (from.graph_scope(), to.graph_scope())
        && let Some(preset) = PresetId::from_key(key, &from.plugin, node)
    {
        return Some(preset.key(&from.plugin, copy));
    }
    let target = LayerTarget::from_key(key, from.graph_scope())?;
    let target = LayerTarget {
        scope: to.scope.clone(),
        ..target
    };
    Some(target.key())
}

/// Makes `wires` in any order that works, and returns those that don't fit. A wire may need the
/// schema that another one passes on.
fn connect_all(graph: &mut Graph, mut wires: Vec<Connection>) -> Vec<Connection> {
    for _ in 0..wires.len() {
        wires.retain(|wire| match wire.edge {
            Edge::Forward => graph.connect(wire.from, wire.to).is_err(),
            Edge::Feedback => graph.connect_feedback(wire.from, wire.to).is_err(),
            Edge::View => graph.connect_view(wire.from, wire.to).is_err(),
        });
    }
    wires
}
