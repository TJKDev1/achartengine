use achart_abi::manifest::{Orders, Role};
use achart_abi::tags::{LIVE_ORDERS, LIVE_ORDERS_BY_HAND, ORDERS, ORDERS_BY_HAND};
use achart_abi::{
    ABI_VERSION, CallResult, ErrorKind, HostError, HostRequest, LogLevel, Request, Response,
};
use achart_core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Graph, Input, Licence,
    LicenceRule, Node, NodeDescription, NodeError, Recompute, Recomputed, Rng, Schema, Timestamp,
};
use alloc::boxed::Box;
use alloc::format;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::PluginNode;
use crate::test_runtime::{RefuseHostCalls, TestPlugin, TestRuntime};
use crate::{
    ArmState, Grants, HostServices, Limits, LogAuthor, LogLine, Logs, NodeLink, Plugin,
    PluginError, RecordConfig, Runtime, StopReason, StrategySwitch, Usage,
};

/// Fuel for each request. The test plugin starts with 100, so finding less than 50 left
/// shows the node refuelled it.
const FUEL: u64 = 50;

/// A request costs three fuel on the test plugin: `alloc`, `call` and `free`.
const FUEL_PER_REQUEST: u64 = 3;

type TestNode = PluginNode<TestPlugin<RefuseHostCalls>>;

fn bars(closes: &[f64]) -> Dataset {
    let times = (1..).take(closes.len()).map(Timestamp).collect();
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("close", ColumnValues::F64(closes.to_vec())),
        ],
        Some("time"),
    )
    .unwrap()
}

