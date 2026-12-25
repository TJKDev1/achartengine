//! Whose plugin an id is (ADR 0074).
//!
//! An id belongs to the app or to a developer tool, never to both in one run of the app. What was
//! the app's stays the app's when it isn't loaded, so a tool never gets at what the user's plugin
//! logged, was set to or stored by taking its id.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use achart_core::NodeId;

use super::Host;
use super::series::SeriesKind;
use crate::DesktopError;
use crate::storage::FileStorage;

/// Who loaded a plugin's module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LoadedBy {
    /// The app, for the user.
    App,
    /// A developer tool, over the developer channel.
    DeveloperTool,
}

/// The stores of the plugins that developer tools load, in the dev folder. A store goes by its
/// plugin's id, and the app's plugin with that id may have written one in an earlier run.
#[derive(Clone, Debug)]
pub(super) struct ToolStores {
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
    /// The ids the app has loaded or begun to load since it started.
    app: BTreeSet<String>,
    /// The graph's next node, and how many graphs were opened, when a tool first loaded each
    /// plugin. A node from there on was added while the tool's plugin ran.
    tools_from: BTreeMap<String, (u64, NodeId)>,
    /// The graph's next node when it was opened.
    graph_from: Option<NodeId>,
    /// The stores of tools' plugins, once the channel was open.
    stores: Option<ToolStores>,
    /// The number of the next prompt that a tool opens.
    next_ticket: u64,
}

impl ToolStores {
    fn new(folder: &Path, quota: usize, catalogs_quota: usize) -> Self {
        let in_folder = |name: &str, quota| {
            let stores = FileStorage::new(folder.join(name), quota);
            Rc::new(RefCell::new(stores))
        };
        Self {
            folder: folder.to_owned(),
            nodes: in_folder("stores", quota),
            catalogs: in_folder("catalogs", catalogs_quota),
        }
    }
}

impl Whose {
    /// Notes that the plugin `id` is the app's from now on.
    pub(super) fn claim(&mut self, id: &str) {
        self.app.insert(id.to_owned());
    }

    /// The stores of the plugins that tools load now.
    pub(super) fn stores(&self) -> Option<&ToolStores> {
        self.stores.as_ref()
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
        let tools = match self.plugins.get(id) {
            Some(loaded) => loaded.tools.is_some(),
            None => self.loads.is_for_tool(id)?,
        };
        Some(if tools {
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
    pub(super) fn refuse_tools_plugin(&self, id: &str) -> Result<(), DesktopError> {
        if self.loaded_by(id) == Some(LoadedBy::DeveloperTool) {
            return Err(DesktopError::DeveloperTools(id.to_owned()));
        }
        Ok(())
    }

    /// Gives tools' plugins stores in the dev folder `folder`.
    pub(super) fn open_tool_stores(&mut self, folder: &Path) {
        // A plugin that outlived an earlier channel still uses these.
        if self
            .whose
            .stores
            .as_ref()
            .is_some_and(|stores| stores.folder == folder)
        {
            return;
        }
        let quota = self.storage.borrow().quota();
        let catalogs = self.catalog_storage.borrow().quota();
        self.whose.stores = Some(ToolStores::new(folder, quota, catalogs));
    }

    /// Notes that a tool's plugin `id` is about to run, for the first time or again.
    pub(super) fn note_tools_load(&mut self, id: &str) {
        let now = (self.graphs_opened, self.graph.next_node_id());
        self.whose.tools_from.entry(id.to_owned()).or_insert(now);
    }

    /// Notes that the graph was replaced by one that was opened.
    pub(super) fn note_graph_opened(&mut self) {
        self.whose.graph_from = Some(self.graph.next_node_id());
    }

    /// Whether `node`, of a plugin `id` that a tool loaded, was added while that plugin ran. The
    /// user may have set any other one for the app's plugin with that id.
    pub(super) fn is_since_tool(&self, id: &str, node: NodeId) -> bool {
        match self.whose.tools_from.get(id) {
            Some(&(graph, from)) if graph == self.graphs_opened => node >= from,
            Some(_) => self.whose.graph_from.is_some_and(|from| node >= from),
            None => false,
        }
    }
}
