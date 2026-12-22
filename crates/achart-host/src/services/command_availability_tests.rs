//! Reports of whether a command is enabled, disabled or hidden (ADR 0078).

use achart_abi::commands::{Availability, Invocation, StaticCommand, StaticCommands};
use achart_abi::manifest::{Manifest, Role};
use achart_abi::{Commands, ErrorKind, HostError, HostRequest, HostResponse};
use alloc::vec;

use super::{HostServices, Logs};
use crate::bus::InvokeError;
use crate::link::ShellMessage;
use crate::test_runtime::{TestPlugin, TestRuntime};
use crate::{Bus, Grants, InvokedBy, Limits, NodeLink, Plugin, Region, Runtime, copy_in, copy_out};

const TOOLS: &str = "test.tools";

/// `toggle-tools`, which has nothing to act on until a tool plugin is installed.
fn tools_commands() -> Commands {
    const COMMANDS: StaticCommands = StaticCommands {
        commands: &[StaticCommand::new("toggle-tools", "Toggle tools")],
        keybindings: &[],
        menu: &[],
    };
    COMMANDS.to_commands().unwrap()
}

fn services() -> HostServices {
    let manifest = Manifest {
        id: TOOLS.into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions: vec![],
        name: None,
        icon: None,
    };
    HostServices::new(Logs::new(), Grants::new(&manifest, &[]))
}

/// An instance of [`TOOLS`] built from `services`, and its link.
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

/// A node of [`TOOLS`] on `bus`, whose commands the bus has installed.
fn tools_node(bus: &Bus) -> (TestPlugin<HostServices>, NodeLink) {
    bus.install_commands(TOOLS, tools_commands());
    instance(
        services()
            .with_commands(TOOLS, tools_commands())
            .with_bus(bus.clone()),
    )
}

fn report(
    plugin: &mut TestPlugin<HostServices>,
    command: &str,
    availability: Availability,
) -> HostResponse {
    let request = HostRequest::CommandAvailability {
        command,
        availability,
    };
    let region = copy_in(plugin, &request.encode().unwrap()).unwrap();
    let results = plugin
        .call("ask_host", &[region.ptr.into(), region.len.into()])
        .unwrap();
    let answer = copy_out(plugin, Region::unpack(results[0])).unwrap();
    HostResponse::decode(&answer).unwrap()
}

fn availability(bus: &Bus) -> Availability {
    bus.command_availability(TOOLS, "toggle-tools")
}

fn invoke(bus: &Bus, by: InvokedBy) -> Result<(), InvokeError> {
    let invocation = Invocation {
        command: "toggle-tools".into(),
        point: None,
        arguments: None,
    };
    bus.invoke(TOOLS, &invocation, by)
}

#[test]
fn the_latest_report_holds_while_its_instance_runs() {
    let bus = Bus::new();
    let (mut first, first_link) = tools_node(&bus);
    assert_eq!(
        availability(&bus),
        Availability::Enabled,
        "enabled until a report"
    );
    for reported in [Availability::Hidden, Availability::Disabled] {
        assert_eq!(
            report(&mut first, "toggle-tools", reported),
            HostResponse::Done
        );
        assert_eq!(availability(&bus), reported, "{reported}");
    }
    first_link.inbox().mark_failed();
    assert_eq!(
        availability(&bus),
        Availability::Enabled,
        "a failed instance's report no longer holds"
    );
    let (mut second, second_link) = tools_node(&bus);
    assert_eq!(
        report(&mut second, "toggle-tools", Availability::Hidden),
        HostResponse::Done
    );
    drop((second, second_link));
    assert_eq!(
        availability(&bus),
        Availability::Enabled,
        "the reporting node's going enables the command again"
    );
}

#[test]
fn a_report_of_a_command_the_plugin_lacks_is_malformed() {
    let bus = Bus::new();
    let (mut node, _link) = tools_node(&bus);
    assert_eq!(
        report(&mut node, "missing", Availability::Hidden),
        HostResponse::Error(HostError {
            kind: ErrorKind::Malformed,
            message: "the plugin declares no command \"missing\"".into(),
        })
    );
    assert_eq!(
        bus.command_availability(TOOLS, "missing"),
        Availability::Enabled
    );
}

#[test]
fn installing_or_removing_the_commands_forgets_their_availability() {
    let bus = Bus::new();
    let (mut node, _link) = tools_node(&bus);
    assert_eq!(
        report(&mut node, "toggle-tools", Availability::Disabled),
        HostResponse::Done
    );
    bus.install_commands(TOOLS, tools_commands());
    assert_eq!(availability(&bus), Availability::Enabled, "installed again");
    assert_eq!(
        report(&mut node, "toggle-tools", Availability::Disabled),
        HostResponse::Done
    );
    bus.remove_commands(TOOLS);
    assert_eq!(availability(&bus), Availability::Enabled, "removed");
}

#[test]
fn the_user_cant_run_a_disabled_or_hidden_command_but_the_app_can() {
    let bus = Bus::new();
    let (mut node, _link) = tools_node(&bus);
    assert_eq!(invoke(&bus, InvokedBy::User), Ok(()), "enabled");
    for reported in [Availability::Disabled, Availability::Hidden] {
        assert_eq!(
            report(&mut node, "toggle-tools", reported),
            HostResponse::Done
        );
        assert_eq!(
            invoke(&bus, InvokedBy::User),
            Err(InvokeError::Unavailable(reported)),
            "{reported}"
        );
        assert_eq!(
            invoke(&bus, InvokedBy::App),
            Ok(()),
            "an undo still runs a {reported} command"
        );
    }
}

#[test]
fn a_shell_may_report_but_not_a_catalog_or_a_palette_instance() {
    let bus = Bus::new();
    bus.install_commands(TOOLS, tools_commands());
    let (mut shell, link) = instance(
        services()
            .with_plugin(TOOLS)
            .with_command_states(bus.clone()),
    );
    link.set_shell_message(Some(ShellMessage::View));
    assert_eq!(
        report(&mut shell, "toggle-tools", Availability::Hidden),
        HostResponse::Done
    );
    assert_eq!(availability(&bus), Availability::Hidden);

    let (mut catalog, _link) = instance(
        services()
            .with_plugin(TOOLS)
            .with_bus(bus.clone())
            .for_catalog(),
    );
    assert_eq!(
        report(&mut catalog, "toggle-tools", Availability::Disabled),
        HostResponse::Error(HostError {
            kind: ErrorKind::Denied,
            message: "a catalog serves the app, and no command reaches it".into(),
        })
    );
    let (mut palette, _link) = instance(
        services()
            .with_plugin(TOOLS)
            .with_bus(bus.clone())
            .for_palette(),
    );
    assert!(
        matches!(
            report(&mut palette, "toggle-tools", Availability::Disabled),
            HostResponse::Error(HostError {
                kind: ErrorKind::Denied,
                ..
            })
        ),
        "a palette instance reports nothing"
    );
    assert_eq!(availability(&bus), Availability::Hidden, "neither recorded");
}
