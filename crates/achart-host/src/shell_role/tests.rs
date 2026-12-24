use achart_abi::commands::{Availability, Chord, ChordKey, MenuContext};
use achart_abi::palette::Scope;
use achart_abi::panel::{Cursor, Event, Handled, PanelResponse, ThemeValues};
use achart_abi::shell::{
    ChartHeader, CommandName, Installed, InstalledCommand, Item, KeyboardTarget, LayoutPart,
    PanelPlugin, ShellCall, ShellCallAnswer, ShellCommand, ShellInput, ShellRequest, ShellResponse,
    ShellViewed, ToolPlugin, WindowChart, WindowPanel, WindowView, ZoneLabel,
};
use achart_abi::{CallValue, ErrorKind, HostError, HostRequest, HostResponse, LogLevel};
use achart_core::{ChartId, WindowId};
use achart_draw::Rect;
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, PointerEvent,
    TextEvent, WheelDelta, WheelEvent,
};
use achart_draw::text::{Measure, Metrics, Run};
use achart_draw::theme::{FontToken, WeightToken};
use achart_draw::{Font, Point, Weight};
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::{MAX_SHELL_STATE_BYTES, PluginShell, ShellActions, ShellCallError, ShellFailure};
use crate::test_runtime::{TestPlugin, TestRuntime};
use crate::{
    Grants, HostServices, InvokedBy, Limits, Logs, Plugin, PluginError, Runtime, StopReason,
};

/// Fuel for each message and its host calls: `alloc`, `call` and `free` cost one each, and each
/// host call two more.
const FUEL: u64 = 20;

/// Measures every run as one pixel wide.
struct OnePixel;

impl Measure for OnePixel {
    fn measure(&self, _run: &Run<'_>) -> Metrics {
        Metrics {
            advance: 1.0,
            ascent: 1.0,
            descent: 0.0,
            boundaries: Vec::new(),
        }
    }
}

/// The app's side: records each call it carries out and answers with `answer`, or the answer
/// the call's kind needs.
#[derive(Default)]
struct Recorder {
    calls: Vec<String>,
    answer: Option<Result<ShellCallAnswer, HostError>>,
}

impl ShellActions for Recorder {
    fn act(&mut self, call: ShellCall<'_>) -> Result<ShellCallAnswer, HostError> {
        self.calls.push(format!("{call:?}"));
        self.answer.clone().unwrap_or(Ok(match call.answer() {
            ShellCallAnswer::Window(_) => ShellCallAnswer::Window(WindowId(6)),
            ShellCallAnswer::Node(_) => ShellCallAnswer::Node(7),
            ShellCallAnswer::Chart(_) => ShellCallAnswer::Chart(ChartId(8)),
            ShellCallAnswer::Done => ShellCallAnswer::Done,
        }))
    }
}

struct Fixture {
    shell: PluginShell<TestPlugin<HostServices>>,
    actions: Rc<RefCell<Recorder>>,
}

impl Fixture {
    /// A shell whose plugin answers with `responses`, each message on [`FUEL`].
    fn new(responses: &[ShellResponse]) -> Self {
        let actions = Rc::new(RefCell::new(Recorder::default()));
        let services = HostServices::new(Logs::new(), Grants::default())
            .with_measure(Rc::new(OnePixel))
            .with_shell(Rc::<RefCell<Recorder>>::clone(&actions));
        Self::with_services(services, responses, actions)
    }

    fn with_services(
        services: HostServices,
        responses: &[ShellResponse],
        actions: Rc<RefCell<Recorder>>,
    ) -> Self {
        let link = services.link();
        let limits = Limits {
            fuel: FUEL,
            memory_bytes: 1 << 17,
            deadline_ticks: None,
        };
        let mut plugin = TestRuntime.instantiate(&(), limits, services).unwrap();
        plugin.responses = responses
            .iter()
            .map(|response| response.encode().unwrap())
            .collect();
        Self {
            shell: PluginShell::new(plugin, link, FUEL),
            actions,
        }
    }

    /// Queues the host calls the plugin makes in its next answers, one list for each.
    fn calls(&mut self, calls: Vec<Vec<HostRequest<'_>>>) {
        self.shell.plugin.host_calls = calls
            .into_iter()
            .map(|calls| calls.iter().map(|call| call.encode().unwrap()).collect())
            .collect();
    }

    /// The host's answers to the plugin's calls, decoded.
    fn answers(&self) -> Vec<HostResponse> {
        self.shell
            .plugin
            .host_answers
            .iter()
            .map(|answer| HostResponse::decode(answer).unwrap())
            .collect()
    }

    fn requests(&self) -> Vec<ShellRequest> {
        self.shell
            .plugin
            .requests
            .iter()
            .map(|request| ShellRequest::decode(request).unwrap())
            .collect()
    }

    fn acted(&self) -> Vec<String> {
        self.actions.borrow().calls.clone()
    }
}

fn rect(x: f32) -> Rect {
    Rect {
        x,
        y: 0.0,
        width: 10.0,
        height: 10.0,
    }
}

fn window_view() -> WindowView {
    WindowView {
        window: WindowId(1),
        width: 800.0,
        height: 600.0,
        content: rect(0.0),
        title_bar: None,
        charts: vec![WindowChart {
            id: ChartId(2),
            symbol: "BTCUSDT".into(),
            timeframe: "1h".into(),
            link: None,
            readout: Some(achart_view::Readout {
                value: "1".into(),
                change: None,
            }),
            source: None,
            part: LayoutPart::WHOLE,
        }],
        panels: vec![WindowPanel {
            node: 3,
            plugin: "achart.watchlist".into(),
            title: "Watchlist".into(),
        }],
        active: Some(ChartId(2)),
        hovered: None,
        keyboard: KeyboardTarget::Shell,
        zone: ZoneLabel::utc(),
    }
}

