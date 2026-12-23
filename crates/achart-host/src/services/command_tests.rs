use achart_abi::commands::{
    ChartPoint, Invocation, MenuContext, StaticCommand, StaticCommands, StaticMenuEntry,
};
use achart_abi::manifest::{Manifest, Permission, Role};
use achart_abi::settings_schema::{
    InvalidSetting, InvalidSettings, Problem, StaticField, StaticGroup, StaticSettingsSchema,
};
use achart_abi::{
    CallResult, CallValue, Commands, ErrorKind, HostError, HostRequest, HostResponse, Settings,
};
use achart_core::{Licence, Timestamp};
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::error::Error as _;

use super::{HostServices, Logs};
use crate::bus::deliver_all;
use crate::test_runtime::{TestPlugin, TestRuntime};
use crate::{
    Bus, Grants, InvokeError, InvokedBy, Limits, MAX_QUEUED_BUS_MESSAGES, MAX_UNREAD_INVOCATIONS,
    MAX_UNREAD_SOCKET_EVENTS, NodeLink, Plugin, PluginCommands, Region, Runtime, Unreached,
    copy_in, copy_out,
};

const MARKER: &str = "test.marker";
const OTHER: &str = "test.other";

const MARK_AT_PARAMS: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::inputs(
    "Mark",
    &[
        StaticField::int("period", "Period", 20, 1..=500, 1),
        StaticField::text("label", "Label", "default"),
    ],
)]);

/// What a marker offers: `mark` (in a chart's menu, no parameters), `clear` (no parameters),
/// and `mark-at` (with parameters).
fn marker_commands() -> Commands {
    const MARKER_COMMANDS: StaticCommands = StaticCommands {
        commands: &[
            StaticCommand::new("mark", "Mark"),
            StaticCommand::new("clear", "Clear"),
            StaticCommand::new("mark-at", "Mark at").with_parameters(MARK_AT_PARAMS),
        ],
        keybindings: &[],
        menu: &[StaticMenuEntry {
            context: MenuContext::Chart,
            command: "mark",
        }],
    };
    MARKER_COMMANDS.to_commands().unwrap()
}

/// A node of `plugin` offering `commands`, granted `permissions`, on `bus` if there is one,
/// and its link.
fn node_on(
    bus: Option<&Bus>,
    plugin: &str,
    commands: Commands,
    permissions: &[Permission],
) -> (TestPlugin<HostServices>, NodeLink) {
    let manifest = Manifest {
        id: plugin.into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions: permissions.to_vec(),
        name: None,
        icon: None,
    };
    let mut host = HostServices::new(Logs::new(), Grants::new(&manifest, permissions))
        .with_commands(plugin, commands);
    if let Some(bus) = bus {
        host = host.with_bus(bus.clone());
    }
    let link = host.link();
    link.read_licence().set(Some(Licence::default()));
    let limits = Limits {
        fuel: 1_000_000,
        memory_bytes: 2 * 64 * 1024,
        deadline_ticks: None,
    };
    let plugin = TestRuntime.instantiate(&(), limits, host).unwrap();
    (plugin, link)
}

/// A marker node on `bus`, handling its commands with call 0.
fn handling_marker(bus: &Bus) -> (TestPlugin<HostServices>, NodeLink) {
    let (mut node, link) = node_on(Some(bus), MARKER, marker_commands(), &[]);
    assert_eq!(
        call(&mut node, &HostRequest::HandleCommands),
        HostResponse::Pending { id: 0 }
    );
    (node, link)
}

fn call(plugin: &mut TestPlugin<HostServices>, request: &HostRequest<'_>) -> HostResponse {
    let region = copy_in(plugin, &request.encode().unwrap()).unwrap();
    let results = plugin
        .call("ask_host", &[region.ptr.into(), region.len.into()])
        .unwrap();
    let answer = copy_out(plugin, Region::unpack(results[0])).unwrap();
    HostResponse::decode(&answer).unwrap()
}