fn schema(column: &str) -> Schema {
    Schema {
        columns: vec![ColumnSpec::new(column, ColumnType::F64)],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

fn ports() -> Response {
    Response::Ports {
        inputs: vec![schema("close")],
        outputs: vec![schema("sma")],
        optional_inputs: Vec::new(),
    }
}

/// A node whose plugin answers with `responses`, in order, starting with its answer to Init.
fn node_answering(responses: &[Response]) -> Result<TestNode, NodeError> {
    node_answering_with_fuel(responses, FUEL)
}

fn node_answering_with_fuel(responses: &[Response], fuel: u64) -> Result<TestNode, NodeError> {
    node_linked(responses, fuel, NodeLink::default())
}

fn node_linked(responses: &[Response], fuel: u64, link: NodeLink) -> Result<TestNode, NodeError> {
    let mut plugin = TestPlugin::new();
    plugin.responses = responses.iter().map(|r| r.encode().unwrap()).collect();
    PluginNode::new(plugin, Role::Compute, b"settings", fuel, link)
}

fn error(message: &str) -> NodeError {
    NodeError {
        message: message.into(),
    }
}

/// The requests the node's plugin got, decoded.
fn requests(node: &TestNode) -> Vec<Request> {
    let requests = &node.plugin.borrow().requests;
    requests
        .iter()
        .map(|r| Request::decode(r).unwrap())
        .collect()
}

/// Updates the node at time 7 with `changes` on its one input, which then holds `dataset`, and
/// a generator seeded with 1, which the node leaves in `rng`.
fn update_at_time_7(
    node: &mut TestNode,
    rng: &mut Rng,
    dataset: &Dataset,
    changes: &[Change],
) -> Result<Vec<Vec<Change>>, NodeError> {
    *rng = Rng::new(1);
    let mut context = Context::new(Timestamp(7), rng, false);
    node.update(&mut context, &[Input { dataset, changes }])
}

/// `time` and `close`, keyed by `time`.
fn keyed() -> Schema {
    bars(&[]).schema()
}

#[test]
fn a_plugins_node_runs_while_its_optional_input_is_free() {
    let declared = Response::Ports {
        inputs: vec![keyed(), keyed()],
        outputs: Vec::new(),
        optional_inputs: vec![1],
    };
    let node = node_answering(core::slice::from_ref(&declared)).unwrap();
    assert_eq!(
        [0, 1].map(|port| node.input_is_optional(port)),
        [false, true]
    );
    let answer = Response::Changes {
        outputs: Vec::new(),
        rng: Rng::new(1),
        update_again: false,
    };
    let source = Response::Ports {
        inputs: Vec::new(),
        outputs: vec![keyed()],
        optional_inputs: Vec::new(),
    };
    let sent = Response::Changes {
        outputs: vec![vec![Change::Reset(bars(&[10.0]))]],
        rng: Rng::new(1),
        update_again: false,
    };
    // Each is asked for its output schemas once: the source when it's added, the reader when its
    // first input is connected.
    let refusal = Response::Error("no".into());
    let source = node_answering(&[source, refusal.clone(), sent]).unwrap();
    let described = |kind: &str| NodeDescription {
        kind: kind.into(),
        settings: Vec::new(),
        settings_version: 1,
    };
    let link = NodeLink::default();
    let node = node_linked(&[declared, refusal, answer], FUEL, link.clone()).unwrap();
    link.start_recording(RecordConfig::for_kind("reader"))
        .unwrap();
    let mut graph = Graph::new();
    let source = graph.add_node(Box::new(source), described("source"));
    let node = graph.add_node(Box::new(node), described("reader"));
    graph.connect(source.output(0), node.input(0)).unwrap();
    graph.step(Timestamp(7)).unwrap();
    let recording = link.stop_recording().unwrap();
    assert_eq!(
        recording.steps[0].inputs,
        [
            vec![Change::Reset(bars(&[10.0]))],
            vec![Change::Reset(bars(&[]))]
        ],
        "the plugin gets an empty dataset on the free input"
    );
}

#[test]
fn an_optional_input_has_to_list_its_key_column() {
    let declared = Response::Ports {
        inputs: vec![keyed(), schema("close")],
        outputs: Vec::new(),
        optional_inputs: vec![1],
    };
    assert_eq!(
        node_answering(&[declared]).unwrap_err(),
        error(
            "input 1 is optional, so its schema has to list its key column and give each column \
             its own name"
        )
    );
}

#[test]
fn update_carries_the_time_the_host_asked_older_rows_from() {
    let answer = Response::Changes {
        outputs: Vec::new(),
        rng: Rng::new(1),
        update_again: false,
    };
    let mut node = node_answering(&[ports(), answer]).unwrap();
    let mut rng = Rng::new(1);
    let mut context = Context::new(Timestamp(7), &mut rng, false).with_load_older(Timestamp(3));
    let changes = [Change::Reset(bars(&[]))];
    let input = Input {
        dataset: &bars(&[]),
        changes: &changes,
    };
    node.update(&mut context, &[input]).unwrap();
    assert!(
        matches!(
            requests(&node).get(1),
            Some(Request::Update {
                load_older: Some(Timestamp(3)),
                ..
            })
        ),
        "the request carries the time from the context"
    );
}

#[test]
fn the_node_has_the_ports_the_plugin_answers_init_with() {
    let node = node_answering(&[ports()]).unwrap();
    assert_eq!(node.inputs(), [schema("close")], "inputs");
    assert_eq!(node.outputs(), [schema("sma")], "outputs");
    assert_eq!(
        requests(&node),
        [Request::Init {
            abi_version: ABI_VERSION,
            settings: b"settings".to_vec(),
            orders: None,
        }],
        "Init carries the ABI version and the settings"
    );
    assert_eq!(
        node.plugin.borrow().fuel(),
        Ok(FUEL - FUEL_PER_REQUEST),
        "Init ran on the node's fuel"
    );
}

#[test]
fn init_fails_unless_the_plugin_answers_with_ports() {
    let cases = [
        (
            "the plugin's error",
            Response::Error("the period must be at least 1".into()),
            "the period must be at least 1",
        ),
        (
            "changes",
            Response::Changes {
                outputs: Vec::new(),
                rng: Rng::new(0),
                update_again: false,
            },
            "the plugin answered Init with changes instead of its ports",
        ),
        (
            "output schemas",
            Response::Outputs(Vec::new()),
            "the plugin answered Init with output schemas instead of its ports",
        ),
    ];
    for (case, response, message) in cases {
        assert_eq!(
            node_answering(&[response]).unwrap_err(),
            error(message),
            "{case}"
        );
    }
}

#[test]
fn updates_send_the_changes_and_return_the_plugins() {
    let sent = vec![vec![Change::Append(bars(&[2.0]))]];
    let answer = Response::Changes {
        outputs: sent.clone(),
        rng: Rng::new(2),
        update_again: false,
    };
    let mut node = node_answering(&[ports(), answer]).unwrap();
    let input = vec![Change::Append(bars(&[1.0]))];
    let mut rng = Rng::new(0);
    assert_eq!(
        update_at_time_7(&mut node, &mut rng, &bars(&[1.0]), &input),
        Ok(sent),
        "the plugin's changes"
    );
    assert_eq!(rng, Rng::new(2), "the node's generator is the plugin's");
    let update_request = Request::Update {
        now: Timestamp(7),
        starting_over: false,
        load_older: None,
        rng: Rng::new(1),
        inputs: vec![input],
        results: Vec::new(),
    };
    assert_eq!(
        requests(&node).get(1),
        Some(&update_request),
        "Update carries the time, whether the node starts over, the generator, and only \
         the changes"
    );
    assert_eq!(
        node.plugin.borrow().fuel(),
        Ok(FUEL - FUEL_PER_REQUEST),
        "each request starts with the node's fuel"
    );
}

#[test]
fn an_update_fails_unless_the_plugin_answers_with_changes() {
    let cases = [
        (
            "the plugin's error",
            Response::Error("the input has no close".into()),
            "the input has no close",
        ),
        (
            "ports",
            ports(),
            "the plugin answered Update with its ports instead of changes",
        ),
        (
            "output schemas",
            Response::Outputs(vec![schema("sma")]),
            "the plugin answered Update with output schemas instead of changes",
        ),
    ];
    for (case, response, message) in cases {
        let mut node = node_answering(&[ports(), response]).unwrap();
        let reset = [Change::Reset(bars(&[1.0]))];
        let mut rng = Rng::new(0);
        assert_eq!(
            update_at_time_7(&mut node, &mut rng, &bars(&[1.0]), &reset),
            Err(error(message)),
            "{case}"
        );
        assert_eq!(rng, Rng::new(1), "{case}: the generator is left as it was");
    }
}

#[test]
fn a_response_that_isnt_a_message_fails_the_request() {
    let mut plugin = TestPlugin::new();
    plugin.responses.push_back(vec![0xc1]);
    assert_eq!(
        PluginNode::new(plugin, Role::Compute, b"", FUEL, NodeLink::default()).unwrap_err(),
        error("couldn't decode the plugin's response: expected a response: an array at byte 0"),
        "0xc1 is never valid MessagePack"
    );
}

#[test]
fn a_plugin_out_of_fuel_fails_the_request() {
    assert_eq!(
        node_answering_with_fuel(&[ports()], 1).unwrap_err(),
        error("plugin ran out of fuel"),
        "one fuel pays for `alloc` but not `call`"
    );
}

/// A test plugin that notes what its node's link lends the services each time `call` runs, as
/// a host call made during the request would see it.
#[derive(Debug)]
struct Watching {
    plugin: TestPlugin<RefuseHostCalls>,
    link: NodeLink,
    seen: Vec<Option<Licence>>,
}

impl Plugin for Watching {
    fn call(&mut self, name: &str, args: &[u64]) -> Result<Vec<u64>, PluginError> {
        if name == "call" {
            self.seen.push(self.link.read_licence().get());
        }
        self.plugin.call(name, args)
    }
    fn read(&mut self, ptr: u32, buffer: &mut [u8]) -> Result<(), PluginError> {
        self.plugin.read(ptr, buffer)
    }
    fn write(&mut self, ptr: u32, bytes: &[u8]) -> Result<(), PluginError> {
        self.plugin.write(ptr, bytes)
    }
    fn set_fuel(&mut self, fuel: u64) -> Result<(), PluginError> {
        self.plugin.set_fuel(fuel)
    }
    fn fuel(&self) -> Result<u64, PluginError> {
        self.plugin.fuel()
    }
}

#[test]
fn host_calls_during_an_update_see_what_the_node_has_read() {
    let link = NodeLink::default();
    let mut plugin = TestPlugin::new();
    let answer = Response::Changes {
        outputs: vec![Vec::new()],
        rng: Rng::new(1),
        update_again: false,
    };
    plugin.responses = [ports(), answer.clone(), answer]
        .iter()
        .map(|r| r.encode().unwrap())
        .collect();
    let watching = Watching {
        plugin,
        link: link.clone(),
        seen: Vec::new(),
    };
    let mut node = PluginNode::new(watching, Role::Compute, b"", FUEL, link.clone()).unwrap();
    assert_eq!(
        node.plugin.get_mut().seen.drain(..).collect::<Vec<_>>(),
        [Some(Licence::default())],
        "Init sees a licence that allows everything, since the plugin has read nothing"
    );
    assert_eq!(link.read_licence().get(), None, "cleared after Init");
    let licence = Licence {
        export: LicenceRule::Forbidden,
        redistribute: LicenceRule::Allowed,
    };
    let dataset = bars(&[1.0]);
    let reset = [Change::Reset(dataset.clone())];
    let input = [Input {
        dataset: &dataset,
        changes: &reset,
    }];
    let mut rng = Rng::new(1);
    let mut context = Context::new(Timestamp(7), &mut rng, true).with_read_licence(licence);
    node.update(&mut context, &input).unwrap();
    assert_eq!(link.read_licence().get(), None, "cleared after the update");
    let mut context = Context::new(Timestamp(8), &mut rng, false);
    node.update(&mut context, &input).unwrap();
    assert_eq!(
        node.plugin.borrow().seen,
        [Some(licence), None],
        "the first update's rules, then nothing for a context that doesn't know them"
    );
}

#[test]
fn a_failed_update_clears_the_read_licence() {
    let link = NodeLink::default();
    let mut plugin = TestPlugin::new();
    plugin.responses.push_back(ports().encode().unwrap());
    plugin.responses.push_back(vec![0xc1]);
    let mut node = PluginNode::new(plugin, Role::Compute, b"", FUEL, link.clone()).unwrap();
    let dataset = bars(&[1.0]);
    let mut rng = Rng::new(1);
    let mut context = Context::new(Timestamp(7), &mut rng, true).with_read_licence(Licence {
        export: LicenceRule::Forbidden,
        redistribute: LicenceRule::Forbidden,
    });
    let input = [Input {
        dataset: &dataset,
        changes: &[],
    }];
    assert!(
        node.update(&mut context, &input).is_err(),
        "0xc1 isn't a response"
    );
    assert_eq!(
        link.read_licence().get(),
        None,
        "cleared though the request failed"
    );
}

#[test]
fn a_failed_init_clears_the_read_licence() {
    let link = NodeLink::default();
    let mut plugin = TestPlugin::new();
    plugin.responses.push_back(vec![0xc1]);
    assert!(PluginNode::new(plugin, Role::Compute, b"", FUEL, link.clone()).is_err());
    assert_eq!(link.read_licence().get(), None);
}

#[test]
fn an_update_carries_the_results_that_arrived_once() {
    let answer = Response::Changes {
        outputs: vec![Vec::new()],
        rng: Rng::new(1),
        update_again: false,
    };
    let link = NodeLink::default();
    let mut node = node_linked(&[ports(), answer.clone(), answer], FUEL, link.clone()).unwrap();
    let arrived = [
        CallResult {
            id: 1,
            outcome: Ok(vec![0xc0]),
        },
        CallResult {
            id: 0,
            outcome: Err(HostError {
                kind: ErrorKind::Failed,
                message: "the disk is full".into(),
            }),
        },
    ];
    let inbox = link.inbox();
    for result in arrived.clone() {
        inbox.push(result);
    }
    assert!(link.has_results(), "the app should wake the node");
    let dataset = bars(&[1.0]);
    let mut rng = Rng::new(0);
    for _ in 0..2 {
        update_at_time_7(&mut node, &mut rng, &dataset, &[]).unwrap();
    }
    assert!(!link.has_results(), "the update took them");
    let results: Vec<Vec<CallResult>> = requests(&node)
        .into_iter()
        .filter_map(|request| match request {
            Request::Update { results, .. } => Some(results),
            Request::Init { .. }
            | Request::OutputsFor { .. }
            | Request::Create { .. }
            | Request::Drag { .. }
            | Request::Draw { .. }
            | Request::Bind { .. }
            | Request::Feed { .. }
            | Request::DrawSeries { .. }
            | Request::InitCatalog { .. }
            | Request::InitPalette { .. }
            | Request::InitQuotes { .. } => None,
        })
        .collect();
    assert_eq!(
        results,
        [arrived.to_vec(), Vec::new()],
        "the first update carries them in the order they arrived, and the second none"
    );
}

#[test]
fn the_link_says_whether_the_node_is_journaled() {
    let node = node_answering(&[ports()]).unwrap();
    assert!(!node.journaled(), "a node with a default link isn't");
    let node = node_linked(&[ports()], FUEL, NodeLink::new(true, None, false)).unwrap();
    assert!(node.journaled(), "a node whose link says so is");
}

#[test]
fn a_sink_with_outputs_is_refused() {
    let sink = |outputs: Vec<Schema>| {
        let mut plugin = TestPlugin::new();
        let ports = Response::Ports {
            inputs: vec![schema("close")],
            outputs,
            optional_inputs: Vec::new(),
        };
        plugin.responses = [ports.encode().unwrap()].into();
        PluginNode::new(plugin, Role::Sink, b"", FUEL, NodeLink::default())
    };
    assert_eq!(
        sink(vec![schema("sma")]).unwrap_err(),
        error("a sink has no outputs, but the plugin declared 1")
    );
    let node = sink(Vec::new()).unwrap();
    assert_eq!(node.inputs(), [schema("close")]);
    assert!(node.outputs().is_empty());
}

fn tagged(mut schema: Schema, tags: &[&str]) -> Schema {
    schema.tags = tags.iter().map(|&tag| tag.into()).collect();
    schema
}

fn orders_input(tags: &[&str]) -> Schema {
    tagged(schema("quantity"), tags)
}

/// Orders of one unit at each of `times`.
fn orders(times: &[i64]) -> Dataset {
    Dataset::new(
        vec![
            Column::new(
                "time",
                ColumnValues::Timestamp(times.iter().copied().map(Timestamp).collect()),
            ),
            Column::new("quantity", ColumnValues::F64(vec![1.0; times.len()])),
        ],
        Some("time"),
    )
    .unwrap()
}

#[test]
fn init_tells_the_plugin_its_granted_orders() {
    for orders in [None, Some(Orders::Paper), Some(Orders::Live)] {
        let node = node_linked(&[ports()], FUEL, NodeLink::new(false, orders, false)).unwrap();
        let [Request::Init { orders: told, .. }] = &requests(&node)[..] else {
            panic!("one Init");
        };
        assert_eq!(*told, orders, "{orders:?}");
    }
}

#[test]
fn output_tags_need_the_grant() {
    let both = [ORDERS, LIVE_ORDERS];
    let cases: [(Option<Orders>, &[&str]); 3] = [
        (None, &[]),
        (Some(Orders::Paper), &[ORDERS]),
        (Some(Orders::Live), &both),
    ];
    for (orders, kept) in cases {
        let declared = Response::Ports {
            inputs: Vec::new(),
            outputs: vec![tagged(schema("quantity"), &both)],
            optional_inputs: Vec::new(),
        };
        let node = node_linked(&[declared], FUEL, NodeLink::new(false, orders, false)).unwrap();
        assert_eq!(
            node.outputs(),
            [tagged(schema("quantity"), kept)],
            "granted {orders:?}"
        );
    }
}

#[test]
fn no_grant_lets_a_plugin_write_orders_by_hand() {
    let all = [ORDERS_BY_HAND, ORDERS, LIVE_ORDERS_BY_HAND, LIVE_ORDERS];
    let cases: [(Option<Orders>, &[&str]); 3] = [
        (None, &[]),
        (Some(Orders::Paper), &[ORDERS]),
        (Some(Orders::Live), &[ORDERS, LIVE_ORDERS]),
    ];
    for (orders, kept) in cases {
        for networked in [false, true] {
            let declared = Response::Ports {
                inputs: vec![orders_input(&[ORDERS_BY_HAND])],
                outputs: vec![tagged(schema("quantity"), &all)],
                optional_inputs: Vec::new(),
            };
            // It answers a request for its schemas with the tags too, as if it passed its input on.
            let derived = Response::Outputs(vec![tagged(schema("quantity"), &all)]);
            let link = NodeLink::new(false, orders, networked);
            let node = node_linked(&[declared, derived], FUEL, link).unwrap();
            let expected = [tagged(schema("quantity"), kept)];
            assert_eq!(node.outputs(), expected, "granted {orders:?}");
            let passed_on = node.outputs_for(&[orders_input(&all)]);
            assert_eq!(passed_on, expected, "derived, granted {orders:?}");
        }
    }
}

#[test]
fn an_input_for_orders_by_hand_is_paper_or_live_and_never_both() {
    let cases: [(&[&str], bool, &str); 5] = [
        (&[ORDERS_BY_HAND], false, ORDERS_BY_HAND),
        (&[ORDERS_BY_HAND], true, LIVE_ORDERS_BY_HAND),
        (&[LIVE_ORDERS_BY_HAND], false, LIVE_ORDERS_BY_HAND),
        (
            &[ORDERS_BY_HAND, LIVE_ORDERS_BY_HAND],
            false,
            LIVE_ORDERS_BY_HAND,
        ),
        (
            &[LIVE_ORDERS_BY_HAND, ORDERS_BY_HAND],
            true,
            LIVE_ORDERS_BY_HAND,
        ),
    ];
    for (declared, networked, needed) in cases {
        let link = NodeLink::new(false, None, networked);
        let ports = Response::Ports {
            inputs: vec![orders_input(declared)],
            outputs: Vec::new(),
            optional_inputs: Vec::new(),
        };
        let node = node_linked(&[ports], FUEL, link.clone()).unwrap();
        let about = format!("{declared:?}, networked {networked}");
        assert_eq!(node.inputs(), [orders_input(&[needed])], "{about}");
        assert_eq!(link.arm_state(), None, "{about}: nothing to arm");
        assert_eq!(node.journaled(), needed == LIVE_ORDERS_BY_HAND, "{about}");
    }
}

#[test]
fn an_input_for_orders_by_hand_stands_alone_and_has_a_time_key() {
    let mut keyless = orders_input(&[ORDERS_BY_HAND]);
    keyless.key = None;
    let mixed = "takes a strategy's orders and those placed by hand, which need an input each";
    let cases: [(Vec<Schema>, alloc::string::String); 4] = [
        (
            vec![orders_input(&[ORDERS, ORDERS_BY_HAND])],
            format!("input 0 {mixed}"),
        ),
        (
            vec![orders_input(&[LIVE_ORDERS_BY_HAND, LIVE_ORDERS])],
            format!("input 0 {mixed}"),
        ),
        (
            vec![
                orders_input(&[ORDERS_BY_HAND]),
                orders_input(&[ORDERS]),
                orders_input(&[LIVE_ORDERS_BY_HAND]),
            ],
            "inputs 0 and 2 both take orders placed by hand".into(),
        ),
        (
            vec![keyless],
            "input 0 takes orders placed by hand, so it needs a time key, but it doesn't".into(),
        ),
    ];
    for (inputs, message) in cases {
        let declared = Response::Ports {
            inputs,
            outputs: Vec::new(),
            optional_inputs: Vec::new(),
        };
        assert_eq!(node_answering(&[declared]).unwrap_err(), error(&message));
    }
}

/// A node that takes a strategy's orders on `first` and more orders on `second`, after `updates`
/// answers that change nothing.
fn broker(first: &[&str], second: &[&str], link: NodeLink, updates: usize) -> TestNode {
    let declared = Response::Ports {
        inputs: vec![orders_input(first), orders_input(second)],
        outputs: Vec::new(),
        optional_inputs: Vec::new(),
    };
    let done = Response::Changes {
        outputs: Vec::new(),
        rng: Rng::new(1),
        update_again: false,
    };
    let answers: Vec<Response> = core::iter::once(declared)
        .chain(core::iter::repeat_n(done, updates))
        .collect();
    node_linked(&answers, FUEL, link).unwrap()
}

#[test]
fn every_paper_broker_has_a_switch() {
    let cases: [(&[&str], &[&str], bool, bool); 5] = [
        (&[ORDERS], &[ORDERS_BY_HAND], false, true),
        (&[ORDERS_BY_HAND], &[ORDERS], false, true),
        (&[ORDERS], &[], false, true),
        (&[], &[ORDERS_BY_HAND], false, false),
        // On a networked plugin both are live, so the user arms it.
        (&[ORDERS], &[ORDERS_BY_HAND], true, false),
    ];
    for (first, second, networked, has_switch) in cases {
        let link = NodeLink::new(false, None, networked);
        let node = broker(first, second, link.clone(), 0);
        let about = format!("{first:?} beside {second:?}, networked {networked}");
        let expected = has_switch.then_some(StrategySwitch::NeverOff);
        assert_eq!(link.strategy_switch(), expected, "{about}");
        assert_eq!(node.journaled(), has_switch || networked, "{about}");
        assert_eq!(link.switch_strategy_off(), has_switch, "{about}");
        let expected = has_switch.then_some(StrategySwitch::Off);
        assert_eq!(link.strategy_switch(), expected, "{about}");
    }
}

#[test]
fn a_paper_broker_starts_with_the_switch_as_the_user_left_it() {
    let signature = |left| {
        let link = NodeLink::default();
        link.set_strategy_switch(left);
        let node = broker(&[ORDERS], &[], link.clone(), 0);
        assert_eq!(link.strategy_switch(), Some(left));
        (node.inputs(), node.outputs(), node.journaled())
    };
    let never_off = signature(StrategySwitch::NeverOff);
    assert!(never_off.2, "a replay can't know what the user does");
    for left in [StrategySwitch::Off, StrategySwitch::OnAgain] {
        assert_eq!(signature(left), never_off, "{left:?}");
    }

    let link = NodeLink::new(false, None, true);
    link.set_strategy_switch(StrategySwitch::OnAgain);
    let _live = broker(&[ORDERS], &[ORDERS_BY_HAND], link.clone(), 0);
    assert_eq!(link.arm_state(), Some(ArmState::Disarmed));
    assert_eq!(link.strategy_switch(), None, "the user arms a live broker");

    let link = NodeLink::default();
    link.set_strategy_switch(StrategySwitch::Off);
    let _other = broker(&[], &[], link.clone(), 0);
    assert_eq!(link.strategy_switch(), None, "no input for orders");
}

#[test]
fn switching_on_never_makes_a_strategy_that_was_off_never_off() {
    let link = NodeLink::default();
    assert!(!link.switch_strategy_off() && !link.switch_strategy_on());
    assert!(!link.arm(), "nothing to arm");
    let _node = broker(&[ORDERS], &[ORDERS_BY_HAND], link.clone(), 0);
    let state = || link.strategy_switch().unwrap();
    assert!(link.switch_strategy_on());
    assert_eq!(state(), StrategySwitch::NeverOff);
    assert!(link.switch_strategy_off());
    assert_eq!(state(), StrategySwitch::Off);
    for _again in 0..2 {
        assert!(link.switch_strategy_on());
        assert_eq!(state(), StrategySwitch::OnAgain);
    }
    assert!(!link.arm(), "a paper broker isn't armed");
    link.disarm();
    assert_eq!(state(), StrategySwitch::OnAgain);
}

#[test]
fn a_broker_trades_on_paper_or_for_real() {
    let declared = Response::Ports {
        inputs: vec![orders_input(&[LIVE_ORDERS]), orders_input(&[ORDERS])],
        outputs: Vec::new(),
        optional_inputs: Vec::new(),
    };
    let message = "input 1 takes a strategy's orders on paper and input 0 live ones, and a broker \
                   trades either on paper or for real";
    assert_eq!(node_answering(&[declared]).unwrap_err(), error(message));
}

#[test]
fn a_strategys_orders_on_paper_need_a_time_key() {
    let mut keyless = orders_input(&[ORDERS]);
    keyless.key = None;
    let declared = Response::Ports {
        inputs: vec![keyless],
        outputs: Vec::new(),
        optional_inputs: Vec::new(),
    };
    let message = "input 0 takes a strategy's orders that the user can switch off, so it needs \
                   a time key, but it doesn't";
    assert_eq!(node_answering(&[declared]).unwrap_err(), error(message));
}

#[test]
fn a_switched_off_strategys_orders_never_reach_the_plugin() {
    let link = NodeLink::new(false, None, false);
    let mut node = broker(&[ORDERS], &[ORDERS_BY_HAND], link.clone(), 4);
    let _init = requests(&node);
    let no_rows = orders(&[]);
    let mut update = |times: &[i64], change: Change| {
        let dataset = orders(times);
        let changes = [change];
        let by_hand = Input {
            dataset: &no_rows,
            changes: &[],
        };
        let mut rng = Rng::new(1);
        let mut context = Context::new(Timestamp(7), &mut rng, false);
        let strategy = Input {
            dataset: &dataset,
            changes: &changes,
        };
        node.update(&mut context, &[strategy, by_hand]).unwrap();
        let sent = requests(&node).pop().unwrap();
        let Request::Update { inputs, .. } = sent else {
            panic!("{sent:?}");
        };
        inputs[0].clone()
    };
    let history = Change::Reset(orders(&[1, 2]));
    assert_eq!(update(&[1, 2], history.clone()), [history], "all of it");

    assert!(link.switch_strategy_off());
    assert_eq!(update(&[1, 2, 3], Change::Append(orders(&[3]))), []);

    assert!(link.switch_strategy_on());
    let next = Change::Append(orders(&[4]));
    assert_eq!(update(&[1, 2, 3, 4], next.clone()), [next]);
    let again = Change::Reset(orders(&[1, 2, 3, 4]));
    let empty = Change::Reset(orders(&[]));
    assert_eq!(update(&[1, 2, 3, 4], again), [empty], "without the third");
}

/// Orders for 1, each with its time and id.
fn named_orders(named: &[(i64, i64)]) -> Dataset {
    named_rows("time", "quantity", 1.0, named)
}

/// Fills that leave nothing of the orders `named`.
fn all_filled(named: &[(i64, i64)]) -> Vec<Change> {
    vec![Change::Append(named_rows("order", "remaining", 0.0, named))]
}

/// Rows about the orders `named`, with their times in the column `time` and `value` in `number`.
fn named_rows(time: &str, number: &str, value: f64, named: &[(i64, i64)]) -> Dataset {
    let times = named.iter().map(|&(time, _)| Timestamp(time)).collect();
    let ids = named.iter().map(|&(_, id)| id).collect();
    let columns = vec![
        Column::new(time, ColumnValues::Timestamp(times)),
        Column::new("id", ColumnValues::I64(ids)),
        Column::new(number, ColumnValues::F64(vec![value; named.len()])),
    ];
    Dataset::new(columns, Some("time").filter(|&key| key == time)).unwrap()
}

/// A broker on `link` with an orders input for each of `tags`, which answers its updates with
/// `fills`, one list of changes for each. It has an output for what rests if `lists`.
fn answering_broker(
    link: &NodeLink,
    tags: &[&str],
    lists: bool,
    fills: &[Vec<Change>],
) -> TestNode {
    let output = |names: &[&str]| {
        let mut output = schema(names[0]);
        let more = names[1..].iter();
        let more = more.map(|&name| ColumnSpec::new(name, ColumnType::F64));
        output.columns.extend(more);
        output
    };
    let answers = output(&["order", "id", "remaining"]);
    let open = lists.then(|| output(&["strategy", "id", "remaining", "stop"]));
    let ports = Response::Ports {
        inputs: tags.iter().map(|&tag| orders_input(&[tag])).collect(),
        outputs: [answers].into_iter().chain(open).collect(),
        optional_inputs: Vec::new(),
    };
    let updates = fills.iter().map(|fills| Response::Changes {
        outputs: [fills.clone()]
            .into_iter()
            .chain(lists.then(Vec::new))
            .collect(),
        rng: Rng::new(1),
        update_again: false,
    });
    let responses: Vec<Response> = [ports].into_iter().chain(updates).collect();
    node_linked(&responses, FUEL, link.clone()).unwrap()
}

/// A paper broker on `link` that answers its updates with `fills`.
fn paper_broker(link: &NodeLink, fills: &[Vec<Change>]) -> TestNode {
    answering_broker(link, &[ORDERS], true, fills)
}

fn send_orders(named: &[(i64, i64)]) -> Change {
    Change::Append(named_orders(named))
}

/// Updates `broker` with `change` of its strategy's orders, and returns the names of the orders that
/// have no answer then, and whether each is unknown.
fn unanswered_after(
    broker: &mut TestNode,
    change: Change,
    starting_over: bool,
) -> Vec<(i64, i64, bool)> {
    let dataset = named_orders(&[]);
    let input = Input {
        dataset: &dataset,
        changes: &[change],
    };
    let mut rng = Rng::new(1);
    let mut context = Context::new(Timestamp(7), &mut rng, starting_over);
    broker.update(&mut context, &[input]).unwrap();
    let orders = broker.link().unanswered_orders().list().into_iter();
    orders
        .map(|order| (order.name.time.0, order.name.id, order.is_unknown))
        .collect()
}

#[test]
fn a_node_keeps_the_orders_its_broker_hasnt_answered() {
    let link = NodeLink::default();
    let mut node = paper_broker(
        &link,
        &[vec![], all_filled(&[(5, 1)]), all_filled(&[(5, 0)])],
    );
    let history = Change::Reset(named_orders(&[(1, 0)]));
    assert_eq!(unanswered_after(&mut node, history, true), []);
    let left = unanswered_after(&mut node, send_orders(&[(5, 0), (5, 1)]), false);
    assert_eq!(left, [(5, 0, false)], "the other is answered at once");
    // A strategy that was never off reaches its broker with an older row too.
    let left = unanswered_after(&mut node, send_orders(&[(3, 0)]), false);
    assert_eq!(left, [(3, 0, false)]);
}

#[test]
fn a_revise_brings_a_node_no_order() {
    let mut node = paper_broker(&NodeLink::default(), &[vec![]]);
    let revised = Change::Revise {
        rows: 0..1,
        with: named_orders(&[(6, 0)]),
    };
    assert_eq!(unanswered_after(&mut node, revised, false), []);
}

#[test]
fn a_node_keeps_no_order_that_its_gate_holds_back() {
    let link = NodeLink::default();
    let mut node = paper_broker(&link, &[vec![], vec![], vec![]]);
    assert_eq!(
        unanswered_after(&mut node, send_orders(&[(5, 0)]), false),
        [(5, 0, false)]
    );
    assert!(link.switch_strategy_off());
    let left = unanswered_after(&mut node, send_orders(&[(8, 0)]), false);
    assert_eq!(left, [(5, 0, false)], "it is off");
    assert!(link.switch_strategy_on());
    let left = unanswered_after(&mut node, send_orders(&[(4, 0), (9, 0)]), false);
    let after = [(5, 0, false), (9, 0, false)];
    assert_eq!(left, after, "the older one is held back");
}

#[test]
fn a_node_that_starts_over_doesnt_know_its_orders_and_gets_new_ones() {
    let mut node = paper_broker(&NodeLink::default(), &[vec![], vec![], vec![], vec![]]);
    unanswered_after(&mut node, send_orders(&[(3, 0), (4, 0)]), false);
    let again = Change::Reset(named_orders(&[(10, 0)]));
    let left = unanswered_after(&mut node, again, true);
    assert_eq!(left, [(3, 0, true), (4, 0, true)]);
    // The strategy starts anew and sends one of them again.
    let left = unanswered_after(&mut node, send_orders(&[(4, 0), (11, 0)]), false);
    assert_eq!(left, [(3, 0, true), (4, 0, false), (11, 0, false)]);
}

/// Two orders can have one name then, and an answer doesn't say whose it is.
#[test]
fn a_node_with_two_strategies_never_has_a_complete_list() {
    for (tags, is_incomplete) in [
        (vec![ORDERS], false),
        (vec![ORDERS, ORDERS_BY_HAND], false),
        (vec![ORDERS, ORDERS], true),
    ] {
        let link = NodeLink::default();
        let mut node = answering_broker(&link, &tags, true, &[vec![]]);
        let rows = named_orders(&[]);
        let changes = [Change::Reset(rows.clone())];
        let input = || Input {
            dataset: &rows,
            changes: &changes,
        };
        let inputs: Vec<_> = tags.iter().map(|_| input()).collect();
        let mut rng = Rng::new(1);
        let mut context = Context::new(Timestamp(7), &mut rng, true);
        node.update(&mut context, &inputs).unwrap();
        let orders = link.unanswered_orders();
        assert_eq!(orders.are_incomplete(), is_incomplete, "{tags:?}");
    }
}

#[test]
fn a_node_keeps_the_orders_while_it_records_too() {
    let link = NodeLink::default();
    let mut node = paper_broker(&link, &[vec![], all_filled(&[(5, 0)])]);
    link.start_recording(RecordConfig::for_kind("broker"))
        .unwrap();
    let left = unanswered_after(&mut node, send_orders(&[(5, 0)]), true);
    assert_eq!(left, [(5, 0, false)], "a start comes before its orders");
    let left = unanswered_after(&mut node, send_orders(&[(6, 0)]), false);
    assert_eq!(left, [(6, 0, false)]);
}

#[test]
fn a_live_brokers_node_keeps_no_orders() {
    let link = NodeLink::default();
    let mut node = answering_broker(&link, &[LIVE_ORDERS], true, &[vec![]]);
    assert!(link.arm());
    let order = send_orders(&[(5, 0)]);
    assert_eq!(unanswered_after(&mut node, order.clone(), false), []);
    let sent = requests(&node).pop().unwrap();
    let Request::Update { inputs, .. } = sent else {
        panic!("{sent:?}");
    };
    assert_eq!(inputs, [vec![order]], "it went out");
}

#[test]
fn a_node_that_never_answers_keeps_no_orders() {
    let mut node = answering_broker(&NodeLink::default(), &[ORDERS], false, &[vec![]]);
    let left = unanswered_after(&mut node, send_orders(&[(5, 0)]), false);
    assert_eq!(left, []);
}

#[test]
fn a_node_built_again_goes_on_with_the_orders_that_have_no_answer() {
    let services = || HostServices::new(Logs::new(), Grants::default());
    let first = services().link();
    let mut node = paper_broker(&first, &[vec![]]);
    let left = unanswered_after(&mut node, send_orders(&[(5, 0)]), false);
    assert_eq!(left, [(5, 0, false)]);
    let kept = first.unanswered_orders().clone();
    let next = services().with_unanswered_orders(kept).link();
    let mut node = paper_broker(&next, &[vec![]]);
    let history = Change::Reset(named_orders(&[(5, 0)]));
    assert_eq!(unanswered_after(&mut node, history, true), [(5, 0, true)]);
}

#[test]
fn a_tag_the_host_doesnt_know_fails_the_node() {
    let unknown = || tagged(schema("close"), &["orders-later"]);
    let cases = [
        (
            Response::Ports {
                inputs: vec![schema("close"), unknown()],
                outputs: Vec::new(),
                optional_inputs: Vec::new(),
            },
            "input 1 has the tag `orders-later`, which the host doesn't know",
        ),
        (
            Response::Ports {
                inputs: Vec::new(),
                outputs: vec![unknown()],
                optional_inputs: Vec::new(),
            },
            "output 0 has the tag `orders-later`, which the host doesn't know",
        ),
    ];
    for (declared, message) in cases {
        let link = NodeLink::new(false, Some(Orders::Live), false);
        assert_eq!(
            node_linked(&[declared], FUEL, link).unwrap_err(),
            error(message)
        );
    }
}

#[test]
fn a_live_orders_input_needs_a_time_key() {
    let mut input = orders_input(&[LIVE_ORDERS]);
    input.key = None;
    let declared = Response::Ports {
        inputs: vec![input],
        outputs: Vec::new(),
        optional_inputs: Vec::new(),
    };
    assert_eq!(
        node_answering(&[declared]).unwrap_err(),
        error("input 0 takes live orders, so it needs a time key, but it doesn't")
    );
}

#[test]
fn each_strategys_orders_have_a_gate_and_only_live_ones_are_armed() {
    let cases: [(&[&str], bool, Option<ArmState>); 3] = [
        (&[], false, None),
        (&[ORDERS], true, None),
        (&[ORDERS, LIVE_ORDERS], true, Some(ArmState::Disarmed)),
    ];
    for (tags, has_gate, arming) in cases {
        let link = NodeLink::default();
        let declared = Response::Ports {
            inputs: vec![orders_input(tags)],
            outputs: Vec::new(),
            optional_inputs: Vec::new(),
        };
        let node = node_linked(&[declared], FUEL, link.clone()).unwrap();
        assert_eq!(node.gates[0].is_some(), has_gate, "{tags:?}");
        assert_eq!(node.journaled(), has_gate, "{tags:?} journaled");
        assert_eq!(link.arm_state(), arming, "{tags:?}");
        assert_eq!(link.arm(), arming.is_some(), "{tags:?} can be armed");
        link.disarm();
        assert_eq!(link.arm_state(), arming, "{tags:?} disarmed again");
        let switched = link.strategy_switch().is_some();
        assert_eq!(switched, has_gate && arming.is_none(), "{tags:?} switch");
    }
}

#[test]
fn a_new_node_starts_disarmed() {
    let link = NodeLink::default();
    let declared = || Response::Ports {
        inputs: vec![orders_input(&[LIVE_ORDERS])],
        outputs: Vec::new(),
        optional_inputs: Vec::new(),
    };
    node_linked(&[declared()], FUEL, link.clone()).unwrap();
    assert!(link.arm());
    node_linked(&[declared()], FUEL, link.clone()).unwrap();
    assert_eq!(link.arm_state(), Some(ArmState::Disarmed));
}

#[test]
fn the_gate_passes_orders_to_the_plugin_only_while_armed() {
    let link = NodeLink::default();
    let declared = Response::Ports {
        inputs: vec![orders_input(&[LIVE_ORDERS])],
        outputs: Vec::new(),
        optional_inputs: Vec::new(),
    };
    let changed = || Response::Changes {
        outputs: Vec::new(),
        rng: Rng::new(1),
        update_again: false,
    };
    let mut node = node_linked(
        &[declared, changed(), changed(), changed()],
        FUEL,
        link.clone(),
    )
    .unwrap();
    let mut rng = Rng::new(0);
    let steps = [
        (Change::Reset(orders(&[1])), false),
        (Change::Append(orders(&[2])), false),
        (Change::Append(orders(&[3])), true),
    ];
    for (change, arm) in steps {
        if arm {
            assert!(link.arm());
        }
        update_at_time_7(&mut node, &mut rng, &orders(&[1, 2, 3]), &[change]).unwrap();
    }
    let sent = sent_inputs(requests(&node));
    assert_eq!(
        sent,
        [
            vec![Change::Reset(orders(&[]))],
            Vec::new(),
            vec![Change::Append(orders(&[3]))],
        ],
        "the history and the order before arming stay back"
    );
}

#[test]
fn a_networked_plugins_orders_input_is_live_and_gated() {
    let cases: [(&[&str], bool, &[&str]); 4] = [
        (&[ORDERS], true, &[ORDERS, LIVE_ORDERS]),
        (&[ORDERS], false, &[ORDERS]),
        (&[ORDERS, LIVE_ORDERS], true, &[ORDERS, LIVE_ORDERS]),
        (&[], true, &[]),
    ];
    for (declared, networked, needed) in cases {
        let link = NodeLink::new(true, None, networked);
        let ports = Response::Ports {
            inputs: vec![orders_input(declared)],
            outputs: Vec::new(),
            optional_inputs: Vec::new(),
        };
        let node = node_linked(&[ports], FUEL, link.clone()).unwrap();
        assert_eq!(
            node.inputs(),
            [orders_input(needed)],
            "{declared:?}, networked {networked}"
        );
        assert_eq!(
            link.arm_state().is_some(),
            needed.contains(&LIVE_ORDERS),
            "{declared:?}, networked {networked}: gated"
        );
    }
}

/// A node a graph owns while the test still reads its plugin's requests.
#[derive(Debug)]
struct Shared(Rc<RefCell<TestNode>>);

impl Node for Shared {
    fn inputs(&self) -> Vec<Schema> {
        self.0.borrow().inputs()
    }
    fn outputs(&self) -> Vec<Schema> {
        self.0.borrow().outputs()
    }
    fn input_is_optional(&self, port: usize) -> bool {
        self.0.borrow().input_is_optional(port)
    }
    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        self.0.borrow_mut().update(context, inputs)
    }
    fn journaled(&self) -> bool {
        self.0.borrow().journaled()
    }
}

/// A source that sends its next batch of orders each time it updates.
#[derive(Debug)]
struct Script(Vec<Vec<Change>>);

impl Node for Script {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![orders_input(&[])]
    }
    fn update(
        &mut self,
        _: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let batch = if self.0.is_empty() {
            Vec::new()
        } else {
            self.0.remove(0)
        };
        Ok(vec![batch])
    }
}

