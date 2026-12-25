//! Whose plugin an id is (ADR 0074).
//!
//! Once the app has begun to load an id, it is the app's for the rest of the run. A tool may use
//! any other id, until the app takes it over. So a tool never gets at what the user's plugin
//! logged, was set to or stored by loading a module of its own under that id.
//!
//! Before something is shown to a tool or changed for one, ask [`Host::is_linked`] for a plugin and
//! [`Host::is_tools_node`] for a node. Before the app changes a plugin, ask
//! [`Host::refuse_dev_tools_plugin`]. [`Host::loaded_by`] knows only what is loaded or compiling
//! now, so it doesn't answer whose an id is.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use achart_core::{NodeId, SavedGraph};

use super::Host;
use super::series::SeriesKind;
use crate::dev_channel::{CATALOGS_FOLDER, STORES_FOLDER};
use crate::storage::FileStorage;
use crate::{DesktopError, LayerTarget, ReloadRefused};

/// Who loaded a plugin's module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LoadedBy {
    /// The app, for the user.
    App,
    /// A developer tool, over the developer channel.
    DeveloperTool,
}

/// The stores of the plugins that developer tools load, in a dev folder. A store goes by its
/// plugin's id, and the app's plugin with that id may have written one in an earlier run.
#[derive(Clone, Debug)]
pub(super) struct DevStores {
    /// The dev folder they are in.
    folder: PathBuf,
    /// The nodes' stores. The app's are in the workspace.
    pub(super) nodes: Rc<RefCell<FileStorage>>,
    /// The stores of the catalogs and quotes, apart from the nodes' as in the app.
    pub(super) catalogs: Rc<RefCell<FileStorage>>,
}

/// What the host knows of whose the ids are.
#[derive(Debug, Default)]
pub(super) struct Whose {
    /// The ids the app has begun to load since it started.
    app: BTreeSet<String>,
    /// The nodes of the graph that the host saw being added while a tool's plugin ran, by the
    /// plugin's id. Every other node of such a plugin is private.
    fresh: BTreeMap<String, BTreeSet<NodeId>>,
    /// The plugins that the workspace had something of as it was opened: a node, a series, an undo
    /// step or a layer of settings.
    opened_with: BTreeSet<String>,
    /// The stores of each dev folder that was open. The last one is that of the open channel.
    stores: Vec<DevStores>,
    /// What tools' shells saved, by plugin id. The app's are in [`Host::shell_states`].
    pub(super) shell_states: BTreeMap<String, Vec<u8>>,
    /// The number of the next prompt that a tool opens.
    next_ticket: u64,
}

impl DevStores {
    fn new(folder: &Path, quota: usize, catalogs_quota: usize) -> Self {
        let in_folder = |name: &str, quota| {
            let stores = FileStorage::new(folder.join(name), quota);
            Rc::new(RefCell::new(stores))
        };
        Self {
            folder: folder.to_owned(),
            nodes: in_folder(STORES_FOLDER, quota),
            catalogs: in_folder(CATALOGS_FOLDER, catalogs_quota),
        }
    }
}

impl Whose {
    /// Notes that the id `id` is the app's from now on. What was added for a tool's plugin with it
    /// is the user's to keep private again.
    pub(super) fn claim(&mut self, id: &str) {
        self.app.insert(id.to_owned());
        self.fresh.remove(id);
    }

    /// The stores of each dev folder that was open.
    pub(super) fn all_stores(&self) -> &[DevStores] {
        &self.stores
    }

    /// The stores for the plugins that tools load now.
    pub(super) fn stores(&self) -> Option<&DevStores> {
        self.stores.last()
    }

    /// A number for a prompt that no other gets.
    pub(super) fn ticket(&mut self) -> u64 {
        self.next_ticket += 1;
        self.next_ticket
    }
}

impl Host {
    /// Who loaded the plugin that runs or compiles under the id `id`, or `None` if none does. The
    /// channel loads node plugins only, so a series or a drawing tool is the app's.
    pub(super) fn loaded_by(&self, id: &str) -> Option<LoadedBy> {
        let series = self.series_kinds.get(id);
        if series.is_some_and(SeriesKind::is_plugin) || self.drawings.plugins.contains_key(id) {
            return Some(LoadedBy::App);
        }
        let for_tool = match self.plugins.get(id) {
            Some(loaded) => loaded.dev_stores.is_some(),
            None => self.loads.is_for_tool(id)?,
        };
        Some(if for_tool {
            LoadedBy::DeveloperTool
        } else {
            LoadedBy::App
        })
    }

    /// Whether `id` is the app's in this run, also if its plugin isn't loaded now.
    pub(super) fn is_apps(&self, id: &str) -> bool {
        self.whose.app.contains(id) || self.loaded_by(id) == Some(LoadedBy::App)
    }

    /// Refuses what only the app's own plugins take, for one that a developer tool loaded: a new
    /// module, a watched file or an approval. The tool may have loaded it with less than the user
    /// allows the app's plugin with that id.
    pub(super) fn refuse_dev_tools_plugin(&self, id: &str) -> Result<(), DesktopError> {
        if self.loaded_by(id) == Some(LoadedBy::DeveloperTool) {
            return Err(DesktopError::DeveloperTools(id.to_owned()));
        }
        Ok(())
    }

