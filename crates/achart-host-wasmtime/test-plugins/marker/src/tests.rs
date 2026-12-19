use achart_host_wasmtime::testing::topics::{
    CROSSHAIR, Crosshair, CrosshairAt, SELECTION, Selected, Selection, TopicMessage,
};
use achart_host_wasmtime::testing::{
    ChartPoint, CommandFlags, Invocation, InvokeError, InvokedBy, NodeLink, PluginCommands,
    TestHost, plugin_node_in, read_commands,
};
use achart_sdk::Settings;
use achart_sdk::SettingsCodec;
use achart_sdk::core::{ColumnValues, Graph, Node, NodeDescription, NodeError, NodeId, Timestamp};

const FUEL: u64 = 10_000_000;
const ID: &str = "test.marker";

/// The marker running in a graph, with the app's side of the bus.
struct Run {
    host: TestHost,
    graph: Graph,
    node: NodeId,
    link: NodeLink,
    now: i64,
}

impl Run {
    fn new() -> Self {
        let host = TestHost::default();
        let mut graph = Graph::with_seed(1);
        let (node, link) = build(&host).unwrap();
        assert!(node.journaled(), "a plugin with commands is journaled");
        let [output] = node.outputs().try_into().unwrap();
        assert_eq!(
            output.columns.first().map(|column| column.name.as_str()),
            Some("price"),
            "one output of prices keyed by time"
        );
        let node = graph.add_node(node, description());
        let mut run = Self {
            host,
            graph,
            node,
            link,
            now: 0,
        };
        run.step();
        run
    }

    /// Delivers the bus, wakes the node if anything reached it, and runs a step, as an app
    /// does after the user moves the pointer or runs a command.
    fn step(&mut self) {
        let _unreached = self.host.bus.deliver();
        if self.link.has_results() {
            self.graph.wake(self.node);
        }
        self.graph.step(Timestamp(self.now)).unwrap();
        self.now += 1;
        let _unreached = self.host.bus.deliver();
    }

    fn move_crosshair(&self, at: CrosshairAt) {
        let crosshair = Crosshair {
            source: "window.1".into(),
            group: Some(1),
            at: Some(at),
        };
        self.host
            .bus
            .publish(CROSSHAIR, crosshair.encode().unwrap())
            .unwrap();
    }

    /// The marks the node outputs, as time and price.
    fn marks(&self) -> Vec<(i64, f64)> {
        let Some(output) = self.graph.output(self.node.output(0)) else {
            return Vec::new();
        };
        let (Some(ColumnValues::Timestamp(times)), Some(ColumnValues::F64(prices))) = (
            output.column("time").map(|column| &column.values),
            output.column("price").map(|column| &column.values),
        ) else {
            panic!("the marks are a time and a price column");
        };
        times
            .iter()
            .zip(prices)
            .map(|(time, &price)| (time.0, price))
            .collect()
    }
}

fn build(host: &TestHost) -> Result<(Box<dyn Node>, NodeLink), NodeError> {
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    plugin_node_in(host, &wasm, &Settings::new().encode().unwrap(), FUEL)
}

fn description() -> NodeDescription {
    NodeDescription {
        kind: ID.into(),
        settings: Settings::new().encode().unwrap(),
        settings_version: 1,
    }
}

fn invocation(command: &str, point: Option<(i64, f64)>) -> Invocation {
    Invocation {
        command: command.into(),
        point: point.map(|(time, price)| ChartPoint {
            time: Timestamp(time),
            price,
        }),
        arguments: None,
    }
}

fn invocation_with_arguments(command: &str, arguments: Settings) -> Invocation {
    Invocation {
        command: command.into(),
        point: None,
        arguments: Some(arguments),
    }
}

fn at(time: i64, price: Option<f64>) -> CrosshairAt {
    CrosshairAt {
        time: Timestamp(time),
        price,
    }
}

