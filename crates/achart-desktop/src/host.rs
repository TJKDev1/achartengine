//! The graph, the plugins it runs on wasmtime, and the I/O behind their host calls.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use achart_core::{Graph, Journal, Node, NodeDescription, NodeId, Timestamp};
use achart_host::manifest::{Manifest, Permission, Role};
use achart_host::settings_schema::SettingsSchema;
use achart_host::{
    Bus, Grants, HostServices, Limits, Logs, NodeLink, PluginNode, Runtime, Services,
    StorageBackend, check_settings, read_manifest, read_services, read_settings_schema,
};
use achart_host_wasmtime::WasmtimeRuntime;

use crate::DesktopError;
use crate::storage::FileStorage;

/// The fuel each request to a plugin gets: its budget of WebAssembly instructions. It is ten
/// times what the first-plugin guide gives, because a plugin that recomputes its whole output on
/// each update, as the SMA plugin does, spends more the longer the app runs.
pub const FUEL_PER_REQUEST: u64 = 100_000_000;

/// The most memory a plugin may use: 256 MiB.
pub const MEMORY_BYTES: usize = 256 << 20;

/// The graph an app runs, the plugins it loaded, and what their host calls reach: the bus they
/// share, their log, and each plugin's store in a [`FileStorage`].
///
/// An app [loads](Self::load_plugin) each plugin's module once, with the permissions the user
/// approved, then [adds nodes](Self::add_node) that run it, and [steps](Self::step) the graph
/// whenever a source has new data or a call has results.
pub struct Host {
    graph: Graph,
    runtime: WasmtimeRuntime,
    bus: Bus,
    logs: Logs,
    storage: Rc<RefCell<FileStorage>>,
    plugins: BTreeMap<String, Loaded>,
    /// The link of each node that runs a plugin, which says when its calls have results.
    links: BTreeMap<NodeId, NodeLink>,
}

/// A plugin's compiled module and what was read from it, with the user's approval.
struct Loaded {
    module: <WasmtimeRuntime as Runtime>::Module,
    manifest: Manifest,
    /// The role its nodes take: compute, or sink if it has no compute role.
    role: Role,
    schema: Option<SettingsSchema>,
    services: Services,
    approved: Vec<Permission>,
}

impl Host {
    /// An empty graph whose random numbers come from `seed`, with each plugin's store kept in
    /// `storage`.
    ///
    /// # Errors
    ///
    /// [`DesktopError::Plugin`] if wasmtime can't set up a compiler for this machine.
    pub fn new(seed: u64, storage: FileStorage) -> Result<Self, DesktopError> {
        Ok(Self {
            graph: Graph::with_seed(seed),
            runtime: WasmtimeRuntime::new()?,
            bus: Bus::new(),
            logs: Logs::new(),
            storage: Rc::new(RefCell::new(storage)),
            plugins: BTreeMap::new(),
            links: BTreeMap::new(),
        })
    }

    /// Compiles the plugin in `wasm` and returns its id, which its nodes' descriptions name.
    /// Its nodes get the permissions in `approved` that its manifest asks for; an app shows the
    /// user the manifest from [`read_manifest`] first and passes what they approved.
    ///
    /// The plugin's services go on the bus (ADR 0046); [`Bus::unmet_needs`] lists what it
    /// needs that no plugin loaded so far provides.
    ///
    /// # Errors
    ///
    /// [`DesktopError::Plugin`] if the manifest, settings schema or services don't read or
    /// wasmtime can't compile the module, [`DesktopError::NotANode`] if the plugin has neither
    /// the compute nor the sink role, and [`DesktopError::AlreadyLoaded`] if a plugin with its
    /// id is loaded.
    pub fn load_plugin(
        &mut self,
        wasm: &[u8],
        approved: &[Permission],
    ) -> Result<String, DesktopError> {
        let manifest = read_manifest(wasm)?;
        let role = [Role::Compute, Role::Sink]
            .into_iter()
            .find(|role| manifest.roles.contains(role))
            .ok_or_else(|| DesktopError::NotANode(manifest.id.clone()))?;
        if self.plugins.contains_key(&manifest.id) {
            return Err(DesktopError::AlreadyLoaded(manifest.id));
        }
        let schema = read_settings_schema(wasm)?;
        let services = read_services(wasm)?;
        let module = self.runtime.load(wasm)?;
        // What's unmet is the app's to ask about, once it has loaded every plugin.
        let _unmet = self.bus.install_services(&manifest.id, services.clone());
        let id = manifest.id.clone();
        self.plugins.insert(
            id.clone(),
            Loaded {
                module,
                manifest,
                role,
                schema,
                services,
                approved: approved.to_vec(),
            },
        );
        Ok(id)
    }