/// A strategy that passes its input on whole as live orders, as a [`Recomputed`] node does
/// with any computation.
#[derive(Debug)]
struct Whole;

impl Recompute for Whole {
    fn inputs(&self) -> Vec<Schema> {
        vec![orders_input(&[])]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![tagged(orders(&[]).schema(), &[ORDERS, LIVE_ORDERS])]
    }
    fn recompute(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[&Dataset],
    ) -> Result<Vec<Dataset>, NodeError> {
        Ok(inputs.iter().map(|&input| input.clone()).collect())
    }
}

/// What an armed live broker gets on its orders input, one list per update, behind a strategy
/// that passes on whole what a source sends in `batches`, one per step. Also checks that the
/// broker is still armed at the end. The broker gets a reset empty, since a reset's rows are
/// the strategy's history and never pass the gate.
fn sent_to_an_armed_broker(batches: Vec<Vec<Change>>) -> Vec<Vec<Change>> {
    sent_through(vec![batches], Box::new(Recomputed::new(Whole)))
}

/// An armed live broker that answers `updates` updates, with `optional_inputs` of its one input.
fn armed_broker(updates: usize, optional_inputs: Vec<usize>) -> (Rc<RefCell<TestNode>>, NodeLink) {
    let link = NodeLink::default();
    let declared = Response::Ports {
        inputs: vec![tagged(orders(&[]).schema(), &[LIVE_ORDERS])],
        outputs: Vec::new(),
        optional_inputs,
    };
    let changed = Response::Changes {
        outputs: Vec::new(),
        rng: Rng::new(1),
        update_again: false,
    };
    let mut responses = vec![declared];
    responses.extend((0..updates).map(|_| changed.clone()));
    let broker = node_linked(&responses, FUEL, link.clone()).unwrap();
    assert!(link.arm());
    (Rc::new(RefCell::new(broker)), link)
}

