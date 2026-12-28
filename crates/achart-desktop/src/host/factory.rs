//! Building plugin nodes from their descriptions for the graph's edits, and keeping each node's
//! link while the graph holds the node (#239, ADR 0055).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::{Rc, Weak};

use super::TextMeasurer;
use achart_core::Change;
use achart_core::{
    Context, DroppedDrawing, Graph, HistoryDropped, Input, JournalStep, LoadError, Node,
    NodeDescription, NodeError, NodeFactory, NodeId, ReplaceError, ReplayError, RestartError,
    SavedGraph, Schema, Unbuilt, Unconnected, UndoError, Unplaced, Walked,
};
use achart_host::manifest::Role;
use achart_host::{
    Bus, Clipboard, Grants, HAND_ORDERS_KIND, HostServices, InvokedBy, Limits, Logs, Measure,
    NetBackend, NodeLink, PluginNode, PluginPanel, Runtime, SharedPlugin, StopRecord, StopSlot,
    StorageBackend, Trial, check_settings_for,
};
use achart_host_wasmtime::{WasmtimePlugin, WasmtimeRuntime};

use super::feeds::FeedId;
use super::hand_orders::Outboxes;
use super::links::Links;
use super::older::OlderRows;
use super::panel::HostedPanel;
use super::{
    FUEL_PER_REQUEST, Host, LeftOut, Loaded, MEMORY_BYTES, StackError, note_failed_start,
    settings_version,
};
use crate::DesktopError;
use crate::net::Network;
use crate::storage::FileStorage;

impl Host {
    /// Takes back the latest step of the graph's [undo history](Graph::undo), building the
    /// plugin nodes it puts back with the host's factory. Nodes of a plugin that isn't loaded
    /// stay out of the graph in [`unbuilt_nodes`](Self::unbuilt_nodes) with their wires in
    /// [`unconnected`](Self::unconnected), kept as on [open](Self::open_workspace) (ADR 0074).
    /// So do those that a developer tool's build can't run, such as ones of an older settings
    /// version.
    /// Returns [`Walked::Nothing`] if there is nothing to undo, and otherwise the app edits to
    /// apply. A plan step that ran a plugin's toggle is taken back by running the toggle again on
    /// its nodes, and its app edit isn't among those returned (#512).
    ///
    /// # Errors
    ///
    /// What [`Graph::undo_keeping_unbuilt`] reports, such as a loaded plugin whose node fails
    /// to start or whose ports changed.
    pub fn undo(&mut self) -> Result<Walked, UndoError> {
        self.take_history_step(HistoryDirection::Undo)
    }

    /// Makes the latest undone step again, as [`Graph::redo`] does, building plugin nodes with
    /// the host's factory and updating [`unbuilt_nodes`](Self::unbuilt_nodes) and
    /// [`unconnected`](Self::unconnected) as [`undo`](Self::undo) does. Returns
    /// [`Walked::Nothing`] if there is nothing to redo, and otherwise the app edits to apply,
    /// without a plugin toggle's, which runs again as [`undo`](Self::undo) runs it.
    ///
    /// # Errors
    ///
    /// What [`Graph::redo_keeping_unbuilt`] reports.
    pub fn redo(&mut self) -> Result<Walked, UndoError> {
        self.take_history_step(HistoryDirection::Redo)
    }

