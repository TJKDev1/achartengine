//! Each node's usage in its last 1,000 updates, kept while the developer channel is open, so
//! `usage.read` can page through them (ADR 0074). The meter alone keeps only the latest.

use std::collections::{BTreeMap, VecDeque};

use achart_core::NodeId;
use achart_host::{Meter, Usage};

/// How many updates of each node the history keeps. A `Usage` is 40 bytes, so a node takes
/// 40 KB, and a graph of 200 nodes 8 MB, 4% of ADR 0070's 200 MB for the desktop host.
pub(crate) const USAGE_STEPS: usize = 1000;

/// The kept usage of every node the host meters.
#[derive(Debug, Default)]
pub(super) struct UsageHistory {
    nodes: BTreeMap<NodeId, NodeUsage>,
}

/// One node's kept usage, each numbered from 1 in the order the node updated.
#[derive(Debug)]
pub(super) struct NodeUsage {
    /// The meter's count of updates when the history last read it. A node built again has a
    /// new meter that counts from 0, so any change means a new update.
    seen_updates: u64,
    entries: VecDeque<(u64, Usage)>,
    /// The number the next entry gets.
    next: u64,
}

/// A node's entries after a number, from [`UsageHistory::after`].
pub(super) struct UsagePage<'a> {
    pub(super) entries: Vec<&'a (u64, Usage)>,
    /// How many entries after the number went before they were read.
    pub(super) dropped: u64,
}

impl UsageHistory {
    /// Adds what each of `meters` recorded since the last call, and forgets the nodes that
    /// aren't among them.
    pub(super) fn record<'a>(&mut self, meters: impl Iterator<Item = (NodeId, &'a Meter)>) {
        let mut kept = BTreeMap::new();
        for (node, meter) in meters {
            let mut usage = self.nodes.remove(&node).unwrap_or_default();
            let updates = meter.updates();
            if updates != usage.seen_updates {
                usage.seen_updates = updates;
                if let Some(latest) = meter.latest() {
                    usage.push(latest);
                }
            }
            kept.insert(node, usage);
        }
        self.nodes = kept;
    }

    /// The nodes with kept usage, in order of id, each with its newest entry.
    pub(super) fn newest(&self) -> impl Iterator<Item = (NodeId, Option<&(u64, Usage)>)> {
        self.nodes
            .iter()
            .map(|(&node, usage)| (node, usage.entries.back()))
    }

    /// At most `limit` of `node`'s entries numbered above `after`, oldest first, or `None` if
    /// the host meters no such node.
    pub(super) fn after(&self, node: NodeId, after: u64, limit: usize) -> Option<UsagePage<'_>> {
        let usage = self.nodes.get(&node)?;
        let oldest = usage
            .entries
            .front()
            .map_or(usage.next, |&(number, _)| number);
        Some(UsagePage {
            entries: usage
                .entries
                .iter()
                .filter(|(number, _)| *number > after)
                .take(limit)
                .collect(),
            dropped: oldest.saturating_sub(after.saturating_add(1)),
        })
    }
}

impl Default for NodeUsage {
    fn default() -> Self {
        Self {
            seen_updates: 0,
            entries: VecDeque::new(),
            next: 1,
        }
    }
}

impl NodeUsage {
    fn push(&mut self, usage: Usage) {
        if self.entries.len() == USAGE_STEPS {
            self.entries.pop_front();
        }
        self.entries.push_back((self.next, usage));
        self.next += 1;
    }
}

#[cfg(test)]
mod tests {
    use achart_core::Timestamp;

    use super::*;

    fn usage(now: i64) -> Usage {
        Usage {
            now: Timestamp(now),
            fuel: Some(10),
            ticks: None,
        }
    }

    #[test]
    fn it_numbers_each_update_and_keeps_the_newest_thousand() {
        let mut node = NodeUsage::default();
        for now in 0..1005 {
            node.push(usage(now));
        }
        let mut history = UsageHistory::default();
        history.nodes.insert(NodeId::from_index(2), node);
        let page = history.after(NodeId::from_index(2), 3, 2).unwrap();
        let numbers: Vec<u64> = page.entries.iter().map(|&&(number, _)| number).collect();
        assert_eq!(numbers, [6, 7], "the oldest kept is 6, and the limit is 2");
        assert_eq!(page.dropped, 2, "4 and 5 went before they were read");
        let all = history.after(NodeId::from_index(2), 0, usize::MAX).unwrap();
        assert_eq!(all.entries.len(), USAGE_STEPS, "1,000 kept");
        assert!(
            history.after(NodeId::from_index(9), 0, 10).is_none(),
            "an unknown node"
        );
    }

    #[test]
    fn it_records_an_update_once_and_forgets_removed_nodes() {
        let meter = Meter::new();
        let node = NodeId::from_index(1);
        let mut history = UsageHistory::default();
        history.record([(node, &meter)].into_iter());
        assert_eq!(
            history.after(node, 0, 10).unwrap().entries.len(),
            0,
            "no update yet"
        );
        history.record(std::iter::empty());
        assert!(history.after(node, 0, 10).is_none(), "forgotten");
        assert_eq!(history.newest().count(), 0, "no node left");
    }
}
