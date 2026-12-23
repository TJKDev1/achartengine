//! Nodes that several charts draw: passing one on when its chart closes, and splitting a source
//! before an entry opens on one of its charts (ADR 0067, #958).

use std::collections::{BTreeMap, BTreeSet};

use achart_core::{
    ChartId, Connection, Edge, Graph, LayerScope, NodeId, OutputPort, Owner, Series, SeriesId,
    SettingsLayer,
};
use achart_host::PresetId;

use super::{LayerTarget, Own, StackError, Subject, TargetScope, own_target};
use crate::Host;
use crate::host::factory::node_error;

impl Host {
    /// Makes `edit`, in one undo group with what keeps the settings of each node that got another
    /// owner by it. For removing a chart, a window or a panel whose nodes pass to a chart that
    /// still draws them.
    pub(crate) fn passing_on<T>(&mut self, edit: impl FnOnce(&mut Graph) -> T) -> T {
        let owners: Vec<(NodeId, Option<Owner>)> = self
            .graph
            .descriptions()
            .map(|(node, _)| (node, self.graph.owner(node)))
            .collect();
        self.graph.begin_group();
        let made = edit(&mut self.graph);
        for (node, owner) in owners {
            if self.graph.owner(node) != owner {
                // Only values too large for a layer fail, and then the node keeps its old layer.
                let _kept = self.keep_values(node);
            }
        }
        self.graph.end_group();
        made
    }