    /// Builds against the candidate without replacing the live plugin or its links.
    /// With a `trial`, the nodes count as the plugin's only once the candidate is published.
    /// On error the candidate and its links drop here. The edit must leave the graph
    /// and left-out lists intact on error. Init can still call external services.
    pub(super) fn stage_plugin<E>(
        &mut self,
        candidate: Loaded,
        trial: Option<Trial>,
        edit: impl FnOnce(&str, &mut Graph, &mut dyn NodeFactory, &mut LeftOut) -> Result<(), E>,
    ) -> Result<StagedPlugin, E> {
        let mut factory = Factory {
            runtime: &self.runtime,
            plugins: &self.plugins,
            links: &self.links,
            feed: None,
            candidate: Some(&candidate),
            storage: &self.storage,
            network: &self.network,
            bus: &self.bus,
            logs: &self.logs,
            trial: trial.unwrap_or(Trial::Start),
            failed: Vec::new(),
            measurer: self.measurer.as_ref(),
            clipboard: &self.clipboard,
            hand_orders: self.hand_orders.outboxes(),
            built: Vec::new(),
        };
        edit(
            &candidate.manifest.id,
            &mut self.graph,
            &mut factory,
            &mut self.left_out,
        )?;
        let (built, failed) = (factory.built, factory.failed);
        Ok(StagedPlugin {
            candidate,
            built,
            failed,
        })
    }

    /// Keeps the module and the links of the nodes the graph accepted. The plugin's quotes and its
    /// price feeds start again on the module in the next step.
    pub(super) fn publish_plugin(&mut self, staged: StagedPlugin) -> String {
        let id = staged.candidate.manifest.id.clone();
        self.stop_quotes(&id);
        self.plugins.insert(id.clone(), staged.candidate);
        self.refit_feeds_of(&id);
        self.links.keep(staged.built);
        keep_unbuilt_stops(self.left_out.unbuilt(), staged.failed);
        self.forget_removal_if_back(&id);
        id
    }

    /// Builds a node from `description` for the feed `id`, with the feeds' store and bus, and
    /// returns it with its link. It goes into the feeds' graph in place of `node`, or as a new one
    /// if the feed has no place there yet. On an error the graph is left unchanged.
    pub(super) fn build_feed(
        &mut self,
        id: FeedId,
        node: Option<NodeId>,
        description: NodeDescription,
    ) -> Result<(NodeId, Linked), NodeError> {
        let nothing = || NodeError {
            message: "the feed has no node".into(),
        };
        let feeds = self.feeds.as_mut().ok_or_else(nothing)?;
        let (links, hand_orders) = (Links::default(), Outboxes::default());
        let mut factory = Factory {
            runtime: &self.runtime,
            plugins: &self.plugins,
            links: &links,
            feed: Some(id),
            candidate: None,
            storage: &feeds.storage,
            network: &self.network,
            bus: &feeds.bus,
            logs: &self.logs,
            trial: Trial::Start,
            failed: Vec::new(),
            measurer: None,
            clipboard: &self.clipboard,
            hand_orders: &hand_orders,
            built: Vec::new(),
        };
        let built = match node {
            Some(node) => {
                let replaced = feeds.graph.replace(node, description, &mut factory);
                replaced.map(|()| node).map_err(|error| match error {
                    ReplaceError::Build { error } => error,
                    ReplaceError::NoSuchNode { .. } => nothing(),
                })
            }
            None => feeds.graph.add_described(description, &mut factory),
        };
        let slot = StopSlot::Feed(id.0);
        for (_, record) in factory.failed {
            record.end_trial();
            record.keep(slot);
        }
        let node = built?;
        let (_, linked) = factory.built.pop().ok_or_else(nothing)?;
        let record = linked.link.stop_record();
        record.end_trial();
        record.take_place(slot);
        Ok((node, linked))
    }