    /// Gives the plugins that tools load from now on the stores in the dev folder `folder`. A
    /// plugin that outlived an earlier channel keeps those it has.
    pub(super) fn open_dev_stores(&mut self, folder: &Path) {
        let stores = &mut self.whose.stores;
        let known = stores.iter().position(|stores| stores.folder == folder);
        let opened = if let Some(at) = known {
            stores.remove(at)
        } else {
            let quota = self.storage.borrow().quota();
            let catalogs = self.catalog_storage.borrow().quota();
            DevStores::new(folder, quota, catalogs)
        };
        self.whose.stores.push(opened);
    }

    /// Notes that the app added `node` with settings of its own choice, so that a tool may read
    /// them if its plugin runs the node. The host calls it for no node that it made from another
    /// one, and a node that nobody noted is private.
    pub(super) fn note_fresh_node(&mut self, node: NodeId) {
        let Some(description) = self.graph.description(node) else {
            return;
        };
        let plugin = description.kind.clone();
        if self.loaded_by(&plugin) == Some(LoadedBy::DeveloperTool) {
            self.whose.fresh.entry(plugin).or_default().insert(node);
        }
    }

    /// Notes that `copy` was made from `node`, so a tool may read it only if it may read that one.
    pub(super) fn note_copied_node(&mut self, node: NodeId, copy: NodeId) {
        let mut fresh = self.whose.fresh.values_mut();
        if let Some(nodes) = fresh.find(|nodes| nodes.contains(&node)) {
            nodes.insert(copy);
        }
    }

    /// Notes that the graph is the one of `saved` now. All that is in it is private.
    pub(super) fn note_graph_opened(&mut self, saved: &SavedGraph) {
        self.whose.fresh.clear();
        let nodes = saved.nodes.iter().map(|node| &node.description.kind);
        let series = saved.series.iter().map(|series| &series.series.kind);
        let past = saved.history.descriptions().map(|past| &past.kind);
        let kinds = nodes.chain(series).chain(past).cloned();
        let layers = saved.layers.iter();
        let layers = layers.filter_map(|(key, layer)| LayerTarget::from_key(key, layer.scope));
        self.whose.opened_with = kinds.chain(layers.map(|target| target.plugin)).collect();
    }

    /// Whether the host saw `node`, of the plugin `plugin`, being added while a tool's plugin ran.
    /// That is half of the check: ask [`Self::is_tools_node`], which also looks whose the plugin
    /// is.
    pub(super) fn is_fresh_node(&self, plugin: &str, node: NodeId) -> bool {
        let fresh = self.whose.fresh.get(plugin);
        fresh.is_some_and(|nodes| nodes.contains(&node))
    }

    /// Whether a tool's build of the plugin `plugin` may upgrade what the workspace has of it to a
    /// newer settings version, which can't be undone. It may if the developer said so with
    /// `upgrade_nodes`, or if all of it was added in this run.
    pub(super) fn may_upgrade_for_tool(&self, plugin: &str, upgrade_nodes: bool) -> bool {
        upgrade_nodes || !self.whose.opened_with.contains(plugin)
    }

    /// Refuses a tool's reload of the plugin `plugin` to a newer settings version that would change
    /// what was in the workspace before.
    ///
    /// # Errors
    ///
    /// [`ReloadRefused::OldSettings`].
    pub(super) fn refuse_upgrade_for_tool(
        &self,
        plugin: &str,
        upgrade_nodes: bool,
    ) -> Result<(), DesktopError> {
        let for_tool = self.loaded_by(plugin) == Some(LoadedBy::DeveloperTool);
        if !for_tool || self.may_upgrade_for_tool(plugin, upgrade_nodes) {
            return Ok(());
        }
        let live = self.graph.descriptions();
        let live = live.map(|(node, description)| (node, &description.kind));
        let kept = self.unbuilt_nodes().iter();
        let kept = kept.map(|kept| (kept.node.id, &kept.node.description.kind));
        let nodes = live
            .chain(kept)
            .filter(|&(node, kind)| kind == plugin && !self.is_fresh_node(plugin, node))
            .count();
        Err(DesktopError::Reload(ReloadRefused::OldSettings { nodes }))
    }

    /// The saved states of the shells that whoever loaded the plugin `plugin` has.
    pub(super) fn shell_states_of(&self, plugin: &str) -> &BTreeMap<String, Vec<u8>> {
        match self.loaded_by(plugin) {
            Some(LoadedBy::DeveloperTool) => &self.whose.shell_states,
            Some(LoadedBy::App) | None => &self.shell_states,
        }
    }

    /// Keeps `state` for the shell `plugin`, apart from the app's if a tool loaded it: a workspace
    /// saves those, and the user's shell with that id may have one there.
    pub(super) fn keep_shell_state(&mut self, plugin: &str, state: Vec<u8>) {
        let states = match self.loaded_by(plugin) {
            Some(LoadedBy::DeveloperTool) => &mut self.whose.shell_states,
            Some(LoadedBy::App) | None => &mut self.shell_states,
        };
        states.insert(plugin.to_owned(), state);
    }
}
