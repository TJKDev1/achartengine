//! The links of the graph's plugin nodes, and for each broker how the user left its strategy and
//! which orders it hasn't answered.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Deref;

use achart_core::{Graph, NodeDescription, NodeId, SavedEdit};
use achart_host::{StrategySwitch, UnansweredOrders};

use super::factory::Linked;

/// The link of each node that runs a plugin, and the switch of each broker's strategy (ADR 0105).
/// It reads as the map of the links.
///
/// A node that is built again starts with the switch kept here, and so does one that an undo brings
/// back. A graph gives no node the id of one that was removed, so a new node never gets another's.
#[derive(Debug, Default)]
pub(super) struct Links {
    nodes: BTreeMap<NodeId, Linked>,
    /// The switch of each paper broker built since the graph was opened, removed ones included, and
    /// of any other node that the user has switched off.
    switches: BTreeMap<NodeId, StrategySwitch>,
    /// The strategy's orders without an answer of each paper broker built since the graph was
    /// opened, removed ones included, and what the broker was built from.
    unanswered: BTreeMap<NodeId, (NodeDescription, UnansweredOrders)>,
    /// The nodes that the graph's undo history could bring back or build in another way when it was
    /// opened.
    in_opened_history: BTreeSet<NodeId>,
    /// The id that the next new node was to get when the user last switched every strategy off.
    /// Any node below it that becomes a paper broker later starts off.
    all_off_below: Option<NodeId>,
}

impl Links {
    /// None yet, for `graph`, which was just loaded.
    pub(super) fn for_graph(graph: &Graph) -> Self {
        let saved = graph.save();
        let steps = saved.history.undo.iter().chain(&saved.history.redo);
        let mut in_opened_history = BTreeSet::new();
        for edit in steps.flat_map(|step| &step.edits) {
            if let SavedEdit::Restore { node } | SavedEdit::Replace { node } = edit {
                in_opened_history.insert(node.id);
            } else if let SavedEdit::Restart { nodes, .. } = edit {
                in_opened_history.extend(nodes.iter().map(|node| node.id));
            }
        }
        Self {
            in_opened_history,
            ..Self::default()
        }
    }

    /// Keeps the links of the nodes in `built` that are alive, in place of those of the nodes they
    /// replaced, and drops every link whose node is gone. The switch of a broker that is gone
    /// stays, and so do its orders without an answer.
    pub(super) fn keep(&mut self, built: Vec<(NodeId, Linked)>) {
        for (node, linked) in built {
            if linked.is_alive() {
                linked.note_kept(node);
                if let Some(switch) = linked.link.strategy_switch() {
                    self.switches.insert(node, switch);
                    let unanswered = linked.link.unanswered_orders().clone();
                    let kept = (linked.description.clone(), unanswered);
                    self.unanswered.insert(node, kept);
                }
                self.nodes.insert(node, linked);
            }
        }
        self.nodes.retain(|_, linked| linked.is_alive());
    }

    /// Drops the links that `keep` returns `false` for.
    pub(super) fn retain(&mut self, keep: impl FnMut(&NodeId, &mut Linked) -> bool) {
        self.nodes.retain(keep);
    }

    pub(super) fn values_mut(&mut self) -> impl Iterator<Item = &mut Linked> {
        self.nodes.values_mut()
    }

    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "it takes what the map's own `get` takes"
    )]
    pub(super) fn get_mut(&mut self, node: &NodeId) -> Option<&mut Linked> {
        self.nodes.get_mut(node)
    }

    /// How the user left the strategy of `node`, or `None` if the host doesn't know the node as a
    /// broker.
    ///
    /// Any node that was there when the user switched every strategy off is off, whatever it was
    /// then.
    ///
    /// A node that wasn't a paper broker when the workspace was opened, and that its undo history
    /// names, is off too: a removed one, or one with other settings. The host doesn't save the
    /// switch, so it can't tell, and a strategy that is off by mistake does less harm than one that
    /// trades by mistake.
    pub(super) fn switch_of(&self, node: NodeId) -> Option<StrategySwitch> {
        let starts_off = self.in_opened_history.contains(&node)
            || self.all_off_below.is_some_and(|below| node < below);
        let unswitched = starts_off.then_some(StrategySwitch::Off);
        self.switches.get(&node).copied().or(unswitched)
    }

    /// The strategy's orders that the broker `node` hasn't answered, for an instance that is built
    /// from `description` in its place, or `None` if there was no such broker. One with other
    /// settings can have another account, so it takes over none.
    pub(super) fn unanswered_of(
        &self,
        node: NodeId,
        description: &NodeDescription,
    ) -> Option<UnansweredOrders> {
        let (built_from, orders) = self.unanswered.get(&node)?;
        (built_from == description).then(|| orders.clone())
    }

    /// Notes that the user has switched the strategy of `node`.
    pub(super) fn set_switch(&mut self, node: NodeId, switch: StrategySwitch) {
        self.switches.insert(node, switch);
    }

    /// Notes that the user has switched off every strategy, also of each node with an id below
    /// `next` that isn't a paper broker now, such as a removed one, and becomes one later.
    pub(super) fn set_all_off(&mut self, next: NodeId) {
        self.all_off_below = Some(next);
        for switch in self.switches.values_mut() {
            *switch = StrategySwitch::Off;
        }
    }
}

impl Deref for Links {
    type Target = BTreeMap<NodeId, Linked>;

    fn deref(&self) -> &Self::Target {
        &self.nodes
    }
}