    /// Runs [`Graph::undo_keeping_unbuilt`] or [`Graph::redo_keeping_unbuilt`] with the host's
    /// factory and [`Self::left_out`], then updates [`Self::links`].
    fn take_history_step(&mut self, direction: HistoryDirection) -> Result<Walked, UndoError> {
        let mut factory = Factory {
            runtime: &self.runtime,
            plugins: &self.plugins,
            links: &self.links,
            feed: None,
            candidate: None,
            storage: &self.storage,
            network: &self.network,
            bus: &self.bus,
            logs: &self.logs,
            trial: Trial::Start,
            failed: Vec::new(),
            measurer: self.measurer.as_ref(),
            clipboard: &self.clipboard,
            hand_orders: self.hand_orders.outboxes(),
            built: Vec::new(),
        };
        let (unbuilt, unconnected) = self.left_out.parts_mut();
        let result = match direction {
            HistoryDirection::Undo => {
                self.graph
                    .undo_keeping_unbuilt(&mut factory, unbuilt, unconnected)
            }
            HistoryDirection::Redo => {
                self.graph
                    .redo_keeping_unbuilt(&mut factory, unbuilt, unconnected)
            }
        };
        let (built, failed) = (factory.built, factory.failed);
        self.links.keep(built);
        keep_unbuilt_stops(self.left_out.unbuilt(), failed);
        self.forget_gone_stops();
        // An undo or a redo is the app's walk of the history, whoever pressed the chord, and an
        // invocation that reaches no node then needs no notice (#512).
        self.rerun_walked_toggles(result, InvokedBy::App)
    }

    /// Builds a node from `description`, whose kind names a loaded plugin, and puts it in
    /// `node`'s place ([`Graph::replace`]). If the graph holds the node's own settings layer,
    /// it then holds the values the rest of the stack doesn't give, in one undo step with the
    /// replace, so an edit of another layer keeps them (ADR 0062).
    ///
    /// # Errors
    ///
    /// [`StackError::Replace`] with what [`Graph::replace`] reports: no such node, or the
    /// plugin isn't loaded, refuses the settings or fails to start. The factory refuses
    /// settings at another settings version than the plugin's. [`StackError::TooLarge`] if the
    /// own layer would take more than [`MAX_LAYER_BYTES`](achart_host::MAX_LAYER_BYTES),
    /// [`StackError::Unwritable`] if the graph holds an own layer the host can't read, and
    /// [`StackError::Overridden`] if one of the node's own symbol or timeframe layers sets a
    /// field to another value than `description`. The graph is then unchanged.
    pub fn replace(
        &mut self,
        node: NodeId,
        description: NodeDescription,
    ) -> Result<(), StackError> {
        self.replace_own(node, description)
    }

    /// Builds `node` and every node downstream of it again from their descriptions, as
    /// [`Graph::restart`] does.
    ///
    /// # Errors
    ///
    /// What [`Graph::restart`] reports. The graph is then unchanged.
    pub fn restart(&mut self, node: NodeId) -> Result<(), RestartError> {
        self.with_factory(|graph, factory| graph.restart(node, factory))
    }

    /// Makes the edits of `recorded` and runs its step, as [`Graph::replay`] does, building
    /// plugin nodes with the host's factory. Unlike [`step`](Self::step), it doesn't deliver
    /// the bus.
    ///
    /// # Errors
    ///
    /// What [`Graph::replay`] reports.
    pub fn replay(&mut self, recorded: &JournalStep) -> Result<(), ReplayError> {
        self.with_factory(|graph, factory| graph.replay(recorded, factory))
    }

    /// Runs `edit` on the graph with the host's factory, for the edits that build nodes and
    /// have no method of their own here, such as [`Graph::add_described`] or a hot reload with
    /// [`achart_host::reload`]. The factory builds a node of each loaded plugin, and the host
    /// keeps the link of each node it built that ends up in the graph.
    pub fn with_factory<T>(
        &mut self,
        edit: impl FnOnce(&mut Graph, &mut dyn NodeFactory) -> T,
    ) -> T {
        let mut factory = Factory {
            runtime: &self.runtime,
            plugins: &self.plugins,
            links: &self.links,
            feed: None,
            candidate: None,
            storage: &self.storage,
            network: &self.network,
            bus: &self.bus,
            logs: &self.logs,
            trial: Trial::Start,
            failed: Vec::new(),
            measurer: self.measurer.as_ref(),
            clipboard: &self.clipboard,
            hand_orders: self.hand_orders.outboxes(),
            built: Vec::new(),
        };
        let result = edit(&mut self.graph, &mut factory);
        let (built, failed) = (factory.built, factory.failed);
        self.links.keep(built);
        keep_unbuilt_stops(self.left_out.unbuilt(), failed);
        self.forget_gone_stops();
        result
    }

