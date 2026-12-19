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
    /// The highest number any entry got. A node the history starts keeping numbers from above
    /// it, so a cursor from a node that was removed never reads as one of the new node's.
    issued: u64,
}

/// One node's kept usage, numbered in the order the node updated: consecutive from `first`,
/// through every rebuild of the node.
#[derive(Debug)]
pub(super) struct NodeUsage {
    /// The meter the history last read. A node built again, in a restart, a replace or a
    /// reload, has a new meter.
    meter: Meter,
    /// That meter's count of updates when the history last read it.
    seen_updates: u64,
    entries: VecDeque<(u64, Usage)>,
    /// The number of the node's first entry.
    first: u64,
    /// The number the next entry gets.
    next: u64,
}

/// A node's entries after a number, from [`UsageHistory::after`].
pub(super) struct UsagePage<'a> {
    pub(super) entries: Vec<&'a (u64, Usage)>,
    /// How many entries after the number went before they were read.
    pub(super) dropped: u64,
    /// Whether the number wasn't one of this node's, such as one from before the channel
    /// closed and opened again, so the page starts from the oldest kept entry instead.
    pub(super) reset: bool,
    /// The number the page reads after: the one asked for, or where a reset starts.
    pub(super) from: u64,
}

impl UsageHistory {
    /// Adds what each of `meters` recorded since the last call, and forgets the nodes that
    /// aren't among them.
    pub(super) fn record<'a>(&mut self, meters: impl Iterator<Item = (NodeId, &'a Meter)>) {
        let mut kept = BTreeMap::new();
        for (node, meter) in meters {
            let mut usage = self
                .nodes
                .remove(&node)
                .unwrap_or_else(|| NodeUsage::new(meter, self.issued + 1));
            usage.read(meter);
            self.issued = self.issued.max(usage.next - 1);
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
    /// the host meters no such node. A number that isn't one of the node's starts the page at
    /// the oldest kept entry, and says so.
    pub(super) fn after(&self, node: NodeId, after: u64, limit: usize) -> Option<UsagePage<'_>> {
        let usage = self.nodes.get(&node)?;
        let start = usage.first - 1;
        let reset = after >= usage.next || (after != 0 && after < start);
        let after = if reset { start } else { after.max(start) };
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
            reset,
            from: after,
        })
    }
}

impl NodeUsage {
    fn new(meter: &Meter, first: u64) -> Self {
        Self {
            meter: meter.clone(),
            seen_updates: 0,
            entries: VecDeque::new(),
            first,
            next: first,
        }
    }

    /// Adds the meter's latest usage if the node updated since the last read. A new meter
    /// counts from 0, so its count is compared with 0, not with the old meter's.
    fn read(&mut self, meter: &Meter) {
        if !self.meter.shares_with(meter) {
            self.meter = meter.clone();
            self.seen_updates = 0;
        }
        let updates = meter.updates();
        if updates == self.seen_updates {
            return;
        }
        self.seen_updates = updates;
        if let Some(latest) = meter.latest() {
            self.push(latest);
        }
    }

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
        let mut node = NodeUsage::new(&Meter::new(), 1);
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

    #[test]
    fn a_new_node_numbers_from_just_after_the_last_number_given() {
        let meter = Meter::new();
        let mut first = NodeUsage::new(&meter, 1);
        for now in 0..3 {
            first.push(Usage {
                now: Timestamp(now),
                fuel: None,
                ticks: None,
            });
        }
        let mut history = UsageHistory::default();
        history.nodes.insert(NodeId::from_index(0), first);
        let other = Meter::new();
        history.record(
            [
                (NodeId::from_index(0), &meter),
                (NodeId::from_index(1), &other),
            ]
            .into_iter(),
        );
        assert_eq!(
            history
                .nodes
                .get(&NodeId::from_index(1))
                .map(|usage| usage.first),
            Some(4),
            "entries 1 to 3 went to the first node"
        );
    }

    fn filled(first: u64, count: i64) -> NodeUsage {
        let mut node = NodeUsage::new(&Meter::new(), first);
        for now in 0..count {
            node.push(Usage {
                now: Timestamp(now),
                fuel: None,
                ticks: None,
            });
        }
        node
    }

    #[test]
    fn a_number_that_isnt_the_nodes_starts_again_from_the_oldest() {
        let mut history = UsageHistory::default();
        let node = NodeId::from_index(0);
        // Entries 11 to 13: the node came after another whose entries had 1 to 10.
        history.nodes.insert(node, filled(11, 3));
        let cases = [
            (0, false, vec![11, 12, 13], "from the start"),
            (10, false, vec![11, 12, 13], "just before its first"),
            (12, false, vec![13], "a cursor of its own"),
            (13, false, vec![], "the newest"),
            (14, true, vec![11, 12, 13], "past the newest"),
            (5, true, vec![11, 12, 13], "another node's"),
        ];
        for (after, reset, numbers, case) in cases {
            let page = history.after(node, after, 10).unwrap();
            let read: Vec<u64> = page.entries.iter().map(|&&(number, _)| number).collect();
            assert_eq!(read, numbers, "{case}");
            assert_eq!(page.reset, reset, "reset for {case}");
            assert_eq!(page.dropped, 0, "nothing dropped for {case}");
        }
    }
}