    /// Changes the own layer the graph holds for `node`, if it holds one, so that the node still
    /// resolves to the settings it runs with after its owner changed. A node without one reads its
    /// own layer from its description, which keeps them already.
    fn keep_values(&mut self, node: NodeId) -> Result<(), StackError> {
        let subject = Subject::Node(node);
        let Some(description) = self.graph.description(node) else {
            return Ok(());
        };
        let key = own_target(description.kind.clone(), subject).key();
        if self.graph.layer(&key).is_none() {
            return Ok(());
        }
        let owner = self.graph.owner(node);
        let own = self.own_layer(
            &description.kind,
            owner,
            Some(subject),
            &description.settings,
        )?;
        match own {
            Own::Values { version, values } => {
                let layer = SettingsLayer {
                    scope: LayerScope::Node(node),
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

    /// Gives `charts`, of which `chart` is the first, a copy of `source`, which another chart
    /// draws too, and returns the copy with the wires that no longer fit. The caller holds an
    /// undo group open.
    ///
    /// What only `charts` draw or own reads the copy from then on. A node between the source and
    /// a series that another chart draws as well gets a copy too, and a series on both charts is
    /// split in two. Everything else stays with `source`, and what `charts` owned of it passes to
    /// the first other chart that draws it.
    pub(super) fn split_source(
        &mut self,
        source: NodeId,
        chart: ChartId,
        charts: &[ChartId],
    ) -> Result<(NodeId, Vec<Connection>), StackError> {
        // Those from before are the app's to hear of, and mustn't be wired again below.
        let mut dropped = self.graph.take_dropped();
        let shared = self.shared_nodes(source, charts);
        let mut copies = BTreeMap::new();
        for node in shared.copied.iter().copied() {
            copies.insert(node, self.copy_node(node, chart, charts)?);
        }
        let mut wires: Vec<Connection> = Vec::new();
        for (&node, &copy) in &copies {
            wires.extend(self.input_wires(node).map(|wire| Connection {
                from: copied(&copies, wire.from),
                to: copy.input(wire.to.port),
                ..wire
            }));
        }
        for &node in &shared.moving {
            let read: Vec<Connection> = self
                .input_wires(node)
                .filter(|wire| copies.contains_key(&wire.from.node))
                .collect();
            for wire in read {
                self.graph.disconnect(wire.to);
                wires.push(Connection {
                    from: copied(&copies, wire.from),
                    ..wire
                });
            }
        }
        wires.extend(self.graph.take_dropped());
        dropped.extend(connect_all(&mut self.graph, wires));
        self.split_series(&copies, chart, charts)?;
        for node in shared.passed {
            let next = self.chart_elsewhere(node, charts).map(Owner::Chart);
            self.graph
                .set_owner(node, next)
                .map_err(StackError::Owner)?;
            self.keep_values(node)?;
        }
        let own = copies.get(&source).copied();
        let own = own.ok_or(StackError::NoSuchSubject(Subject::Node(source)))?;
        Ok((own, dropped))
    }

    /// What of `source` and the nodes it feeds moves to a copy for `charts`, and what stays.
    fn shared_nodes(&self, source: NodeId, charts: &[ChartId]) -> SharedNodes {
        let mut fed = vec![source];
        let mut at = 0;
        while let Some(&node) = fed.get(at) {
            for wire in self.graph.connections(node) {
                if !fed.contains(&wire.to.node) {
                    fed.push(wire.to.node);
                }
            }
            at += 1;
        }
        let moves = |&node: &NodeId| {
            node != source
                && !self.is_drawn_elsewhere(node, charts)
                && (self.belongs_to(node, charts) || !self.graph.charts_drawing(node).is_empty())
        };
        let (moving, staying): (Vec<NodeId>, Vec<NodeId>) = fed.into_iter().partition(moves);
        let mut read: Vec<NodeId> = self
            .graph
            .series_in_order()
            .filter(|(_, series)| is_on(series, charts))
            .flat_map(|(_, series)| series.inputs.iter().map(|port| port.node))
            .collect();
        read.extend(moving.iter().flat_map(|&node| self.sources_into(node)));
        let mut copied = BTreeSet::from([source]);
        while let Some(node) = read.pop() {
            if staying.contains(&node) && copied.insert(node) {
                read.extend(self.sources_into(node));
            }
        }
        let passed = staying
            .into_iter()
            .filter(|&node| self.belongs_to(node, charts) && self.is_drawn_elsewhere(node, charts))
            .collect();
        SharedNodes {
            moving,
            copied,
            passed,
        }
    }

    /// Whether one of `charts` owns `node`, or the node that owns it.
    fn belongs_to(&self, node: NodeId, charts: &[ChartId]) -> bool {
        match self.graph.owner(node) {
            Some(Owner::Chart(chart)) => charts.contains(&chart),
            Some(Owner::Node(owner)) => self.belongs_to(owner, charts),
            Some(Owner::Window(_)) | None => false,
        }
    }

    fn input_wires(&self, node: NodeId) -> impl Iterator<Item = Connection> + use<> {
        let wires = self.graph.connections(node).into_iter();
        wires.filter(move |wire| wire.to.node == node)
    }

    fn sources_into(&self, node: NodeId) -> impl Iterator<Item = NodeId> + use<> {
        self.input_wires(node).map(|wire| wire.from.node)
    }

    /// Adds a node with the settings and the own layers of `node`. Its owner is `node`'s if that
    /// belongs to `charts`, and otherwise `chart`.
    fn copy_node(
        &mut self,
        node: NodeId,
        chart: ChartId,
        charts: &[ChartId],
    ) -> Result<NodeId, StackError> {
        let missing = StackError::NoSuchSubject(Subject::Node(node));
        let description = self.graph.description(node).ok_or(missing)?.clone();
        let kind = description.kind.clone();
        let kept = self.graph.owner(node);
        let kept = kept.filter(|_| self.belongs_to(node, charts));
        let owner = kept.unwrap_or(Owner::Chart(chart));
        let copy = self
            .add_started(description, Some(owner), Vec::new())
            .map_err(|error| StackError::Build {
                node,
                error: node_error(error),
            })?;
        let layers: Vec<(Vec<u8>, SettingsLayer)> = self
            .graph
            .layers()
            .filter(|(_, layer)| layer.scope == LayerScope::Node(node))
            .filter_map(|(key, layer)| {
                let layer = SettingsLayer {
                    scope: LayerScope::Node(copy),
                    ..layer.clone()
                };
                Some((copied_key(key, &kind, node, copy)?, layer))
            })
            .collect();
        for (key, layer) in layers {
            self.graph
                .set_layer(key, layer)
                .map_err(StackError::Layer)?;
        }
        self.keep_values(copy)?;
        Ok(copy)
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
    let inputs = series
        .inputs
        .iter()
        .map(|&port| copied(copies, port))
        .collect();
    let ours = Series {
        inputs,
        ..series.clone()
    };
    let (moving, staying): (Vec<_>, Vec<_>) = series
        .placements
        .iter()
        .copied()
        .partition(|placement| charts.contains(&placement.chart));
    let Some(other) = staying.first().map(|placement| placement.chart) else {
        return (ours, None);
    };
    let is_ours = matches!(series.owner, Some(Owner::Chart(owner)) if charts.contains(&owner));
    let mut theirs = Series {
        placements: staying,
        ..series.clone()
    };
    let mut ours = Series {
        placements: moving,
        ..ours
    };
    if is_ours {
        theirs.owner = Some(Owner::Chart(other));
    } else {
        ours.owner = Some(Owner::Chart(chart));
    }
    (ours, Some(theirs))
}

/// What a split does with a source and the nodes it feeds.
struct SharedNodes {
    /// Those that read a copy from now on: only the charts that move draw them, or they belong to
    /// one of them and no chart draws them.
    moving: Vec<NodeId>,
    /// Those that stay with the source and that the charts that move read too. The source is one.
    copied: BTreeSet<NodeId>,
    /// Those that belong to a chart that moves and pass to one that stays.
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

/// The key of `node`'s layer under `key`, for its copy.
fn copied_key(key: &[u8], plugin: &str, node: NodeId, copy: NodeId) -> Option<Vec<u8>> {
    if let Some(preset) = PresetId::from_key(key, plugin, node) {
        return Some(preset.key(plugin, copy));
    }
    let target = LayerTarget::from_key(key, LayerScope::Node(node))?;
    let target = LayerTarget {
        scope: TargetScope::Node(copy),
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
        });
    }
    wires
}
