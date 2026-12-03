//! What a plugin's [`HostServices`](crate::HostServices) and its node share.

use achart_abi::CallResult;
use achart_core::Licence;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

/// The connection between a plugin's [`HostServices`](crate::HostServices) and its
/// [`PluginNode`](crate::PluginNode). Get it with
/// [`HostServices::link`](crate::HostServices::link) and give it to
/// [`PluginNode::new`](crate::PluginNode::new). Clones share one connection. It holds an `Rc`,
/// so a node and its services stay on one thread.
///
/// The results of the plugin's pending host calls reach the node through it. A result arrives
/// when the app's [`StorageBackend`](crate::StorageBackend) finishes a call, which may be
/// during a step or between steps. After each step, and each time the backend finishes calls,
/// the app wakes every node whose link [`has_results`](Self::has_results), and the node passes
/// them on in its next Update (ADR 0021).
///
/// A default link connects to no services: its node gets no results and isn't journaled.
#[derive(Clone, Debug, Default)]
pub struct NodeLink {
    /// What the node lends the services while it updates (ADR 0016).
    read_licence: ReadLicence,
    results: Inbox,
    /// Whether the plugin has any permission, which makes its node journaled.
    journaled: bool,
}

impl NodeLink {
    pub(crate) fn new(journaled: bool) -> Self {
        Self {
            journaled,
            ..Self::default()
        }
    }

    /// Whether results wait for the node's next update, so the app should wake it.
    #[must_use]
    pub fn has_results(&self) -> bool {
        !self.results.0.borrow().arrived.is_empty()
    }

    pub(crate) fn read_licence(&self) -> &ReadLicence {
        &self.read_licence
    }

    pub(crate) fn inbox(&self) -> &Inbox {
        &self.results
    }

    /// Removes and returns the results that arrived since the last call, oldest first.
    pub(crate) fn take_results(&self) -> Vec<CallResult> {
        self.results.0.borrow_mut().arrived.drain(..).collect()
    }

    pub(crate) fn journaled(&self) -> bool {
        self.journaled
    }
}

/// Where the results of a node's pending host calls wait for the node.
#[derive(Clone, Debug, Default)]
pub(crate) struct Inbox(Rc<RefCell<Results>>);

#[derive(Debug, Default)]
struct Results {
    /// The results the node hasn't taken, in the order they arrived.
    arrived: VecDeque<CallResult>,
    /// The calls that haven't finished, and whether the plugin still wants each one's result.
    unfinished: BTreeMap<u64, bool>,
}

impl Inbox {
    /// Expects the result of call `id`.
    pub(crate) fn expect(&self, id: u64) {
        self.0.borrow_mut().unfinished.insert(id, true);
    }

    /// Queues `result` for the node, unless the plugin forgot its call.
    pub(crate) fn push(&self, result: CallResult) {
        let mut results = self.0.borrow_mut();
        if results.unfinished.remove(&result.id) != Some(false) {
            results.arrived.push_back(result);
        }
    }

    /// Throws away the result of call `id`, now if it has arrived or else when it does.
    /// Returns whether call `id` was waiting for the node.
    pub(crate) fn forget(&self, id: u64) -> bool {
        let mut results = self.0.borrow_mut();
        if let Some(wanted) = results.unfinished.get_mut(&id) {
            *wanted = false;
            return true;
        }
        let before = results.arrived.len();
        results.arrived.retain(|result| result.id != id);
        results.arrived.len() < before
    }
}

/// The licence rules of what a node has read, while its plugin updates (ADR 0016).
///
/// A [`PluginNode`](crate::PluginNode) sets it to the update's
/// [`Context::read_licence`](achart_core::Context::read_licence) for as long as the plugin
/// handles the Update request, and clears it after. It stays empty during an update whose
/// context doesn't know the rules. During Init it allows everything, since the plugin has read
/// nothing yet. The graph is busy during the update, so this is how a host call made then,
/// such as an HTTP request (ADR 0022) or a sink's write (#152), learns what the plugin may do
/// with the rows it holds.
#[derive(Clone, Debug, Default)]
pub(crate) struct ReadLicence(Rc<Cell<Option<Licence>>>);

impl ReadLicence {
    /// The rules of the request running now. `None` outside Init and Update, or during an
    /// update whose context doesn't know them, so a check should refuse on `None`.
    pub(crate) fn get(&self) -> Option<Licence> {
        self.0.get()
    }

    pub(crate) fn set(&self, licence: Option<Licence>) {
        self.0.set(licence);
    }
}
