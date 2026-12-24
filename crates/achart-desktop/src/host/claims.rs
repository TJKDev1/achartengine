//! The names that nodes claim in their plugins' stores (ADR 0021).

use super::Host;

impl Host {
    /// Frees the names whose nodes are gone and answers the claims the others made. Before a
    /// step it sees the edits made since the last one, so a node finds the answer to a claim in
    /// its Init in the first update. After a step it sees which nodes claimed their names again in
    /// their first update.
    pub(super) fn settle_claims(&mut self) {
        let nodes = self.links.iter().filter(|(_, linked)| linked.is_alive());
        let nodes = nodes.map(|(&node, linked)| (node, &linked.link));
        self.storage.borrow_mut().settle_claims(nodes);
    }
}
