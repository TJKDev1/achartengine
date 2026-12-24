//! The names that nodes claim in their plugins' stores (ADR 0021).

use achart_abi::{ErrorKind, HostError};
use achart_core::NodeId;
use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::cell::RefCell;

use crate::{Completion, NodeLink};

/// The longest name a node may claim, in bytes. A longer one gets [`ErrorKind::TooLarge`], so an
/// app can put a name in hex into the name of a lock file.
pub const MAX_CLAIM_BYTES: usize = 64;

/// The most names the nodes of one plugin may hold at once. A claim past it gets
/// [`ErrorKind::TooLarge`], so a plugin can't make an app keep a lock for every string.
pub const MAX_CLAIMS: usize = 256;

/// A claim a node made that the app hasn't answered yet.
#[derive(Debug)]
pub(crate) struct Waiting {
    pub(crate) plugin: String,
    pub(crate) name: String,
    pub(crate) done: Completion<bool>,
}

/// The claims one instance of a plugin made and waits for. Its clones share them.
#[derive(Clone, Debug, Default)]
pub(crate) struct ClaimQueue {
    waiting: Rc<RefCell<Vec<Waiting>>>,
    instance: Instance,
}

/// Tells an instance from the one it took the place of. An [`Arc`], so that an app can move its
/// claims to another thread.
#[derive(Clone, Debug, Default)]
struct Instance(Arc<()>);

impl PartialEq for Instance {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl ClaimQueue {
    pub(crate) fn push(&self, claim: Waiting) {
        self.waiting.borrow_mut().push(claim);
    }

    /// Removes and returns the claims whose answers the node still wants.
    fn take(&self) -> Vec<Waiting> {
        let mut waiting = self.waiting.take();
        waiting.retain(|claim| claim.done.is_wanted());
        waiting
    }
}

/// Which node holds each name that the nodes of a graph claimed in their plugins' stores (ADR
/// 0021).
///
/// The app calls [`settle`](Self::settle) before and after each step of its graph. `L` is what
/// keeps the name from others who share the stores, such as a locked file, and `()` if there are
/// none. Dropping the table drops them all.
#[derive(Debug)]
pub struct Claims<L> {
    /// By plugin and name.
    held: BTreeMap<(String, String), Held<L>>,
}

#[derive(Debug)]
struct Held<L> {
    node: NodeId,
    /// The instance that claimed the name last. A node that was built anew has another one until
    /// it claims the name again.
    by: Instance,
    #[expect(dead_code, reason = "kept to be dropped with the claim")]
    lock: L,
}

impl<L> Default for Claims<L> {
    fn default() -> Self {
        Self {
            held: BTreeMap::new(),
        }
    }
}

impl<L> Claims<L> {
    /// Frees the names whose nodes are gone, and answers the claims made since the last call.
    ///
    /// `nodes` are the nodes in the graph now, each with the link of the instance it runs. Leave
    /// out those that an edit built and the graph refused. Their claims get no answer, so such an
    /// edit takes no name.
    ///
    /// A name stays with its node when the node is built anew, if the new instance claims it again
    /// by the end of its first Update. The claims are answered in the order of `nodes`, and each
    /// node's in the order it made them. A name that no node here holds goes to the one whose claim
    /// is first, once `lock` gives a lock for the plugin and the name. `lock` returns `None` if
    /// someone else who shares the stores holds it, and an error if it can't tell, which fails the
    /// claim.
    ///
    /// The next holder must find everything the last one wrote. An app whose
    /// [`StorageBackend`](crate::StorageBackend) finishes a set later than it starts drops an `L`
    /// only once the plugin's writes are done. Where others write the stores too, `lock` reads
    /// again what the app keeps of the plugin's store.
    pub fn settle<'a>(
        &mut self,
        nodes: impl IntoIterator<Item = (NodeId, &'a NodeLink)>,
        mut lock: impl FnMut(&str, &str) -> Result<Option<L>, HostError>,
    ) {
        let mut running = BTreeMap::new();
        let mut waiting = Vec::new();
        for (node, link) in nodes {
            let queue = link.claims();
            let by = &queue.instance;
            for claim in queue.take() {
                let key = (claim.plugin, claim.name);
                if let Some(held) = self.held.get_mut(&key).filter(|held| held.node == node) {
                    held.by = by.clone();
                }
                waiting.push((node, by.clone(), key, claim.done));
            }
            running.insert(node, (by.clone(), link.has_updated()));
        }
        self.held.retain(|_, held| {
            running
                .get(&held.node)
                .is_some_and(|(by, has_updated)| held.by == *by || !has_updated)
        });
        for (node, by, key, done) in waiting {
            done.finish(self.claim(node, by, key, &mut lock));
        }
    }

    /// Whether `node`'s instance `by` holds the name `key` now, taking it if it is free.
    fn claim(
        &mut self,
        node: NodeId,
        by: Instance,
        key: (String, String),
        lock: &mut impl FnMut(&str, &str) -> Result<Option<L>, HostError>,
    ) -> Result<bool, HostError> {
        if let Some(held) = self.held.get(&key) {
            return Ok(held.node == node);
        }
        let (plugin, name) = &key;
        let names = self.held.keys().filter(|(owner, _)| owner == plugin);
        if names.count() >= MAX_CLAIMS {
            return Err(HostError {
                kind: ErrorKind::TooLarge,
                message: alloc::format!("the plugin's nodes hold {MAX_CLAIMS} names already"),
            });
        }
        let Some(lock) = lock(plugin, name)? else {
            return Ok(false);
        };
        self.held.insert(key, Held { node, by, lock });
        Ok(true)
    }

    /// The same names held by the same nodes, each with the lock that `lock` gives for its plugin
    /// and its name, for stores that were copied. This table keeps its own locks.
    pub fn with_locks<M>(&self, mut lock: impl FnMut(&str, &str) -> M) -> Claims<M> {
        let held = self.held.iter().map(|(key, held)| {
            let (plugin, name) = key;
            let copy = Held {
                node: held.node,
                by: held.by.clone(),
                lock: lock(plugin, name),
            };
            (key.clone(), copy)
        });
        Claims {
            held: held.collect(),
        }
    }

    /// The node that holds `name` in `plugin`'s store, or `None` if none in this table does.
    #[must_use]
    pub fn holder(&self, plugin: &str, name: &str) -> Option<NodeId> {
        let key = (plugin.into(), name.into());
        self.held.get(&key).map(|held| held.node)
    }
}

/// Why a node may not claim `name`, if it may not.
pub(crate) fn check_name(name: &str) -> Result<(), HostError> {
    if name.is_empty() {
        return Err(HostError {
            kind: ErrorKind::Malformed,
            message: "a claimed name can't be empty".into(),
        });
    }
    if name.len() > MAX_CLAIM_BYTES {
        return Err(HostError {
            kind: ErrorKind::TooLarge,
            message: alloc::format!(
                "the claimed name is {} bytes, past the limit of {MAX_CLAIM_BYTES}",
                name.len()
            ),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests;
