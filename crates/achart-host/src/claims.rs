//! The names that nodes claim in their plugins' stores (ADR 0021).

use achart_abi::{ErrorKind, HostError};
use achart_core::NodeId;
use alloc::collections::BTreeMap;
use alloc::collections::btree_map::Entry;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use crate::{Completion, NodeLink};

/// The longest name a node may claim, in bytes. A longer one gets [`ErrorKind::TooLarge`], so an
/// app can put a name in hex into the name of a lock file.
pub const MAX_CLAIM_BYTES: usize = 64;

/// A claim a node made that the app hasn't answered yet.
#[derive(Debug)]
pub(crate) struct Waiting {
    pub(crate) plugin: String,
    pub(crate) name: String,
    pub(crate) done: Completion<bool>,
}

/// The claims one instance of a plugin made and waits for. Its clones share them, so it also tells
/// the instance from the one it took the place of.
#[derive(Clone, Debug, Default)]
pub(crate) struct ClaimQueue(Rc<RefCell<Vec<Waiting>>>);

impl ClaimQueue {
    pub(crate) fn push(&self, claim: Waiting) {
        self.0.borrow_mut().push(claim);
    }

    /// Removes and returns the claims whose answers the node still wants.
    fn take(&self) -> Vec<Waiting> {
        let mut waiting = self.0.take();
        waiting.retain(|claim| claim.done.is_wanted());
        waiting
    }

    fn is_of_same_instance(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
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
    by: ClaimQueue,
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
    pub fn settle<'a>(
        &mut self,
        nodes: impl IntoIterator<Item = (NodeId, &'a NodeLink)>,
        mut lock: impl FnMut(&str, &str) -> Result<Option<L>, HostError>,
    ) {
        let mut running = BTreeMap::new();
        let mut waiting = Vec::new();
        for (node, link) in nodes {
            let queue = link.claims();
            for claim in queue.take() {
                let key = (claim.plugin, claim.name);
                if let Some(held) = self.held.get_mut(&key).filter(|held| held.node == node) {
                    held.by = queue.clone();
                }
                waiting.push((node, queue.clone(), key, claim.done));
            }
            running.insert(node, (queue.clone(), link.has_updated()));
        }
        self.held.retain(|_, held| {
            running.get(&held.node).is_some_and(|(queue, has_updated)| {
                held.by.is_of_same_instance(queue) || !has_updated
            })
        });
        for (node, by, key, done) in waiting {
            done.finish(match self.held.entry(key) {
                Entry::Occupied(held) => Ok(held.get().node == node),
                Entry::Vacant(free) => {
                    let (plugin, name) = free.key();
                    lock(plugin, name).map(|lock| {
                        lock.map(|lock| free.insert(Held { node, by, lock }))
                            .is_some()
                    })
                }
            });
        }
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