#[test]
fn the_app_lists_the_markers_commands() {
    let run = Run::new();
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let commands = read_commands(&wasm).unwrap();
    assert_eq!(
        commands.commands.len(),
        4,
        "mark, clear, mark-at and show-marks"
    );
    assert_eq!(commands.keybindings.len(), 2, "two default bindings");
    assert_eq!(commands.menu.len(), 2, "two context-menu entries");
    let mark = commands.command("mark").unwrap();
    assert_eq!(mark.aliases, ["m"], "mark alias");
    assert_eq!(mark.keywords, ["crosshair"], "mark keyword");
    assert_eq!(mark.flags, CommandFlags::NONE, "mark flags");
    assert!(mark.parameters.is_none(), "mark has no parameters");
    let mark_at = commands.command("mark-at").unwrap();
    assert_eq!(mark_at.flags, CommandFlags::SENSITIVE, "mark-at sensitive");
    assert!(commands.is_toggle("show-marks"), "show-marks is a toggle");
    assert_eq!(
        mark_at.parameters.as_ref().unwrap().fields().count(),
        2,
        "mark-at has time and price parameters"
    );
    assert_eq!(
        run.host.bus.commands(),
        [PluginCommands {
            plugin: ID.into(),
            commands,
        }],
        "installed when the node was built, as an app does at load"
    );
}

#[test]
fn the_marker_reports_its_toggle_when_built_and_when_it_runs() {
    let mut run = Run::new();
    let state = |run: &Run| run.host.bus.command_state(ID, "show-marks");
    assert_eq!(
        state(&run),
        Some(true),
        "reported on when the node was built"
    );
    run.host
        .bus
        .invoke(ID, &invocation("show-marks", None), InvokedBy::User)
        .unwrap();
    run.step();
    assert_eq!(state(&run), Some(false), "running it turns it off");
    run.host
        .bus
        .invoke(ID, &invocation("show-marks", None), InvokedBy::User)
        .unwrap();
    run.step();
    assert_eq!(state(&run), Some(true), "and on again");
    assert_eq!(run.marks(), [], "it changes no output");
    assert!(run.graph.remove(run.node), "the node was there");
    drop(run.link);
    assert_eq!(
        run.host.bus.command_state(ID, "show-marks"),
        None,
        "the removed node's report no longer holds"
    );
}

#[test]
fn a_parameterized_command_takes_arguments_or_falls_back_to_defaults() {
    let mut run = Run::new();
    let args = Settings::new().with("time", 25_i64).with("price", 99.5_f64);
    run.host
        .bus
        .invoke(
            ID,
            &invocation_with_arguments("mark-at", args),
            InvokedBy::User,
        )
        .unwrap();
    run.step();
    assert_eq!(run.marks(), [(25, 99.5)], "explicit arguments reach plugin");

    run.host
        .bus
        .invoke(ID, &invocation("mark-at", None), InvokedBy::User)
        .unwrap();
    run.step();
    assert_eq!(
        run.marks(),
        [(0, 0.0), (25, 99.5)],
        "no arguments falls back to parameter defaults"
    );

    assert_eq!(
        run.host.bus.invoke(
            ID,
            &invocation_with_arguments("clear", Settings::new()),
            InvokedBy::User
        ),
        Err(InvokeError::UnexpectedArguments),
        "command without parameters refuses arguments"
    );
    assert!(
        matches!(
            run.host.bus.invoke(
                ID,
                &invocation_with_arguments("mark-at", Settings::new()),
                InvokedBy::User
            ),
            Err(InvokeError::InvalidArguments(_))
        ),
        "missing parameter arguments are refused"
    );
}