fn viewed(items: Vec<Item>) -> ShellResponse {
    ShellResponse::Viewed(ShellViewed {
        items,
        text_area: None,
    })
}

fn pointer(action: PointerAction) -> ShellInput {
    ShellInput {
        window: WindowId(1),
        event: Event::Input(Input::Pointer(PointerEvent {
            action,
            point: Point::new(1.0, 1.0),
            modifiers: Modifiers::NONE,
        })),
        chart: None,
    }
}

fn press() -> ShellInput {
    pointer(PointerAction::Pressed(Button::Primary))
}

const HANDLED: Handled = Handled {
    used: true,
    redraw: true,
    wake: false,
    cursor: Cursor::Hand,
};

fn handled() -> ShellResponse {
    ShellResponse::Handled(HANDLED)
}

fn command() -> ShellCommand {
    ShellCommand {
        command: "focus-mode".into(),
        window: WindowId(1),
    }
}

fn error(message: &str) -> ShellResponse {
    ShellResponse::Error(message.into())
}

const OPEN: HostRequest<'static> = HostRequest::Shell(ShellCall::OpenWindow);

fn denied(message: &str) -> HostResponse {
    HostResponse::Error(HostError {
        kind: ErrorKind::Denied,
        message: message.into(),
    })
}

fn only_on_presses() -> HostResponse {
    denied(
        "the shell changes the app only while it handles a button press or release, a key press, \
         typed text or one of its commands",
    )
}

/// One item of each kind, naming what [`window_view`] lists.
fn every_item() -> Vec<Item> {
    vec![
        Item::Drawing {
            step: 1,
            commands: Vec::new(),
            regions: vec![rect(0.0)],
        },
        Item::Charts {
            area: rect(1.0),
            chart: Some(ChartId(2)),
            legend: None,
            header_width: None,
            by_chart: Vec::new(),
        },
        Item::Panel {
            node: 3,
            area: rect(2.0),
            step: 1,
        },
    ]
}

#[test]
fn each_message_reaches_the_shell_and_comes_back() {
    let state = vec![1, 2, 3];
    let items = every_item();
    let mut fixture = Fixture::new(&[
        ShellResponse::Done,
        ShellResponse::Done,
        ShellResponse::Done,
        viewed(items.clone()),
        handled(),
        ShellResponse::Done,
        ShellResponse::Saved(state.clone()),
    ]);
    let installed = Installed {
        panels: vec![PanelPlugin {
            plugin: "achart.watchlist".into(),
            name: "Watchlist".into(),
        }],
        ..Installed::default()
    };
    let shell = &mut fixture.shell;
    assert_eq!(shell.start(Some(state.clone())), Ok(()));
    assert_eq!(shell.theme(ThemeValues::default()), Ok(()));
    assert_eq!(shell.installed(installed.clone()), Ok(()));
    assert_eq!(
        shell.view(window_view()),
        Ok(ShellViewed {
            items,
            text_area: None
        })
    );
    assert_eq!(shell.input(press()), Ok(HANDLED));
    assert_eq!(shell.command(command(), InvokedBy::User), Ok(()));
    assert_eq!(shell.save(), Ok(state.clone()));
    assert_eq!(shell.failed(), None);
    assert_eq!(
        fixture.requests(),
        [
            ShellRequest::Start(Some(state)),
            ShellRequest::Theme(ThemeValues::default()),
            ShellRequest::Installed(installed),
            ShellRequest::View(window_view()),
            ShellRequest::Input(press()),
            ShellRequest::Command(command()),
            ShellRequest::Save,
        ]
    );
}

#[test]
fn unmodified_menu_reaches_an_abi_11_shell_as_another_key() {
    let mut fixture = Fixture::new(&[handled()]);
    let input = |unmodified| ShellInput {
        event: Event::Input(Input::Key(KeyEvent {
            key: Key::Named(NamedKey::F1),
            unmodified,
            modifiers: Modifiers::ALT,
            state: KeyState::Released,
        })),
        ..press()
    };
    assert_eq!(
        fixture
            .shell
            .input(input(Key::Named(NamedKey::ContextMenu))),
        Ok(HANDLED)
    );
    assert_eq!(fixture.requests(), [ShellRequest::Input(input(Key::Other))]);
}

#[test]
fn abi_11_shells_keep_commands_and_matching_labels_when_menu_shortcuts_are_omitted() {
    let mut fixture = Fixture::new(&[ShellResponse::Done]);
    let chord = |key| Chord {
        modifiers: Modifiers::ALT,
        primary: false,
        key: ChordKey::Named(key),
    };
    let mut list = watchlist();
    list.commands[0].chords = vec![chord(NamedKey::F1), chord(NamedKey::F2)];
    list.commands[0].chord_labels = vec!["Alt+F1".into(), "Alt+F2".into()];
    let expected = list.clone();
    list.commands[0]
        .chords
        .insert(1, chord(NamedKey::ContextMenu));
    list.commands[0].chord_labels.insert(1, "Alt+Menu".into());
    list.commands[1].chords.push(chord(NamedKey::ContextMenu));
    list.commands[1].chord_labels.push("Alt+Menu".into());

    fixture.shell.installed(list).unwrap();
    assert_eq!(fixture.requests(), [ShellRequest::Installed(expected)]);
}

