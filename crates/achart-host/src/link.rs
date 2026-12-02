//! What a plugin's [`HostServices`](crate::HostServices) and its node share.

use achart_abi::CallResult;
use achart_core::Licence;
use alloc::collections::VecDeque;
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

/// The connection between a plugin's [`HostServices`](crate::HostServices) and its
/// [`PluginNode`](crate::PluginNode). Get it with
/// [`HostServices::link`](crate::HostServices::link) and give it to the node with
/// [`PluginNode::with_link`](crate::PluginNode::with_link) before the node joins a graph.
///
/// Through it the node lends the services the licence rules of what it has read while it
/// updates (ADR 0016), and the services hand the node the results of its pending host calls,
/// which the node passes on in its next Update (ADR 0021). The node is journaled if the
/// plugin has any permission.
///
/// A result arrives when the app's [`StorageBackend`](crate::StorageBackend) finishes a call,
/// which may be during a step or between steps. After each step, and each time the backend
/// finishes calls, the app wakes every node whose link [`has_results`](Self::has_results).
///
/// Clones share one connection. It holds an `Rc`, so a node and its services stay on one
/// thread.
#[derive(Clone, Debug, Default)]
pub struct NodeLink {
    read_licence: ReadLicence,
    results: Inbox,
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
        !self.results.0.borrow().is_empty()
    }

    pub(crate) fn read_licence(&self) -> &ReadLicence {
        &self.read_licence
    }

    pub(crate) fn inbox(&self) -> &Inbox {
        &self.results
    }

    /// Removes and returns the results that arrived since the last call, oldest first.
    pub(crate) fn take_results(&self) -> Vec<CallResult> {
        self.results.0.borrow_mut().drain(..).collect()
    }

    pub(crate) fn journaled(&self) -> bool {
        self.journaled
    }
}

/// The results of a node's pending host calls, in the order they arrived.
#[derive(Clone, Debug, Default)]
pub(crate) struct Inbox(Rc<RefCell<VecDeque<CallResult>>>);

impl Inbox {
    pub(crate) fn push(&self, result: CallResult) {
        self.0.borrow_mut().push_back(result);
    }
}

/// The licence rules of what a node has read, while its plugin updates (ADR 0016).
///
/// A [`PluginNode`](crate::PluginNode) sets it to the update's
/// [`Context::read_licence`](achart_core::Context::read_licence) for as long as the plugin
/// handles the Update request, and clears it after. It stays empty during an update whose
/// context doesn't know the rules. The graph is busy during the update, so this is how a host
/// call made then, such as a sink's write (#152), learns what the plugin may do with the rows
/// it holds.
#[derive(Clone, Debug, Default)]
pub(crate) struct ReadLicence(Rc<Cell<Option<Licence>>>);

impl ReadLicence {
    /// The rules of the update running now. `None` outside an update, such as during Init, or
    /// when the node wasn't given the link, so a check should refuse on `None`.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the first host call to check it is a sink's write, #152"
        )
    )]
    pub(crate) fn get(&self) -> Option<Licence> {
        self.0.get()
    }

    pub(crate) fn set(&self, licence: Option<Licence>) {
        self.0.set(licence);
    }
}
