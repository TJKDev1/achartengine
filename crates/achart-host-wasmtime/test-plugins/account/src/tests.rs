use achart_host_wasmtime::testing::{MemoryStorage, NodeLink, TestHost, plugin_node_in};
use achart_sdk::core::{
    ColumnSpec, ColumnType, ColumnValues, Graph, NodeDescription, NodeId, Schema, Timestamp,
};
use achart_sdk::{Settings, SettingsCodec};

/// Nodes of the plugin in `host`, stepped as an app steps them.
struct App {
    host: TestHost,
    graph: Graph,
    nodes: Vec<(NodeId, NodeLink)>,
    now: i64,
}

impl App {
    /// An app in which each of `names` is the account of a node.
    fn new(names: &[&str]) -> Self {
        let mut app = Self {
            host: TestHost::default(),
            graph: Graph::with_seed(1),
            nodes: Vec::new(),
            now: 0,
        };
        for name in names {
            app.add(&Settings::new().with("name", *name));
        }
        app
    }

    fn add(&mut self, settings: &Settings) {
        let wasm = achart_host_wasmtime::build_plugin!().unwrap();
        let settings = settings.encode().unwrap();
        let (node, link) = plugin_node_in(&self.host, &wasm, &settings, 10_000_000).unwrap();
        let columns = vec![
            ColumnSpec::new("holds", ColumnType::Bool),
            ColumnSpec::new("balance", ColumnType::I64),
        ];
        let expected = Schema {
            columns,
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        };
        assert_eq!(node.outputs(), [expected]);
        let description = NodeDescription {
            kind: "test.account".into(),
            settings,
            settings_version: 1,
        };
        let node = self.graph.add_node(node, description);
        self.nodes.push((node, link));
    }

    /// Updates every node, and returns whether each holds its name, and its balance.
    fn step(&mut self) -> Vec<(bool, i64)> {
        self.settle();
        for (node, _) in &self.nodes {
            self.graph.wake(*node);
        }
        self.graph.step(Timestamp(self.now)).unwrap();
        self.now += 1;
        self.settle();
        self.nodes.iter().map(|(node, _)| self.row(*node)).collect()
    }

    fn settle(&self) {
        let nodes = self.nodes.iter().map(|(node, link)| (*node, link));
        self.host.settle_claims(nodes);
    }

    fn row(&self, node: NodeId) -> (bool, i64) {
        let output = self.graph.output(node.output(0)).unwrap();
        let ColumnValues::Bool(holds) = &output.column("holds").unwrap().values else {
            panic!("holds is a bool column");
        };
        let ColumnValues::I64(balances) = &output.column("balance").unwrap().values else {
            panic!("balance is an i64 column");
        };
        (holds[0], balances[0])
    }
}

#[test]
fn a_node_opens_its_account_once_it_holds_the_name() {
    let mut app = App::new(&["a", "b"]);
    // The answer to the claim comes with the first update, and the balance with the second.
    assert_eq!(app.step(), [(true, 0), (true, 0)]);
    assert_eq!(app.step(), [(true, 1), (true, 1)]);
    assert_eq!(app.step(), [(true, 2), (true, 2)]);
}

#[test]
fn the_second_node_of_an_account_opens_it_after_the_first_is_gone() {
    let mut app = App::new(&["a", "a"]);
    app.step();
    assert_eq!(app.step(), [(true, 1), (false, 0)]);
    assert_eq!(app.step(), [(true, 2), (false, 0)]);
    let (first, _) = app.nodes.remove(0);
    assert!(app.graph.remove(first));
    // It claims the name in one update, and has the answer and then the balance in the next two.
    let steps: Vec<_> = (0..4).flat_map(|_| app.step()).collect();
    assert_eq!(steps, [(false, 0), (true, 0), (true, 3), (true, 4)]);
}

#[test]
fn a_node_fails_in_the_update_its_settings_name() {
    let mut app = App::new(&[]);
    app.add(&Settings::new().with("fails_at", 3));
    app.step();
    assert_eq!(app.step(), [(true, 1)]);
    app.graph.wake(app.nodes[0].0);
    let failed = app.graph.step(Timestamp(app.now)).unwrap_err();
    assert!(failed[0].to_string().contains("the update that fails"));
}

#[test]
fn an_account_another_process_holds_stays_closed() {
    let mut app = App::new(&["a"]);
    let theirs = ("test.account".to_owned(), "a".to_owned());
    app.host
        .claimed_elsewhere
        .borrow_mut()
        .insert(theirs.clone());
    assert_eq!(app.step(), [(false, 0)]);
    assert_eq!(app.step(), [(false, 0)]);
    app.host.claimed_elsewhere.borrow_mut().remove(&theirs);
    let steps: Vec<_> = (0..4).flat_map(|_| app.step()).collect();
    assert_eq!(steps[2..], [(true, 0), (true, 1)]);
}

#[test]
fn a_balance_that_wasnt_stored_is_written_again() {
    let mut app = App::new(&["a"]);
    app.step();
    assert_eq!(app.step(), [(true, 1)]);
    // A store that takes no balance, until the old one is back.
    let old = app.host.storage.replace(MemoryStorage::new(4));
    assert_eq!(app.step(), [(true, 2)], "its write fails");
    assert_eq!(app.step(), [(true, 2)], "and again");
    app.host.storage.replace(old);
    assert_eq!(app.step(), [(true, 2)]);
    let two = 2_i64.to_le_bytes();
    let stored = app
        .host
        .storage
        .borrow()
        .get("test.account", "a")
        .map(<[u8]>::to_vec);
    assert_eq!(stored, Some(two.to_vec()));
    assert_eq!(app.step(), [(true, 3)]);
}
