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
/// [`ErrorKind::TooLarge`], so one plugin can't take every name of [`MAX_CLAIMS`].
pub const MAX_CLAIMS_PER_PLUGIN: usize = 16;

/// The most names the nodes of all plugins may hold at once. A claim past it gets
/// [`ErrorKind::TooLarge`]. An app may keep a file open for each name, and macOS lets an app that
/// was started from the Finder open 256 files in all.
pub const MAX_CLAIMS: usize = 64;

/// A claim a node made that the app hasn't answered yet.
#[derive(Debug)]
pub(crate) struct WaitingClaim {
    pub(crate) plugin: String,
    pub(crate) name: String,
    /// How many times the instance had failed when it made the claim.
    pub(crate) failures: u64,
    pub(crate) done: Completion<bool>,
}

/// The claims one instance of a plugin made and waits for. Its clones share them.
#[derive(Clone, Debug, Default)]
pub(crate) struct ClaimQueue {
    waiting: Rc<RefCell<Vec<WaitingClaim>>>,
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
    pub(crate) fn push(&self, claim: WaitingClaim) {
        self.waiting.borrow_mut().push(claim);
    }

    /// Removes and returns the claims whose answers the node still wants.
    fn take(&self) -> Vec<WaitingClaim> {
        let mut waiting = self.waiting.take();
        waiting.retain(|claim| claim.done.is_wanted());
        waiting
    }
}

/// Why [`Claims::settle`] asks for the lock on a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockReason {
    /// A node claimed the name, and no node here holds it.
    Claimed,
    /// A node holds the name since the stores were copied, and [`Claims::with_locks`] got no lock.
    Missing,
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
    /// How many times [`settle`](Self::settle) found a name without a lock.
    unlocked: u32,
}

#[derive(Debug)]
struct Held<L> {
    node: NodeId,
    /// The instance that claimed the name last. A node that was built anew has another one until
    /// it claims the name again.
    instance: Instance,
    /// `None` only in a table that [`Claims::with_locks`] made.
    lock: Option<L>,
}

impl<L> Default for Claims<L> {
    fn default() -> Self {
        Self {
            held: BTreeMap::new(),
            unlocked: 0,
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
    /// is first, once `take_lock` gives a lock for the plugin and the name. `take_lock` returns
    /// `None` if someone else who shares the stores holds it, and an error if it can't tell, which
    /// fails the claim. The [`LockReason`] says whether a node holds the name already.
    ///
    /// A node that failed keeps the names it held. The claims it made in the update that failed
    /// fail too, so it takes no name. If it updates well again, its next claims count as before.
    ///
    /// The next holder must find everything the last one wrote. An app whose
    /// [`StorageBackend`](crate::StorageBackend) finishes a set later than it starts drops an `L`
    /// only once the plugin's writes are done. Where others write the stores too, `take_lock` reads
    /// again what the app keeps of the plugin's store.
    pub fn settle<'a>(
        &mut self,
        nodes: impl IntoIterator<Item = (NodeId, &'a NodeLink)>,
        mut take_lock: impl FnMut(&str, &str, LockReason) -> Result<Option<L>, HostError>,
    ) {
        // Three passes over every node, in this order. First each node renews the names it claims
        // again. Then those it didn't renew are free, so the last pass can give them to any claim,
        // also to one of a node that comes earlier.
        let mut running = BTreeMap::new();
        let mut waiting = Vec::new();
        for (node, link) in nodes {
            let queue = link.claims();
            let instance = &queue.instance;
            let failures = link.inbox().failures();
            for claim in queue.take() {
                let key = (claim.plugin, claim.name);
                if let Some(held) = self.held.get_mut(&key).filter(|held| held.node == node) {
                    held.instance = instance.clone();
                }
                if failures > claim.failures {
                    claim.done.finish(Err(HostError {
                        kind: ErrorKind::Failed,
                        message: "the node failed".into(),
                    }));
                } else {
                    waiting.push((node, instance.clone(), key, claim.done));
                }
            }
            // Until its first Update ends well, a new instance may still claim what the node held.
            let may_renew = !link.has_updated_well();
            running.insert(node, (instance.clone(), may_renew));
        }
        self.held.retain(|_, held| {
            running
                .get(&held.node)
                .is_some_and(|(instance, may_renew)| held.instance == *instance || *may_renew)
        });
        self.take_missing_locks(&mut take_lock);
        for (node, instance, key, done) in waiting {
            done.finish(self.claim(node, instance, key, &mut take_lock));
        }
    }

    /// Tries again for the locks that [`with_locks`](Self::with_locks) didn't get, in the 1st, 2nd,
    /// 4th, 8th call that finds one missing and so on: where nothing can be locked, a try in each
    /// step would only slow the app down. A name that someone else holds by now is no longer the
    /// node's, so its next claim gets `false`.
    fn take_missing_locks(
        &mut self,
        take_lock: &mut impl FnMut(&str, &str, LockReason) -> Result<Option<L>, HostError>,
    ) {
        if self.held.values().all(|held| held.lock.is_some()) {
            return;
        }
        self.unlocked = self.unlocked.saturating_add(1);
        if !self.unlocked.is_power_of_two() {
            return;
        }
        self.held.retain(|(plugin, name), held| {
            if held.lock.is_some() {
                return true;
            }
            match take_lock(plugin, name, LockReason::Missing) {
                Ok(lock) => {
                    held.lock = lock;
                    held.lock.is_some()
                }
                Err(_no_lock_yet) => true,
            }
        });
    }

    /// Whether `node`, which runs `instance`, holds the name `key` now, taking it if it is free.
    fn claim(
        &mut self,
        node: NodeId,
        instance: Instance,
        key: (String, String),
        take_lock: &mut impl FnMut(&str, &str, LockReason) -> Result<Option<L>, HostError>,
    ) -> Result<bool, HostError> {
        if let Some(held) = self.held.get(&key) {
            return Ok(held.node == node);
        }
        let (plugin, name) = &key;
        let too_many = |message| {
            Err(HostError {
                kind: ErrorKind::TooLarge,
                message,
            })
        };
        let of_plugin = self.held.keys().filter(|(owner, _)| owner == plugin);
        if of_plugin.count() >= MAX_CLAIMS_PER_PLUGIN {
            return too_many(alloc::format!(
                "the plugin's nodes hold {MAX_CLAIMS_PER_PLUGIN} names already"
            ));
        }
        if self.held.len() >= MAX_CLAIMS {
            return too_many(alloc::format!(
                "the nodes of all plugins hold {MAX_CLAIMS} names already"
            ));
        }
        let Some(lock) = take_lock(plugin, name, LockReason::Claimed)? else {
            return Ok(false);
        };
        let held = Held {
            node,
            instance,
            lock: Some(lock),
        };
        self.held.insert(key, held);
        Ok(true)
    }

    /// The same names held by the same nodes, each with the lock that `take_lock` gives for its
    /// plugin and its name, for stores that were copied. This table keeps its own locks.
    ///
    /// A node goes on holding a name for which `take_lock` returns `None`, since it was told that
    /// it does. [`settle`](Self::settle) tries for the lock again from time to time.
    pub fn with_locks<M>(&self, mut take_lock: impl FnMut(&str, &str) -> Option<M>) -> Claims<M> {
        let held = self.held.iter().map(|(key, held)| {
            let (plugin, name) = key;
            let copy = Held {
                node: held.node,
                instance: held.instance.clone(),
                lock: take_lock(plugin, name),
            };
            (key.clone(), copy)
        });
        Claims {
            held: held.collect(),
            unlocked: 0,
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