#[test]
fn a_state_over_the_limit_fails_only_that_save() {
    let mut fixture = Fixture::new(&[
        ShellResponse::Saved(vec![0; MAX_SHELL_STATE_BYTES + 1]),
        ShellResponse::Saved(vec![0; MAX_SHELL_STATE_BYTES]),
    ]);
    let shell = &mut fixture.shell;
    assert_eq!(
        shell.save(),
        Err(ShellCallError::StateTooLarge(MAX_SHELL_STATE_BYTES + 1))
    );
    assert_eq!(shell.failed(), None);
    assert_eq!(
        shell.save(),
        Ok(vec![0; MAX_SHELL_STATE_BYTES]),
        "the limit"
    );
}

#[test]
fn an_error_to_start_theme_installed_or_view_fails_the_shell() {
    type Send = fn(&mut PluginShell<TestPlugin<HostServices>>) -> Result<(), ShellCallError>;
    let sends: [(&str, Send); 4] = [
        ("start", |shell| shell.start(None)),
        ("theme", |shell| shell.theme(ThemeValues::default())),
        ("installed", |shell| shell.installed(Installed::default())),
        ("view", |shell| shell.view(window_view()).map(|_| ())),
    ];
    for (name, send) in sends {
        let mut fixture = Fixture::new(&[error("no"), ShellResponse::Done]);
        let failure = ShellFailure::Refused("no".into());
        assert_eq!(
            send(&mut fixture.shell),
            Err(ShellCallError::Failed(failure.clone())),
            "{name}"
        );
        assert_eq!(fixture.shell.failed(), Some(&failure), "{name}");
        let stopped = fixture.shell.link.stop_record().stopped().unwrap();
        assert_eq!(stopped.reason, StopReason::Crashed, "{name}");
        assert_eq!(
            fixture.shell.start(None),
            Err(ShellCallError::Failed(failure)),
            "{name}: a later message"
        );
        assert_eq!(fixture.shell.plugin.requests.len(), 1, "{name}: not sent");
    }
}

#[test]
fn an_error_to_input_command_or_save_fails_only_that_message() {
    let mut fixture = Fixture::new(&[
        error("not now"),
        error("unknown command"),
        error("can't save"),
        ShellResponse::Done,
    ]);
    let shell = &mut fixture.shell;
    assert_eq!(
        shell.input(press()),
        Err(ShellCallError::Plugin("not now".into()))
    );
    assert_eq!(
        shell.command(command(), InvokedBy::User),
        Err(ShellCallError::Plugin("unknown command".into()))
    );
    assert_eq!(
        shell.save(),
        Err(ShellCallError::Plugin("can't save".into()))
    );
    assert_eq!(shell.failed(), None);
    assert_eq!(shell.start(None), Ok(()), "the shell goes on");
}

#[test]
fn an_answer_that_doesnt_decode_fails_the_shell() {
    let mut fixture = Fixture::new(&[]);
    fixture.shell.plugin.responses = [vec![0x91, 99]].into();
    let Err(ShellCallError::Failed(ShellFailure::Answer(message))) = fixture.shell.input(press())
    else {
        panic!("expected a failure")
    };
    assert!(
        message.starts_with("couldn't decode the shell's answer"),
        "{message}"
    );
    assert!(fixture.shell.failed().is_some());
}

#[test]
fn a_handled_input_that_wakes_fails_the_shell() {
    let wakes = PanelResponse::Handled(Handled {
        wake: true,
        ..Handled::default()
    });
    let mut fixture = Fixture::new(&[]);
    fixture.shell.plugin.responses = [wakes.encode().unwrap()].into();
    assert!(
        matches!(
            fixture.shell.input(press()),
            Err(ShellCallError::Failed(ShellFailure::Answer(_)))
        ),
        "a handled input that wakes"
    );
}

#[test]
fn an_answer_to_another_request_fails_the_shell() {
    type Send = fn(&mut PluginShell<TestPlugin<HostServices>>) -> Result<(), ShellCallError>;
    let cases: [(Send, ShellResponse, &str); 7] = [
        (
            |shell| shell.start(None),
            handled(),
            "Start with a handled input",
        ),
        (
            |shell| shell.theme(ThemeValues::default()),
            ShellResponse::Saved(Vec::new()),
            "Theme with its state",
        ),
        (
            |shell| shell.installed(Installed::default()),
            viewed(Vec::new()),
            "Installed with a window's items",
        ),
        (
            |shell| shell.view(window_view()).map(|_| ()),
            ShellResponse::Done,
            "View with done",
        ),
        (
            |shell| shell.input(press()).map(|_| ()),
            ShellResponse::Done,
            "Input with done",
        ),
        (
            |shell| shell.command(command(), InvokedBy::User),
            handled(),
            "Command with a handled input",
        ),
        (
            |shell| shell.save().map(|_| ()),
            ShellResponse::Done,
            "Save with done",
        ),
    ];
    for (send, answer, what) in cases {
        let mut fixture = Fixture::new(&[answer]);
        let failure = ShellFailure::Answer(format!("the shell answered {what}"));
        assert_eq!(
            send(&mut fixture.shell),
            Err(ShellCallError::Failed(failure.clone())),
        );
        assert_eq!(fixture.shell.failed(), Some(&failure));
    }
}

