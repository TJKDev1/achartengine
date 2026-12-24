use achart_abi::manifest::Role;
use achart_abi::{HostRequest, LogLevel, Response, encode_create, encode_drag, encode_draw};
use achart_core::Timestamp;
use achart_draw::{Command, Dash, Point};
use achart_tools::{Created, Drag, Drawn, Frame, Look, Part, Tool, ToolError};
use achart_view::{LinearScale, Span, TimeScale, XScale, YScale};
use alloc::vec;
use alloc::vec::Vec;

use super::PluginTool;
use crate::test_runtime::{RefuseHostCalls, TestPlugin, TestRuntime};
use crate::{
    Grants, HostServices, Limits, LogAuthor, LogLine, Logs, NodeLink, Plugin, PluginNode, Runtime,
    StopReason, StopRecord,
};

/// Fuel for each call. The test plugin starts with 100, and a call costs three: `alloc`, `call`
/// and `free`.
const FUEL: u64 = 50;

type TestTool = PluginTool<TestPlugin<RefuseHostCalls>>;

fn frame() -> Frame {
    Frame {
        x: XScale::Time(
            TimeScale::new(Timestamp(0), Timestamp(10), Span::new(0.0, 100.0)).unwrap(),
        ),
        y: YScale::Linear(LinearScale::new(Span::new(0.0, 1.0), Span::new(10.0, 0.0)).unwrap()),
    }
}

/// A tool whose plugin answers with `responses`, in order.
fn tool_answering(responses: &[Response], fuel: u64) -> TestTool {
    let mut plugin = TestPlugin::new();
    plugin.responses = responses.iter().map(|r| r.encode().unwrap()).collect();
    PluginTool::new(plugin, "example.line", fuel)
}

fn requests(tool: &TestTool) -> Vec<Vec<u8>> {
    tool.plugin.borrow().requests.clone()
}

fn failed(message: &str) -> ToolError {
    ToolError::Plugin(message.into())
}

#[test]
fn each_call_sends_its_request_and_returns_the_answer() {
    let created = Created {
        state: vec![1, 2, 3],
        dragging: Part::Handle(1),
    };
    let drawn = Drawn {
        commands: vec![Command::Polyline {
            stroke: achart_draw::Stroke {
                color: achart_draw::theme::ColorToken::Drawing.into(),
                width: 2.0.into(),
                dash: Dash::SOLID,
            },
            points: vec![Point::new(1.0, 2.0)],
        }],
        parts: Vec::new(),
    };
    let tool = tool_answering(
        &[
            Response::Created(created.clone()),
            Response::Dragged(vec![4]),
            Response::Drawn(drawn.clone()),
        ],
        FUEL,
    );
    assert_eq!(tool.kind(), "example.line", "the kind the app gave it");
    let frame = frame();
    let at = Point::new(5.0, 6.0);
    assert_eq!(tool.create(at, &frame), Ok(created), "create");
    let drag = Drag {
        part: Part::Body,
        from: at,
        to: Point::new(7.0, 8.0),
    };
    assert_eq!(tool.drag(&[1, 2, 3], drag, &frame), Ok(vec![4]), "drag");
    assert_eq!(tool.draw(&[4], &frame, Look::Selected), Ok(drawn), "draw");
    assert_eq!(
        requests(&tool),
        [
            encode_create(at, &frame).unwrap(),
            encode_drag(&[1, 2, 3], &drag, &frame).unwrap(),
            encode_draw(&[4], &frame, Look::Selected).unwrap(),
        ],
        "the requests, in order"
    );
}

#[test]
fn every_call_starts_with_the_same_fuel() {
    let tool = tool_answering(
        &[Response::Dragged(Vec::new()), Response::Dragged(Vec::new())],
        FUEL,
    );
    let drag = Drag {
        part: Part::Body,
        from: Point::new(0.0, 0.0),
        to: Point::new(1.0, 1.0),
    };
    for call in 0..2 {
        assert_eq!(
            tool.drag(&[], drag, &frame()),
            Ok(Vec::new()),
            "call {call}"
        );
        assert_eq!(
            tool.plugin.borrow().fuel(),
            Ok(FUEL - 3),
            "fuel after call {call}"
        );
    }
}

#[test]
fn running_out_of_fuel_fails_the_call() {
    let tool = tool_answering(&[Response::Dragged(Vec::new())], 2);
    assert_eq!(
        tool.draw(&[], &frame(), Look::Plain),
        Err(failed("plugin ran out of fuel")),
        "three calls on two fuel"
    );
}

#[test]
fn the_plugins_error_comes_back_and_leaves_the_tool_working() {
    let tool = tool_answering(
        &[
            Response::Error("not a line".into()),
            Response::Drawn(Drawn::default()),
        ],
        FUEL,
    );
    assert_eq!(
        tool.draw(&[0xc0], &frame(), Look::Plain),
        Err(failed("not a line")),
        "the plugin's message"
    );
    assert_eq!(
        tool.draw(&[], &frame(), Look::Plain),
        Ok(Drawn::default()),
        "the next call"
    );
}

