//! Reports of a toggle command's on state (ADR 0078).

use achart_abi::commands::{CommandFlags, StaticCommand, StaticCommands};
use achart_abi::manifest::{Manifest, Role};
use achart_abi::{Commands, ErrorKind, HostError, HostRequest, HostResponse};
use alloc::vec;

use super::{HostServices, Logs};
use crate::link::{PanelMessage, ShellMessage};
use crate::test_runtime::{TestPlugin, TestRuntime};
use crate::{Bus, Grants, Limits, NodeLink, Plugin, Region, Runtime, copy_in, copy_out};

const TOGGLER: &str = "test.toggler";

/// `crosshair`, a toggle, and `mark`, which isn't one.
fn toggler_commands() -> Commands {
    const COMMANDS: StaticCommands = StaticCommands {
        commands: &[
            StaticCommand::new("crosshair", "Crosshair").with_flags(CommandFlags::TOGGLE),
            StaticCommand::new("mark", "Mark"),
        ],
        keybindings: &[],
        menu: &[],
    };
    COMMANDS.to_commands().unwrap()
}

/// An instance of [`TOGGLER`] built from `services`, and its link.
fn instance(services: HostServices) -> (TestPlugin<HostServices>, NodeLink) {
    let link = services.link();
    let limits = Limits {
        fuel: 1_000_000,
        memory_bytes: 2 * 64 * 1024,
        deadline_ticks: None,
    };
    (
        TestRuntime.instantiate(&(), limits, services).unwrap(),
        link,
    )
}

fn services() -> HostServices {
    let manifest = Manifest {
        id: TOGGLER.into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions: vec![],
        name: None,
        icon: None,
    };
    HostServices::new(Logs::new(), Grants::new(&manifest, &[]))
}

/// A node of [`TOGGLER`] on `bus`, whose commands the bus has installed.
fn node(bus: &Bus) -> (TestPlugin<HostServices>, NodeLink) {
    bus.install_commands(TOGGLER, toggler_commands());
    instance(
        services()
            .with_commands(TOGGLER, toggler_commands())
            .with_bus(bus.clone()),
    )
}

fn call(plugin: &mut TestPlugin<HostServices>, request: &HostRequest<'_>) -> HostResponse {
    let region = copy_in(plugin, &request.encode().unwrap()).unwrap();
    let results = plugin
        .call("ask_host", &[region.ptr.into(), region.len.into()])
        .unwrap();
    let answer = copy_out(plugin, Region::unpack(results[0])).unwrap();
    HostResponse::decode(&answer).unwrap()
}

fn report(plugin: &mut TestPlugin<HostServices>, command: &str, on: bool) -> HostResponse {
    call(plugin, &HostRequest::CommandState { command, on })
}

fn refused(kind: ErrorKind, message: &str) -> HostResponse {
    HostResponse::Error(HostError {
        kind,
        message: message.into(),
    })
}

#[test]
fn the_latest_report_holds_while_its_instance_runs() {
    let bus = Bus::new();
    let (mut first, first_link) = node(&bus);
    let (mut second, second_link) = node(&bus);
    assert_eq!(
        bus.command_state(TOGGLER, "crosshair"),
        None,
        "no report yet"
    );

    assert_eq!(report(&mut first, "crosshair", true), HostResponse::Done);
    assert_eq!(bus.command_state(TOGGLER, "crosshair"), Some(true));
    assert_eq!(report(&mut first, "crosshair", false), HostResponse::Done);
    assert_eq!(bus.command_state(TOGGLER, "crosshair"), Some(false));
    assert_eq!(report(&mut second, "crosshair", true), HostResponse::Done);
    assert_eq!(
        bus.command_state(TOGGLER, "crosshair"),
        Some(true),
        "the later report of either node holds"
    );
    assert_eq!(bus.command_state("test.other", "crosshair"), None);

    drop((first, first_link));
    assert_eq!(
        bus.command_state(TOGGLER, "crosshair"),
        Some(true),
        "the first node's going leaves the second's report"
    );
    drop((second, second_link));
    assert_eq!(
        bus.command_state(TOGGLER, "crosshair"),
        None,
        "the reporting node's going leaves the state unknown"
    );
}