#[test]
fn a_trap_or_running_out_of_fuel_fails_the_shell() {
    let mut fixture = Fixture::new(&[]);
    let Err(ShellCallError::Failed(ShellFailure::Trapped(PluginError::Trap(_)))) =
        fixture.shell.start(None)
    else {
        panic!("expected a trap")
    };
    assert!(fixture.shell.failed().is_some());

    // Each message gets a fresh tank: two run on `FUEL`, and one that makes many calls doesn't.
    let mut fixture = Fixture::new(&[ShellResponse::Done, ShellResponse::Done, handled()]);
    assert_eq!(fixture.shell.start(None), Ok(()));
    assert_eq!(fixture.shell.command(command(), InvokedBy::User), Ok(()));
    let logs = (0..FUEL)
        .map(|_| HostRequest::Log {
            level: LogLevel::Info,
            message: "",
        })
        .collect();
    fixture.calls(vec![logs]);
    assert_eq!(
        fixture.shell.input(press()),
        Err(ShellCallError::Failed(ShellFailure::Trapped(
            PluginError::OutOfFuel
        )))
    );
    let stopped = fixture.shell.link.stop_record().stopped().unwrap();
    assert_eq!(stopped.reason, StopReason::RanTooLong);
}

#[test]
fn a_view_runs_under_its_deadline_and_other_messages_dont() {
    let mut fixture = Fixture::new(&[ShellResponse::Done, viewed(Vec::new())]);
    fixture.shell.set_view_deadline(0).unwrap();
    assert_eq!(fixture.shell.plugin.deadline, None, "set and put back");
    assert_eq!(
        fixture.shell.start(None),
        Ok(()),
        "no deadline outside a View"
    );
    assert_eq!(
        fixture.shell.view(window_view()),
        Err(ShellCallError::Failed(ShellFailure::Trapped(
            PluginError::DeadlineExceeded
        )))
    );
    assert_eq!(
        fixture.shell.plugin.deadline, None,
        "put back after the View"
    );

    let mut fixture = Fixture::new(&[viewed(Vec::new())]);
    fixture.shell.set_view_deadline(5).unwrap();
    assert!(fixture.shell.view(window_view()).is_ok());
    assert_eq!(fixture.shell.plugin.deadline, None);
}

/// The layout, or `chart` alone, with a header for each of the `named` charts.
fn charts(chart: Option<u64>, named: &[u64]) -> Item {
    let headers = named.iter().map(|&chart| ChartHeader {
        chart: ChartId(chart),
        legend: None,
        header_width: Some(80.0),
    });
    Item::Charts {
        area: rect(0.0),
        chart: chart.map(ChartId),
        legend: None,
        header_width: None,
        by_chart: headers.collect(),
    }
}

#[test]
fn a_view_places_only_what_it_lists() {
    let panel = |node| Item::Panel {
        node,
        area: rect(0.0),
        step: 1,
    };
    for item in [
        charts(Some(9), &[]),
        panel(9),
        charts(None, &[2, 9]),
        charts(Some(2), &[9]),
    ] {
        let mut fixture = Fixture::new(&[viewed(vec![item.clone()])]);
        let failure = ShellFailure::Answer(format!(
            "the shell placed {item:?}, which the View doesn't list"
        ));
        assert_eq!(
            fixture.shell.view(window_view()),
            Err(ShellCallError::Failed(failure.clone()))
        );
        assert_eq!(fixture.shell.failed(), Some(&failure));
    }
    let listed = vec![charts(None, &[]), panel(3)];
    let mut fixture = Fixture::new(&[viewed(listed)]);
    assert!(fixture.shell.view(window_view()).is_ok());
    // A header for a chart that isn't shown is fine, as long as the View listed the chart.
    for item in [
        charts(Some(2), &[]),
        charts(None, &[2, 1]),
        charts(Some(1), &[1, 2]),
    ] {
        let mut view = window_view();
        let other = view.charts.first().cloned().map(|chart| WindowChart {
            id: ChartId(1),
            ..chart
        });
        view.charts.extend(other);
        let mut fixture = Fixture::new(&[viewed(vec![item.clone()])]);
        assert!(fixture.shell.view(view).is_ok(), "{item:?}");
    }
}

#[test]
fn the_shell_acts_during_a_press_a_key_or_a_command() {
    let mut fixture = Fixture::new(&[ShellResponse::Done, handled(), ShellResponse::Done]);
    let split = HostRequest::Shell(ShellCall::SplitChart {
        chart: ChartId(2),
        direction: achart_view::Direction::LeftToRight,
        place: achart_view::Place::After,
    });
    let close = HostRequest::Shell(ShellCall::CloseWindow(WindowId(1)));
    let panel = HostRequest::Shell(ShellCall::OpenPanel {
        window: WindowId(1),
        plugin: "achart.watchlist",
    });
    fixture.calls(vec![Vec::new(), vec![OPEN, split, panel], vec![close]]);
    fixture.shell.installed(watchlist()).unwrap();
    assert!(fixture.shell.input(press()).is_ok());
    assert!(fixture.shell.command(command(), InvokedBy::User).is_ok());
    assert_eq!(
        fixture.answers(),
        [
            HostResponse::Value(6_u64.encode().unwrap()),
            HostResponse::Value(8_u64.encode().unwrap()),
            HostResponse::Value(7_u64.encode().unwrap()),
            HostResponse::Value(().encode().unwrap()),
        ]
    );
    assert_eq!(
        fixture.acted(),
        [
            "OpenWindow",
            "SplitChart { chart: ChartId(2), direction: LeftToRight, place: After }",
            "OpenPanel { window: WindowId(1), plugin: \"achart.watchlist\" }",
            "CloseWindow(WindowId(1))",
        ]
    );
}