fn refused(kind: ErrorKind, message: &str) -> HostResponse {
    HostResponse::Error(HostError {
        kind,
        message: message.into(),
    })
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

fn invocation_with_arguments(
    command: &str,
    point: Option<(i64, f64)>,
    arguments: Settings,
) -> Invocation {
    Invocation {
        arguments: Some(arguments),
        ..invocation(command, point)
    }
}

/// The result of handle-commands call `id` that carries `invocation`.
fn invoked(id: u64, invocation: &Invocation) -> CallResult {
    CallResult {
        id,
        outcome: Ok(invocation.encode().unwrap()),
    }
}

#[test]
fn the_app_lists_the_installed_commands_by_plugin_id() {
    let bus = Bus::new();
    bus.install_commands(MARKER, marker_commands());
    bus.install_commands("test.empty", Commands::default());
    bus.install_commands("test.alpha", marker_commands());
    let listed = |bus: &Bus| -> Vec<String> {
        bus.commands()
            .into_iter()
            .map(|listed| listed.plugin)
            .collect()
    };
    assert_eq!(
        listed(&bus),
        ["test.alpha", MARKER],
        "in id order, without a plugin that offers none"
    );
    assert_eq!(
        bus.commands().first(),
        Some(&PluginCommands {
            plugin: "test.alpha".into(),
            commands: marker_commands(),
        })
    );
    bus.install_commands("test.alpha", Commands::default());
    assert_eq!(listed(&bus), [MARKER], "installing none forgets them");
    bus.remove_commands(MARKER);
    assert_eq!(listed(&bus), Vec::<String>::new());
}

#[test]
fn an_invocation_reaches_every_handling_node_of_its_plugin_at_the_delivery() {
    let bus = Bus::new();
    bus.install_commands(MARKER, marker_commands());
    bus.install_commands(OTHER, marker_commands());
    let (_first, first) = handling_marker(&bus);
    let (_second, second) = handling_marker(&bus);
    let (mut other, other_link) = node_on(Some(&bus), OTHER, marker_commands(), &[]);
    assert_eq!(
        call(&mut other, &HostRequest::HandleCommands),
        HostResponse::Pending { id: 0 }
    );
    let mark = invocation("mark", Some((5, 101.5)));
    let clear = invocation("clear", None);

    bus.invoke(MARKER, &mark, InvokedBy::User).unwrap();
    bus.invoke(MARKER, &clear, InvokedBy::User).unwrap();
    assert!(!first.has_results(), "nothing before the delivery");
    deliver_all(&bus);
    for link in [&first, &second] {
        assert_eq!(
            link.take_results(),
            [invoked(0, &mark), invoked(0, &clear)],
            "in the order the app ran them"
        );
    }
    assert!(!other_link.has_results(), "another plugin's node gets none");
}

#[test]
fn invoke_node_reaches_only_that_node() {
    let bus = Bus::new();
    bus.install_commands(MARKER, marker_commands());
    let (_first, first) = handling_marker(&bus);
    let (_second, second) = handling_marker(&bus);
    let clear = invocation("clear", None);
    bus.invoke_node(MARKER, &second, &clear, InvokedBy::User)
        .unwrap();
    deliver_all(&bus);
    assert!(!first.has_results());
    assert_eq!(second.take_results(), [invoked(0, &clear)]);
}

#[test]
fn the_bus_refuses_a_command_the_plugin_doesnt_offer() {
    let bus = Bus::new();
    bus.install_commands(MARKER, marker_commands());
    let (_node, link) = handling_marker(&bus);
    assert_eq!(
        bus.invoke(MARKER, &invocation("delete", None), InvokedBy::User),
        Err(InvokeError::UnknownCommand)
    );
    assert_eq!(
        bus.invoke(OTHER, &invocation("mark", None), InvokedBy::User),
        Err(InvokeError::UnknownCommand),
        "a plugin that isn't installed"
    );
    assert_eq!(
        bus.invoke_node(MARKER, &link, &invocation("delete", None), InvokedBy::User),
        Err(InvokeError::UnknownCommand)
    );
    deliver_all(&bus);
    assert!(!link.has_results());
}

#[test]
fn an_invocation_waits_in_the_bus_queue() {
    let bus = Bus::new();
    bus.install_commands(MARKER, marker_commands());
    for _ in 0..MAX_QUEUED_BUS_MESSAGES {
        bus.publish("alert", Vec::new()).unwrap();
    }
    assert_eq!(
        bus.invoke(MARKER, &invocation("mark", None), InvokedBy::User),
        Err(InvokeError::Full)
    );
    deliver_all(&bus);
    assert_eq!(
        bus.invoke(MARKER, &invocation("mark", None), InvokedBy::User),
        Ok(())
    );
}

#[test]
fn invocations_and_messages_arrive_in_the_order_they_were_sent() {
    let bus = Bus::new();
    bus.install_commands(MARKER, marker_commands());
    let permission = Permission::Bus {
        publish: Vec::new(),
        subscribe: vec!["crosshair.1".into()],
    };
    let (mut node, link) = node_on(Some(&bus), MARKER, marker_commands(), &[permission]);
    assert_eq!(
        call(
            &mut node,
            &HostRequest::Subscribe {
                topic: "crosshair.1"
            }
        ),
        HostResponse::Pending { id: 0 }
    );
    assert_eq!(
        call(&mut node, &HostRequest::HandleCommands),
        HostResponse::Pending { id: 1 }
    );
    let mark = invocation("mark", None);
    bus.publish("crosshair.1", vec![1]).unwrap();
    bus.invoke(MARKER, &mark, InvokedBy::User).unwrap();
    bus.publish("crosshair.1", vec![2]).unwrap();
    deliver_all(&bus);
    let message = |bytes: Vec<u8>| CallResult {
        id: 0,
        outcome: Ok(bytes.encode().unwrap()),
    };
    assert_eq!(
        link.take_results(),
        [message(vec![1]), invoked(1, &mark), message(vec![2])]
    );
}

#[test]
fn a_node_full_of_messages_still_takes_an_invocation() {
    let bus = Bus::new();
    bus.install_commands(MARKER, marker_commands());
    let permission = Permission::Bus {
        publish: Vec::new(),
        subscribe: vec!["crosshair.1".into()],
    };
    let (mut node, link) = node_on(Some(&bus), MARKER, marker_commands(), &[permission]);
    let subscribe = HostRequest::Subscribe {
        topic: "crosshair.1",
    };
    assert_eq!(call(&mut node, &subscribe), HostResponse::Pending { id: 0 });
    assert_eq!(
        call(&mut node, &HostRequest::HandleCommands),
        HostResponse::Pending { id: 1 }
    );
    for _ in 0..MAX_UNREAD_SOCKET_EVENTS {
        bus.publish("crosshair.1", vec![1]).unwrap();
    }
    deliver_all(&bus);
    let mark = invocation("mark", None);
    bus.invoke(MARKER, &mark, InvokedBy::User).unwrap();
    bus.publish("crosshair.1", vec![2]).unwrap();
    deliver_all(&bus);
    let results = link.take_results();
    let [.., invocation, message] = results.as_slice() else {
        panic!("too few results: {}", results.len());
    };
    assert_eq!(invocation, &invoked(1, &mark), "the command arrives");
    assert!(
        matches!(
            message,
            CallResult {
                id: 0,
                outcome: Err(HostError {
                    kind: ErrorKind::TooLarge,
                    ..
                }),
            }
        ),
        "the messages' limit still holds: {message:?}"
    );
}

#[test]
fn invocations_leave_the_messages_their_limit() {
    let bus = Bus::new();
    bus.install_commands(MARKER, marker_commands());
    let permission = Permission::Bus {
        publish: Vec::new(),
        subscribe: vec!["crosshair.1".into()],
    };
    let (mut node, link) = node_on(Some(&bus), MARKER, marker_commands(), &[permission]);
    let subscribe = HostRequest::Subscribe {
        topic: "crosshair.1",
    };
    assert_eq!(call(&mut node, &subscribe), HostResponse::Pending { id: 0 });
    assert_eq!(
        call(&mut node, &HostRequest::HandleCommands),
        HostResponse::Pending { id: 1 }
    );
    // The bus's queue holds as many messages as the node may, so the invocation goes first.
    bus.invoke(MARKER, &invocation("mark", None), InvokedBy::User)
        .unwrap();
    deliver_all(&bus);
    for _ in 0..MAX_UNREAD_SOCKET_EVENTS {
        bus.publish("crosshair.1", vec![1]).unwrap();
    }
    deliver_all(&bus);
    let results = link.take_results();
    assert_eq!(results.len(), MAX_UNREAD_SOCKET_EVENTS + 1);
    assert!(
        results.iter().all(|result| result.outcome.is_ok()),
        "every message arrives beside the invocation"
    );
}

#[test]
fn handling_commands_needs_commands_and_a_bus_and_happens_once() {
    let bus = Bus::new();
    let (mut without, _link) = node_on(Some(&bus), MARKER, Commands::default(), &[]);
    assert_eq!(
        call(&mut without, &HostRequest::HandleCommands),
        refused(
            ErrorKind::Denied,
            "the plugin's commands section declares no command"
        )
    );
    let (mut no_bus, _link) = node_on(None, MARKER, marker_commands(), &[]);
    assert_eq!(
        call(&mut no_bus, &HostRequest::HandleCommands),
        refused(ErrorKind::Failed, "the app gives plugins no bus")
    );
    let (mut node, _link) = handling_marker(&bus);
    assert_eq!(
        call(&mut node, &HostRequest::HandleCommands),
        refused(
            ErrorKind::Malformed,
            "the node already handles its commands"
        )
    );
}

#[test]
fn forgetting_the_call_stops_the_invocations() {
    let bus = Bus::new();
    bus.install_commands(MARKER, marker_commands());
    let (mut node, link) = handling_marker(&bus);
    assert_eq!(
        call(&mut node, &HostRequest::Forget { id: 0 }),
        HostResponse::Done
    );
    deliver_all(&bus);
    assert_eq!(
        bus.handler_count(),
        0,
        "a delivery drops the handler, even with nothing to deliver"
    );
    bus.invoke(MARKER, &invocation("mark", None), InvokedBy::User)
        .unwrap();
    deliver_all(&bus);
    assert!(!link.has_results(), "the forgotten call gets nothing");
    assert_eq!(bus.handler_count(), 0, "and the bus dropped it");
    assert_eq!(
        call(&mut node, &HostRequest::HandleCommands),
        HostResponse::Pending { id: 1 },
        "the node may handle them again"
    );
    bus.invoke(MARKER, &invocation("clear", None), InvokedBy::User)
        .unwrap();
    deliver_all(&bus);
    assert_eq!(
        link.take_results(),
        [invoked(1, &invocation("clear", None))]
    );
}

#[test]
fn a_removed_node_gets_no_invocations() {
    let bus = Bus::new();
    bus.install_commands(MARKER, marker_commands());
    let (node, link) = handling_marker(&bus);
    drop(node);
    drop(link);
    bus.invoke(MARKER, &invocation("mark", None), InvokedBy::User)
        .unwrap();
    deliver_all(&bus);
    assert_eq!(bus.handler_count(), 0);
}

#[test]
fn a_node_that_falls_behind_loses_its_handling() {
    let bus = Bus::new();
    bus.install_commands(MARKER, marker_commands());
    let (mut node, link) = handling_marker(&bus);
    let mark = invocation("mark", None);
    for _ in 0..=MAX_UNREAD_INVOCATIONS {
        bus.invoke(MARKER, &mark, InvokedBy::User).unwrap();
    }
    assert_eq!(
        bus.deliver(),
        [unreached(MARKER, &mark, InvokedBy::User)],
        "the one past the limit reached no node"
    );
    let results = link.take_results();
    assert_eq!(results.len(), MAX_UNREAD_INVOCATIONS + 1);
    assert!(
        results
            .iter()
            .rev()
            .skip(1)
            .all(|result| result.outcome.is_ok()),
        "as many as the limit arrive"
    );
    assert!(
        matches!(
            results.last(),
            Some(CallResult {
                outcome: Err(HostError {
                    kind: ErrorKind::TooLarge,
                    ..
                }),
                ..
            })
        ),
        "the last one fails the call: {:?}",
        results.last()
    );
    assert_eq!(
        call(&mut node, &HostRequest::HandleCommands),
        HostResponse::Pending { id: 1 },
        "the failed call no longer counts as handling"
    );
}

#[test]
fn a_plugin_that_offers_commands_is_journaled() {
    let (_node, with) = node_on(None, MARKER, marker_commands(), &[]);
    assert!(with.journaled());
    let (_node, without) = node_on(None, MARKER, Commands::default(), &[]);
    assert!(!without.journaled());
}

#[test]
fn invoke_errors_say_why() {
    assert_eq!(
        InvokeError::UnknownCommand.to_string(),
        "the plugin offers no such command",
        "unknown command message"
    );
    assert!(
        InvokeError::UnknownCommand.source().is_none(),
        "unknown command has no source"
    );
    assert_eq!(
        InvokeError::UnexpectedArguments.to_string(),
        "the command takes no arguments",
        "unexpected arguments message"
    );
    assert!(
        InvokeError::UnexpectedArguments.source().is_none(),
        "unexpected arguments has no source"
    );
    let invalid = InvalidSettings {
        invalid: vec![InvalidSetting {
            name: "period".into(),
            problem: Problem::Missing,
        }],
    };
    let error = InvokeError::InvalidArguments(invalid.clone());
    assert_eq!(
        error.to_string(),
        alloc::format!("invalid command arguments: {invalid}"),
        "invalid arguments message"
    );
    assert!(error.source().is_some(), "invalid arguments exposes source");
    assert_eq!(
        InvokeError::Full.to_string(),
        "the bus holds as many messages as it may until the next delivery",
        "full message"
    );
    assert!(InvokeError::Full.source().is_none(), "full has no source");
}

#[test]
fn invocations_carry_arguments_only_when_command_declares_parameters() {
    let bus = Bus::new();
    bus.install_commands(MARKER, marker_commands());
    let (_node, link) = handling_marker(&bus);

    let valid_args = Settings::new()
        .with("period", 50_i64)
        .with("label", "pivot");
    let with_args = invocation_with_arguments("mark-at", Some((10, 42.5)), valid_args.clone());
    let without_args = invocation("mark-at", None);
    bus.invoke(MARKER, &with_args, InvokedBy::User).unwrap();
    bus.invoke(MARKER, &without_args, InvokedBy::User).unwrap();
    deliver_all(&bus);
    let results = link.take_results();
    assert_eq!(
        results,
        [invoked(0, &with_args), invoked(0, &without_args)],
        "parameterized command receives both 3-field arguments and 2-field chord invocations"
    );
    let first_bytes = results[0].outcome.as_ref().unwrap();
    let second_bytes = results[1].outcome.as_ref().unwrap();
    assert_eq!(
        first_bytes.first(),
        Some(&0x93),
        "with arguments encodes as 3-element array"
    );
    assert_eq!(
        second_bytes.first(),
        Some(&0x92),
        "without arguments encodes as 2-element array"
    );
    assert_eq!(
        Invocation::decode(first_bytes),
        Ok(with_args),
        "arguments round-trip across the bus"
    );
    assert_eq!(
        Invocation::decode(second_bytes),
        Ok(without_args),
        "no arguments round-trip across the bus"
    );
}

#[test]
fn the_bus_refuses_arguments_for_a_command_without_parameters() {
    let bus = Bus::new();
    bus.install_commands(MARKER, marker_commands());
    let (_node, link) = handling_marker(&bus);

    for args in [Settings::new(), Settings::new().with("period", 20_i64)] {
        assert_eq!(
            bus.invoke(
                MARKER,
                &invocation_with_arguments("mark", None, args.clone()),
                InvokedBy::User
            ),
            Err(InvokeError::UnexpectedArguments),
            "invoke refuses arguments on command without parameters"
        );
        assert_eq!(
            bus.invoke_node(
                MARKER,
                &link,
                &invocation_with_arguments("mark", None, args),
                InvokedBy::User
            ),
            Err(InvokeError::UnexpectedArguments),
            "invoke_node refuses arguments on command without parameters"
        );
    }
    assert_eq!(
        bus.invoke(
            MARKER,
            &invocation_with_arguments("delete", None, Settings::new()),
            InvokedBy::User
        ),
        Err(InvokeError::UnknownCommand),
        "unknown command fails before argument check"
    );
    deliver_all(&bus);
    assert!(
        !link.has_results(),
        "no refused invocation reaches the node"
    );
}

#[test]
fn the_bus_refuses_invalid_command_arguments() {
    let bus = Bus::new();
    bus.install_commands(MARKER, marker_commands());
    let (_node, link) = handling_marker(&bus);

    let bad_cases = [
        ("missing all", Settings::new(), "period", Problem::Missing),
        (
            "missing one",
            Settings::new().with("period", 20_i64),
            "label",
            Problem::Missing,
        ),
        (
            "unknown field",
            Settings::new()
                .with("period", 20_i64)
                .with("label", "ok")
                .with("extra", true),
            "extra",
            Problem::Unknown,
        ),
        (
            "wrong type",
            Settings::new().with("period", "20").with("label", "ok"),
            "period",
            Problem::WrongType {
                expected: "an integer",
            },
        ),
        (
            "out of range",
            Settings::new().with("period", 501_i64).with("label", "ok"),
            "period",
            Problem::IntOutOfRange { min: 1, max: 500 },
        ),
    ];
    for (label, args, field, problem) in bad_cases {
        let inv = invocation_with_arguments("mark-at", None, args);
        assert!(
            matches!(
                bus.invoke(MARKER, &inv, InvokedBy::User),
                Err(InvokeError::InvalidArguments(ref invalid))
                    if invalid.invalid.iter().any(|item| item.name == field && item.problem == problem)
            ),
            "{label}: invoke refuses invalid arguments"
        );
        assert!(
            matches!(
                bus.invoke_node(MARKER, &link, &inv, InvokedBy::User),
                Err(InvokeError::InvalidArguments(_))
            ),
            "{label}: invoke_node refuses invalid arguments"
        );
    }
    deliver_all(&bus);
    assert!(
        !link.has_results(),
        "no refused invocation reaches the node"
    );
}

fn unreached(plugin: &str, invocation: &Invocation, by: InvokedBy) -> Unreached {
    Unreached {
        plugin: plugin.into(),
        invocation: invocation.clone(),
        by,
    }
}

/// The delivery returns who started each, so the app tells them rather than the user.
#[test]
fn the_delivery_returns_the_invocations_that_reached_no_node() {
    let bus = Bus::new();
    bus.install_commands(MARKER, marker_commands());
    bus.install_commands(OTHER, marker_commands());
    let (_node, link) = handling_marker(&bus);
    let mark = invocation("mark", None);
    let clear = invocation("clear", None);
    bus.invoke(OTHER, &mark, InvokedBy::DeveloperTool).unwrap();
    bus.invoke(MARKER, &mark, InvokedBy::User).unwrap();
    bus.invoke(OTHER, &clear, InvokedBy::App).unwrap();
    assert_eq!(
        bus.deliver(),
        [
            unreached(OTHER, &mark, InvokedBy::DeveloperTool),
            unreached(OTHER, &clear, InvokedBy::App),
        ],
        "the other plugin has no node, in the order the app ran them"
    );
    assert_eq!(link.take_results(), [invoked(0, &mark)]);
    assert_eq!(bus.deliver(), [], "each delivery returns its own");
}

#[test]
fn an_invocation_for_one_node_reaches_no_node_if_that_one_doesnt_handle_commands() {
    let bus = Bus::new();
    bus.install_commands(MARKER, marker_commands());
    let (_handling, handling) = handling_marker(&bus);
    let (_idle, idle) = node_on(Some(&bus), MARKER, marker_commands(), &[]);
    let clear = invocation("clear", None);
    bus.invoke_node(MARKER, &idle, &clear, InvokedBy::DeveloperTool)
        .unwrap();
    assert_eq!(
        bus.deliver(),
        [unreached(MARKER, &clear, InvokedBy::DeveloperTool)]
    );
    assert!(!handling.has_results());
}

#[test]
fn an_invocation_reaches_no_node_once_its_node_is_gone() {
    let bus = Bus::new();
    bus.install_commands(MARKER, marker_commands());
    let (node, link) = handling_marker(&bus);
    drop((node, link));
    let mark = invocation("mark", None);
    bus.invoke(MARKER, &mark, InvokedBy::User).unwrap();
    assert_eq!(bus.deliver(), [unreached(MARKER, &mark, InvokedBy::User)]);
}