fn describe(kind: &str) -> NodeDescription {
    NodeDescription {
        kind: kind.into(),
        settings: Vec::new(),
        settings_version: 1,
    }
}

/// What an armed live broker gets behind `strategy`, whose input `i` is fed by a source that
/// sends what `sources[i]` holds, one batch per step, as [`sent_to_an_armed_broker`] does.
fn sent_through(sources: Vec<Vec<Vec<Change>>>, strategy: Box<dyn Node>) -> Vec<Vec<Change>> {
    let steps = sources.iter().map(Vec::len).max().unwrap_or(0);
    let (broker, link) = armed_broker(steps, Vec::new());
    let mut graph = Graph::with_seed(1);
    let strategy = graph.add_node(strategy, describe("strategy"));
    let sources: Vec<_> = sources
        .into_iter()
        .enumerate()
        .map(|(input, batches)| {
            let source = graph.add_node(Box::new(Script(batches)), describe("script"));
            graph
                .connect(source.output(0), strategy.input(input))
                .unwrap();
            source
        })
        .collect();
    let gated = graph.add_node(Box::new(Shared(Rc::clone(&broker))), describe("broker"));
    graph.connect(strategy.output(0), gated.input(0)).unwrap();
    for step in (0..).take(steps) {
        for &source in &sources {
            graph.wake(source);
        }
        graph.step(Timestamp(step)).unwrap();
    }
    assert_eq!(link.arm_state(), Some(ArmState::Armed), "still armed");
    sent_inputs(requests(&broker.borrow()))
}