    /// Builds `saved` with the host's factory and runs it in place of the graph, keeping the
    /// links of its nodes. Returns what [`Graph::load`] couldn't build, connect and place, and
    /// why it dropped the undo history, if it did.
    pub(crate) fn run_loaded(&mut self, saved: &SavedGraph) -> Result<LoadReport, LoadError> {
        // A node of the new graph may have the id of one that still runs in the old one.
        let hand_orders = Outboxes::default();
        let links = Links::default();
        let mut factory = Factory {
            runtime: &self.runtime,
            plugins: &self.plugins,
            links: &links,
            feed: None,
            candidate: None,
            storage: &self.storage,
            network: &self.network,
            bus: &self.bus,
            logs: &self.logs,
            trial: Trial::Start,
            failed: Vec::new(),
            measurer: self.measurer.as_ref(),
            clipboard: &self.clipboard,
            hand_orders: &hand_orders,
            built: Vec::new(),
        };
        let loaded = Graph::load(saved, &mut factory)?;
        let (built, failed) = (factory.built, factory.failed);
        self.graph = loaded.graph;
        // The old graph's nodes and series are gone with it.
        self.logs.retain_stops(|_, slot| match slot {
            StopSlot::Node(_) | StopSlot::NewNode | StopSlot::Series => false,
            StopSlot::Tool
            | StopSlot::Shell
            | StopSlot::Catalog
            | StopSlot::Quotes
            | StopSlot::Palette
            // Another workspace and an edit of this one leave the feeds alone.
            | StopSlot::Feed(_) => true,
        });
        // The new graph can have a series of the same id and kind, which needs an instance of its
        // own.
        for kind in self.series_kinds.keys() {
            self.series.drop_kind(kind);
        }
        // A preview was in the old graph.
        self.previewing = false;
        self.graphs_opened += 1;
        self.note_graph_opened(saved);
        self.older = OlderRows::default();
        self.drawings.charts.clear();
        // The old graph's nodes are gone, and a new node may have an old one's id.
        self.links = Links::for_graph(&self.graph);
        self.panel_data.clear();
        self.hand_orders.start_graph(hand_orders);
        self.links.keep(built);
        keep_unbuilt_stops(&loaded.unbuilt, failed);
        Ok(LoadReport {
            unbuilt: loaded.unbuilt,
            unconnected: loaded.unconnected,
            history_dropped: loaded.history_dropped,
            unplaced: loaded.unplaced,
            dropped_drawings: loaded.dropped_drawings,
        })
    }

    /// Starts a node from `description` with the host's factory and returns it, with the link
    /// the host keeps for it while the graph holds it. If it `replaces` a node of the graph, it
    /// starts as the user left that one's strategy.
    pub(super) fn start(
        &self,
        description: &NodeDescription,
        replaces: Option<NodeId>,
    ) -> Result<(Box<dyn Node>, Linked), DesktopError> {
        let mut factory = Factory {
            runtime: &self.runtime,
            plugins: &self.plugins,
            links: &self.links,
            feed: None,
            candidate: None,
            storage: &self.storage,
            network: &self.network,
            bus: &self.bus,
            logs: &self.logs,
            trial: Trial::Start,
            failed: Vec::new(),
            measurer: self.measurer.as_ref(),
            clipboard: &self.clipboard,
            hand_orders: self.hand_orders.outboxes(),
            built: Vec::new(),
        };
        let started = factory.start(description, replaces);
        // An instance that a running node was to get leaves that node running, and one for a
        // new node leaves the plugin's others. With none, the plugin does nothing at all.
        let plugin = &description.kind;
        let has_nodes = self
            .graph
            .descriptions()
            .any(|(_, node)| node.kind == *plugin);
        if !has_nodes {
            for (_, record) in factory.failed {
                record.end_trial();
                record.keep(StopSlot::NewNode);
            }
        }
        started
    }