    /// Starts a node of the loaded plugin `plugin` with `settings`, adds it to the graph
    /// unconnected, and returns its id. Its description names the plugin and holds the
    /// settings, so a workspace can save it.
    ///
    /// # Errors
    ///
    /// [`DesktopError::UnknownPlugin`] if no plugin with that id is loaded,
    /// [`DesktopError::Node`] if the settings don't fit the plugin's schema or its Init fails,
    /// and [`DesktopError::Plugin`] if wasmtime can't start it.
    pub fn add_node(&mut self, plugin: &str, settings: Vec<u8>) -> Result<NodeId, DesktopError> {
        let description = NodeDescription {
            kind: plugin.to_owned(),
            settings,
        };
        let (node, link) = self.build(&description)?;
        let id = self.graph.add_node(node, description);
        self.links.insert(id, link);
        Ok(id)
    }

    /// Wakes every node whose host calls have results, steps the graph at `now`, then delivers
    /// what the plugins published on the bus during the step (DESIGN §6.4).
    ///
    /// `now` must not go back; [`step_time`](crate::step_time) makes one from the wall clock
    /// that doesn't. The app wakes its sources with [`Graph::wake`] before calling this.
    ///
    /// # Errors
    ///
    /// [`DesktopError::Step`] with every node that failed. The bus is delivered either way,
    /// and the graph steps again the next time.
    pub fn step(&mut self, now: Timestamp) -> Result<(), DesktopError> {
        let graph = &mut self.graph;
        // A node the app removed through `graph_mut` can't be woken, and its link goes.
        self.links
            .retain(|&node, link| !link.has_results() || graph.wake(node));
        let stepped = graph.step(now);
        self.bus.deliver();
        stepped.map_err(DesktopError::Step)
    }

    /// The graph, to read outputs from.
    #[must_use]
    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    /// The graph, to connect, disconnect, wake and remove. Add a plugin's node with
    /// [`add_node`](Self::add_node) instead of [`Graph::add_node`], so its calls' results
    /// wake it. The host has no [`NodeFactory`](achart_core::NodeFactory) yet, so the edits
    /// that build nodes from their descriptions, such as undoing a removal, can't rebuild a
    /// plugin's node (#239).
    pub fn graph_mut(&mut self) -> &mut Graph {
        &mut self.graph
    }

    /// Hands over the steps run since the last call, as [`Graph::take_journal`] does. The graph
    /// journals every step, so an app that doesn't save its journal still takes it now and then
    /// to keep memory from growing.
    pub fn take_journal(&mut self) -> Journal {
        self.graph.take_journal()
    }

    /// The bus every plugin's node publishes, subscribes and calls services on.
    #[must_use]
    pub fn bus(&self) -> &Bus {
        &self.bus
    }

    /// The log lines of every plugin's node.
    #[must_use]
    pub fn logs(&self) -> &Logs {
        &self.logs
    }

    /// The manifest of the loaded plugin `plugin`.
    #[must_use]
    pub fn manifest(&self, plugin: &str) -> Option<&Manifest> {
        self.plugins.get(plugin).map(|loaded| &loaded.manifest)
    }

    /// Starts a node from `description`, whose kind names a loaded plugin, and returns it with
    /// the link its host calls' results come through.
    fn build(
        &self,
        description: &NodeDescription,
    ) -> Result<(Box<dyn Node>, NodeLink), DesktopError> {
        let loaded = self
            .plugins
            .get(&description.kind)
            .ok_or_else(|| DesktopError::UnknownPlugin(description.kind.clone()))?;
        if let Some(schema) = &loaded.schema {
            check_settings(schema, &description.settings)?;
        }
        let id = &loaded.manifest.id;
        let storage: Rc<RefCell<dyn StorageBackend>> =
            Rc::<RefCell<FileStorage>>::clone(&self.storage);
        let services = HostServices::new(
            self.logs.clone(),
            Grants::new(&loaded.manifest, &loaded.approved),
        )
        .with_storage(id, storage)
        .with_bus(self.bus.clone())
        .with_services(id, loaded.services.clone());
        let link = services.link();
        let limits = Limits {
            // What starting the module may spend. The node then gives each request its own.
            fuel: FUEL_PER_REQUEST,
            memory_bytes: MEMORY_BYTES,
            // Fuel stops a plugin that never returns, at the same point on every machine.
            deadline_ticks: None,
        };
        let plugin = self.runtime.instantiate(&loaded.module, limits, services)?;
        let node = PluginNode::new(
            plugin,
            loaded.role,
            &description.settings,
            FUEL_PER_REQUEST,
            link.clone(),
        )?;
        Ok((Box::new(node), link))
    }
}

impl std::fmt::Debug for Host {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Host")
            .field("plugins", &self.plugins.keys().collect::<Vec<_>>())
            .field("nodes_with_links", &self.links.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;