fn sent_inputs(requests: Vec<Request>) -> Vec<Vec<Change>> {
    requests
        .into_iter()
        .filter_map(|request| match request {
            Request::Update { mut inputs, .. } => inputs.pop(),
            Request::Init { .. }
            | Request::OutputsFor { .. }
            | Request::Create { .. }
            | Request::Drag { .. }
            | Request::Draw { .. }
            | Request::Bind { .. }
            | Request::Feed { .. }
            | Request::DrawSeries { .. }
            | Request::InitCatalog { .. }
            | Request::InitPalette { .. }
            | Request::InitQuotes { .. } => None,
        })
        .collect()
}

#[test]
fn an_armed_gate_passes_no_history_from_a_strategy_with_no_orders() {
    let batches = vec![
        vec![Change::Reset(orders(&[]))],
        // Older rows, which a source sends as a revise at row 0. `Recomputed` sends them on as
        // an append, since what it had sent is empty, and the graph makes that a revise.
        vec![Change::Revise {
            rows: 0..0,
            with: orders(&[1, 2]),
        }],
        vec![Change::Append(orders(&[5]))],
    ];
    assert_eq!(
        sent_to_an_armed_broker(batches),
        [
            vec![Change::Reset(orders(&[]))],
            Vec::new(),
            vec![Change::Append(orders(&[5]))],
        ],
        "the historical orders stay back, and the live one after them passes"
    );
}

/// A feed that sends its next batch each time it updates and could read an input nothing feeds.
#[derive(Debug)]
struct FreeInputFeed {
    script: Script,
    live_window: u64,
}

impl Node for FreeInputFeed {
    fn inputs(&self) -> Vec<Schema> {
        vec![orders(&[]).schema()]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![orders(&[]).schema()]
    }
    fn input_is_optional(&self, _: usize) -> bool {
        true
    }
    fn live_window(&self) -> u64 {
        self.live_window
    }
    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        self.script.update(context, inputs)
    }
}

#[test]
fn an_armed_gate_passes_no_bars_that_a_feed_with_a_free_input_fetched_late() {
    // The feed starts at 10. The bars come at 20: with the widest window only the time it
    // started tells that they are old, and with none a bar dated after that is late too.
    let cases = [
        ("before its start", u64::MAX, [3, 10]),
        ("late", 0, [12, 19]),
    ];
    for (case, live_window, fetched) in cases {
        let batches = vec![
            vec![Change::Reset(orders(&[]))],
            vec![Change::Append(orders(&fetched))],
            vec![Change::Append(orders(&[30]))],
        ];
        let (broker, link) = armed_broker(batches.len(), Vec::new());
        let mut graph = Graph::with_seed(1);
        let script = Script(batches);
        let feed = FreeInputFeed {
            script,
            live_window,
        };
        let feed = graph.add_node(Box::new(feed), describe("feed"));
        let strategy = Box::new(Recomputed::new(Whole));
        let strategy = graph.add_node(strategy, describe("strategy"));
        let gated = graph.add_node(Box::new(Shared(Rc::clone(&broker))), describe("broker"));
        graph.connect(feed.output(0), strategy.input(0)).unwrap();
        graph.connect(strategy.output(0), gated.input(0)).unwrap();
        for now in [10, 20, 30] {
            graph.wake(feed);
            graph.step(Timestamp(now)).unwrap();
        }
        assert_eq!(link.arm_state(), Some(ArmState::Armed), "{case}");
        assert_eq!(
            sent_inputs(requests(&broker.borrow())),
            [
                vec![Change::Reset(orders(&[]))],
                Vec::new(),
                vec![Change::Append(orders(&[30]))],
            ],
            "{case}: only the bar of its step is live"
        );
    }
}

#[test]
fn a_strategy_that_starts_beside_an_armed_broker_disarms_it() {
    for connected_first in [false, true] {
        let (broker, link) = armed_broker(3, vec![0]);
        let mut graph = Graph::with_seed(1);
        let script = Script(vec![
            Vec::new(),
            vec![Change::Reset(orders(&[1]))],
            vec![Change::Append(orders(&[30]))],
        ]);
        let script = graph.add_node(Box::new(script), describe("script"));
        let strategy = Box::new(Recomputed::new(Whole));
        let strategy = graph.add_node(strategy, describe("strategy"));
        let gated = graph.add_node(Box::new(Shared(Rc::clone(&broker))), describe("broker"));
        graph.connect(script.output(0), strategy.input(0)).unwrap();
        let connect = |graph: &mut Graph| {
            graph.connect(strategy.output(0), gated.input(0)).unwrap();
        };
        if connected_first {
            connect(&mut graph);
        }
        graph.step(Timestamp(10)).unwrap();
        let state = || link.arm_state();
        assert_eq!(state(), Some(ArmState::Armed), "it runs without orders");
        if !connected_first {
            connect(&mut graph);
        }
        graph.wake(script);
        graph.step(Timestamp(20)).unwrap();
        assert_eq!(
            state(),
            Some(ArmState::Disarmed),
            "the strategy's first dataset, connected first: {connected_first}"
        );
        assert!(link.arm());
        graph.wake(script);
        graph.step(Timestamp(30)).unwrap();
        assert_eq!(
            sent_inputs(requests(&broker.borrow())),
            [
                vec![Change::Reset(orders(&[]))],
                vec![Change::Reset(orders(&[]))],
                vec![Change::Append(orders(&[30]))],
            ],
            "connected first: {connected_first}"
        );
    }
}