    /// Whether [`Logs::stops`], the instances the host stopped and why, changed since the last
    /// call, so the app should read it again.
    ///
    /// Call it in [`delivered`](crate::MultiWindowApp::delivered), which runs after every step and
    /// each input, and return `true` from there if this does and a window shows the stops, so that
    /// it draws again. If a plugin stops while a window draws, the app hears of it after the next
    /// step or input.
    ///
    /// Only one reader should call it, since the next call says `false` until something changes.
    pub fn take_stops_changed(&mut self) -> bool {
        self.logs.take_stops_changed()
    }

    /// Forgets the kept stops of nodes and series that are no longer in the workspace.
    pub(super) fn forget_gone_stops(&self) {
        self.logs.retain_stops(|plugin, slot| match slot {
            // The node can have become one of another plugin.
            StopSlot::Node(id) => {
                let unbuilt = self.left_out.unbuilt().iter().map(|entry| &entry.node);
                let mut unbuilt = unbuilt.filter(|node| node.id == id);
                self.graph
                    .description(id)
                    .or_else(|| unbuilt.next().map(|node| &node.description))
                    .is_some_and(|description| description.kind == plugin)
            }
            StopSlot::Series => self
                .graph
                .series_in_order()
                .any(|(_, series)| series.kind == plugin),
            StopSlot::NewNode
            | StopSlot::Tool
            | StopSlot::Shell
            | StopSlot::Catalog
            | StopSlot::Quotes
            | StopSlot::Palette
            // Another workspace and an edit of this one leave the feeds alone.
            | StopSlot::Feed(_) => true,
        });
    }
}

/// Which history stack [`Host::take_history_step`] walks.
#[derive(Clone, Copy)]
enum HistoryDirection {
    Undo,
    Redo,
}

/// A node's link, its panel if it is one, and whether the graph still holds the node.
#[derive(Debug)]
pub(super) struct Linked {
    pub(super) link: NodeLink,
    /// The panel's side of a panel's node, on the instance the node runs. A node the graph
    /// builds again, in a restart, a replace or a reload, gets a new one with it (ADR 0063).
    pub(super) panel: Option<HostedPanel>,
    /// What it was built from.
    pub(super) description: NodeDescription,
    /// The log its plugin writes to, which names the node once the host knows its id.
    logs: Logs,
    /// Alive while the node is. The graph drops a node when it's removed, replaced or
    /// restarted, and an edit drops one it built but couldn't put in place, so the host can
    /// tell a link it still needs from one it doesn't without knowing what each edit did.
    pub(super) alive: Weak<()>,
    /// The stores of its plugin if a developer tool loaded that, apart from the app's.
    pub(super) dev_store: Option<Rc<RefCell<FileStorage>>>,
}

impl Linked {
    pub(super) fn is_alive(&self) -> bool {
        self.alive.strong_count() > 0
    }

    /// Notes that the graph has the node as `node`: its log lines name it, and it takes the
    /// place of the instance before it.
    pub(super) fn note_kept(&self, node: NodeId) {
        self.logs.name_node(node);
        let record = self.link.stop_record();
        record.end_trial();
        record.take_place(StopSlot::Node(node));
        record.end_kept(StopSlot::NewNode);
    }
}

/// Keeps why the nodes in `failed` didn't start, for those that ended up in `unbuilt`. The edit of
/// any other was refused, so the graph is as it was, with the node's old instance if it had one.
fn keep_unbuilt_stops(unbuilt: &[Unbuilt], failed: Vec<(Option<NodeId>, StopRecord)>) {
    for (node, record) in failed {
        if let Some(node) = node.filter(|&node| is_unbuilt(unbuilt, node)) {
            record.end_trial();
            record.keep(StopSlot::Node(node));
        }
    }
}