#[test]
fn a_command_marks_where_the_crosshair_is_and_selects_it() {
    let mut run = Run::new();
    let selections = run.host.bus.listen(SELECTION);
    run.move_crosshair(at(100, Some(42.5)));
    run.host
        .bus
        .invoke(ID, &invocation("mark", None), InvokedBy::User)
        .unwrap();
    run.step();
    assert_eq!(
        run.marks(),
        [(100, 42.5)],
        "the crosshair, which came first"
    );
    let selected: Vec<Selection> = selections
        .take()
        .into_iter()
        .map(|delivered| Selection::decode(&delivered.message).unwrap())
        .collect();
    assert_eq!(
        selected,
        [Selection {
            source: ID.into(),
            selected: Selected::Rows {
                from: Timestamp(100),
                to: Timestamp(100),
            },
        }],
        "delivered after the step"
    );

    run.host
        .bus
        .invoke(ID, &invocation("mark", Some((50, 7.0))), InvokedBy::User)
        .unwrap();
    run.step();
    assert_eq!(
        run.marks(),
        [(50, 7.0), (100, 42.5)],
        "a chart menu's point wins over the crosshair"
    );

    run.host
        .bus
        .invoke(ID, &invocation("mark", Some((50, 8.0))), InvokedBy::User)
        .unwrap();
    run.step();
    assert_eq!(
        run.marks(),
        [(50, 8.0), (100, 42.5)],
        "marking a time again moves its mark"
    );

    run.move_crosshair(at(200, None));
    run.host
        .bus
        .invoke(ID, &invocation("mark", None), InvokedBy::User)
        .unwrap();
    run.step();
    assert_eq!(
        run.marks(),
        [(50, 8.0), (100, 42.5)],
        "over the time axis there's no price to mark"
    );
}

#[test]
fn a_command_from_the_nodes_menu_reaches_that_node() {
    let mut run = Run::new();
    run.host
        .bus
        .invoke(ID, &invocation("mark", Some((1, 1.0))), InvokedBy::User)
        .unwrap();
    run.step();
    let (other, other_link) = build(&run.host).unwrap();
    let other = run.graph.add_node(other, description());
    run.step();
    run.host
        .bus
        .invoke_node(ID, &other_link, &invocation("clear", None), InvokedBy::User)
        .unwrap();
    run.step();
    assert_eq!(run.marks(), [(1, 1.0)], "the first node keeps its mark");
    assert!(
        run.graph.output(other.output(0)).is_none(),
        "the other had none to clear"
    );
    run.host
        .bus
        .invoke_node(ID, &run.link, &invocation("clear", None), InvokedBy::User)
        .unwrap();
    run.step();
    assert_eq!(run.marks(), []);
    assert_eq!(
        run.host
            .bus
            .invoke(ID, &invocation("delete", None), InvokedBy::User),
        Err(InvokeError::UnknownCommand)
    );
}

#[test]
fn a_replay_gives_the_same_marks_without_the_bus() {
    let mut run = Run::new();
    run.move_crosshair(at(10, Some(3.0)));
    run.step();
    run.host
        .bus
        .invoke(ID, &invocation("mark", None), InvokedBy::User)
        .unwrap();
    run.step();
    run.move_crosshair(at(20, Some(4.0)));
    run.step();
    run.host
        .bus
        .invoke(ID, &invocation("mark", None), InvokedBy::User)
        .unwrap();
    run.step();
    assert_eq!(run.marks(), [(10, 3.0), (20, 4.0)]);

    // A host whose bus never delivers: the marks come from the journal.
    let replay_host = TestHost::default();
    let mut factory = |description: &NodeDescription| -> Result<Box<dyn Node>, NodeError> {
        assert_eq!(description.kind, ID);
        build(&replay_host).map(|(node, _link)| node)
    };
    let mut replayed = Graph::with_seed(1);
    for step in &run.graph.journal().steps {
        replayed.replay(step, &mut factory).unwrap();
    }
    assert_eq!(replayed.outputs_hash(), run.graph.outputs_hash());
    assert_eq!(
        replayed.output(run.node.output(0)),
        run.graph.output(run.node.output(0))
    );
}
