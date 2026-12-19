use achart_host_wasmtime::testing::{
    CommandFlags, Invocation, InvokeError, InvokedBy, NodeLink, TestHost, plugin_node_in,
    read_commands,
};
use achart_sdk::Settings;
use achart_sdk::SettingsCodec;
use achart_sdk::core::{
    ColumnSpec, ColumnType, ColumnValues, Graph, NodeDescription, NodeId, Schema, Timestamp,
};
use achart_sdk::host::command::Availability;

const FUEL: u64 = 10_000_000;
const ID: &str = "test.switch";

/// The switch running in a graph, with the app's side of the bus.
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
        let wasm = achart_host_wasmtime::build_plugin!().unwrap();
        let settings = Settings::new().encode().unwrap();
        let (node, link) = plugin_node_in(&host, &wasm, &settings, FUEL).unwrap();
        let mut graph = Graph::with_seed(1);
        let description = NodeDescription {
            kind: ID.into(),
            settings,
            settings_version: 1,
        };
        let node = graph.add_node(node, description);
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

    /// Runs `command` as the user, then delivers it and steps, as an app does.
    fn run(&mut self, command: &str) {
        let invocation = Invocation {
            command: command.into(),
            point: None,
            arguments: None,
        };
        self.host
            .bus
            .invoke(ID, &invocation, InvokedBy::User)
            .unwrap();
        self.step();
    }

    /// Delivers the bus, wakes the node if anything reached it, and runs a step.
    fn step(&mut self) {
        let _unreached = self.host.bus.deliver();
        if self.link.has_results() {
            self.graph.wake(self.node);
        }
        self.graph.step(Timestamp(self.now)).unwrap();
        self.now += 1;
    }

    /// Each row the node outputs, as its time and `on`.
    fn rows(&self) -> Vec<(i64, f64)> {
        let Some(output) = self.graph.output(self.node.output(0)) else {
            return Vec::new();
        };
        let (Some(ColumnValues::Timestamp(times)), Some(ColumnValues::F64(on))) = (
            output.column("time").map(|column| &column.values),
            output.column("on").map(|column| &column.values),
        ) else {
            panic!("the output is a time and an `on` column");
        };
        times
            .iter()
            .zip(on)
            .map(|(time, &on)| (time.0, on))
            .collect()
    }

    fn state(&self, command: &str) -> Option<bool> {
        self.host.bus.command_state(ID, command)
    }
}

#[test]
fn labels_is_a_plannable_toggle_and_flip_a_plain_one() {
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let commands = read_commands(&wasm).unwrap();
    let flags: Vec<(&str, CommandFlags)> = commands
        .commands
        .iter()
        .map(|command| (command.id.as_str(), command.flags))
        .collect();
    assert_eq!(
        flags,
        [
            ("labels", CommandFlags::PLANNABLE_TOGGLE),
            ("flip", CommandFlags::TOGGLE),
            ("clear", CommandFlags::NONE)
        ]
    );
}

#[test]
fn it_takes_no_input_and_outputs_on_by_time() {
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let settings = Settings::new().encode().unwrap();
    let (node, _link) = plugin_node_in(&TestHost::default(), &wasm, &settings, FUEL).unwrap();
    assert!(node.inputs().is_empty(), "no inputs");
    assert_eq!(
        node.outputs(),
        [Schema {
            columns: vec![ColumnSpec::new("on", ColumnType::F64)],
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        }]
    );
}

#[test]
fn running_labels_flips_it_reports_it_and_outputs_it() {
    let mut run = Run::new();
    assert_eq!(run.state("labels"), Some(false), "reported off when built");
    assert_eq!(run.rows(), [], "no row until a command runs");
    run.run("labels");
    assert_eq!(run.state("labels"), Some(true), "running it turns it on");
    assert_eq!(run.rows(), [(1, 1.0)], "a row at the step's time");
    run.run("labels");
    assert_eq!(run.state("labels"), Some(false), "and off again");
    assert_eq!(run.rows(), [(2, 0.0)]);
}

#[test]
fn flip_has_a_state_of_its_own_and_a_step_with_no_command_outputs_nothing_new() {
    let mut run = Run::new();
    run.run("labels");
    run.run("flip");
    assert_eq!(run.state("flip"), Some(true), "flip turned on");
    assert_eq!(run.state("labels"), Some(true), "labels left as it was");
    assert_eq!(run.rows(), [(2, 1.0)], "a command ran, so a new row");
    // Woken with nothing to run, the node changes nothing.
    run.graph.wake(run.node);
    run.step();
    assert_eq!(run.rows(), [(2, 1.0)], "the row stays");
}

#[test]
fn the_bus_refuses_a_command_the_switch_doesnt_offer() {
    let run = Run::new();
    let invocation = Invocation {
        command: "missing".into(),
        point: None,
        arguments: None,
    };
    assert_eq!(
        run.host.bus.invoke(ID, &invocation, InvokedBy::User),
        Err(InvokeError::UnknownCommand)
    );
}

#[test]
fn clear_is_enabled_only_while_labels_is_on() {
    let mut run = Run::new();
    let clear = |run: &Run| run.host.bus.command_availability(ID, "clear");
    assert_eq!(
        clear(&run),
        Availability::Disabled,
        "nothing to clear when built"
    );
    let invocation = Invocation {
        command: "clear".into(),
        point: None,
        arguments: None,
    };
    assert_eq!(
        run.host.bus.invoke(ID, &invocation, InvokedBy::User),
        Err(InvokeError::Unavailable(Availability::Disabled)),
        "the user can't run it while it's disabled"
    );
    run.run("labels");
    assert_eq!(
        clear(&run),
        Availability::Enabled,
        "labels on, so something to clear"
    );
    run.run("clear");
    assert_eq!(run.state("labels"), Some(false), "clear turned labels off");
    assert_eq!(clear(&run), Availability::Disabled, "and disabled itself");
}