#[test]
fn an_armed_gate_passes_only_orders_on_live_rows() {
    let batches = vec![
        vec![Change::Reset(orders(&[1]))],
        vec![Change::Append(orders(&[5]))],
        // Rewrites row 0, which came with the reset, so the order the strategy adds on 6 is
        // held back, and every row is history until the next append.
        vec![Change::Revise {
            rows: 0..2,
            with: orders(&[1, 5, 6]),
        }],
        vec![Change::Revise {
            rows: 2..3,
            with: orders(&[6, 7]),
        }],
        vec![Change::Append(orders(&[8]))],
        // Rewrites only the live row 8 and adds 9, as `Align::new` does while a bar forms.
        vec![Change::Revise {
            rows: 4..5,
            with: orders(&[8, 9]),
        }],
    ];
    assert_eq!(
        sent_to_an_armed_broker(batches),
        [
            vec![Change::Reset(orders(&[]))],
            vec![Change::Append(orders(&[5]))],
            Vec::new(),
            Vec::new(),
            vec![Change::Append(orders(&[8]))],
            vec![Change::Append(orders(&[9]))],
        ],
        "orders on live rows pass, and orders after a revise that reaches history don't"
    );
}

/// A strategy that reads the hour forming on input 1 itself: once that hour's quantity is
/// above 1, it orders on every bar of input 0 in the hour, as a strategy that looks up a
/// higher timeframe does.
#[derive(Debug)]
struct HourLookup;

impl Recompute for HourLookup {
    fn inputs(&self) -> Vec<Schema> {
        vec![orders_input(&[]), orders_input(&[])]
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![tagged(orders(&[]).schema(), &[ORDERS, LIVE_ORDERS])]
    }
    fn recompute(
        &mut self,
        _: &mut Context<'_>,
        inputs: &[&Dataset],
    ) -> Result<Vec<Dataset>, NodeError> {
        fn column<'a>(dataset: &'a Dataset, name: &str) -> Option<&'a ColumnValues> {
            dataset.column(name).map(|column| &column.values)
        }
        let (Some(&minutes), Some(&hours)) = (inputs.first(), inputs.get(1)) else {
            return Ok(vec![orders(&[])]);
        };
        let (Some(ColumnValues::Timestamp(times)), Some(ColumnValues::F64(quantities))) =
            (column(hours, "time"), column(hours, "quantity"))
        else {
            return Ok(vec![orders(&[])]);
        };
        let (Some(&hour), Some(&quantity)) = (times.last(), quantities.last()) else {
            return Ok(vec![orders(&[])]);
        };
        let Some(ColumnValues::Timestamp(minute_times)) = column(minutes, "time") else {
            return Ok(vec![orders(&[])]);
        };
        let in_hour: Vec<i64> = minute_times
            .iter()
            .filter(|&&time| quantity > 1.0 && time >= hour)
            .map(|time| time.0)
            .collect();
        Ok(vec![orders(&in_hour)])
    }
}

/// One bar at `time` with `quantity`.
fn hour(time: i64, quantity: f64) -> Dataset {
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(vec![Timestamp(time)])),
            Column::new("quantity", ColumnValues::F64(vec![quantity])),
        ],
        Some("time"),
    )
    .unwrap()
}

#[test]
fn an_armed_gate_passes_no_order_a_strategy_dates_on_history_from_another_input() {
    // The session starts at minute 12: minutes 10 to 12 and the hour from 10 are history.
    // Minute 13 arrives live while the hour, still forming, turns up, and the strategy orders
    // on every minute of it.
    let minutes = vec![
        vec![Change::Reset(orders(&[10, 11, 12]))],
        vec![Change::Append(orders(&[13]))],
    ];
    let hours = |start| {
        vec![
            vec![Change::Reset(hour(start, 1.0))],
            vec![Change::UpdateLast(hour(start, 2.0))],
        ]
    };
    assert_eq!(
        sent_through(
            vec![minutes.clone(), hours(10)],
            Box::new(Recomputed::new(HourLookup))
        ),
        [vec![Change::Reset(orders(&[]))], Vec::new()],
        "the orders on minutes 10 to 12 came from history, so none pass, nor the one after them"
    );
    assert_eq!(
        sent_through(
            vec![minutes, hours(13)],
            Box::new(Recomputed::new(HourLookup))
        ),
        [
            vec![Change::Reset(orders(&[]))],
            vec![Change::Append(orders(&[13]))]
        ],
        "an hour from the first live minute orders on live minutes only"
    );
}

/// A clock that moves on by 4 ticks each time it's read.
fn ticking_by_4() -> crate::Clock {
    let time = core::cell::Cell::new(0_u64);
    Rc::new(move || {
        let now = time.get();
        time.set(now + 4);
        now
    })
}

#[test]
fn an_update_records_its_fuel_and_time_in_the_links_meter() {
    let cases = [
        (
            "changes",
            Response::Changes {
                outputs: vec![Vec::new()],
                rng: Rng::new(1),
                update_again: false,
            },
        ),
        ("an error", Response::Error("no close".into())),
    ];
    for (case, answer) in cases {
        let link = NodeLink::default();
        link.meter().set_clock(ticking_by_4());
        let mut node = node_linked(&[ports(), answer], FUEL, link.clone()).unwrap();
        assert_eq!(link.meter().take(), None, "{case}: Init isn't an update");
        let reset = [Change::Reset(bars(&[1.0]))];
        let mut rng = Rng::new(0);
        let _changes = update_at_time_7(&mut node, &mut rng, &bars(&[1.0]), &reset);
        assert_eq!(
            link.meter().take(),
            Some(Usage {
                now: Timestamp(7),
                fuel: Some(FUEL_PER_REQUEST),
                ticks: Some(4),
            }),
            "{case}: the update's time, the fuel its request spent, and one tick of the clock"
        );
    }
}

/// A test plugin whose backend sets its fuel only `refuels` times, and reads its fuel gauge
/// only if `reads_fuel`.
#[derive(Debug)]
struct FaultyFuel {
    plugin: TestPlugin<RefuseHostCalls>,
    refuels: u32,
    reads_fuel: bool,
}

impl Plugin for FaultyFuel {
    fn call(&mut self, name: &str, args: &[u64]) -> Result<Vec<u64>, PluginError> {
        self.plugin.call(name, args)
    }
    fn read(&mut self, ptr: u32, buffer: &mut [u8]) -> Result<(), PluginError> {
        self.plugin.read(ptr, buffer)
    }
    fn write(&mut self, ptr: u32, bytes: &[u8]) -> Result<(), PluginError> {
        self.plugin.write(ptr, bytes)
    }
    fn set_fuel(&mut self, fuel: u64) -> Result<(), PluginError> {
        let Some(left) = self.refuels.checked_sub(1) else {
            return Err(PluginError::Trap("no more fuel".into()));
        };
        self.refuels = left;
        self.plugin.set_fuel(fuel)
    }
    fn fuel(&self) -> Result<u64, PluginError> {
        if self.reads_fuel {
            self.plugin.fuel()
        } else {
            Err(PluginError::Trap("no fuel gauge".into()))
        }
    }
}

/// Builds a node on `plugin`, updates it once at time 9, and returns the update's result and
/// the usage its link's meter recorded.
fn update_faulty_fuel(plugin: FaultyFuel) -> (Result<(), NodeError>, Option<Usage>) {
    let mut plugin = plugin;
    let answer = Response::Changes {
        outputs: vec![Vec::new()],
        rng: Rng::new(1),
        update_again: false,
    };
    plugin.plugin.responses = [ports(), answer]
        .iter()
        .map(|r| r.encode().unwrap())
        .collect();
    let link = NodeLink::default();
    let mut node = PluginNode::new(plugin, Role::Compute, b"", FUEL, link.clone()).unwrap();
    let dataset = bars(&[1.0]);
    let reset = [Change::Reset(dataset.clone())];
    let mut rng = Rng::new(1);
    let mut context = Context::new(Timestamp(9), &mut rng, true);
    let input = [Input {
        dataset: &dataset,
        changes: &reset,
    }];
    let updated = node.update(&mut context, &input).map(|_| ());
    (updated, link.meter().take())
}

#[test]
fn a_backend_that_cant_meter_fuel_records_none() {
    let (updated, usage) = update_faulty_fuel(FaultyFuel {
        plugin: TestPlugin::new(),
        refuels: u32::MAX,
        reads_fuel: false,
    });
    assert_eq!(updated, Ok(()));
    assert_eq!(
        usage,
        Some(Usage {
            now: Timestamp(9),
            fuel: None,
            ticks: None,
        }),
        "neither fuel nor, without a clock, time"
    );
}

#[test]
fn an_update_whose_fuel_couldnt_be_set_records_no_fuel() {
    // Init refuels once. The gauge then still shows what Init left, which isn't this update's.
    let (updated, usage) = update_faulty_fuel(FaultyFuel {
        plugin: TestPlugin::new(),
        refuels: 1,
        reads_fuel: true,
    });
    assert!(updated.is_err(), "the update fails without fuel");
    assert_eq!(
        usage,
        Some(Usage {
            now: Timestamp(9),
            fuel: None,
            ticks: None,
        }),
        "the failed update is recorded, without the fuel Init spent"
    );
}

/// `schema(column)` with a `volume` column after it, as a pass-through gives it.
fn with_volume(column: &str) -> Schema {
    let mut schema = schema(column);
    schema
        .columns
        .push(ColumnSpec::new("volume", ColumnType::F64));
    schema
}

#[test]
fn outputs_for_asks_the_plugin() {
    let derived = Response::Outputs(vec![with_volume("sma")]);
    let node = node_answering(&[ports(), derived]).unwrap();
    let inputs = [with_volume("close")];
    assert_eq!(node.outputs_for(&inputs), [with_volume("sma")]);
    assert_eq!(
        requests(&node).get(1),
        Some(&Request::OutputsFor {
            inputs: inputs.to_vec(),
        }),
        "OutputsFor carries the input schemas"
    );
    assert_eq!(
        node.plugin.borrow().fuel(),
        Ok(FUEL - FUEL_PER_REQUEST),
        "OutputsFor runs on the node's fuel"
    );
}

#[test]
fn a_derived_output_loses_tags_its_port_didnt_declare() {
    let both = [ORDERS, LIVE_ORDERS];
    let cases: [(Option<Orders>, &[&str]); 3] = [
        (None, &[]),
        (Some(Orders::Paper), &[ORDERS]),
        (Some(Orders::Live), &both),
    ];
    for (orders, kept) in cases {
        let declared = Response::Ports {
            inputs: vec![orders_input(&both)],
            outputs: vec![tagged(schema("quantity"), &both)],
            optional_inputs: Vec::new(),
        };
        // The plugin passes its input through with its tags, and adds one the host doesn't know.
        let derived = Response::Outputs(vec![tagged(
            schema("quantity"),
            &[ORDERS, LIVE_ORDERS, "unknown"],
        )]);
        let link = NodeLink::new(false, orders, false);
        let node = node_linked(&[declared, derived], FUEL, link).unwrap();
        assert_eq!(
            node.outputs_for(&[orders_input(&both)]),
            [tagged(schema("quantity"), kept)],
            "granted {orders:?}"
        );
    }
}

