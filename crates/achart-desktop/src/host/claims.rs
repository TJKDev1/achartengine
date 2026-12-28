//! The names that nodes claim in their plugins' stores (ADR 0021).

use std::cell::RefCell;
use std::rc::Rc;

use achart_abi::LogLevel;

use super::Host;
use crate::storage::FileStorage;

impl Host {
    /// What the plugins' stores need before each step: the claims are settled, the writes of the
    /// step get their time to wait for other processes, and what went wrong since the last step
    /// goes to the logs.
    pub(super) fn start_storage_step(&mut self) {
        self.settle_claims();
        let mut notes = self.storage.borrow_mut().start_step();
        notes.append(&mut self.catalog_storage.borrow_mut().start_step());
        for dev in self.whose.all_stores() {
            notes.append(&mut dev.nodes.borrow_mut().start_step());
            notes.append(&mut dev.catalogs.borrow_mut().start_step());
        }
        for (plugin, note) in notes {
            self.logs.written_by(&plugin).write(LogLevel::Warn, &note);
        }
    }

    /// Frees the names whose nodes are gone and answers the claims the others made. Before a
    /// step it sees the edits made since the last one, so a node finds the answer to a claim in
    /// its Init in the first update. After a step it sees which nodes claimed their names again in
    /// their first update.
    pub(super) fn settle_claims(&mut self) {
        // Each store answers its own nodes.
        let nodes_in = |store: Option<&Rc<RefCell<FileStorage>>>| {
            let store = store.map(Rc::as_ptr);
            let nodes = self.links.iter();
            nodes
                .filter(move |(_, linked)| {
                    linked.is_alive() && linked.dev_store.as_ref().map(Rc::as_ptr) == store
                })
                .map(|(&node, linked)| (node, &linked.link))
        };
        self.storage.borrow_mut().settle_claims(nodes_in(None));
        for dev in self.whose.all_stores() {
            let nodes = nodes_in(Some(&dev.nodes));
            dev.nodes.borrow_mut().settle_claims(nodes);
        }
    }
}