#[test]
fn the_shell_changes_nothing_during_a_command_a_developer_tool_started() {
    let mut fixture = Fixture::new(&[
        ShellResponse::Done,
        ShellResponse::Done,
        ShellResponse::Done,
    ]);
    let install = HostRequest::Shell(ShellCall::Install);
    let log = HostRequest::Log {
        level: LogLevel::Info,
        message: "still logs",
    };
    fixture.calls(vec![vec![log, OPEN], vec![install], vec![OPEN]]);
    for by in [
        InvokedBy::DeveloperTool,
        InvokedBy::DeveloperTool,
        InvokedBy::App,
    ] {
        fixture.shell.command(command(), by).unwrap();
    }
    let refused = denied(
        "a developer tool started this command, and the shell changes the app only for the user \
         (ADR 0074)",
    );
    assert_eq!(
        fixture.answers(),
        [
            HostResponse::Done,
            refused.clone(),
            refused,
            HostResponse::Value(6_u64.encode().unwrap()),
        ]
    );
    assert_eq!(fixture.acted(), ["OpenWindow"]);
}

/// What the app offers the shell: the watchlist panel, an app command with no menu and a
/// plugin's command in a node's menu.
fn watchlist() -> Installed {
    let command = |plugin: Option<&str>, id: &str, menus: Vec<MenuContext>| InstalledCommand {
        plugin: plugin.map(Into::into),
        id: id.into(),
        title: id.into(),
        chords: Vec::new(),
        chord_labels: Vec::new(),
        menus,
        on: None,
        availability: Availability::Enabled,
    };
    Installed {
        panels: vec![PanelPlugin {
            plugin: "achart.watchlist".into(),
            name: "Watchlist".into(),
        }],
        commands: vec![
            command(None, "zoom-in", Vec::new()),
            command(Some("achart.sma"), "reset", vec![MenuContext::Node]),
            InstalledCommand {
                availability: Availability::Disabled,
                ..command(None, "export", Vec::new())
            },
            InstalledCommand {
                availability: Availability::Hidden,
                ..command(None, "tools", Vec::new())
            },
        ],
        ..Installed::default()
    }
}

#[test]
fn the_shell_selects_only_an_available_tool_while_acting_for_the_user() {
    let select = HostRequest::Shell(ShellCall::SetActiveTool(Some("line")));
    let clear = HostRequest::Shell(ShellCall::SetActiveTool(None));
    let mut list = watchlist();
    list.tools.push(ToolPlugin {
        plugin: "line".into(),
        name: "Line".into(),
        icon: None,
    });
    let mut fixture = Fixture::new(&[handled(), ShellResponse::Done, handled(), handled()]);
    fixture.calls(vec![
        vec![select.clone()],
        Vec::new(),
        vec![select.clone(), clear.clone()],
        vec![
            select,
            HostRequest::Shell(ShellCall::SetActiveTool(Some("achart.watchlist"))),
            clear,
        ],
    ]);
    fixture.shell.input(press()).unwrap();
    fixture.shell.installed(list).unwrap();
    fixture.shell.input(pointer(PointerAction::Moved)).unwrap();
    fixture.shell.input(press()).unwrap();
    let done = HostResponse::Value(().encode().unwrap());
    assert_eq!(
        fixture.answers(),
        [
            denied("the shell can't select tool line"),
            only_on_presses(),
            only_on_presses(),
            done.clone(),
            denied("the shell can't select tool achart.watchlist"),
            done,
        ]
    );
    assert_eq!(
        fixture.acted(),
        ["SetActiveTool(Some(\"line\"))", "SetActiveTool(None)"]
    );
}

#[test]
fn the_tool_call_respects_the_matching_app_commands_availability() {
    for availability in Availability::ALL {
        let mut list = watchlist();
        list.tools.push(ToolPlugin {
            plugin: "line".into(),
            name: "Line".into(),
            icon: None,
        });
        let mut other = list.commands[1].clone();
        other.id = "tool.use.line".into();
        other.availability = Availability::Hidden;
        list.commands.push(other);
        let mut command = list.commands[0].clone();
        command.id = "tool.use.line".into();
        command.availability = availability;
        list.commands.push(command);
        assert_eq!(list.tool_availability("line"), availability);
        let mut fixture = Fixture::new(&[ShellResponse::Done, handled()]);
        fixture.calls(vec![
            Vec::new(),
            vec![HostRequest::Shell(ShellCall::SetActiveTool(Some("line")))],
        ]);
        fixture.shell.installed(list).unwrap();
        fixture.shell.input(press()).unwrap();
        let answer = if availability.can_run() {
            HostResponse::Value(().encode().unwrap())
        } else {
            denied("the shell can't select tool line")
        };
        assert_eq!(fixture.answers(), [answer], "{availability}");
        assert_eq!(fixture.acted().len(), usize::from(availability.can_run()));
    }
}