#[test]
fn a_derived_output_regains_declared_tags_the_plugin_left_off() {
    let declared = Response::Ports {
        inputs: vec![schema("close")],
        outputs: vec![tagged(schema("quantity"), &[ORDERS])],
        optional_inputs: Vec::new(),
    };
    let derived = Response::Outputs(vec![with_volume("quantity")]);
    let link = NodeLink::new(false, Some(Orders::Paper), false);
    let node = node_linked(&[declared, derived], FUEL, link).unwrap();
    assert_eq!(
        node.outputs_for(&[schema("close")]),
        [tagged(with_volume("quantity"), &[ORDERS])],
        "a granted tag the plugin left off is kept"
    );
}

#[test]
fn a_plugin_that_doesnt_derive_keeps_its_declared_outputs() {
    let cases = [
        (
            "an error, as a plugin built before OutputsFor answers",
            // What a plugin built before OutputsFor says.
            Some(Response::Error(
                "couldn't decode the request: expected a request: tag 0 or 1, with its fields \
                 at byte 0"
                    .into(),
            )),
        ),
        (
            "too many schemas",
            Some(Response::Outputs(vec![with_volume("sma"), schema("sma")])),
        ),
        ("too few schemas", Some(Response::Outputs(Vec::new()))),
        ("ports", Some(ports())),
        (
            "changes",
            Some(Response::Changes {
                outputs: Vec::new(),
                rng: Rng::new(1),
                update_again: false,
            }),
        ),
    ];
    for (case, answer) in cases {
        let responses: Vec<Response> = [Some(ports()), answer].into_iter().flatten().collect();
        let node = node_answering(&responses).unwrap();
        assert_eq!(
            node.outputs_for(&[with_volume("close")]),
            [schema("sma")],
            "{case}"
        );
    }
}

#[test]
fn a_failed_outputs_for_breaks_the_node() {
    // The plugin has no response left for OutputsFor, so its call traps.
    let mut node = node_answering(&[ports()]).unwrap();
    assert_eq!(
        node.outputs_for(&[with_volume("close")]),
        [schema("sma")],
        "the node keeps its declared outputs"
    );
    assert_eq!(
        node.outputs_for(&[with_volume("close")]),
        [schema("sma")],
        "and asks no more"
    );
    assert_eq!(
        requests(&node).len(),
        2,
        "Init and one OutputsFor reached the plugin"
    );
    let reset = [Change::Reset(bars(&[1.0]))];
    let mut rng = Rng::new(0);
    assert_eq!(
        update_at_time_7(&mut node, &mut rng, &bars(&[1.0]), &reset),
        Err(error(
            "the plugin failed while deriving its output schemas: plugin trapped: no \
             response left"
        )),
        "the update fails with the cause, without calling the plugin"
    );
    assert_eq!(node.plugin.borrow().requests.len(), 2, "no Update was sent");
}

#[test]
fn a_refused_outputs_for_leaves_the_node_working() {
    let changes = Response::Changes {
        outputs: vec![Vec::new()],
        rng: Rng::new(1),
        update_again: false,
    };
    let refusal = Response::Error("unknown request".into());
    let mut node = node_answering(&[ports(), refusal, changes]).unwrap();
    assert_eq!(node.outputs_for(&[schema("close")]), [schema("sma")]);
    let reset = [Change::Reset(bars(&[1.0]))];
    let mut rng = Rng::new(0);
    assert_eq!(
        update_at_time_7(&mut node, &mut rng, &bars(&[1.0]), &reset),
        Ok(vec![Vec::new()])
    );
}

/// A source of orders that starts with none. Asked for older rows, it sends its orders at
/// times 1 and 2 as a revise at row 0, as [`Context::load_older`] says a source should, and
/// otherwise its next live batch.
#[derive(Debug)]
struct OlderOrders(Vec<Vec<Change>>);

impl Node for OlderOrders {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }
    fn outputs(&self) -> Vec<Schema> {
        vec![orders_input(&[])]
    }
    fn update(
        &mut self,
        context: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        if context.starting_over() {
            return Ok(vec![vec![Change::Reset(orders(&[]))]]);
        }
        if context.load_older().is_some() {
            return Ok(vec![vec![Change::Revise {
                rows: 0..0,
                with: orders(&[1, 2]),
            }]]);
        }
        let batch = if self.0.is_empty() {
            Vec::new()
        } else {
            self.0.remove(0)
        };
        Ok(vec![batch])
    }
}

#[test]
fn an_armed_gate_passes_no_orders_on_older_rows_a_source_loads() {
    let link = NodeLink::default();
    let declared = Response::Ports {
        inputs: vec![orders_input(&[LIVE_ORDERS])],
        outputs: Vec::new(),
        optional_inputs: Vec::new(),
    };
    let changed = || Response::Changes {
        outputs: Vec::new(),
        rng: Rng::new(1),
        update_again: false,
    };
    let broker = Rc::new(RefCell::new(
        node_linked(
            &[declared, changed(), changed(), changed()],
            FUEL,
            link.clone(),
        )
        .unwrap(),
    ));
    assert!(link.arm());
    let describe = |kind: &str| NodeDescription {
        kind: kind.into(),
        settings: Vec::new(),
        settings_version: 1,
    };
    let mut graph = Graph::with_seed(1);
    let live = vec![vec![Change::Append(orders(&[5]))]];
    let source = graph.add_node(Box::new(OlderOrders(live)), describe("source"));
    let strategy = graph.add_node(Box::new(Recomputed::new(Whole)), describe("strategy"));
    let gated = graph.add_node(Box::new(Shared(Rc::clone(&broker))), describe("broker"));
    graph.connect(source.output(0), strategy.input(0)).unwrap();
    graph.connect(strategy.output(0), gated.input(0)).unwrap();
    graph.step(Timestamp(0)).unwrap();
    // The user scrolls back: the older orders reach `Recomputed`'s empty output, which sends
    // them on as an append, and the graph makes that a revise (ADR 0036, 0037).
    assert!(graph.load_older(source, Timestamp(1)));
    graph.step(Timestamp(1)).unwrap();
    graph.wake(source);
    graph.step(Timestamp(2)).unwrap();
    let sent = sent_inputs(requests(&broker.borrow()));
    assert_eq!(
        sent,
        [
            vec![Change::Reset(orders(&[]))],
            Vec::new(),
            vec![Change::Append(orders(&[5]))],
        ],
        "the loaded orders stay back, and the live one after them passes"
    );
    assert_eq!(link.arm_state(), Some(ArmState::Armed), "still armed");
}

#[test]
fn update_forwards_the_plugins_update_again_request_to_context() {
    let ask = Response::Changes {
        outputs: vec![Vec::new()],
        rng: Rng::new(1),
        update_again: true,
    };
    let done = Response::Changes {
        outputs: vec![Vec::new()],
        rng: Rng::new(2),
        update_again: false,
    };
    let mut node = node_answering(&[ports(), ask, done]).unwrap();
    let dataset = bars(&[1.0]);
    let changes = [Change::Reset(dataset.clone())];
    let input = Input {
        dataset: &dataset,
        changes: &changes,
    };

    let mut rng = Rng::new(0);
    let mut context = Context::new(Timestamp(7), &mut rng, true);
    node.update(&mut context, &[input]).unwrap();
    assert!(
        context.wants_update_again(),
        "update_again = true sets the context flag"
    );

    let mut context = Context::new(Timestamp(8), &mut rng, false);
    node.update(&mut context, &[input]).unwrap();
    assert!(
        !context.wants_update_again(),
        "update_again = false leaves the context flag unset"
    );
}

fn bars_from(first: i64, closes: &[f64]) -> Dataset {
    let times = (first..).take(closes.len()).map(Timestamp).collect();
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("close", ColumnValues::F64(closes.to_vec())),
        ],
        Some("time"),
    )
    .unwrap()
}

fn chunked_test_plugin() -> TestNode {
    let declared = Response::Ports {
        inputs: Vec::new(),
        outputs: vec![schema("close")],
        optional_inputs: Vec::new(),
    };
    let answer = |change: Change, update_again: bool| Response::Changes {
        outputs: vec![vec![change]],
        rng: Rng::new(1),
        update_again,
    };
    node_answering(&[
        declared,
        Response::Outputs(vec![schema("close")]),
        answer(Change::Reset(bars_from(1, &[1.0, 2.0])), true),
        answer(
            Change::Revise {
                rows: 2..2,
                with: bars_from(3, &[3.0, 4.0]),
            },
            true,
        ),
        answer(
            Change::Revise {
                rows: 4..4,
                with: bars_from(5, &[5.0]),
            },
            false,
        ),
    ])
    .unwrap()
}

#[test]
fn a_plugin_node_runs_chunked_history_across_three_steps_without_journal_entries() {
    let mut graph = Graph::with_seed(1);
    let node = graph.add_node(
        Box::new(chunked_test_plugin()),
        NodeDescription {
            kind: "test.chunked".into(),
            settings: Vec::new(),
            settings_version: 1,
        },
    );

    for (index, (now, waiting, rows)) in [(10, true, 2), (20, true, 4), (30, false, 5)]
        .into_iter()
        .enumerate()
    {
        graph.step(Timestamp(now)).unwrap();
        assert_eq!(
            graph.feedback_waiting(),
            waiting,
            "waiting step {}",
            index + 1
        );
        assert_eq!(
            graph.output(node.output(0)).unwrap().row_count(),
            rows,
            "rows step {}",
            index + 1
        );
        if index > 0 {
            let recorded = &graph.journal().steps[index];
            assert!(
                recorded.edits.is_empty(),
                "step {} has no host edits",
                index + 1
            );
            assert!(
                recorded.entries.is_empty(),
                "step {} has no journal entries",
                index + 1
            );
        }
    }
}

fn log_call(level: LogLevel, message: &str) -> Vec<u8> {
    HostRequest::Log { level, message }.encode().unwrap()
}

fn log_line(level: LogLevel, message: &str, step: Option<Timestamp>) -> LogLine {
    LogLine {
        level,
        message: message.into(),
        step,
        written_at: None,
        author: LogAuthor::Plugin,
        trial: None,
        source: None,
    }
}

fn logging_node(
    responses: &[Response],
    host_calls: Vec<Vec<Vec<u8>>>,
) -> (PluginNode<TestPlugin<HostServices>>, Logs, NodeLink) {
    let logs = Logs::new();
    let services = HostServices::new(logs.clone(), Grants::default());
    let link = services.link();
    let limits = Limits {
        fuel: FUEL,
        memory_bytes: 2 * 64 * 1024,
        deadline_ticks: None,
    };
    let mut plugin = TestRuntime.instantiate(&(), limits, services).unwrap();
    plugin.responses = responses.iter().map(|r| r.encode().unwrap()).collect();
    plugin.host_calls = host_calls.into();
    let node = PluginNode::new(plugin, Role::Compute, b"", FUEL, link.clone()).unwrap();
    (node, logs, link)
}