#[test]
fn a_report_of_a_command_that_isnt_a_toggle_is_malformed_and_records_nothing() {
    let bus = Bus::new();
    let (mut node, _link) = node(&bus);
    for command in ["mark", "missing"] {
        assert_eq!(
            report(&mut node, command, true),
            refused(
                ErrorKind::Malformed,
                &alloc::format!("the plugin declares no toggle command \"{command}\"")
            ),
            "{command}"
        );
        assert_eq!(bus.command_state(TOGGLER, command), None, "{command}");
    }
    assert_eq!(
        report(&mut node, "crosshair", true),
        HostResponse::Done,
        "the node reports after a refusal"
    );
}

#[test]
fn installing_or_removing_the_commands_forgets_their_states() {
    let bus = Bus::new();
    let (mut node, _link) = node(&bus);
    assert_eq!(report(&mut node, "crosshair", true), HostResponse::Done);
    bus.install_commands(TOGGLER, toggler_commands());
    assert_eq!(
        bus.command_state(TOGGLER, "crosshair"),
        None,
        "installed again"
    );
    assert_eq!(report(&mut node, "crosshair", true), HostResponse::Done);
    bus.remove_commands(TOGGLER);
    assert_eq!(bus.command_state(TOGGLER, "crosshair"), None, "removed");
    assert_eq!(
        report(&mut node, "crosshair", true),
        refused(
            ErrorKind::Malformed,
            "the plugin declares no toggle command \"crosshair\""
        ),
        "a removed plugin's commands are no toggles"
    );
}

#[test]
fn reporting_needs_a_bus_and_a_node_or_shell() {
    let (mut no_bus, _link) = instance(services().with_commands(TOGGLER, toggler_commands()));
    assert_eq!(
        report(&mut no_bus, "crosshair", true),
        refused(ErrorKind::Failed, "the app keeps no command reports")
    );

    let bus = Bus::new();
    bus.install_commands(TOGGLER, toggler_commands());
    let (mut catalog, _link) = instance(
        services()
            .with_plugin(TOGGLER)
            .with_bus(bus.clone())
            .for_catalog(),
    );
    assert_eq!(
        report(&mut catalog, "crosshair", true),
        refused(
            ErrorKind::Denied,
            "a catalog serves the app, and no command reaches it"
        )
    );
    let (mut palette, _link) = instance(
        services()
            .with_plugin(TOGGLER)
            .with_bus(bus.clone())
            .for_palette(),
    );
    assert_eq!(
        report(&mut palette, "crosshair", true),
        refused(
            ErrorKind::Denied,
            "a palette instance serves the app and takes no other part in the bus"
        )
    );
    assert_eq!(bus.command_state(TOGGLER, "crosshair"), None);
}

#[test]
fn the_shell_reports_during_any_message_without_a_bus() {
    let bus = Bus::new();
    bus.install_commands(TOGGLER, toggler_commands());
    let (mut shell, link) = instance(
        services()
            .with_plugin(TOGGLER)
            .with_command_states(bus.clone()),
    );
    for (message, on) in [
        (ShellMessage::Start, true),
        (ShellMessage::View, false),
        (ShellMessage::Input { acts: false }, true),
    ] {
        link.set_shell_message(Some(message));
        assert_eq!(report(&mut shell, "crosshair", on), HostResponse::Done);
        assert_eq!(bus.command_state(TOGGLER, "crosshair"), Some(on));
    }
    assert!(
        matches!(
            call(
                &mut shell,
                &HostRequest::Publish {
                    topic: "alert",
                    message: b""
                }
            ),
            HostResponse::Error(HostError {
                kind: ErrorKind::Denied,
                ..
            })
        ),
        "the states' bus lets the shell publish nothing"
    );
    link.set_shell_message(None);
    link.inbox().mark_failed();
    assert_eq!(
        bus.command_state(TOGGLER, "crosshair"),
        None,
        "a failed shell's report no longer holds"
    );
}

#[test]
fn a_panel_reports_during_an_input_but_not_while_it_draws() {
    let bus = Bus::new();
    let (mut panel, link) = node(&bus);
    link.set_panel_message(Some(PanelMessage::View));
    assert_eq!(
        report(&mut panel, "crosshair", true),
        refused(
            ErrorKind::Denied,
            "a panel makes only log and measure calls while it lays out, draws or takes app data"
        )
    );
    link.set_panel_message(Some(PanelMessage::Input));
    assert_eq!(report(&mut panel, "crosshair", true), HostResponse::Done);
    assert_eq!(bus.command_state(TOGGLER, "crosshair"), Some(true));
}