#[test]
fn the_shell_opens_and_runs_only_what_installed_offers() {
    let open = |plugin| {
        HostRequest::Shell(ShellCall::OpenPanel {
            window: WindowId(1),
            plugin,
        })
    };
    let run = |plugin, id, node| {
        HostRequest::Shell(ShellCall::RunCommand {
            window: WindowId(1),
            command: CommandName { plugin, id },
            node,
        })
    };
    let mut fixture = Fixture::new(&[handled(), ShellResponse::Done, handled()]);
    fixture.calls(vec![
        vec![open("achart.watchlist"), run(None, "zoom-in", None)],
        Vec::new(),
        vec![
            open("achart.watchlist"),
            open("achart.sma"),
            run(None, "zoom-in", None),
            run(None, "zoom-in", Some(3)),
            run(Some("achart.sma"), "reset", Some(3)),
            run(None, "reset", None),
            run(Some("achart.sma"), "zoom-in", None),
            run(None, "save", None),
        ],
    ]);
    fixture.shell.input(press()).unwrap();
    fixture.shell.installed(watchlist()).unwrap();
    fixture.shell.input(press()).unwrap();
    let done = HostResponse::Value(().encode().unwrap());
    assert_eq!(
        fixture.answers(),
        [
            denied("the app didn't offer the shell achart.watchlist as a panel"),
            denied("the app didn't offer the shell the app's command zoom-in"),
            HostResponse::Value(7_u64.encode().unwrap()),
            denied("the app didn't offer the shell achart.sma as a panel"),
            done.clone(),
            denied("the app's command zoom-in isn't in a node's menu, so it takes no node"),
            done,
            denied("the app didn't offer the shell the app's command reset"),
            denied("the app didn't offer the shell achart.sma's command zoom-in"),
            denied("the app didn't offer the shell the app's command save"),
        ]
    );
    assert_eq!(
        fixture.acted(),
        [
            "OpenPanel { window: WindowId(1), plugin: \"achart.watchlist\" }",
            "RunCommand { window: WindowId(1), command: CommandName { plugin: None, id: \
             \"zoom-in\" }, node: None }",
            "RunCommand { window: WindowId(1), command: CommandName { plugin: Some(\
             \"achart.sma\"), id: \"reset\" }, node: Some(3) }",
        ]
    );
}

#[test]
fn the_shell_cant_run_a_disabled_or_hidden_command() {
    let run = |id| {
        HostRequest::Shell(ShellCall::RunCommand {
            window: WindowId(1),
            command: CommandName { plugin: None, id },
            node: None,
        })
    };
    let mut fixture = Fixture::new(&[ShellResponse::Done, handled()]);
    fixture.calls(vec![
        Vec::new(),
        vec![run("export"), run("tools"), run("zoom-in")],
    ]);
    fixture.shell.installed(watchlist()).unwrap();
    fixture.shell.input(press()).unwrap();
    assert_eq!(
        fixture.answers(),
        [
            denied("the app's command export is disabled now, so it doesn't run"),
            denied("the app's command tools is hidden now, so it doesn't run"),
            HostResponse::Value(().encode().unwrap()),
        ]
    );
    assert_eq!(fixture.acted().len(), 1, "only the enabled command ran");
}

#[test]
fn the_shell_changes_nothing_while_it_isnt_acting_for_the_user() {
    let moved = pointer(PointerAction::Moved);
    let wheel = ShellInput {
        event: Event::Input(Input::Wheel(WheelEvent {
            point: Point::new(0.0, 0.0),
            delta: WheelDelta::Lines { x: 0.0, y: 1.0 },
            modifiers: Modifiers::NONE,
        })),
        ..press()
    };
    let focus = ShellInput {
        event: Event::Text(TextEvent::FocusGained),
        ..press()
    };
    let key_up = ShellInput {
        event: Event::Input(Input::Key(KeyEvent {
            key: Key::Other,
            unmodified: Key::Other,
            state: KeyState::Released,
            modifiers: Modifiers::NONE,
        })),
        ..press()
    };
    let mut fixture = Fixture::new(&[
        ShellResponse::Done,
        ShellResponse::Done,
        ShellResponse::Done,
        viewed(Vec::new()),
        handled(),
        handled(),
        handled(),
        handled(),
        ShellResponse::Saved(Vec::new()),
    ]);
    fixture.calls(vec![vec![OPEN]; 9]);
    let shell = &mut fixture.shell;
    shell.start(None).unwrap();
    shell.theme(ThemeValues::default()).unwrap();
    shell.installed(Installed::default()).unwrap();
    shell.view(window_view()).unwrap();
    shell.input(moved).unwrap();
    shell.input(wheel).unwrap();
    shell.input(focus).unwrap();
    shell.input(key_up).unwrap();
    shell.save().unwrap();
    assert_eq!(fixture.answers(), vec![only_on_presses(); 9]);
    assert!(fixture.acted().is_empty());
}

#[test]
fn the_shell_makes_only_log_measure_command_state_and_its_own_calls() {
    let mut fixture = Fixture::new(&[handled()]);
    let run = Run {
        content: "a",
        size: 10.0,
        font: Font::Token(FontToken::Ui),
        weight: Weight::Token(WeightToken::Text),
    };
    fixture.calls(vec![vec![
        HostRequest::Log {
            level: LogLevel::Info,
            message: "hello",
        },
        HostRequest::MeasureText(run.clone()),
        HostRequest::StorageKeys,
        HostRequest::Publish {
            topic: "symbol.1",
            message: &[],
        },
        // The shell can't copy out (ADR 0064).
        HostRequest::WriteClipboard { text: "a" },
    ]]);
    fixture.shell.input(press()).unwrap();
    let refused = denied("the shell makes only log, measure, command state and its own calls");
    assert_eq!(
        fixture.answers(),
        [
            HostResponse::Done,
            HostResponse::Value(OnePixel.measure(&run).encode().unwrap()),
            refused.clone(),
            refused.clone(),
            refused,
        ]
    );
}

#[test]
fn the_shell_measures_during_a_view() {
    let mut fixture = Fixture::new(&[viewed(Vec::new())]);
    let run = Run {
        content: "a",
        size: 10.0,
        font: Font::Token(FontToken::Ui),
        weight: Weight::Token(WeightToken::Text),
    };
    fixture.calls(vec![vec![HostRequest::MeasureText(run.clone())]]);
    fixture.shell.view(window_view()).unwrap();
    assert_eq!(
        fixture.answers(),
        [HostResponse::Value(
            OnePixel.measure(&run).encode().unwrap()
        )]
    );
}

