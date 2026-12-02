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

    /// Runs a step, then wakes the node if results wait for it, as an app does, and returns
    /// the count the node outputs.
    fn step(&mut self) -> Option<i64> {
        self.step_without_waking();
        if self.link.has_results() {
            self.graph.wake(self.node);
        }
        self.count()
    }

    fn step_without_waking(&mut self) {
        self.graph.step(Timestamp(self.now)).unwrap();
        self.now += 1;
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
    // update. Each update's write then wakes the node for the next.
    let counts: Vec<_> = (0..3).map(|_| first.step()).collect();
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
        second.step(),
        Some(4),
        "a second run reads the stored count"
    );
}

#[test]
fn a_node_updates_for_its_results_only_when_woken() {
    let host = TestHost::default();
    let mut run = Run::new(&host);
    run.step_without_waking();
    assert_eq!(run.count(), Some(1), "a new node updates without a wake");
    assert!(run.link.has_results(), "the write's result waits");
    run.step_without_waking();
    assert_eq!(run.count(), Some(1), "nothing woke it");
    run.graph.wake(run.node);
    run.step_without_waking();
    assert_eq!(
        run.count(),
        Some(2),
        "woken, it takes the result and counts"
    );
}