fn is_unbuilt(unbuilt: &[Unbuilt], node: NodeId) -> bool {
    unbuilt.iter().any(|entry| entry.node.id == node)
}

/// The node error inside `error`, or one with its message, for an edit that builds a node.
pub(super) fn node_error(error: DesktopError) -> NodeError {
    match error {
        DesktopError::Node(error) => error,
        DesktopError::Plugin(_)
        | DesktopError::NotANode(_)
        | DesktopError::NotAPanel(_)
        | DesktopError::NotAShell(_)
        | DesktopError::NotASeries(_)
        | DesktopError::NotATool(_)
        | DesktopError::Series(_)
        | DesktopError::AlreadyLoaded(_)
        | DesktopError::Compiling(_)
        | DesktopError::UnknownPlugin(_)
        | DesktopError::DeveloperTools(_)
        | DesktopError::Reload(_)
        | DesktopError::Migration(_)
        | DesktopError::Step(_)
        | DesktopError::Chart(_)
        | DesktopError::Renderer(_)
        | DesktopError::EventLoop(_)
        | DesktopError::Window(_)
        | DesktopError::Icon(_)
        | DesktopError::Preferences(_)
        | DesktopError::Invoke(_)
        | DesktopError::Settings(_)
        | DesktopError::Exit { .. } => NodeError {
            message: error.to_string(),
        },
    }
}

/// A compiled plugin and the links built during one graph edit.
pub(super) struct StagedPlugin {
    pub(super) candidate: Loaded,
    built: Vec<(NodeId, Linked)>,
    failed: Vec<(Option<NodeId>, StopRecord)>,
}

/// The host's [`NodeFactory`]: it builds a node of a loaded plugin from a description whose
/// kind is the plugin's id, and records the link of each node it builds under the node's id.
struct Factory<'a> {
    runtime: &'a WasmtimeRuntime,
    plugins: &'a BTreeMap<String, Loaded>,
    /// How the user left the strategies of the brokers it builds.
    links: &'a Links,
    /// The price feed it builds a node for, if it is for one.
    feed: Option<FeedId>,
    candidate: Option<&'a Loaded>,
    storage: &'a Rc<RefCell<FileStorage>>,
    network: &'a Rc<RefCell<Network>>,
    bus: &'a Bus,
    logs: &'a Logs,
    /// What the nodes are on trial for until they are in the graph.
    trial: Trial,
    /// The record of each node that failed to start in a call into its plugin, with the node's
    /// id if the graph gave one. What the failure means depends on how the edit ends.
    failed: Vec<(Option<NodeId>, StopRecord)>,
    /// What answers a panel's measure calls, if the host has it.
    measurer: Option<&'a Rc<TextMeasurer>>,
    /// Where a panel's copies go (ADR 0009).
    clipboard: &'a Rc<RefCell<dyn Clipboard>>,
    /// What the host's own nodes for orders placed by hand share with it.
    hand_orders: &'a Outboxes,
    built: Vec<(NodeId, Linked)>,
}

/// What [`Host::run_loaded`] couldn't put in the graph: [`Graph::load`]'s report.
pub(crate) struct LoadReport {
    /// The nodes it couldn't build.
    pub(crate) unbuilt: Vec<Unbuilt>,
    /// The connections it couldn't make.
    pub(crate) unconnected: Vec<Unconnected>,
    /// Why it dropped the undo history, if it did.
    pub(crate) history_dropped: Option<HistoryDropped>,
    /// The placements it dropped because their chart wasn't saved.
    pub(crate) unplaced: Vec<Unplaced>,
    /// The drawings it dropped because their chart wasn't saved.
    pub(crate) dropped_drawings: Vec<DroppedDrawing>,
}