#[test]
fn node_logs_carry_the_step_time_during_update_and_none_outside() {
    let changed = || Response::Changes {
        outputs: vec![Vec::new()],
        rng: Rng::new(1),
        update_again: false,
    };
    let (mut node, logs, link) = logging_node(
        &[
            ports(),
            Response::Outputs(vec![schema("sma")]),
            changed(),
            changed(),
        ],
        vec![
            vec![log_call(LogLevel::Info, "init")],
            vec![log_call(LogLevel::Debug, "outputs-for")],
            vec![log_call(LogLevel::Info, "step-10")],
            vec![log_call(LogLevel::Warn, "step-25")],
        ],
    );
    assert_eq!(node.outputs_for(&[schema("close")]), [schema("sma")]);
    let dataset = bars(&[1.0]);
    let input = [Input {
        dataset: &dataset,
        changes: &[],
    }];
    let mut rng = Rng::new(1);
    node.update(&mut Context::new(Timestamp(10), &mut rng, true), &input)
        .unwrap();
    assert_eq!(link.step_time(), None, "cleared after first update");
    node.update(&mut Context::new(Timestamp(25), &mut rng, false), &input)
        .unwrap();
    assert_eq!(link.step_time(), None, "cleared after second update");
    assert_eq!(
        logs.take(),
        [
            log_line(LogLevel::Info, "init", None),
            log_line(LogLevel::Debug, "outputs-for", None),
            log_line(LogLevel::Info, "step-10", Some(Timestamp(10))),
            log_line(LogLevel::Warn, "step-25", Some(Timestamp(25))),
        ]
    );
}

#[test]
fn a_trapping_or_failing_update_clears_the_step_time() {
    let dataset = bars(&[1.0]);
    let input = [Input {
        dataset: &dataset,
        changes: &[],
    }];
    // Update logs then traps (no response left).
    let (mut trapping, logs, link) = logging_node(
        &[ports()],
        vec![Vec::new(), vec![log_call(LogLevel::Warn, "before-trap")]],
    );
    let mut rng = Rng::new(1);
    assert!(
        trapping
            .update(&mut Context::new(Timestamp(42), &mut rng, true), &input)
            .is_err(),
        "no response left traps"
    );
    assert_eq!(link.step_time(), None, "cleared after a trap");
    assert_eq!(
        logs.take(),
        [
            log_line(LogLevel::Warn, "before-trap", Some(Timestamp(42))),
            LogLine {
                author: LogAuthor::Host,
                ..log_line(LogLevel::Error, "Stopped: crashed", None)
            },
        ],
        "the line logged before the trap kept its step time"
    );

    // Update returns Response::Error, then OutputsFor logs outside a step.
    let (mut errored, logs, link) = logging_node(
        &[
            ports(),
            Response::Error("boom".into()),
            Response::Outputs(vec![schema("sma")]),
        ],
        vec![
            Vec::new(),
            vec![log_call(LogLevel::Error, "before-error")],
            vec![log_call(LogLevel::Info, "after-error")],
        ],
    );
    assert!(
        errored
            .update(&mut Context::new(Timestamp(99), &mut rng, true), &input)
            .is_err(),
        "error response fails the update"
    );
    assert_eq!(link.step_time(), None, "cleared after an error response");
    assert_eq!(errored.outputs_for(&[schema("close")]), [schema("sma")]);
    assert_eq!(
        logs.take(),
        [
            log_line(LogLevel::Error, "before-error", Some(Timestamp(99))),
            log_line(LogLevel::Info, "after-error", None),
        ],
        "the next call outside a step has no step time"
    );
}

const TOGGLER: &str = "test.toggler";

/// A node of [`TOGGLER`] on `bus`, which declares the toggle `crosshair`, answering with
/// `responses` and making `host_calls` in each request.
fn toggling_node(
    bus: &crate::Bus,
    responses: &[Response],
    host_calls: Vec<Vec<Vec<u8>>>,
) -> PluginNode<TestPlugin<HostServices>> {
    use achart_abi::commands::{CommandFlags, StaticCommand, StaticCommands};
    const COMMANDS: StaticCommands = StaticCommands {
        commands: &[StaticCommand::new("crosshair", "Crosshair").with_flags(CommandFlags::TOGGLE)],
        keybindings: &[],
        menu: &[],
    };
    let commands = COMMANDS.to_commands().unwrap();
    bus.install_commands(TOGGLER, commands.clone());
    let services = HostServices::new(Logs::new(), Grants::default())
        .with_commands(TOGGLER, commands)
        .with_bus(bus.clone());
    let link = services.link();
    let limits = Limits {
        fuel: FUEL,
        memory_bytes: 2 * 64 * 1024,
        deadline_ticks: None,
    };
    let mut plugin = TestRuntime.instantiate(&(), limits, services).unwrap();
    plugin.responses = responses.iter().map(|r| r.encode().unwrap()).collect();
    plugin.host_calls = host_calls.into();
    PluginNode::new(plugin, Role::Compute, b"", FUEL, link).unwrap()
}

fn crosshair_state(on: bool) -> Vec<u8> {
    HostRequest::CommandState {
        command: "crosshair",
        on,
    }
    .encode()
    .unwrap()
}

/// A step's answer that changes nothing.
fn unchanged() -> Response {
    Response::Changes {
        outputs: vec![Vec::new()],
        rng: Rng::new(1),
        update_again: false,
    }
}

/// Updates `node` at `time` with one bar, as a step does.
fn update_at(
    node: &mut PluginNode<TestPlugin<HostServices>>,
    time: i64,
) -> Result<Vec<Vec<Change>>, NodeError> {
    let dataset = bars(&[1.0]);
    let input = [Input {
        dataset: &dataset,
        changes: &[],
    }];
    let mut rng = Rng::new(1);
    node.update(&mut Context::new(Timestamp(time), &mut rng, true), &input)
}

fn toggle_state(bus: &crate::Bus) -> Option<bool> {
    bus.command_state(TOGGLER, "crosshair")
}

#[test]
fn a_trap_forgets_the_toggle_states_the_node_reported() {
    // Reported on at Init and off in an update, then on in an update that traps, since no
    // response is left.
    let bus = crate::Bus::new();
    let mut trapping = toggling_node(
        &bus,
        &[ports(), unchanged()],
        vec![
            vec![crosshair_state(true)],
            vec![crosshair_state(false)],
            vec![crosshair_state(true)],
        ],
    );
    assert_eq!(toggle_state(&bus), Some(true), "reported at Init");
    update_at(&mut trapping, 1).unwrap();
    assert_eq!(toggle_state(&bus), Some(false), "reported in an update");
    assert!(
        update_at(&mut trapping, 2).is_err(),
        "no response left traps"
    );
    assert_eq!(toggle_state(&bus), None, "a trap leaves the state unknown");
}

#[test]
fn an_error_answer_forgets_the_states_until_the_node_reports_again() {
    // Reported on in an update that answers with an error, then in one that succeeds.
    let bus = crate::Bus::new();
    let mut errored = toggling_node(
        &bus,
        &[ports(), Response::Error("boom".into()), unchanged()],
        vec![
            Vec::new(),
            vec![crosshair_state(true)],
            vec![crosshair_state(true)],
        ],
    );
    assert_eq!(toggle_state(&bus), None, "no report yet");
    assert!(
        update_at(&mut errored, 1).is_err(),
        "an error answer fails the update"
    );
    assert_eq!(
        toggle_state(&bus),
        None,
        "an error answer leaves the state unknown"
    );
    update_at(&mut errored, 2).unwrap();
    assert_eq!(
        toggle_state(&bus),
        Some(true),
        "the graph runs the node again, and a report after the failure holds"
    );
}

#[test]
fn a_broken_node_forgets_its_toggle_states() {
    // Reported on at Init, then OutputsFor traps, since no response is left.
    let bus = crate::Bus::new();
    let broken = toggling_node(&bus, &[ports()], vec![vec![crosshair_state(true)]]);
    assert_eq!(toggle_state(&bus), Some(true), "reported at Init");
    let _outputs = broken.outputs_for(&[schema("close")]);
    assert_eq!(toggle_state(&bus), None, "a broken node's state is unknown");
}

#[test]
fn a_link_awaits_results_until_the_node_takes_them() {
    let link = NodeLink::default();
    assert!(!link.awaits_results(), "no call was made");
    let inbox = link.inbox();
    inbox.expect(0);
    assert!(link.awaits_results(), "the call has no result yet");
    assert!(!link.has_results(), "so there is nothing to wake for");
    inbox.push(CallResult {
        id: 0,
        outcome: Ok(vec![0xc0]),
    });
    assert!(link.awaits_results(), "the node hasn't taken the result");
    link.take_results();
    assert!(!link.awaits_results(), "the node took it");
    inbox.expect(1);
    inbox.forget(1);
    assert!(!link.awaits_results(), "the plugin forgot the call");
    inbox.open_stream(2);
    assert!(!link.awaits_results(), "a stream stays open");
}

#[test]
fn a_node_is_stopped_after_a_failed_call_until_one_succeeds() {
    let changed = || Response::Changes {
        outputs: vec![Vec::new()],
        rng: Rng::new(1),
        update_again: false,
    };
    let (mut node, logs, link) = logging_node(
        &[ports(), Response::Error("no such symbol".into())],
        Vec::new(),
    );
    let dataset = bars(&[1.0]);
    let input = [Input {
        dataset: &dataset,
        changes: &[],
    }];
    let mut rng = Rng::new(1);
    let mut update = |node: &mut PluginNode<_>| {
        node.update(&mut Context::new(Timestamp(1), &mut rng, true), &input)
            .is_ok()
    };
    let reason = || link.stop_record().stopped().map(|stopped| stopped.reason);

    assert!(!update(&mut node), "the plugin's own error");
    assert_eq!(reason(), None, "it ran to its end");
    assert!(!update(&mut node), "no response left traps");
    assert!(!update(&mut node));
    assert_eq!(reason(), Some(StopReason::Crashed));
    let logged: Vec<_> = logs.take().into_iter().map(|l| l.message).collect();
    assert_eq!(logged, ["Stopped: crashed"], "once for both");

    let plugin = node.plugin.get_mut();
    plugin.responses = [vec![0xc1], changed().encode().unwrap()].into();
    assert!(!update(&mut node), "an answer that doesn't decode");
    assert_eq!(reason(), Some(StopReason::Crashed));
    assert!(update(&mut node));
    assert_eq!(reason(), None, "it runs again");
    node.plugin.get_mut().responses = [vec![0xc1]].into();
    assert!(!update(&mut node));
    assert_eq!(reason(), Some(StopReason::Crashed), "noted by itself");

    node.fuel = 0;
    node.link.stop_record().clear();
    assert!(!update(&mut node));
    assert_eq!(reason(), Some(StopReason::RanTooLong));
}