#[test]
fn a_failed_call_breaks_the_tool_for_good() {
    // The test plugin traps once its responses run out.
    let record = StopRecord::default();
    let tool = tool_answering(&[], FUEL).with_stop_record(record.clone());
    let trap = failed("plugin trapped: no response left");
    assert_eq!(
        tool.draw(&[], &frame(), Look::Plain),
        Err(trap.clone()),
        "the trap"
    );
    assert_eq!(record.stopped().unwrap().reason, StopReason::Crashed);
    tool.plugin.borrow_mut().responses =
        [Response::Drawn(Drawn::default()).encode().unwrap()].into();
    assert_eq!(
        tool.draw(&[], &frame(), Look::Plain),
        Err(trap),
        "later calls fail with the same error"
    );
    assert_eq!(requests(&tool).len(), 1, "and never reach the plugin");
}

#[test]
fn an_answer_that_doesnt_decode_is_an_error_that_leaves_the_tool_working() {
    let mut plugin = TestPlugin::new();
    // An answer naming a token this host doesn't know: Dragged, then 0xc1, which is no
    // MessagePack value.
    plugin.responses = [
        vec![0x92, 5, 0xc1],
        Response::Dragged(vec![9]).encode().unwrap(),
    ]
    .into();
    let tool = PluginTool::new(plugin, "example.line", FUEL);
    let drag = Drag {
        part: Part::Body,
        from: Point::new(0.0, 0.0),
        to: Point::new(1.0, 1.0),
    };
    let Err(ToolError::Plugin(message)) = tool.drag(&[], drag, &frame()) else {
        panic!("an answer that doesn't decode fails");
    };
    assert!(
        message.starts_with("couldn't decode the plugin's answer: expected"),
        "{message}"
    );
    assert_eq!(
        tool.drag(&[], drag, &frame()),
        Ok(vec![9]),
        "the next call reaches the plugin"
    );
}

#[test]
fn an_answer_of_the_wrong_kind_is_an_error() {
    let tool = tool_answering(
        &[
            Response::Dragged(Vec::new()),
            Response::Drawn(Drawn::default()),
            Response::Created(Created {
                state: Vec::new(),
                dragging: Part::Body,
            }),
            Response::Outputs(Vec::new()),
            Response::Ports {
                inputs: Vec::new(),
                outputs: Vec::new(),
                optional_inputs: Vec::new(),
            },
            Response::Changes {
                outputs: Vec::new(),
                rng: achart_core::Rng::new(1),
                update_again: false,
            },
        ],
        FUEL,
    );
    let frame = frame();
    let drag = Drag {
        part: Part::Body,
        from: Point::new(0.0, 0.0),
        to: Point::new(1.0, 1.0),
    };
    assert_eq!(
        tool.create(Point::new(0.0, 0.0), &frame),
        Err(failed("the plugin answered Create with a dragged state")),
        "create"
    );
    assert_eq!(
        tool.drag(&[], drag, &frame),
        Err(failed("the plugin answered Drag with draw commands")),
        "drag"
    );
    assert_eq!(
        tool.draw(&[], &frame, Look::Plain),
        Err(failed("the plugin answered Draw with a new drawing")),
        "draw"
    );
    assert_eq!(
        tool.draw(&[], &frame, Look::Plain),
        Err(failed("the plugin answered Draw with output schemas")),
        "outputs"
    );
    assert_eq!(
        tool.draw(&[], &frame, Look::Plain),
        Err(failed("the plugin answered Draw with ports")),
        "ports"
    );
    assert_eq!(
        tool.draw(&[], &frame, Look::Plain),
        Err(failed("the plugin answered Draw with changes")),
        "changes"
    );
}

#[test]
fn a_tool_plugin_isnt_a_node() {
    let plugin = TestPlugin::new();
    let error = PluginNode::new(plugin, Role::Tool, b"", FUEL, NodeLink::default()).unwrap_err();
    assert_eq!(
        error.message, "a tool plugin isn't a node; run it as a tool",
        "the node refuses the role"
    );
}

#[test]
fn tool_calls_log_without_a_step() {
    let logs = Logs::new();
    let services = HostServices::new(logs.clone(), Grants::default());
    let limits = Limits {
        fuel: FUEL,
        memory_bytes: 2 * 64 * 1024,
        deadline_ticks: None,
    };
    let mut plugin = TestRuntime.instantiate(&(), limits, services).unwrap();
    let created = Created {
        state: Vec::new(),
        dragging: Part::Body,
    };
    plugin.responses = [
        Response::Created(created),
        Response::Dragged(Vec::new()),
        Response::Drawn(Drawn::default()),
    ]
    .iter()
    .map(|response| response.encode().unwrap())
    .collect();
    let log = |message| {
        HostRequest::Log {
            level: LogLevel::Info,
            message,
        }
        .encode()
        .unwrap()
    };
    plugin.host_calls = [vec![log("create")], vec![log("drag")], vec![log("draw")]].into();
    let tool = PluginTool::new(plugin, "example.line", FUEL);
    let frame = frame();
    let at = Point::new(1.0, 2.0);
    tool.create(at, &frame).unwrap();
    let drag = Drag {
        part: Part::Body,
        from: at,
        to: Point::new(3.0, 4.0),
    };
    tool.drag(&[], drag, &frame).unwrap();
    tool.draw(&[], &frame, Look::Plain).unwrap();

    let expected: Vec<LogLine> = ["create", "drag", "draw"]
        .into_iter()
        .map(|message| LogLine {
            level: LogLevel::Info,
            message: message.into(),
            step: None,
            written_at: None,
            author: LogAuthor::Plugin,
            trial: None,
            source: None,
        })
        .collect();
    assert_eq!(logs.take(), expected);
}