impl NodeFactory for Factory<'_> {
    fn build(
        &mut self,
        node: NodeId,
        description: &NodeDescription,
    ) -> Result<Box<dyn Node>, NodeError> {
        if description.kind == HAND_ORDERS_KIND {
            return self.hand_orders.build(node, description);
        }
        let (built, linked) = self.start(description, Some(node)).map_err(node_error)?;
        self.built.push((node, linked));
        Ok(built)
    }

    fn settings_version(&self, kind: &str) -> Option<u32> {
        let loaded = self.plugin(kind)?;
        // The graph drops its whole undo history for a step of another version. A build that a
        // developer tool loaded does that only while it is upgraded itself, and not for the
        // upgrade of another plugin (ADR 0074). Without a version here, an undo keeps such a node
        // unbuilt.
        let candidate = self.candidate.map(|candidate| &candidate.manifest.id);
        if loaded.dev_stores.is_some() && candidate != Some(&loaded.manifest.id) {
            return None;
        }
        Some(settings_version(loaded.schema.as_ref()))
    }
}

impl Factory<'_> {
    fn plugin(&self, kind: &str) -> Option<&Loaded> {
        self.candidate
            .filter(|plugin| plugin.manifest.id == kind)
            .or_else(|| self.plugins.get(kind))
    }

    /// Starts a node from `description`, whose kind names a loaded plugin, and returns it with
    /// its link. Its log lines name `node` from Init on if the graph gave the id already, and
    /// from when the host keeps its link otherwise.
    fn start(
        &mut self,
        description: &NodeDescription,
        node: Option<NodeId>,
    ) -> Result<(Box<dyn Node>, Linked), DesktopError> {
        let loaded = self
            .plugin(&description.kind)
            .ok_or_else(|| DesktopError::UnknownPlugin(description.kind.clone()))?;
        if loaded.role == Role::Shell {
            return Err(DesktopError::NotANode(description.kind.clone()));
        }
        let installed = settings_version(loaded.schema.as_ref());
        if description.settings_version != installed {
            return Err(DesktopError::Node(NodeError {
                message: format!(
                    "the settings are at settings version {}, and {} is at version {installed}",
                    description.settings_version, description.kind
                ),
            }));
        }
        if let Some(schema) = &loaded.schema {
            check_settings_for(schema, &description.settings, Some(&loaded.manifest.id))?;
        }
        let logs = self.node_logs(&loaded.manifest.id, node);
        // One that is new to the graph has no id yet, and starts with its strategy on.
        let switch = node.and_then(|node| self.links.switch_of(node));
        let unanswered = node.and_then(|node| self.links.unanswered_of(node, description));
        let services = self
            .services(loaded, logs.clone())
            .with_strategy_switch(switch.unwrap_or_default())
            .with_unanswered_orders(unanswered.unwrap_or_default());
        let link = services.link();
        let limits = Limits {
            // What starting the module may spend. The node then gives each request its own.
            fuel: FUEL_PER_REQUEST,
            memory_bytes: MEMORY_BYTES,
            // Fuel stops a plugin that never returns, at the same point on every machine.
            deadline_ticks: None,
        };
        let started = self
            .runtime
            .instantiate(&loaded.module, limits, services)
            .map_err(DesktopError::Plugin)
            .and_then(|plugin| node_of(plugin, loaded, &description.settings, &link));
        let (built, panel) = match started {
            Ok(started) => started,
            Err(error) => {
                note_failed_start(link.stop_record(), &error);
                self.failed.push((node, link.stop_record().clone()));
                return Err(error);
            }
        };
        let alive = Rc::new(());
        let linked = Linked {
            link,
            panel,
            description: description.clone(),
            logs,
            alive: Rc::downgrade(&alive),
            dev_store: loaded.dev_stores.as_ref().map(|dev| Rc::clone(&dev.nodes)),
        };
        let tracked = Tracked {
            node: built,
            _alive: alive,
        };
        Ok((Box::new(tracked), linked))
    }

    /// The log a node of `plugin` writes to. It names the feed the node is for, or else `node` if
    /// the graph gave its id already.
    fn node_logs(&self, plugin: &str, node: Option<NodeId>) -> Logs {
        let logs = self.logs.written_by(plugin);
        if let Some(feed) = self.feed {
            // Its node's id would name a node of the workspace.
            logs.name_feed(feed.0);
        } else if let Some(node) = node {
            logs.name_node(node);
        }
        logs.on_trial(self.trial)
    }

    /// The services a node of `loaded` calls the host through, writing its log lines to `logs`.
    fn services(&self, loaded: &Loaded, logs: Logs) -> HostServices {
        let id = &loaded.manifest.id;
        let dev = loaded.dev_stores.as_ref();
        let stores = dev.map_or(self.storage, |dev| &dev.nodes);
        let storage: Rc<RefCell<dyn StorageBackend>> = Rc::<RefCell<FileStorage>>::clone(stores);
        let network: Rc<RefCell<dyn NetBackend>> = Rc::<RefCell<Network>>::clone(self.network);
        let services = HostServices::new(logs, Grants::new(&loaded.manifest, &loaded.approved))
            .with_storage(id, storage)
            .with_claims()
            .with_net(id, network)
            .with_bus(self.bus.clone())
            .with_services(id, loaded.services.clone())
            .with_commands(id, loaded.commands.clone())
            .with_clipboard(Rc::clone(self.clipboard))
            .with_orders_from_panels();
        match self.measurer {
            Some(measurer) => {
                let measure: Rc<dyn Measure> = Rc::<TextMeasurer>::clone(measurer);
                services.with_measure(measure)
            }
            None => services,
        }
    }
}