#[test]
fn only_the_shell_makes_shell_calls() {
    // A plugin answering no shell message, such as a node in an Update.
    let actions = Rc::new(RefCell::new(Recorder::default()));
    let services =
        HostServices::new(Logs::new(), Grants::default())
            .with_shell(Rc::<RefCell<Recorder>>::clone(&actions));
    let link = services.link();
    let limits = Limits {
        fuel: FUEL,
        memory_bytes: 1 << 17,
        deadline_ticks: None,
    };
    let mut plugin = TestRuntime.instantiate(&(), limits, services).unwrap();
    let call = OPEN.encode().unwrap();
    let region = crate::copy_in(&mut plugin, &call).unwrap();
    let answer = plugin
        .call("ask_host", &[region.ptr.into(), region.len.into()])
        .unwrap();
    let answer = crate::Region::unpack(*answer.first().unwrap());
    let bytes = crate::copy_out(&mut plugin, answer).unwrap();
    assert_eq!(
        HostResponse::decode(&bytes),
        Ok(denied(
            "only the shell makes this call, while it handles a button press or release, a key \
             press, typed text or one of its commands"
        ))
    );
    assert!(actions.borrow().calls.is_empty());
    drop(link);
}

#[test]
fn the_apps_answer_reaches_the_shell() {
    let mut fixture = Fixture::new(&[handled(), handled(), handled()]);
    let refusal = HostError {
        kind: ErrorKind::Malformed,
        message: "no window 9".into(),
    };
    fixture.actions.borrow_mut().answer = Some(Err(refusal.clone()));
    fixture.calls(vec![vec![HostRequest::Shell(ShellCall::CloseWindow(
        WindowId(9),
    ))]]);
    fixture.shell.input(press()).unwrap();
    // An answer of another kind than the call needs.
    fixture.actions.borrow_mut().answer = Some(Ok(ShellCallAnswer::Done));
    fixture.calls(vec![vec![OPEN]]);
    fixture.shell.input(press()).unwrap();
    fixture.actions.borrow_mut().answer = Some(Ok(ShellCallAnswer::Chart(ChartId(1))));
    fixture.calls(vec![vec![HostRequest::Shell(ShellCall::Install)]]);
    fixture.shell.input(press()).unwrap();
    let failed = |message: &str| {
        HostResponse::Error(HostError {
            kind: ErrorKind::Failed,
            message: message.into(),
        })
    };
    assert_eq!(
        fixture.answers(),
        [
            HostResponse::Error(refusal),
            failed("the app answered OpenWindow with Done, another kind of answer"),
            failed("the app answered Install with Chart(ChartId(1)), another kind of answer"),
        ]
    );
}

#[test]
fn without_actions_the_calls_fail() {
    let services = HostServices::new(Logs::new(), Grants::default());
    let actions = Rc::new(RefCell::new(Recorder::default()));
    let mut fixture = Fixture::with_services(services, &[handled(), handled()], actions);
    fixture.calls(vec![vec![OPEN]]);
    fixture.shell.input(press()).unwrap();
    assert_eq!(
        fixture.answers(),
        [HostResponse::Error(HostError {
            kind: ErrorKind::Failed,
            message: "the app takes no shell calls".into(),
        })]
    );
}

#[test]
fn calls_made_before_a_trap_stay_done() {
    let mut fixture = Fixture::new(&[]);
    fixture.calls(vec![vec![OPEN]]);
    assert!(matches!(
        fixture.shell.input(press()),
        Err(ShellCallError::Failed(ShellFailure::Trapped(_)))
    ));
    assert_eq!(fixture.acted(), ["OpenWindow"]);
}

#[test]
fn errors_say_what_went_wrong() {
    assert_eq!(ShellCallError::Plugin("no".into()).to_string(), "no");
    assert_eq!(
        ShellCallError::Failed(ShellFailure::Refused("bad state".into())).to_string(),
        "the shell failed: bad state"
    );
    assert_eq!(
        ShellCallError::Failed(ShellFailure::Trapped(PluginError::OutOfFuel)).to_string(),
        format!("the shell failed: {}", PluginError::OutOfFuel)
    );
    assert_eq!(
        ShellCallError::Failed(ShellFailure::Answer("odd".into())).to_string(),
        "the shell failed: odd"
    );
    assert_eq!(
        ShellCallError::TooLarge.to_string(),
        "the request is too large for the ABI"
    );
    assert_eq!(
        ShellCallError::StateTooLarge(70_000).to_string(),
        "the shell's state takes 70000 bytes, more than the 65536 it may"
    );
}

#[test]
fn services_show_whether_they_take_shell_calls() {
    let services = HostServices::new(Logs::new(), Grants::default());
    assert!(format!("{services:?}").contains("shell: None"));
    let shell = services.with_shell(Rc::new(RefCell::new(Recorder::default())));
    assert!(format!("{shell:?}").contains("shell: Some(Actions)"));
}

