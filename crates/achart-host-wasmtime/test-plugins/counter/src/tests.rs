use achart_host_wasmtime::testing::{NodeLink, TestHost, plugin_node_in};
use achart_sdk::Settings;
use achart_sdk::core::{ColumnValues, Graph, NodeDescription, NodeId, Timestamp};

const FUEL: u64 = 10_000_000;

/// A graph running the counter plugin in `host`, woken as an app wakes it.
struct Run {
    graph: Graph,
    node: NodeId,
    link: NodeLink,
    now: i64,
}

impl Run {
    fn new(host: &TestHost) -> Self {
        let wasm = achart_host_wasmtime::build_plugin!().unwrap();
        let settings = Settings::new().encode().unwrap();
        let (node, link) = plugin_node_in(host, &wasm, &settings, FUEL).unwrap();
        assert!(node.journaled(), "a plugin with storage is journaled");
        let mut graph = Graph::with_seed(1);
        let description = NodeDescription {
            kind: "test.counter".into(),
            settings,
        };
        let node = graph.add_node(node, description);
        Self {
            graph,
            node,
            link,
            now: 0,
        }
    }

    /// Wakes the node, as a timer in the app would, then runs a step and returns the count the
    /// node outputs.
    fn tick(&mut self) -> Option<i64> {
        self.graph.wake(self.node);
        self.step()
    }

    /// Runs a step, then wakes the node if results wait for it, as an app does, and returns the
    /// count the node outputs.
    fn step(&mut self) -> Option<i64> {
        self.graph.step(Timestamp(self.now)).unwrap();
        self.now += 1;
        if self.link.has_results() {
            self.graph.wake(self.node);
        }
        self.count()
    }

    /// The last count the node output.
    fn count(&self) -> Option<i64> {
        let output = self.graph.output(self.node.output(0))?;
        let ColumnValues::I64(counts) = &output.column("count")?.values else {
            panic!("the count is an i64 column");
        };
        counts.last().copied()
    }
}

#[test]
fn the_count_is_stored_and_read_back() {
    let host = TestHost::default();
    let mut first = Run::new(&host);
    // The memory store answers the read during Init, so its result comes with the first
    // update.
    let counts: Vec<_> = (0..3).map(|_| first.tick()).collect();
    assert_eq!(
        counts,
        [Some(1), Some(2), Some(3)],
        "the first run counts up"
    );
    assert_eq!(
        host.storage.borrow().get("test.counter", "count"),
        Some(&3_i64.to_le_bytes()[..]),
        "the last count is in the plugin's store"
    );
    let mut second = Run::new(&host);
    assert_eq!(
        second.tick(),
        Some(4),
        "a second run reads the stored count"
    );
}

#[test]
fn a_write_whose_token_was_dropped_doesnt_wake_the_node() {
    let host = TestHost::default();
    let mut run = Run::new(&host);
    assert_eq!(run.step(), Some(1), "a new node updates without a wake");
    assert!(
        !run.link.has_results(),
        "the plugin forgot the write, so its result doesn't wait"
    );
    assert_eq!(run.step(), Some(1), "nothing woke it");
    assert_eq!(
        host.storage.borrow().get("test.counter", "count"),
        Some(&1_i64.to_le_bytes()[..]),
        "though the write ran"
    );
}