/// The node that runs `plugin`, a started instance of `loaded` with `settings` and `link`, and,
/// for a panel, the panel's side on the same instance.
fn node_of(
    plugin: WasmtimePlugin<HostServices>,
    loaded: &Loaded,
    settings: &[u8],
    link: &NodeLink,
) -> Result<(Box<dyn Node>, Option<HostedPanel>), DesktopError> {
    Ok(match loaded.role {
        Role::Panel => {
            // The node and the panel share the instance, so a failure in either fails both.
            let shared = SharedPlugin::new(plugin);
            let node = PluginNode::new(
                shared.clone(),
                Role::Panel,
                settings,
                FUEL_PER_REQUEST,
                link.clone(),
            )?;
            let panel = PluginPanel::new(shared, link.clone(), FUEL_PER_REQUEST);
            let id = loaded.manifest.id.clone();
            (
                Box::new(node),
                Some(HostedPanel::new(panel, id, link.meter())),
            )
        }
        Role::Compute | Role::Sink | Role::Tool | Role::Series | Role::Shell => {
            let node = PluginNode::new(
                plugin,
                loaded.role,
                settings,
                FUEL_PER_REQUEST,
                link.clone(),
            )?;
            (Box::new(node), None)
        }
    })
}

/// A plugin's node with the token that keeps its [`Linked`] alive. It passes every call on to
/// the node.
#[derive(Debug)]
struct Tracked {
    node: Box<dyn Node>,
    _alive: Rc<()>,
}

#[deny(
    clippy::missing_trait_methods,
    reason = "a method left to its default hides the wrapped node's own"
)]
impl Node for Tracked {
    fn inputs(&self) -> Vec<Schema> {
        self.node.inputs()
    }

    fn outputs(&self) -> Vec<Schema> {
        self.node.outputs()
    }

    fn input_is_optional(&self, port: usize) -> bool {
        self.node.input_is_optional(port)
    }

    fn outputs_for(&self, inputs: &[Schema]) -> Vec<Schema> {
        self.node.outputs_for(inputs)
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        self.node.update(context, inputs)
    }

    fn journaled(&self) -> bool {
        self.node.journaled()
    }

    fn live_window(&self) -> u64 {
        self.node.live_window()
    }
}

#[cfg(test)]
mod tests;