#[test]
fn shell_messages_log_without_a_step() {
    let logs = Logs::new();
    let actions = Rc::new(RefCell::new(Recorder::default()));
    let services = HostServices::new(logs.clone(), Grants::default())
        .with_measure(Rc::new(OnePixel))
        .with_shell(Rc::<RefCell<Recorder>>::clone(&actions));
    let mut fixture = Fixture::with_services(
        services,
        &[
            ShellResponse::Done,
            ShellResponse::Done,
            ShellResponse::Done,
            ShellResponse::Viewed(ShellViewed::default()),
            handled(),
            ShellResponse::Done,
            ShellResponse::Saved(Vec::new()),
        ],
        actions,
    );
    let names = [
        "start",
        "theme",
        "installed",
        "view",
        "input",
        "command",
        "save",
    ];
    fixture.calls(
        names
            .iter()
            .map(|&message| {
                vec![HostRequest::Log {
                    level: LogLevel::Info,
                    message,
                }]
            })
            .collect(),
    );
    fixture.shell.start(None).unwrap();
    fixture.shell.theme(ThemeValues::default()).unwrap();
    fixture.shell.installed(Installed::default()).unwrap();
    fixture.shell.view(window_view()).unwrap();
    fixture.shell.input(press()).unwrap();
    let toggle = ShellCommand {
        command: "toggle".into(),
        window: WindowId(1),
    };
    fixture.shell.command(toggle, InvokedBy::User).unwrap();
    fixture.shell.save().unwrap();
    let logged: Vec<(String, Option<achart_core::Timestamp>)> = logs
        .take()
        .into_iter()
        .map(|line| (line.message, line.step))
        .collect();
    let expected: Vec<_> = names.into_iter().map(|name| (name.into(), None)).collect();
    assert_eq!(logged, expected);
}

#[test]
fn open_palette_acts_only_during_acting_input_or_command() {
    let anchor = Rect {
        x: 12.0,
        y: 8.0,
        width: 200.0,
        height: 28.0,
    };
    let open_scoped = HostRequest::Shell(ShellCall::OpenPalette {
        window: WindowId(1),
        scope: Some(Scope::Symbols),
        anchor: Some(anchor),
    });
    let open_plain = HostRequest::Shell(ShellCall::OpenPalette {
        window: WindowId(1),
        scope: None,
        anchor: None,
    });
    let mut fixture = Fixture::new(&[
        viewed(Vec::new()),
        handled(),
        handled(),
        ShellResponse::Done,
        ShellResponse::Saved(Vec::new()),
    ]);
    fixture.calls(vec![
        vec![open_plain.clone()],
        vec![open_plain.clone()],
        vec![open_scoped.clone()],
        vec![open_plain.clone()],
        vec![open_plain.clone()],
    ]);
    // OpenPalette doesn't depend on Installed, and is denied during View, hover and Save.
    fixture.shell.view(window_view()).unwrap();
    fixture.shell.input(pointer(PointerAction::Moved)).unwrap();
    fixture.shell.input(press()).unwrap();
    fixture.shell.command(command(), InvokedBy::User).unwrap();
    fixture.shell.save().unwrap();
    let done = HostResponse::Value(().encode().unwrap());
    assert_eq!(
        fixture.answers(),
        [
            only_on_presses(),
            only_on_presses(),
            done.clone(),
            done,
            only_on_presses(),
        ]
    );
    assert_eq!(
        fixture.acted(),
        [
            format!(
                "OpenPalette {{ window: WindowId(1), scope: Some(Symbols), anchor: Some({anchor:?}) }}"
            ),
            "OpenPalette { window: WindowId(1), scope: None, anchor: None }".into(),
        ]
    );
}

#[test]
fn only_the_shell_can_open_palette() {
    let actions = Rc::new(RefCell::new(Recorder::default()));
    let services =
        HostServices::new(Logs::new(), Grants::default())
            .with_shell(Rc::<RefCell<Recorder>>::clone(&actions));
    let link = services.link();
    let limits = Limits {
        fuel: FUEL,
        memory_bytes: 1 << 17,
        deadline_ticks: None,
    };
    let mut plugin = TestRuntime.instantiate(&(), limits, services).unwrap();
    let call = HostRequest::Shell(ShellCall::OpenPalette {
        window: WindowId(1),
        scope: Some(Scope::Commands),
        anchor: None,
    })
    .encode()
    .unwrap();
    let region = crate::copy_in(&mut plugin, &call).unwrap();
    let answer = plugin
        .call("ask_host", &[region.ptr.into(), region.len.into()])
        .unwrap();
    let answer = crate::Region::unpack(*answer.first().unwrap());
    let bytes = crate::copy_out(&mut plugin, answer).unwrap();
    assert_eq!(
        HostResponse::decode(&bytes),
        Ok(denied(
            "only the shell makes this call, while it handles a button press or release, a key \
             press, typed text or one of its commands"
        ))
    );
    assert!(actions.borrow().calls.is_empty());
    drop(link);
}

#[test]
fn a_failed_shell_leaves_its_toggles_unknown() {
    use achart_abi::commands::{CommandFlags, StaticCommand, StaticCommands};
    const COMMANDS: StaticCommands = StaticCommands {
        commands: &[StaticCommand::new("toolbar", "Toolbar").with_flags(CommandFlags::TOGGLE)],
        keybindings: &[],
        menu: &[],
    };
    let bus = crate::Bus::new();
    bus.install_commands("test.shell", COMMANDS.to_commands().unwrap());
    let actions = Rc::new(RefCell::new(Recorder::default()));
    let services = HostServices::new(Logs::new(), Grants::default())
        .with_shell(Rc::<RefCell<Recorder>>::clone(&actions))
        .with_plugin("test.shell")
        .with_command_states(bus.clone());
    // Start answers, and the command after it traps, since no answer is left.
    let mut fixture = Fixture::with_services(services, &[ShellResponse::Done], actions);
    fixture.calls(vec![vec![HostRequest::CommandState {
        command: "toolbar",
        on: true,
    }]]);
    assert_eq!(fixture.shell.start(None), Ok(()));
    assert_eq!(fixture.answers(), [HostResponse::Done]);
    assert_eq!(bus.command_state("test.shell", "toolbar"), Some(true));
    assert!(
        fixture.shell.command(command(), InvokedBy::User).is_err(),
        "no answer left traps"
    );
    assert_eq!(
        bus.command_state("test.shell", "toolbar"),
        None,
        "the failed shell's report no longer holds"
    );
}
