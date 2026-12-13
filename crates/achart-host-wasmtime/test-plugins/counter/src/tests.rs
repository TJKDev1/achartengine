use achart_host_wasmtime::testing::{NodeLink, TestHost, plugin_node_in, reload};
use achart_sdk::Settings;
use achart_sdk::SettingsCodec;
use achart_sdk::core::{
    ColumnValues, Graph, Node, NodeDescription, NodeError, NodeFactory, NodeId, Timestamp,
};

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
            settings_version: 1,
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

/// A factory for `test.counter#1` and `test.counter#2`, two versions of the counter's module.
/// Both kinds load the same build here, so only the kind tells them apart. It keeps the link
/// of the node it built last.
struct Modules {
    host: TestHost,
    wasm: Vec<u8>,
    built: usize,
    link: Option<NodeLink>,
}

impl NodeFactory for Modules {
    fn build(
        &mut self,
        _node: NodeId,
        description: &NodeDescription,
    ) -> Result<Box<dyn Node>, NodeError> {
        if !["test.counter#1", "test.counter#2"].contains(&description.kind.as_str()) {
            return Err(NodeError {
                message: format!("no module for {}", description.kind),
            });
        }
        let (node, link) = plugin_node_in(&self.host, &self.wasm, &description.settings, FUEL)?;
        self.built += 1;
        self.link = Some(link);
        Ok(node)
    }
}

#[test]
fn a_reloaded_counter_counts_on_from_its_store() {
    let mut modules = Modules {
        host: TestHost::default(),
        wasm: achart_host_wasmtime::build_plugin!().unwrap(),
        built: 0,
        link: None,
    };
    let settings = Settings::new().encode().unwrap();
    let mut graph = Graph::with_seed(1);
    let description = NodeDescription {
        kind: "test.counter#1".into(),
        settings,
        settings_version: 1,
    };
    let node = graph.add_described(description, &mut modules).unwrap();
    let mut run = Run {
        graph,
        node,
        link: modules.link.clone().unwrap(),
        now: 0,
    };
    let counts: Vec<_> = (0..3).map(|_| run.tick()).collect();
    assert_eq!(counts, [Some(1), Some(2), Some(3)], "before the reload");

    let reloaded = reload(
        &mut run.graph,
        "test.counter#1",
        "test.counter#2",
        &mut modules,
    );
    assert_eq!(reloaded, Ok(vec![node]), "the reload rebuilt the counter");
    assert_eq!(modules.built, 2, "the factory built a second instance");
    assert_eq!(
        run.count(),
        None,
        "the new node has no output until it runs"
    );
    run.link = modules.link.clone().unwrap();
    // A new node updates in the next step without a wake.
    assert_eq!(
        run.step(),
        Some(4),
        "the new instance reads the stored count 3 and adds one"
    );
}

#[test]
fn each_update_records_the_fuel_it_spent() {
    let host = TestHost::default();
    let mut run = Run::new(&host);
    let meter = run.link.meter();
    let mut spent = Vec::new();
    for _ in 0..2 {
        let step = Timestamp(run.now);
        run.tick();
        let usage = meter.take().unwrap();
        assert_eq!(usage.now, step, "the step's time");
        assert_eq!(usage.ticks, None, "the meter has no clock");
        let fuel = usage.fuel.unwrap();
        assert!(
            (1..FUEL).contains(&fuel),
            "an update spends some of its fuel, not {fuel}"
        );
        spent.push(fuel);
    }
    let mut again = Run::new(&TestHost::default());
    again.tick();
    let again_fuel = again.link.meter().take().and_then(|usage| usage.fuel);
    assert_eq!(
        again_fuel,
        spent.first().copied(),
        "the same update spends the same fuel on another run"
    );
}
