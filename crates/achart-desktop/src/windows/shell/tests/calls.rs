//! Tests of the shell's host calls (17..=33, 36 and 39), call-context enforcement, mid-Input trap
//! persistence, undo grouping, `RunCommand` chart-plot points, and security refusals (#332, #507).

use std::cell::RefCell;
use std::rc::Rc;

use achart_abi::commands::{
    Command as AppCommand, MenuContext, MenuEntry, StaticCommand, StaticCommands, StaticMenuEntry,
};
use achart_abi::manifest::{Role, StaticManifest};
use achart_abi::palette::Scope;
use achart_abi::panel::Event;
use achart_abi::settings_schema::{
    self, StaticChoice, StaticField, StaticGroup, StaticSettingsSchema, TIMEFRAME_ALIAS,
    encode_static, static_len,
};
use achart_abi::shell::{
    CommandName, FormView, KeyboardTarget, SettingsTarget, SettingsVariant, ShellCall,
    ShellCallAnswer,
};
use achart_abi::{ErrorKind, HostError, Setting, Settings, SettingsCodec};
use achart_chart::ChartView;
use achart_core::{
    AxisId, ChartId, NodeError, NodeId, Owner as GraphOwner, PaneId, Placement as SeriesPlacement,
    Series, Timestamp, Walked, WindowId,
};
use achart_draw::input::{
    Button, Input, Key, Modifiers, NamedKey, PointerAction, TextEvent, WheelDelta, WheelEvent,
};
use achart_draw::theme::{ColorToken, Layer, Token, Value};
use achart_draw::{Point, Rect};
use achart_host::{
    Commands, Invocation, InvokedBy, LayerValues, ShellActions, ShellFailure, View, read_manifest,
    with_section,
};
use achart_series::Line;
use achart_view::{Direction, LinkGroup, PaneLayout, Place};
use winit::dpi::PhysicalSize;

use super::{App, SHELL, key_press, moved, new_chart, press, secondary, texts};
use crate::host::tests::{f64s, no_settings, wake_and_step, wasm};
use crate::tests::empty_folder;
use crate::windows::shell::{act_shell_call, node_number, place_palette};
use crate::{
    CommandRef, CommandRun, KeyOverrides, Keymap, LayerTarget, OpenedEntry, Owner, ShellEffect,
    StackError, Subject, TargetScope, TimeframeRefusal, Variant, WindowError, WindowKey,
};
use crate::{Preferences, YourDefaults};

pub(super) fn act(app: &mut App, call: ShellCall<'_>) -> Result<ShellCallAnswer, HostError> {
    act_shell_call(&mut app.windows, &mut app.host, call)
}

fn act_err(app: &mut App, call: ShellCall<'_>) -> ErrorKind {
    act(app, call).unwrap_err().kind
}

fn run_cmd(
    app: &mut App,
    key: WindowKey,
    plugin: Option<&str>,
    id: &str,
    node: Option<u64>,
) -> Result<ShellCallAnswer, HostError> {
    act(
        app,
        ShellCall::RunCommand {
            window: WindowId(key.0),
            command: CommandName { plugin, id },
            node,
        },
    )
}

fn open_settings_err(
    app: &mut App,
    node: u64,
    target: SettingsTarget,
    variant: SettingsVariant,
) -> ErrorKind {
    act_err(
        app,
        ShellCall::OpenSettings {
            node,
            target,
            variant,
            view: FormView::Full,
        },
    )
}

fn secondary_release(point: Point) -> Input {
    achart_chart::testing::pointer(PointerAction::Released(Button::Secondary), point.x, point.y)
}

pub(super) fn undo(app: &mut App) {
    let Walked::Step { app_edits, .. } = app.host.undo().unwrap() else {
        panic!("expected an undo step");
    };
    let rest = app
        .windows
        .walked(app.host.graph(), &app_edits, |_, _, _| ChartView::new());
    assert!(rest.is_empty(), "windows handled its own layout edits");
}

pub(super) fn redo(app: &mut App) {
    let Walked::Step { app_edits, .. } = app.host.redo().unwrap() else {
        panic!("expected a redo step");
    };
    let rest = app
        .windows
        .walked(app.host.graph(), &app_edits, |_, _, _| ChartView::new());
    assert!(rest.is_empty(), "windows handled its own layout edits");
}

fn load_plugin(app: &mut App, package: &str) -> String {
    let bytes = wasm(package);
    let manifest = read_manifest(&bytes).unwrap();
    app.host.load_plugin(&bytes, &manifest.permissions).unwrap()
}

pub(super) fn load_random_walk_on_chart(app: &mut App, chart: ChartId) -> NodeId {
    let id = load_plugin(app, "achart-test-plugin-random-walk");
    app.host
        .add_resolved(&id, Some(GraphOwner::Chart(chart)), YourDefaults::none())
        .unwrap()
}

pub(super) fn attach_price_series(app: &mut App, chart: ChartId) -> NodeId {
    let walk = load_random_walk_on_chart(app, chart);
    for step in 1..=5 {
        wake_and_step(&mut app.host, walk, step * 60_000);
    }
    show_close(app, chart, walk);
    walk
}

/// Shows the `close` column of `source`'s first output on `chart`, as a line in its first
/// pane.
pub(super) fn show_close(app: &mut App, chart: ChartId, source: NodeId) {
    // A second chart in the same test has the kind already.
    let _added = app.host.add_native_series("test.line", || Box::new(Line));
    let settings = Line::SETTINGS
        .defaults()
        .with("column", "close")
        .encode()
        .unwrap();
    app.host
        .graph_mut()
        .add_series(Series {
            kind: "test.line".into(),
            settings_version: None,
            settings,
            inputs: vec![source.output(0)],
            owner: Some(GraphOwner::Chart(chart)),
            placements: vec![SeriesPlacement {
                chart,
                pane: PaneId(0),
                axis: AxisId(1),
            }],
        })
        .unwrap();
}

#[test]
fn wasm_shell_clicks_and_commands_carry_out_host_calls_live() {
    let mut app = App::new("shell-calls-wasm", true);
    let (key, chart) = app.chart_window();
    app.draw(key);
    app.click(key, "+");
    assert_eq!(app.windows.window(key).unwrap().panels().len(), 1);
    app.draw(key);
    app.click(key, "×");
    assert!(
        app.windows.window(key).unwrap().panels().is_empty(),
        "panel closed"
    );
    let effects = app.windows.take_shell_effects();
    assert!(
        matches!(
            effects.as_slice(),
            [
                ShellEffect::PanelOpened { .. },
                ShellEffect::PanelClosed { .. }
            ]
        ),
        "the panel emitted effects: {effects:?}"
    );
    let mut panes = PaneLayout::default();
    panes.add_pane(1, 0.25).unwrap();
    app.windows.set_new_chart_panes(panes.clone());
    app.click(key, "Split");
    assert_eq!(app.windows.shown_charts(key).len(), 2);
    let panes_of = |app: &App, key| {
        let layout = app.windows.window(key).unwrap().layout().unwrap();
        let charts = layout.charts();
        charts
            .iter()
            .map(|(_, chart)| chart.panes.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        panes_of(&app, key),
        [PaneLayout::default(), panes.clone()],
        "the new chart has the app's panes"
    );
    let effects = app.windows.take_shell_effects();
    assert!(
        matches!(effects.as_slice(), [ShellEffect::ChartSplit { from, .. }] if *from == chart),
        "split emitted effect: {effects:?}"
    );
    assert!(app.windows.shell_command(&mut app.host, key, "new-window"));
    assert_eq!(app.windows.keys().len(), 2);
    assert!(
        matches!(
            app.windows.take_shell_effects().as_slice(),
            [ShellEffect::WindowOpened { .. }]
        ),
        "open window emitted effect"
    );
    let opened = *app.windows.keys().last().unwrap();
    assert_eq!(panes_of(&app, opened), [panes], "and so has a new window's");
}

#[test]
fn wasm_shell_symbol_typing_sets_symbol_and_returns_focus_in_one_undo() {
    let mut app = App::new("shell-calls-symbol", true);
    let (key, chart) = app.chart_window();
    app.draw(key);
    let revision_before = app.host.graph().revision();
    app.type_symbol(key, "BTC 1h");
    assert_eq!(
        app.host.graph().revision(),
        revision_before,
        "keyboard target is view state, outside undo history"
    );
    app.windows
        .text(&mut app.host, key, TextEvent::Commit("SOL".into()));
    let routed = app.input(key, &key_press(Key::Named(NamedKey::Enter)));
    assert!(routed.redraw, "symbol edit redraws");
    assert_eq!(app.host.graph().chart(chart).unwrap().symbol, "SOL");
    let effects = app.windows.take_shell_effects();
    assert!(
        matches!(effects.as_slice(), [ShellEffect::SymbolChanged(c)] if c.old == "BTC"),
        "symbol effect: {effects:?}"
    );
    assert!(app.shows(key, "SOL 1h"), "tab reflects new symbol");
    undo(&mut app);
    assert_eq!(app.host.graph().chart(chart).unwrap().symbol, "BTC");
}

#[test]
fn wasm_shell_run_command_routes_shell_plugin_and_app_commands() {
    let mut app = App::new("shell-windows-run-cmd", true);
    load_plugin(&mut app, "achart-test-plugin-marker");
    let (key, _) = app.chart_window();
    app.draw(key);
    let shell_cmd = CommandRef {
        owner: Owner::Plugin(SHELL.into()),
        command: "split".into(),
    };
    assert_eq!(
        app.windows.run_command(&mut app.host, key, &shell_cmd),
        Ok(CommandRun::Shell { redraw: true })
    );
    assert_eq!(app.windows.shown_charts(key).len(), 2);
    let marker_cmd = CommandRef {
        owner: Owner::Plugin("test.marker".into()),
        command: "mark".into(),
    };
    assert_eq!(
        app.windows.run_command(&mut app.host, key, &marker_cmd),
        Ok(CommandRun::Queued)
    );
    let app_cmd = CommandRef {
        owner: Owner::App,
        command: "toggle".into(),
    };
    assert_eq!(
        app.windows.run_command(&mut app.host, key, &app_cmd),
        Ok(CommandRun::App)
    );
}

#[test]
fn the_desktop_refuses_a_tool_it_did_not_load() {
    let mut app = App::new("shell-tool-denied", true);
    assert_eq!(
        act_err(&mut app, ShellCall::SetActiveTool(Some(SHELL))),
        ErrorKind::Denied
    );
    assert_eq!(app.host.active_tool(), None);
}

#[test]
fn calls_are_refused_during_pointer_moves_and_wheel_events() {
    let mut app = App::new("shell-calls-context", true);
    let (key, _) = app.chart_window();
    app.draw(key);
    assert!(
        app.windows
            .shell_command(&mut app.host, key, "call-on-move")
    );
    assert!(
        app.windows
            .shell_command(&mut app.host, key, "call-on-wheel")
    );
    let at = app.label(key, "All");
    app.logged();
    app.input(key, &moved(at.x, at.y));
    assert_eq!(app.windows.keys().len(), 1, "move opened no window");
    let wheel = Input::Wheel(WheelEvent {
        point: at,
        delta: WheelDelta::Lines { x: 0.0, y: 1.0 },
        modifiers: Modifiers::NONE,
    });
    app.input(key, &wheel);
    assert_eq!(app.windows.keys().len(), 1, "wheel opened no window");
    let logged = app.logged();
    assert_eq!(
        logged.iter().filter(|line| line.contains("Denied")).count(),
        2,
        "both move and wheel were refused as Denied: {logged:?}"
    );
}

#[test]
fn calls_committed_before_a_trap_mid_input_stay_applied() {
    let mut app = App::new("shell-trap-keeps-calls", true);
    let (key, _) = app.chart_window();
    app.draw(key);
    assert!(
        app.windows
            .shell_command(&mut app.host, key, "trap-after-open")
    );
    let at = app.label(key, "All");
    let routed = app.input(key, &press(at.x, at.y));
    assert!(routed.redraw, "trap asks for fallback redraw");
    assert!(
        matches!(app.host.shell_failure(), Some(ShellFailure::Trapped(_))),
        "shell trapped: {:?}",
        app.host.shell_failure()
    );
    assert_eq!(
        app.windows.keys().len(),
        2,
        "window opened before the trap stays open"
    );
    assert!(
        matches!(
            app.windows.take_shell_effects().as_slice(),
            [ShellEffect::WindowOpened { .. }]
        ),
        "effect from before the trap is kept"
    );
    undo(&mut app);
    assert_eq!(app.windows.keys().len(), 1, "undo takes back the kept open");
}

#[test]
fn chart_context_menu_command_gets_host_point_never_from_shell() {
    let mut app = App::new("shell-context-point", true);
    load_plugin(&mut app, "achart-test-plugin-marker");
    let marker = add_marker(&mut app);
    let (key, chart) = app.chart_window();
    attach_price_series(&mut app, chart);
    let app_cmds = Commands {
        commands: vec![
            AppCommand::new("plain", "Plain"),
            AppCommand::new("inspect", "Inspect"),
        ],
        keybindings: Vec::new(),
        menu: vec![MenuEntry {
            context: MenuContext::Chart,
            command: "inspect".into(),
        }],
    };
    let keymap = Keymap::new(
        &app_cmds,
        &app.host.bus().commands(),
        &KeyOverrides::default(),
    );
    app.host.shell_installed(&app_cmds, &keymap, &[]);
    app.draw(key);
    let point = Point::new(200.0, 150.0);
    app.input(key, &moved(point.x, point.y));
    app.input(key, &secondary(point.x, point.y));
    app.input(key, &secondary_release(point));
    app.click(key, "Mark the crosshair");
    app.host.deliver();
    app.host.step(Timestamp(400_000)).unwrap();
    let prices = f64s(&app.host, marker, "price");
    assert_eq!(prices.len(), 1, "marker got host's chart point");
    assert!(prices[0].is_finite(), "price came from chart scale");
    assert_non_chart_and_node_commands_omit_point(&mut app, key);
    app.draw(key);
    app.input(key, &secondary(point.x, point.y));
    app.input(key, &secondary_release(point));
    app.click(key, "Inspect");
    let effects = app.windows.take_shell_effects();
    assert!(
        matches!(
            effects.as_slice(),
            [ShellEffect::RunCommand { command, point: Some(pt), node: None, .. }]
                if command == "inspect" && (pt.price - prices[0]).abs() < 1e-9
        ),
        "app chart command got same host ChartPoint: {effects:?}"
    );
}

fn assert_non_chart_and_node_commands_omit_point(app: &mut App, key: WindowKey) {
    assert_eq!(
        run_cmd(app, key, None, "plain", None),
        Ok(ShellCallAnswer::Done)
    );
    assert!(
        matches!(
            app.windows.take_shell_effects().as_slice(),
            [ShellEffect::RunCommand { command, point: None, node: None, .. }] if command == "plain"
        ),
        "non-chart command omits chart point"
    );
    let p_node = app.panel(key);
    assert_eq!(
        run_cmd(app, key, None, "inspect", Some(node_number(p_node))),
        Ok(ShellCallAnswer::Done)
    );
    assert!(
        matches!(
            app.windows.take_shell_effects().as_slice(),
            [ShellEffect::RunCommand { command, point: None, node: Some(n), .. }]
                if command == "inspect" && *n == p_node
        ),
        "node-targeted command omits chart point"
    );
}

#[test]
fn close_window_undoes_window_charts_panels_and_layers_in_one_group() {
    let mut app = App::new("shell-close-window-undo", false);
    let (key, left, right) = app.two_charts();
    let panel = app.panel(key);
    let mut layer = Layer::new("w");
    let token = Token::Color(ColorToken::Surface1);
    layer.set(token, Value::parse_for(token.kind(), "#112233").unwrap());
    app.windows
        .set_window_theme(&mut app.host, key, layer)
        .unwrap();
    assert_eq!(
        act(&mut app, ShellCall::CloseWindow(WindowId(key.0))),
        Ok(ShellCallAnswer::Done)
    );
    assert!(app.windows.keys().is_empty(), "window closed");
    assert!(
        !app.host.graph().has_window(WindowId(key.0)),
        "graph window removed"
    );
    undo(&mut app);
    assert_eq!(app.windows.keys(), vec![key]);
    assert_eq!(app.windows.shown_charts(key), vec![left, right]);
    assert_eq!(app.windows.window(key).unwrap().panels(), &[panel]);
    assert!(
        !app.windows.window(key).unwrap().theme().is_empty(),
        "theme restored"
    );
}

#[test]
fn split_remove_and_move_chart_undo_in_one_group_and_keep_panel_windows_open() {
    let mut app = App::new("shell-chart-calls-undo", false);
    let (w1, c1) = app.chart_window();
    let panel = app.panel(w1);
    let ShellCallAnswer::Chart(c2) = act(
        &mut app,
        ShellCall::SplitChart {
            chart: c1,
            direction: Direction::TopToBottom,
            place: Place::Before,
        },
    )
    .unwrap() else {
        panic!("expected Chart answer");
    };
    assert_eq!(app.windows.shown_charts(w1), vec![c1, c2]);
    let ShellCallAnswer::Window(w2_id) = act(&mut app, ShellCall::OpenWindow).unwrap() else {
        panic!("expected Window answer");
    };
    let w2 = WindowKey(w2_id.0);
    assert_eq!(
        act(
            &mut app,
            ShellCall::MoveChart {
                chart: c2,
                window: w2_id
            }
        ),
        Ok(ShellCallAnswer::Done)
    );
    assert_eq!(app.windows.shown_charts(w1), vec![c1]);
    assert_eq!(
        act(&mut app, ShellCall::RemoveChart(c1)),
        Ok(ShellCallAnswer::Done)
    );
    assert!(
        app.windows.window(w1).is_some(),
        "window holding only a panel stays open"
    );
    assert_eq!(app.windows.window(w1).unwrap().panels(), &[panel]);
    assert!(
        app.windows.shown_charts(w1).is_empty(),
        "no charts left in w1"
    );
    undo(&mut app);
    assert_eq!(
        app.windows.shown_charts(w1),
        vec![c1],
        "one undo restores removed chart"
    );
    undo(&mut app);
    assert_eq!(
        app.windows.shown_charts(w1),
        vec![c1, c2],
        "one undo moves chart back"
    );
    assert_eq!(app.windows.shown_charts(w2).len(), 1);
}

#[test]
fn move_panel_changes_owner_closes_empty_source_and_undoes_in_one_group() {
    let mut app = App::new("shell-move-panel", false);
    let (w1, panel) = app
        .windows
        .open_panel_window(&mut app.host, "test.panel", no_settings())
        .unwrap();
    let (w2, _) = app.chart_window();
    app.windows
        .focus_panel(&mut app.host, w1, Some(panel))
        .unwrap();
    assert_eq!(
        act(
            &mut app,
            ShellCall::MovePanel {
                node: node_number(panel),
                window: WindowId(w2.0),
            },
        ),
        Ok(ShellCallAnswer::Done)
    );
    assert!(
        app.windows.window(w1).is_none(),
        "empty source window closed"
    );
    assert_eq!(app.windows.window(w2).unwrap().panels(), &[panel]);
    assert_eq!(
        app.host.graph().owner(panel),
        Some(GraphOwner::Window(WindowId(w2.0)))
    );
    undo(&mut app);
    assert!(
        app.windows.window(w1).is_some(),
        "undo reopens source window"
    );
    assert_eq!(app.windows.window(w1).unwrap().panels(), &[panel]);
    assert!(
        app.windows.window(w2).unwrap().panels().is_empty(),
        "panel left w2"
    );
    redo(&mut app);
    assert!(app.windows.window(w1).is_none(), "redo closes w1 again");
    assert_eq!(app.windows.window(w2).unwrap().panels(), &[panel]);
}

#[test]
fn move_panel_keeps_non_empty_source_window_and_clears_focus() {
    let mut app = App::new("shell-move-panel-keep", false);
    let (w1, _) = app.chart_window();
    let panel = app.panel(w1);
    let (w2, _) = app.chart_window();
    app.windows
        .focus_panel(&mut app.host, w1, Some(panel))
        .unwrap();
    let closed = app.windows.move_panel(&mut app.host, panel, w2).unwrap();
    assert_eq!(closed, None, "source window still has its chart");
    assert_eq!(app.windows.window(w1).unwrap().panel_focus(), None);
    assert_eq!(app.windows.window(w2).unwrap().panels(), &[panel]);
}

fn chart_link(app: &App, key: WindowKey, chart: ChartId) -> Option<LinkGroup> {
    app.windows.window(key)?.layout()?.chart(chart)?.link
}

/// The range of `chart`, wherever it is.
fn range(app: &App, chart: ChartId) -> achart_view::ChartRange {
    let windows = app.windows.saved();
    let mut layouts = windows.iter().filter_map(|window| window.layout.as_ref());
    layouts
        .find_map(|layout| layout.chart(chart))
        .unwrap()
        .range
}

#[test]
fn charts_the_shell_makes_start_on_the_apps_range() {
    use achart_view::{ChartRange, Latest};

    let mut app = App::new("shell-starting-range", false);
    let (_key, first) = app.chart_window();
    let latest = ChartRange::Latest(Latest::new(7.5, 4.0).unwrap());
    app.windows.set_starting_range(latest);
    let split = ShellCall::SplitChart {
        chart: first,
        direction: Direction::LeftToRight,
        place: Place::After,
    };
    let Ok(ShellCallAnswer::Chart(beside)) = act(&mut app, split) else {
        panic!("a chart");
    };
    assert_eq!(range(&app, beside), latest, "split off");
    assert_eq!(range(&app, first), ChartRange::All, "the open one stays");
    act(&mut app, ShellCall::OpenWindow).unwrap();
    let opened = app.windows.keys().pop().unwrap();
    let opened = app.windows.shown_charts(opened)[0];
    assert_eq!(range(&app, opened), latest, "in a new window");
}

fn act_done(app: &mut App, call: ShellCall<'_>) {
    assert_eq!(act(app, call), Ok(ShellCallAnswer::Done));
}

fn sym(app: &App, chart: ChartId) -> &str {
    &app.host.graph().chart(chart).unwrap().symbol
}

fn tf(app: &App, chart: ChartId) -> &str {
    &app.host.graph().chart(chart).unwrap().timeframe
}

/// Adds the random walk with a setting that picks its timeframe, `1h` or `4h`, and shows it on
/// `chart`.
fn show_timed_walk(app: &mut App, chart: ChartId) -> NodeId {
    const INTERVALS: &[StaticChoice] = &[
        StaticChoice {
            value: "1h",
            label: "1 hour",
        },
        StaticChoice {
            value: "4h",
            label: "4 hours",
        },
    ];
    const SETTINGS: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::inputs(
        "Walk",
        &[
            StaticField::f64("start", "Start", 100.0, 0.01..=1_000.0, 1.0),
            StaticField::f64("volatility", "Volatility", 0.01, 0.0..=0.99, 0.01),
            StaticField::choice("interval", "Interval", "1h", INTERVALS)
                .with_aliases(&[TIMEFRAME_ALIAS]),
        ],
    )]);
    let section = encode_static::<{ static_len(&SETTINGS) }>(&SETTINGS).unwrap();
    let walk = wasm("achart-test-plugin-random-walk");
    let walk = with_section(&walk, settings_schema::SECTION, &section).unwrap();
    let id = app.host.load_plugin(&walk, &[]).unwrap();
    let owner = Some(GraphOwner::Chart(chart));
    let node = app
        .host
        .add_resolved(&id, owner, YourDefaults::none())
        .unwrap();
    show_close(app, chart, node);
    node
}

#[test]
fn set_timeframe_loads_the_charts_source_and_tells_the_app() {
    let mut app = App::new("shell-timeframe", false);
    let (window, chart) = app.chart_window();
    let source = show_timed_walk(&mut app, chart);
    let view = app.view(window).charts[0].source.clone().unwrap();
    assert_eq!(view.timeframes, ["1h", "4h"]);
    let (_, linked) = app.chart_window();
    for chart in [chart, linked] {
        let group = Some(LinkGroup(3));
        act_done(&mut app, ShellCall::SetLinkGroup { chart, group });
    }
    let set = |timeframe| ShellCall::SetTimeframe { chart, timeframe };

    let refused = act(&mut app, set("5m")).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Malformed);
    let not_offered = ShellEffect::TimeframeRefused {
        window,
        chart,
        timeframe: "5m".into(),
        reason: TimeframeRefusal::NotOffered,
    };
    assert_eq!(app.windows.take_shell_effects(), [not_offered]);
    assert_eq!(tf(&app, chart), "1h");
    act_done(&mut app, set("1h"));
    assert_eq!(app.windows.take_shell_effects(), [], "nothing to load");

    act_done(&mut app, set("4h"));
    let opened = OpenedEntry {
        node: source,
        dropped: Vec::new(),
    };
    let changed = ShellEffect::TimeframeChanged {
        window,
        chart,
        old: "1h".into(),
        opened,
    };
    assert_eq!(app.windows.take_shell_effects(), [changed]);
    assert_eq!((tf(&app, chart), tf(&app, linked)), ("4h", "1h"));
    let loaded = app.host.graph().description(source).unwrap();
    let loaded = Settings::decode(&loaded.settings).unwrap();
    assert_eq!(loaded.str("interval"), Ok("4h"));
    undo(&mut app);
    assert_eq!(tf(&app, chart), "1h");
}

#[test]
fn the_app_hears_of_a_timeframe_that_the_source_offers_and_cant_load() {
    let mut app = App::new("shell-timeframe-fails", false);
    let (window, chart) = app.chart_window();
    let source = show_timed_walk(&mut app, chart);
    let kind = app.host.graph().description(source).unwrap().kind.clone();
    let on_4h = LayerTarget {
        plugin: kind,
        scope: TargetScope::Node(source),
        variant: Variant::Timeframe("4h".into()),
    };
    let fixed = Settings::new().with("interval", "1h");
    app.host.set_settings_layer(&on_4h, &fixed).unwrap();
    let before = app.host.graph().revision();
    let call = ShellCall::SetTimeframe {
        chart,
        timeframe: "4h",
    };
    let error = act(&mut app, call).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Failed);
    let refused = ShellEffect::TimeframeRefused {
        window,
        chart,
        timeframe: "4h".into(),
        reason: TimeframeRefusal::NotLoaded(error.message),
    };
    assert_eq!(app.windows.take_shell_effects(), [refused]);
    assert_eq!(tf(&app, chart), "1h");
    assert_eq!(app.host.graph().revision(), before);
}

#[test]
fn the_app_hears_whether_a_refused_timeframe_left_anything_changed() {
    let mut app = App::new("shell-timeframe-half", false);
    let (_, chart) = app.chart_window();
    let source = show_timed_walk(&mut app, chart);
    let alert = wasm("achart-plugin-alert");
    let manifest = read_manifest(&alert).unwrap();
    app.host.load_plugin(&alert, &manifest.permissions).unwrap();
    let owner = Some(GraphOwner::Chart(chart));
    app.host
        .add_resolved(&manifest.id, owner, YourDefaults::none())
        .unwrap();
    // The alert refuses an unmatched brace once the chart is at 4h, after the source loaded it.
    let on_4h = LayerTarget {
        plugin: manifest.id,
        scope: TargetScope::Workspace,
        variant: Variant::Timeframe("4h".into()),
    };
    let brace = Settings::new().with("text", "{");
    app.host.set_settings_layer(&on_4h, &brace).unwrap();
    let interval = |app: &App| {
        let running = app.host.graph().description(source).unwrap();
        let settings = Settings::decode(&running.settings).unwrap();
        settings.str("interval").unwrap().to_owned()
    };
    let refusal = |app: &mut App| {
        let timeframe = "4h";
        act(app, ShellCall::SetTimeframe { chart, timeframe }).unwrap_err();
        let effects = app.windows.take_shell_effects();
        let [ShellEffect::TimeframeRefused { reason, .. }] = &effects[..] else {
            panic!("{effects:?}");
        };
        reason.clone()
    };

    let nothing = refusal(&mut app);
    assert!(
        matches!(nothing, TimeframeRefusal::NotLoaded(_)),
        "{nothing:?}"
    );
    assert_eq!((interval(&app), tf(&app, chart)), ("1h".into(), "1h"));

    app.host.graph_mut().set_undo_limit(0);
    let half = refusal(&mut app);
    assert!(matches!(half, TimeframeRefusal::HalfMade(_)), "{half:?}");
    assert_eq!((interval(&app), tf(&app, chart)), ("4h".into(), "1h"));
}

#[test]
fn a_refused_timeframe_passes_on_a_plugins_error_only_in_part() {
    let error = NodeError {
        message: "ä".repeat(1000),
    };
    let node = NodeId::from_index(3);
    let build = StackError::Build { node, error };
    let refusal = TimeframeRefusal::of(&WindowError::Source(Box::new(build.into())));
    let TimeframeRefusal::NotLoaded(text) = refusal else {
        panic!("{refusal:?}");
    };
    assert!((1023..=1024).contains(&text.len()), "{}", text.len());
}

#[test]
fn a_timeframe_the_engine_cant_load_is_the_apps_to_set() {
    let mut app = App::new("shell-timeframe-app", false);
    let (window, chart) = app.chart_window();
    let before = app.host.graph().revision();
    let call = ShellCall::SetTimeframe {
        chart,
        timeframe: "4h",
    };
    act_done(&mut app, call);
    let asked = ShellEffect::SetTimeframe {
        window,
        chart,
        timeframe: "4h".into(),
    };
    assert_eq!(app.windows.take_shell_effects(), [asked]);
    assert_eq!(tf(&app, chart), "1h", "it keeps the name of its bars");
    assert_eq!(app.host.graph().revision(), before);
}

#[test]
fn set_symbol_and_link_group_record_undoable_edits() {
    let mut app = App::new("shell-chart-props", false);
    let (w1, c1) = app.chart_window();
    let (w2, c2) = app.chart_window();
    let g3 = Some(LinkGroup(3));
    for chart in [c1, c2] {
        act_done(&mut app, ShellCall::SetLinkGroup { chart, group: g3 });
    }
    act_done(
        &mut app,
        ShellCall::SetSymbol {
            chart: c1,
            symbol: "ADA",
        },
    );
    assert_eq!((sym(&app, c1), sym(&app, c2)), ("ADA", "ADA"));
    let label = Some("Symbol changed");
    assert_eq!(app.host.undo().unwrap().label(), label);
    assert_eq!(app.host.redo().unwrap().label(), label);
    let rev = app.host.graph().revision();
    act_done(
        &mut app,
        ShellCall::SetLinkGroup {
            chart: c1,
            group: g3,
        },
    );
    assert_eq!(app.host.graph().revision(), rev, "no-op edits add no step");
    undo(&mut app);
    assert_eq!((sym(&app, c1), sym(&app, c2)), ("BTC", "BTC"));
    undo(&mut app);
    assert_eq!(
        (chart_link(&app, w2, c2), chart_link(&app, w1, c1)),
        (None, g3)
    );
}

fn assert_settings_effect(
    app: &mut App,
    (key, node): (WindowKey, NodeId),
    (target, variant, view): (SettingsTarget, SettingsVariant, FormView),
    (scope, expected_variant, expected_view): (TargetScope, Variant, View),
) {
    let call = ShellCall::OpenSettings {
        node: node_number(node),
        target,
        variant,
        view,
    };
    act_done(app, call);
    assert_eq!(
        app.windows.take_shell_effects(),
        vec![ShellEffect::OpenSettings {
            window: key,
            node,
            target: LayerTarget {
                plugin: "test.random-walk".into(),
                scope,
                variant: expected_variant,
            },
            view: expected_view,
        }]
    );
}

#[test]
fn open_settings_allows_reachable_nodes_and_validates_target_and_variant() {
    use FormView as F;
    use SettingsTarget as T;
    use SettingsVariant as V;
    let mut app = App::new("shell-open-settings", false);
    let (key, chart) = app.chart_window();
    let node = load_random_walk_on_chart(&mut app, chart);
    let mut check = |req, expected| assert_settings_effect(&mut app, (key, node), req, expected);
    check(
        (T::Node, V::All, F::Primary),
        (TargetScope::Node(node), Variant::All, View::Primary),
    );
    check(
        (T::Chart, V::Symbol, F::Full),
        (
            TargetScope::Chart(chart),
            Variant::Symbol("BTC".into()),
            View::Full,
        ),
    );
    check(
        (T::Window, V::Timeframe, F::Primary),
        (
            TargetScope::Window(WindowId(key.0)),
            Variant::Timeframe("1h".into()),
            View::Primary,
        ),
    );
    let both = Variant::Both {
        symbol: "BTC".into(),
        timeframe: "1h".into(),
    };
    check(
        (T::Workspace, V::SymbolAndTimeframe, F::Full),
        (TargetScope::Workspace, both, View::Full),
    );
    check(
        (T::Defaults, V::All, F::Full),
        (TargetScope::Defaults, Variant::All, View::Full),
    );
    let err = open_settings_err(&mut app, node_number(node), T::Preset, V::All);
    assert_eq!(err, ErrorKind::Failed);
}

#[test]
fn plugin_manager_and_install_emit_effects_with_no_arguments() {
    let mut app = App::new("shell-trust-calls", false);
    assert_eq!(
        act(&mut app, ShellCall::PluginManager),
        Ok(ShellCallAnswer::Done)
    );
    assert_eq!(act(&mut app, ShellCall::Install), Ok(ShellCallAnswer::Done));
    assert_eq!(
        app.windows.take_shell_effects(),
        vec![ShellEffect::PluginManager, ShellEffect::Install]
    );
}

#[test]
fn non_panel_nodes_are_refused_in_panel_calls_and_run_command() {
    let mut app = App::new("shell-refuse-non-panel", true);
    load_plugin(&mut app, "achart-test-plugin-marker");
    let (key, chart) = app.chart_window();
    let (other, _) = app.chart_window();
    let unowned = add_marker(&mut app);
    let chart_owned = add_marker(&mut app);
    app.host
        .set_owner(Subject::Node(chart_owned), Some(GraphOwner::Chart(chart)))
        .unwrap();
    let window_owned = add_marker(&mut app);
    let owner = Some(GraphOwner::Window(WindowId(key.0)));
    app.host
        .set_owner(Subject::Node(window_owned), owner)
        .unwrap();
    for node in [unowned, chart_owned, window_owned] {
        let num = node_number(node);
        assert_eq!(
            act_err(&mut app, ShellCall::ClosePanel { node: num }),
            ErrorKind::Denied
        );
        assert_eq!(
            act_err(
                &mut app,
                ShellCall::MovePanel {
                    node: num,
                    window: WindowId(other.0)
                }
            ),
            ErrorKind::Denied
        );
        assert_eq!(
            act_err(
                &mut app,
                ShellCall::KeyboardTarget {
                    window: WindowId(key.0),
                    target: KeyboardTarget::Panel(num)
                }
            ),
            ErrorKind::Denied
        );
        assert_eq!(
            run_cmd(&mut app, key, Some("test.marker"), "clear", Some(num))
                .unwrap_err()
                .kind,
            ErrorKind::Denied
        );
    }
    let panel_other = app.panel(other);
    let target = KeyboardTarget::Panel(node_number(panel_other));
    assert_eq!(
        act_err(
            &mut app,
            ShellCall::KeyboardTarget {
                window: WindowId(key.0),
                target
            }
        ),
        ErrorKind::Denied,
        "panel in another window cannot take this window's keyboard"
    );
}

#[test]
fn open_settings_refuses_unreachable_and_invalid_nodes() {
    let mut app = App::new("shell-refuse-settings", false);
    let (key, _) = app.chart_window();
    let walk_id = load_plugin(&mut app, "achart-test-plugin-random-walk");
    let unowned = app
        .host
        .add_resolved(&walk_id, None, YourDefaults::none())
        .unwrap();
    assert_eq!(
        open_settings_err(
            &mut app,
            node_number(unowned),
            SettingsTarget::Node,
            SettingsVariant::All
        ),
        ErrorKind::Denied,
        "unowned broker/strategy node is unreachable from any window"
    );
    let panel = app.panel(key);
    assert_eq!(
        open_settings_err(
            &mut app,
            node_number(panel),
            SettingsTarget::Chart,
            SettingsVariant::All
        ),
        ErrorKind::Malformed
    );
    assert_eq!(
        open_settings_err(
            &mut app,
            node_number(panel),
            SettingsTarget::Node,
            SettingsVariant::All
        ),
        ErrorKind::Malformed,
        "panel without schema has no settings form"
    );
    assert_eq!(
        open_settings_err(&mut app, 9999, SettingsTarget::Node, SettingsVariant::All),
        ErrorKind::Malformed
    );
}

fn missing_window_and_panel_cases(key: WindowKey, panel: NodeId) -> Vec<ShellCall<'static>> {
    let (win, no_win, no_chart, no_node) = (WindowId(key.0), WindowId(99), ChartId(99), 9999);
    let pnum = node_number(panel);
    vec![
        ShellCall::CloseWindow(no_win),
        ShellCall::KeyboardTarget {
            window: no_win,
            target: KeyboardTarget::Shell,
        },
        ShellCall::KeyboardTarget {
            window: win,
            target: KeyboardTarget::Chart(no_chart),
        },
        ShellCall::KeyboardTarget {
            window: win,
            target: KeyboardTarget::Panel(no_node),
        },
        ShellCall::OpenPanel {
            window: no_win,
            plugin: "test.panel",
        },
        ShellCall::ClosePanel { node: no_node },
        ShellCall::MovePanel {
            node: no_node,
            window: win,
        },
        ShellCall::MovePanel {
            node: pnum,
            window: no_win,
        },
        ShellCall::MovePanel {
            node: pnum,
            window: win,
        },
        ShellCall::OpenPalette {
            window: no_win,
            scope: None,
            anchor: None,
        },
    ]
}

fn missing_chart_and_cmd_cases(key: WindowKey, chart: ChartId) -> Vec<ShellCall<'static>> {
    let (win, no_win, no_chart, no_node) = (WindowId(key.0), WindowId(99), ChartId(99), 9999);
    let cmd = CommandName {
        plugin: None,
        id: "x",
    };
    vec![
        ShellCall::SplitChart {
            chart: no_chart,
            direction: Direction::LeftToRight,
            place: Place::After,
        },
        ShellCall::RemoveChart(no_chart),
        ShellCall::MoveChart {
            chart: no_chart,
            window: win,
        },
        ShellCall::MoveChart {
            chart,
            window: no_win,
        },
        ShellCall::MoveChart { chart, window: win },
        ShellCall::SetSymbol {
            chart: no_chart,
            symbol: "BTC",
        },
        ShellCall::SetTimeframe {
            chart: no_chart,
            timeframe: "1h",
        },
        ShellCall::SetLinkGroup {
            chart: no_chart,
            group: None,
        },
        ShellCall::RunCommand {
            window: no_win,
            command: cmd,
            node: None,
        },
        ShellCall::RunCommand {
            window: win,
            command: cmd,
            node: Some(no_node),
        },
    ]
}

#[test]
fn missing_windows_charts_and_nodes_are_refused() {
    let mut app = App::new("shell-refuse-missing", false);
    let (key, chart) = app.chart_window();
    let panel = app.panel(key);
    let cases = missing_window_and_panel_cases(key, panel)
        .into_iter()
        .chain(missing_chart_and_cmd_cases(key, chart));
    for call in cases {
        assert_eq!(act_err(&mut app, call), ErrorKind::Malformed, "{call:?}");
    }
    let bad = ShellCall::OpenPanel {
        window: WindowId(key.0),
        plugin: SHELL,
    };
    assert_eq!(act_err(&mut app, bad), ErrorKind::Denied);
}

#[test]
fn reserved_chords_are_left_out_of_installed_so_run_command_cannot_reach_them() {
    let mut app = App::new("shell-reserved-chords", true);
    let (key, _) = app.chart_window();
    let app_cmds = Commands {
        commands: vec![
            AppCommand::new("save", "Save"),
            AppCommand::new("settings", "Settings"),
            AppCommand::new("panic", "Plain window"),
            AppCommand::new("toggle", "Toggle"),
        ],
        keybindings: Vec::new(),
        menu: vec![
            MenuEntry {
                context: MenuContext::Chart,
                command: "save".into(),
            },
            MenuEntry {
                context: MenuContext::Chart,
                command: "settings".into(),
            },
            MenuEntry {
                context: MenuContext::Chart,
                command: "panic".into(),
            },
            MenuEntry {
                context: MenuContext::Chart,
                command: "toggle".into(),
            },
        ],
    };
    let reserved = ["save", "settings", "panic"];
    let keymap = Keymap::new(&app_cmds, &[], &KeyOverrides::default());
    let installed = app.host.installed(&app_cmds, &keymap, &reserved);
    for id in reserved {
        assert!(
            !installed
                .commands
                .iter()
                .any(|c| c.plugin.is_none() && c.id == id),
            "reserved command {id} excluded from Installed"
        );
    }
    app.host.shell_installed(&app_cmds, &keymap, &reserved);
    app.draw(key);
    app.input(key, &secondary(200.0, 200.0));
    let shown = texts(&app.draw(key));
    assert!(
        shown.contains(&"Toggle".to_owned()),
        "non-reserved command shown"
    );
    for title in ["Save", "Settings", "Plain window"] {
        assert!(
            !shown.contains(&title.to_owned()),
            "reserved {title} never offered"
        );
    }
}

#[test]
fn custom_shell_actions_override_and_standalone_host_command_work() {
    struct Counting(usize);
    impl ShellActions for Counting {
        fn act(&mut self, call: ShellCall<'_>) -> Result<ShellCallAnswer, HostError> {
            self.0 += 1;
            Ok(match call.answer() {
                ShellCallAnswer::Window(_) => ShellCallAnswer::Window(WindowId(42)),
                other @ (ShellCallAnswer::Done
                | ShellCallAnswer::Node(_)
                | ShellCallAnswer::Chart(_)) => other,
            })
        }
    }
    let mut app = App::new("shell-custom-actions", false);
    let counter = Rc::new(RefCell::new(Counting(0)));
    let actions: Rc<RefCell<dyn ShellActions>> = Rc::<RefCell<Counting>>::clone(&counter);
    let theme = app.theme.clone();
    app.host
        .start_shell(SHELL, None, &theme, Some(actions))
        .unwrap();
    let (key, _) = app.chart_window();
    assert!(app.windows.shell_command(&mut app.host, key, "new-window"));
    assert_eq!(counter.borrow().0, 1, "custom actions answered the call");
    assert_eq!(app.windows.keys().len(), 1, "desktop bridge was bypassed");
    // Without Windows attached, Host::shell_command fails the bridge call cleanly.
    let mut plain = App::new("shell-bridge-unattached", true);
    let (plain_key, _) = plain.chart_window();
    plain.logged();
    assert!(
        plain
            .host
            .shell_command(WindowId(plain_key.0), "new-window")
    );
    assert!(
        plain.logged().iter().any(|line| line.contains("Failed")),
        "unattached bridge reports Failed"
    );
}

#[test]
fn window_methods_report_errors_for_missing_windows_and_charts() {
    let mut app = App::new("shell-window-errors", false);
    let (w1, c1) = app.chart_window();
    let panel = app.panel(w1);
    assert_eq!(
        app.windows.move_panel(&mut app.host, panel, WindowKey(99)),
        Err(WindowError::NoSuchWindow(WindowKey(99)))
    );
    assert_eq!(
        app.windows.move_panel(&mut app.host, panel, w1),
        Err(WindowError::SameWindow(w1))
    );
    assert_eq!(
        app.windows
            .move_panel(&mut app.host, NodeId::from_index(99), w1),
        Err(WindowError::NoSuchPanel(NodeId::from_index(99)))
    );
    assert!(matches!(
        app.windows
            .set_timeframe(&mut app.host, WindowKey(99), c1, "5m"),
        Err(WindowError::NoSuchWindow(_))
    ));
    assert!(matches!(
        app.windows
            .set_timeframe(&mut app.host, w1, ChartId(99), "5m"),
        Err(WindowError::Layout(_))
    ));
    assert!(matches!(
        app.windows
            .set_link_group(&mut app.host, WindowKey(99), c1, None),
        Err(WindowError::NoSuchWindow(_))
    ));
    assert!(matches!(
        app.windows
            .set_link_group(&mut app.host, w1, ChartId(99), None),
        Err(WindowError::Layout(_))
    ));
    assert_eq!(
        app.windows
            .set_link_group(&mut app.host, w1, c1, Some(LinkGroup(1))),
        Ok(true)
    );
    assert_eq!(
        app.windows
            .set_link_group(&mut app.host, w1, c1, Some(LinkGroup(1))),
        Ok(false)
    );
}

fn load_schema_cmd_panel(app: &mut App) -> String {
    const MANIFEST: StaticManifest = StaticManifest {
        id: "test.panel.rich",
        version: "0.1.0",
        roles: &[Role::Panel],
        permissions: &[],
        ..StaticManifest::BLANK
    };
    const SCHEMA: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::inputs(
        "Panel",
        &[StaticField::int("buttons", "Buttons", 1, 1..=10, 1)],
    )]);
    const CMDS: StaticCommands = StaticCommands {
        commands: &[StaticCommand::new("reset", "Reset")],
        keybindings: &[],
        menu: &[StaticMenuEntry {
            context: MenuContext::Node,
            command: "reset",
        }],
    };
    let raw = wasm("achart-test-plugin-panel");
    let manifest_bytes = MANIFEST.encode::<{ MANIFEST.encoded_len() }>().unwrap();
    let schema_bytes = encode_static::<{ static_len(&SCHEMA) }>(&SCHEMA).unwrap();
    let cmd_bytes = CMDS.encode::<{ CMDS.encoded_len() }>().unwrap();
    let patched = with_section(&raw, achart_abi::manifest::SECTION, &manifest_bytes).unwrap();
    let patched = with_section(&patched, settings_schema::SECTION, &schema_bytes).unwrap();
    let patched = with_section(&patched, achart_abi::commands::SECTION, &cmd_bytes).unwrap();
    app.host.load_plugin(&patched, &[]).unwrap()
}

#[test]
fn host_is_panel_and_node_link_distinguish_live_panels_from_compute_nodes() {
    let mut app = App::new("shell-is-panel", false);
    load_plugin(&mut app, "achart-test-plugin-marker");
    let (key, _) = app.chart_window();
    let marker = add_marker(&mut app);
    assert!(!app.host.is_panel(marker), "compute node is not a panel");
    let owner = Some(GraphOwner::Window(WindowId(key.0)));
    app.host.set_owner(Subject::Node(marker), owner).unwrap();
    app.windows.follow_graph(app.host.graph());
    assert_eq!(
        act_err(
            &mut app,
            ShellCall::ClosePanel {
                node: node_number(marker)
            }
        ),
        ErrorKind::Denied
    );
    let link = app.host.node_link(marker).unwrap().clone();
    let clear = Invocation {
        command: "clear".into(),
        point: None,
        arguments: None,
    };
    app.host
        .bus()
        .invoke_node("test.marker", &link, &clear, InvokedBy::App)
        .unwrap();
    app.host.deliver();
    assert!(
        app.host.take_unreached().is_empty(),
        "real node_link reached marker"
    );
}

#[test]
fn open_panel_resolves_settings_schema_and_routes_node_commands() {
    let mut app = App::new("shell-rich-panel", false);
    load_plugin(&mut app, "achart-test-plugin-marker");
    let rich = load_schema_cmd_panel(&mut app);
    let (key, _) = app.chart_window();
    let layer = LayerTarget {
        plugin: rich.clone(),
        scope: TargetScope::Window(WindowId(key.0)),
        variant: Variant::All,
    };
    app.host
        .set_layer_value(&layer, "buttons", Some(Setting::Int(3)))
        .unwrap();
    let call = ShellCall::OpenPanel {
        window: WindowId(key.0),
        plugin: &rich,
    };
    let ShellCallAnswer::Node(num) = act(&mut app, call).unwrap() else {
        panic!("expected Node answer");
    };
    let panel = NodeId::from_index(usize::try_from(num).unwrap());
    assert!(app.host.is_panel(panel), "opened panel is live");
    assert_eq!(
        app.host
            .resolve_settings(Subject::Node(panel))
            .unwrap()
            .settings
            .get("buttons"),
        Some(&Setting::Int(3))
    );
    assert_eq!(
        run_cmd(&mut app, key, Some(&rich), "reset", Some(num)),
        Ok(ShellCallAnswer::Done)
    );
    assert_eq!(
        run_cmd(&mut app, key, Some("test.marker"), "clear", Some(num))
            .unwrap_err()
            .kind,
        ErrorKind::Denied
    );
    app.windows.close_panel(&mut app.host, key, panel).unwrap();
    assert!(!app.host.is_panel(panel), "removed panel is no longer live");
}

/// Opens a panel of `plugin` in `key`'s window through the shell's call, and returns its node.
fn open_panel(app: &mut App, key: WindowKey, plugin: &str) -> NodeId {
    let call = ShellCall::OpenPanel {
        window: WindowId(key.0),
        plugin,
    };
    let Ok(ShellCallAnswer::Node(number)) = act(app, call) else {
        panic!("expected Node answer");
    };
    NodeId::from_index(usize::try_from(number).unwrap())
}

/// The value of `buttons` the node `panel` resolves to.
fn buttons(app: &App, panel: NodeId) -> Option<Setting> {
    app.host
        .resolve_settings(Subject::Node(panel))
        .unwrap()
        .settings
        .get("buttons")
        .cloned()
}

/// The value of `buttons` in the workspace's copy of your defaults for `plugin`, if it holds one.
fn copied_buttons(app: &App, plugin: &str) -> Option<Setting> {
    let copy = LayerTarget {
        plugin: plugin.to_owned(),
        scope: TargetScope::Defaults,
        variant: Variant::All,
    };
    match app.host.settings_layer(&copy).unwrap() {
        None => None,
        Some(LayerValues::Applied(values)) => values.get("buttons").cloned(),
        Some(other) => panic!("the copy doesn't read: {other:?}"),
    }
}

/// Preferences in `test`'s folder whose your defaults for `plugin` set `buttons`.
fn preferences_with_buttons(app: &App, test: &str, plugin: &str, buttons: i64) -> Preferences {
    let mut preferences = Preferences::empty(empty_folder(test).join("preferences.toml"));
    let schema = app.host.schema_of(plugin).unwrap();
    preferences
        .set_plugin(
            plugin,
            schema,
            Settings::new().with("buttons", Setting::Int(buttons)),
        )
        .unwrap();
    preferences
}

#[test]
fn a_shell_opened_panel_takes_the_workspaces_copy_of_your_defaults() {
    let mut app = App::new("shell-panel-defaults", false);
    let rich = load_schema_cmd_panel(&mut app);
    let (key, _) = app.chart_window();
    let preferences = preferences_with_buttons(&app, "shell-panel-defaults-file", &rich, 7);
    let _none = app.host.set_preferences(preferences);

    let first = open_panel(&mut app, key, &rich);
    assert_eq!(buttons(&app, first), Some(Setting::Int(7)));
    assert_eq!(copied_buttons(&app, &rich), Some(Setting::Int(7)));

    // The file changes, but the workspace keeps the copy it took.
    let changed = preferences_with_buttons(&app, "shell-panel-defaults-changed", &rich, 9);
    let _held = app.host.set_preferences(changed);
    let second = open_panel(&mut app, key, &rich);
    assert_eq!(buttons(&app, second), Some(Setting::Int(7)));

    undo(&mut app);
    assert!(!app.host.is_panel(second));
    assert_eq!(copied_buttons(&app, &rich), Some(Setting::Int(7)));
    undo(&mut app);
    assert!(!app.host.is_panel(first), "undo takes the panel away");
    assert_eq!(copied_buttons(&app, &rich), None, "and the copy with it");
}

#[test]
fn a_shell_opened_panel_reads_the_defaults_the_host_just_set() {
    let mut app = App::new("shell-panel-set-defaults", false);
    let rich = load_schema_cmd_panel(&mut app);
    let (key, _) = app.chart_window();
    let _held = app.host.set_preferences(Preferences::empty(
        empty_folder("shell-panel-set-defaults-file").join("preferences.toml"),
    ));
    app.host
        .set_your_defaults(&rich, &Variant::All, &[("buttons", Some(Setting::Int(4)))])
        .unwrap();
    let panel = open_panel(&mut app, key, &rich);
    assert_eq!(buttons(&app, panel), Some(Setting::Int(4)));
}

#[test]
fn a_shell_opened_panel_reads_your_defaults_after_undo_and_redo() {
    let mut app = App::new("shell-panel-walked-defaults", false);
    let rich = load_schema_cmd_panel(&mut app);
    let (key, _) = app.chart_window();
    let _held = app.host.set_preferences(Preferences::empty(
        empty_folder("shell-panel-walked-defaults-file").join("preferences.toml"),
    ));
    let set = [("buttons", Some(Setting::Int(4)))];
    app.host
        .set_your_defaults(&rich, &Variant::All, &set)
        .unwrap();
    let walked = app.host.undo_with_preferences().unwrap();
    assert!(
        matches!(&walked, Walked::Step { app_edits, .. } if app_edits.is_empty()),
        "the undo edits only the file: {walked:?}"
    );
    let walked = app.host.redo_with_preferences().unwrap();
    assert!(
        matches!(&walked, Walked::Step { app_edits, .. } if app_edits.is_empty()),
        "the redo edits only the file: {walked:?}"
    );
    let redone = open_panel(&mut app, key, &rich);
    assert_eq!(buttons(&app, redone), Some(Setting::Int(4)), "after redo");

    undo(&mut app);
    let walked = app.host.undo_with_preferences().unwrap();
    assert!(
        matches!(&walked, Walked::Step { app_edits, .. } if app_edits.is_empty()),
        "the undo edits only the file: {walked:?}"
    );
    let undone = open_panel(&mut app, key, &rich);
    assert_eq!(buttons(&app, undone), Some(Setting::Int(1)), "after undo");
}

#[test]
fn a_shell_opened_panel_without_preferences_takes_the_plugins_defaults() {
    let mut app = App::new("shell-panel-no-defaults", false);
    let rich = load_schema_cmd_panel(&mut app);
    let (key, _) = app.chart_window();
    let panel = open_panel(&mut app, key, &rich);
    assert_eq!(buttons(&app, panel), Some(Setting::Int(1)));
    assert_eq!(copied_buttons(&app, &rich), None);
}

#[test]
fn shell_self_run_command_queues_during_input_and_blocks_recursion() {
    let mut app = App::new("shell-self-cmd", true);
    let (key, _) = app.chart_window();
    app.draw(key);
    assert!(!app.windows.shell_command(&mut app.host, key, "nothing"));
    assert!(
        app.windows
            .shell_command(&mut app.host, key, "act-then-err")
    );
    assert_eq!(
        app.windows.keys().len(),
        2,
        "window opened before Err stayed"
    );
    assert!(
        app.windows
            .shell_command(&mut app.host, key, "run-self-on-press")
    );
    let at = app.label(key, "All");
    let views_before = app.host.shell_views();
    let routed = app.input(key, &press(at.x, at.y));
    assert!(routed.redraw, "acted forces redraw");
    assert_eq!(
        app.windows.keys().len(),
        3,
        "queued self-command opened third window"
    );
    app.draw(key);
    assert!(
        app.host.shell_views() > views_before,
        "acted invalidated views"
    );
    app.logged();
    assert!(
        app.windows
            .shell_command(&mut app.host, key, "run-self-in-cmd")
    );
    assert_eq!(
        app.windows.keys().len(),
        3,
        "recursive self-command blocked"
    );
    assert!(app.logged().iter().any(|l| l.contains("Failed")));
}

#[test]
fn direct_shell_run_command_and_focus_drain_work() {
    let mut app = App::new("shell-direct-cmd", true);
    let (key, _) = app.chart_window();
    app.draw(key);
    assert_eq!(
        run_cmd(&mut app, key, Some(SHELL), "new-window", None),
        Ok(ShellCallAnswer::Done)
    );
    assert_eq!(
        app.windows.keys().len(),
        2,
        "direct self RunCommand opened window"
    );
    let panel = app.panel(key);
    assert_eq!(
        run_cmd(
            &mut app,
            key,
            Some(SHELL),
            "new-window",
            Some(node_number(panel))
        )
        .unwrap_err()
        .kind,
        ErrorKind::Denied
    );
    app.host.take_shell_inputs();
    app.type_symbol(key, "BTC 1h");
    assert!(
        app.host
            .take_shell_inputs()
            .contains(&Event::Text(TextEvent::FocusGained)),
        "FocusGained drained"
    );
}

#[test]
fn open_settings_checks_empty_symbol_and_timeframe_variants() {
    let mut app = App::new("shell-settings-empty-vars", false);
    let (_, c_blank_sym) = app.windows.open(&mut app.host, new_chart("")).unwrap();
    let walk = load_random_walk_on_chart(&mut app, c_blank_sym);
    for variant in [SettingsVariant::Symbol, SettingsVariant::SymbolAndTimeframe] {
        let err = act(
            &mut app,
            ShellCall::OpenSettings {
                node: node_number(walk),
                target: SettingsTarget::Chart,
                variant,
                view: FormView::Full,
            },
        );
        assert_eq!(err.unwrap_err().kind, ErrorKind::Malformed, "{variant:?}");
    }
    let mut blank_tf = new_chart("ETH");
    blank_tf.timeframe.clear();
    let (_, c_blank_tf) = app.windows.open(&mut app.host, blank_tf).unwrap();
    let walk_tf = app
        .host
        .add_resolved(
            "test.random-walk",
            Some(GraphOwner::Chart(c_blank_tf)),
            YourDefaults::none(),
        )
        .unwrap();
    for variant in [
        SettingsVariant::Timeframe,
        SettingsVariant::SymbolAndTimeframe,
    ] {
        let err = act(
            &mut app,
            ShellCall::OpenSettings {
                node: node_number(walk_tf),
                target: SettingsTarget::Chart,
                variant,
                view: FormView::Full,
            },
        );
        assert_eq!(err.unwrap_err().kind, ErrorKind::Malformed, "{variant:?}");
    }
}

#[test]
fn open_settings_checks_panel_schema_and_non_open_window_owner() {
    let mut app = App::new("shell-settings-panel-closed", false);
    let rich = load_schema_cmd_panel(&mut app);
    let (key, _) = app.chart_window();
    let ShellCallAnswer::Node(pnum) = act(
        &mut app,
        ShellCall::OpenPanel {
            window: WindowId(key.0),
            plugin: &rich,
        },
    )
    .unwrap() else {
        panic!("expected Node");
    };
    assert_eq!(
        act(
            &mut app,
            ShellCall::OpenSettings {
                node: pnum,
                target: SettingsTarget::Window,
                variant: SettingsVariant::All,
                view: FormView::Primary,
            }
        ),
        Ok(ShellCallAnswer::Done)
    );
    assert_eq!(
        act(
            &mut app,
            ShellCall::OpenSettings {
                node: pnum,
                target: SettingsTarget::Window,
                variant: SettingsVariant::Symbol,
                view: FormView::Primary,
            }
        )
        .unwrap_err()
        .kind,
        ErrorKind::Malformed
    );
    load_plugin(&mut app, "achart-test-plugin-random-walk");
    let closed_win = WindowId(777);
    assert!(app.host.graph_mut().add_window(closed_win));
    let hidden_node = add_walk(&mut app, GraphOwner::Window(closed_win));
    assert_eq!(
        act(
            &mut app,
            ShellCall::OpenSettings {
                node: node_number(hidden_node),
                target: SettingsTarget::Node,
                variant: SettingsVariant::All,
                view: FormView::Full,
            }
        )
        .unwrap_err()
        .kind,
        ErrorKind::Denied
    );
}

#[test]
fn bus_fallback_menus_and_app_node_command_omit_chart_point() {
    let mut app = App::new("shell-bus-fallback", false);
    load_plugin(&mut app, "achart-test-plugin-marker");
    let marker = add_marker(&mut app);
    let (w1, c1) = app.chart_window();
    attach_price_series(&mut app, c1);
    app.draw(w1);
    let area = app
        .windows
        .window(w1)
        .unwrap()
        .area(c1, super::SIZE)
        .unwrap();
    let win1 = app.windows.open.get_mut(&w1).unwrap();
    win1.panel_state.shell.context = Some(crate::ContextPress {
        chart: c1,
        point: Point::new(200.0, 150.0),
        time: None,
    });
    win1.panel_state.shell.context_area = Some(area);
    assert_eq!(
        run_cmd(&mut app, w1, Some("test.marker"), "mark", None),
        Ok(ShellCallAnswer::Done)
    );
    app.host.deliver();
    app.host.step(Timestamp(400_000)).unwrap();
    assert_eq!(f64s(&app.host, marker, "price").len(), 1);
    let p1 = app.panel(w1);
    assert_eq!(
        run_cmd(&mut app, w1, None, "panel-act", Some(node_number(p1))),
        Ok(ShellCallAnswer::Done)
    );
    assert!(
        matches!(
            app.windows.take_shell_effects().as_slice(),
            [ShellEffect::RunCommand { node: Some(n), point: None, .. }] if *n == p1
        ),
        "node command gets no chart point"
    );
}

#[test]
fn move_panel_focus_loss_and_set_link_group_crosshair_clear() {
    let mut app = App::new("shell-move-link-focus", false);
    let (w1, c1) = app.chart_window();
    let (w2, c2) = app.chart_window();
    attach_price_series(&mut app, c1);
    app.draw(w1);
    let p1 = app.panel(w1);
    app.inputs(p1);
    app.windows.move_panel(&mut app.host, p1, w2).unwrap();
    assert_eq!(app.inputs(p1), 0, "unfocused move sent no FocusLost");
    app.windows
        .focus_panel(&mut app.host, w2, Some(p1))
        .unwrap();
    app.inputs(p1);
    app.windows.move_panel(&mut app.host, p1, w1).unwrap();
    assert_eq!(app.inputs(p1), 1, "focused move sent FocusLost");
    app.windows
        .set_link_group(&mut app.host, w1, c1, Some(LinkGroup(1)))
        .unwrap();
    app.windows
        .set_link_group(&mut app.host, w2, c2, Some(LinkGroup(1)))
        .unwrap();
    app.input(w1, &moved(200.0, 150.0));
    app.host.deliver();
    assert!(
        app.windows.receive(&mut app.host, &mut |_, _| {}).0,
        "w2 followed crosshair"
    );
    app.windows
        .set_link_group(&mut app.host, w1, c1, None)
        .unwrap();
    app.host.deliver();
    assert!(
        app.windows.receive(&mut app.host, &mut |_, _| {}).0,
        "w2 crosshair cleared"
    );
}

#[test]
fn second_queued_self_command_is_refused_and_closed_window_is_skipped() {
    let mut app = App::new("shell-self-cmd-cap", true);
    let (key, _) = app.chart_window();
    app.draw(key);
    let at = app.label(key, "All");
    assert!(
        app.windows
            .shell_command(&mut app.host, key, "run-two-self-on-press")
    );
    app.logged();
    app.input(key, &press(at.x, at.y));
    assert_eq!(app.windows.keys().len(), 2, "at most one self-command ran");
    let logged = app.logged();
    assert!(
        logged.iter().any(|line| line.contains("Denied")),
        "second queued self-command refused as Denied: {logged:?}"
    );
    // Closing the window in the same Input skips draining the queued self-command.
    let second = app.windows.keys()[1];
    app.windows.close(&mut app.host, second);
    app.draw(key);
    assert!(
        app.windows
            .shell_command(&mut app.host, key, "run-self-then-close")
    );
    app.input(key, &press(at.x, at.y));
    assert!(
        app.windows.keys().is_empty(),
        "queued self-command on closed window was skipped"
    );
}

#[test]
fn removing_a_chart_clears_its_stale_context_press() {
    let mut app = App::new("shell-clear-context", true);
    let (key, left, _right) = app.two_charts();
    app.draw(key);
    app.input(key, &secondary(200.0, 200.0));
    assert_eq!(
        app.windows.context_press(key).map(|press| press.chart),
        Some(left)
    );
    app.windows.close_chart(&mut app.host, key, left).unwrap();
    assert_eq!(
        app.windows.context_press(key),
        None,
        "removing chart cleared stale context press"
    );
}

fn test_rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

#[test]
fn open_palette_emits_effect_for_each_scope_and_anchor() {
    let mut app = App::new("shell-open-palette", false);
    let (key, _) = app.chart_window();
    let window = WindowId(key.0);
    let anchor = test_rect(24.0, 12.0, 180.0, 28.0);
    act_done(
        &mut app,
        ShellCall::OpenPalette {
            window,
            scope: None,
            anchor: None,
        },
    );
    for scope in Scope::ALL {
        act_done(
            &mut app,
            ShellCall::OpenPalette {
                window,
                scope: Some(scope),
                anchor: Some(anchor),
            },
        );
    }
    let effects = app.windows.take_shell_effects();
    assert_eq!(
        effects.len(),
        1 + Scope::ALL.len(),
        "each call emitted one effect"
    );
    assert_eq!(
        effects[0],
        ShellEffect::OpenPalette {
            window: key,
            scope: None,
            anchor: None,
        }
    );
    for (effect, scope) in effects[1..].iter().zip(Scope::ALL) {
        assert_eq!(
            *effect,
            ShellEffect::OpenPalette {
                window: key,
                scope: Some(scope),
                anchor: Some(anchor),
            }
        );
    }
}

#[test]
fn open_palette_refuses_bad_anchors_and_accepts_zero_size_anchor() {
    let mut app = App::new("shell-open-palette-anchors", false);
    let (key, _) = app.chart_window();
    let window = WindowId(key.0);
    let zero_anchor = test_rect(-10.0, -5.0, 0.0, 0.0);
    act_done(
        &mut app,
        ShellCall::OpenPalette {
            window,
            scope: None,
            anchor: Some(zero_anchor),
        },
    );
    assert_eq!(
        app.windows.take_shell_effects(),
        vec![ShellEffect::OpenPalette {
            window: key,
            scope: None,
            anchor: Some(zero_anchor),
        }]
    );
    let bad = [
        test_rect(f32::NAN, 0.0, 10.0, 10.0),
        test_rect(0.0, f32::INFINITY, 10.0, 10.0),
        test_rect(0.0, 0.0, f32::NEG_INFINITY, 10.0),
        test_rect(0.0, 0.0, 10.0, f32::NAN),
        test_rect(0.0, 0.0, -1.0, 10.0),
        test_rect(0.0, 0.0, 10.0, -1.0),
    ];
    for rect in bad {
        assert_eq!(
            act_err(
                &mut app,
                ShellCall::OpenPalette {
                    window,
                    scope: None,
                    anchor: Some(rect),
                },
            ),
            ErrorKind::Malformed,
            "invalid anchor {rect:?}"
        );
    }
    assert!(
        app.windows.take_shell_effects().is_empty(),
        "refused calls emit no effect"
    );
}

#[test]
fn wasm_shell_open_palette_acts_in_command_and_press() {
    let mut app = App::new("shell-wasm-open-palette", true);
    let (key, _) = app.chart_window();
    app.draw(key);
    assert!(
        app.windows
            .shell_command(&mut app.host, key, "open-palette")
    );
    assert!(
        app.windows
            .shell_command(&mut app.host, key, "open-palette-scoped")
    );
    assert!(
        app.windows
            .shell_command(&mut app.host, key, "open-palette-on-press")
    );
    let at = app.label(key, "All");
    let routed = app.input(key, &press(at.x, at.y));
    assert!(routed.redraw, "OpenPalette during press marks redraw");
    assert_eq!(
        app.windows.take_shell_effects(),
        vec![
            ShellEffect::OpenPalette {
                window: key,
                scope: None,
                anchor: None,
            },
            ShellEffect::OpenPalette {
                window: key,
                scope: Some(Scope::Symbols),
                anchor: Some(test_rect(16.0, 24.0, 200.0, 28.0)),
            },
            ShellEffect::OpenPalette {
                window: key,
                scope: Some(Scope::Commands),
                anchor: Some(test_rect(at.x, at.y, 120.0, 24.0)),
            },
        ]
    );
}

#[test]
fn wasm_shell_open_palette_is_denied_in_move_and_view() {
    let mut app = App::new("shell-wasm-open-palette-denied", true);
    let (key, _) = app.chart_window();
    app.draw(key);
    let at = app.label(key, "All");
    assert!(
        app.windows
            .shell_command(&mut app.host, key, "open-palette-on-move")
    );
    assert!(
        app.windows
            .shell_command(&mut app.host, key, "open-palette-in-view")
    );
    app.logged();
    app.input(key, &moved(at.x, at.y));
    app.draw(key);
    assert!(
        app.windows.take_shell_effects().is_empty(),
        "hover and View cannot open the palette"
    );
    let denied = app.logged();
    assert_eq!(
        denied.iter().filter(|line| line.contains("Denied")).count(),
        2,
        "hover and View both received Denied: {denied:?}"
    );
}

#[test]
fn place_palette_opens_below_anchor_or_top_centre() {
    let win = PhysicalSize::new(1000, 600);
    assert_eq!(
        place_palette(win, (400.0, 300.0), None, 16.0),
        test_rect(300.0, 16.0, 400.0, 300.0),
        "no anchor opens top-centred"
    );
    let search = test_rect(120.0, 40.0, 200.0, 28.0);
    assert_eq!(
        place_palette(win, (400.0, 300.0), Some(search), 16.0),
        test_rect(120.0, 76.0, 400.0, 300.0),
        "anchored box opens directly below anchor"
    );
}

#[test]
fn place_palette_clamps_to_window_and_ignores_invalid_anchors() {
    let win = PhysicalSize::new(1000, 600);
    let top_centre = place_palette(win, (400.0, 300.0), None, 16.0);
    assert_eq!(
        place_palette(
            win,
            (400.0, 300.0),
            Some(test_rect(900.0, 550.0, 80.0, 24.0)),
            16.0
        ),
        test_rect(600.0, 300.0, 400.0, 300.0),
        "anchor near bottom-right clamps whole box inside window"
    );
    assert_eq!(
        place_palette(
            win,
            (400.0, 300.0),
            Some(test_rect(-40.0, -50.0, 20.0, 10.0)),
            16.0
        ),
        test_rect(0.0, 0.0, 400.0, 300.0),
        "negative anchor clamps to top-left origin"
    );
    assert_eq!(
        place_palette(PhysicalSize::new(300, 200), (560.0, 440.0), None, 16.0),
        test_rect(16.0, 16.0, 268.0, 168.0),
        "small window shrinks box to fit inside margins"
    );
    assert_eq!(
        place_palette(
            win,
            (400.0, 300.0),
            Some(test_rect(120.0, 40.0, -20.0, 28.0)),
            16.0
        ),
        top_centre,
        "negative anchor width falls back to top centre"
    );
    assert_eq!(
        place_palette(
            win,
            (400.0, 300.0),
            Some(test_rect(120.0, 40.0, 200.0, -10.0)),
            16.0
        ),
        top_centre,
        "negative anchor height falls back to top centre"
    );
}

/// Whether the command `id` of `plugin`, or of the app with `None`, is on in `installed`,
/// which lists it.
fn installed_on(
    installed: Option<&achart_abi::shell::Installed>,
    plugin: Option<&str>,
    id: &str,
) -> Option<bool> {
    installed
        .unwrap()
        .commands
        .iter()
        .find(|command| command.plugin.as_deref() == plugin && command.id == id)
        .unwrap()
        .on
}

/// An app with a shell, a marker node, the app's toggle `crosshair` on and its plain command,
/// with Installed sent.
fn app_with_toggles() -> (App, NodeId) {
    use achart_abi::commands::CommandFlags;

    let mut app = App::new("shell-toggle-state", true);
    load_plugin(&mut app, "achart-test-plugin-marker");
    let marker = add_marker(&mut app);
    let app_cmds = Commands {
        commands: vec![
            AppCommand::new("crosshair", "Crosshair").with_flags(CommandFlags::TOGGLE),
            AppCommand::new("plain", "Plain"),
        ],
        keybindings: Vec::new(),
        menu: Vec::new(),
    };
    let keymap = Keymap::new(
        &app_cmds,
        &app.host.bus().commands(),
        &KeyOverrides::default(),
    );
    app.host.set_app_command_state("crosshair", Some(true));
    app.host.shell_installed(&app_cmds, &keymap, &[]);
    (app, marker)
}

#[test]
fn installed_carries_each_toggles_state() {
    let (app, _marker) = app_with_toggles();
    let sent = app.host.shell_installed_sent();
    assert_eq!(
        installed_on(sent, None, "crosshair"),
        Some(true),
        "the app's"
    );
    assert_eq!(installed_on(sent, None, "plain"), None, "not a toggle");
    assert_eq!(
        installed_on(sent, Some("test.marker"), "show-marks"),
        Some(true),
        "the marker reported on when its node was built"
    );
    assert_eq!(
        installed_on(sent, Some("test.marker"), "mark"),
        None,
        "not a toggle"
    );
    assert_eq!(
        app.host.command_state(Some("test.marker"), "show-marks"),
        Some(true)
    );
}

#[test]
fn installed_follows_a_toggles_changes() {
    let (mut app, marker) = app_with_toggles();
    let (key, _chart) = app.chart_window();
    app.draw(key);
    let views = app.host.shell_views();
    app.host.set_app_command_state("crosshair", Some(false));
    assert_eq!(
        installed_on(app.host.shell_installed_sent(), None, "crosshair"),
        Some(false),
        "setting the app's state sends Installed again"
    );
    app.draw(key);
    assert_eq!(
        app.host.shell_views(),
        views + 1,
        "and the shell draws again"
    );

    let show = Invocation {
        command: "show-marks".into(),
        point: None,
        arguments: None,
    };
    app.host
        .bus()
        .invoke("test.marker", &show, InvokedBy::App)
        .unwrap();
    app.host.deliver();
    wake_and_step(&mut app.host, marker, 400_000);
    assert_eq!(
        installed_on(
            app.host.shell_installed_sent(),
            Some("test.marker"),
            "show-marks"
        ),
        Some(false),
        "the step the marker reported in sends Installed again"
    );

    app.host.set_app_command_state("crosshair", None);
    assert_eq!(
        installed_on(app.host.shell_installed_sent(), None, "crosshair"),
        None,
        "an unknown state shows no mark"
    );
    app.draw(key);
    let views = app.host.shell_views();
    app.host.step(Timestamp(400_001)).unwrap();
    app.draw(key);
    assert_eq!(
        app.host.shell_views(),
        views,
        "a step that changes no state sends nothing"
    );
}

#[test]
fn a_failed_shell_gets_no_installed_when_a_state_changes() {
    let (mut app, _marker) = app_with_toggles();
    let (key, _chart) = app.chart_window();
    assert!(app.host.shell_command(WindowId(key.0), "break"));
    app.draw(key);
    assert!(app.host.shell_failure().is_some(), "the View failed it");
    app.host.set_app_command_state("crosshair", Some(false));
    assert_eq!(
        installed_on(app.host.shell_installed_sent(), None, "crosshair"),
        Some(true),
        "the failed shell keeps the Installed it had"
    );
}

#[test]
fn a_shell_with_no_installed_yet_gets_none_when_a_state_changes() {
    let mut app = App::new("shell-toggle-uninstalled", false);
    let theme = app.theme.clone();
    app.host.start_shell(SHELL, None, &theme, None).unwrap();
    assert_eq!(app.host.shell_failure(), None);
    assert!(app.host.shell_installed_sent().is_none(), "none sent yet");
    app.host.set_app_command_state("crosshair", Some(true));
    app.host.step(Timestamp(1)).unwrap();
    assert!(
        app.host.shell_installed_sent().is_none(),
        "a state change sends no first Installed"
    );
}

/// Adds an unowned node of the marker plugin, which has no settings schema.
fn add_marker(app: &mut App) -> NodeId {
    app.host
        .add_node("test.marker", no_settings(), YourDefaults::none())
        .unwrap()
}

/// Adds a node of the random walk owned by `owner`, with the settings its stack resolves to.
fn add_walk(app: &mut App, owner: GraphOwner) -> NodeId {
    app.host
        .add_resolved("test.random-walk", Some(owner), YourDefaults::none())
        .unwrap()
}

/// An app with a chart, native line, area and volume kinds, and a line of a source's closes
/// that draws the chart's prices.
fn charted_line(test: &str) -> (App, ChartId, achart_core::SeriesId) {
    let mut app = App::new(test, false);
    let (_key, chart) = app.chart_window();
    app.host
        .add_native_series("test.line", || Box::new(Line))
        .unwrap();
    app.host
        .add_native_series("test.area", || Box::new(achart_series::Area))
        .unwrap();
    app.host
        .add_native_series("test.volume", || Box::new(achart_series::Histogram))
        .unwrap();
    let source = achart_chart::testing::rows(app.host.graph_mut(), vec![0, 10, 20]).unwrap();
    let series = app
        .host
        .add_resolved_series(Series {
            kind: "test.line".into(),
            settings_version: None,
            settings: Vec::new(),
            inputs: vec![source.output(0)],
            owner: Some(GraphOwner::Chart(chart)),
            placements: vec![SeriesPlacement {
                chart,
                pane: PaneId(1),
                axis: AxisId(1),
            }],
        })
        .unwrap();
    (app, chart, series)
}

#[test]
fn set_chart_type_switches_the_price_series_and_marks_it() {
    let (mut app, chart, series) = charted_line("shell-chart-type");
    let kind = |app: &App| app.host.graph().series(series).unwrap().kind.clone();

    act_done(
        &mut app,
        ShellCall::SetChartType {
            chart,
            kind: "test.area",
        },
    );
    assert_eq!(kind(&app), "test.area", "the shell's call switched it");
    assert_eq!(
        app.host.command_state(None, "chart.type.test.area"),
        Some(true),
        "the call shows the chart's type"
    );
    app.host.set_command_chart(None);
    for refused in ["test.volume", "test.missing"] {
        let call = ShellCall::SetChartType {
            chart,
            kind: refused,
        };
        assert_eq!(act_err(&mut app, call), ErrorKind::Malformed, "{refused}");
    }
    let missing = ShellCall::SetChartType {
        chart: ChartId(99),
        kind: "test.line",
    };
    assert_eq!(
        act_err(&mut app, missing),
        ErrorKind::Malformed,
        "no chart 99"
    );
    assert_eq!(kind(&app), "test.area", "a refused call changes nothing");
    assert_eq!(
        app.host.command_state(None, "chart.type.test.area"),
        None,
        "a refused call shows no chart"
    );
    let _undone = app.host.undo().unwrap();
    assert_eq!(kind(&app), "test.line", "undo takes the switch back");
}

/// What the app does in the step that opens or closes the panel `node`.
fn in_step_of(app: &mut App, node: NodeId, edit: impl FnOnce(&mut App)) {
    assert!(app.host.graph_mut().reopen_step(node));
    edit(app);
    app.host.graph_mut().end_group();
}

/// Opens a panel in a window from the shell, and adds a source it owns and the app's state in the
/// same step.
fn opened_with_source(app: &mut App) -> (WindowKey, NodeId, NodeId) {
    load_plugin(app, "achart-test-plugin-marker");
    let (key, _) = app.chart_window();
    let open = ShellCall::OpenPanel {
        window: WindowId(key.0),
        plugin: "test.panel",
    };
    let Ok(ShellCallAnswer::Node(number)) = act(app, open) else {
        panic!("the panel opens");
    };
    let effects = app.windows.take_shell_effects();
    let [
        ShellEffect::PanelOpened {
            window,
            node,
            plugin,
        },
    ] = effects.as_slice()
    else {
        panic!("{effects:?}");
    };
    let panel = *node;
    assert_eq!((*window, node_number(panel)), (key, number));
    assert_eq!(plugin, "test.panel");
    in_step_of(app, panel, |app| {
        let source = add_marker(app);
        let owner = Some(GraphOwner::Node(panel));
        app.host.set_owner(Subject::Node(source), owner).unwrap();
        app.host.set_app_state("test.list", 1, vec![1]).unwrap();
    });
    let owned = app.host.graph().owned_by(GraphOwner::Node(panel));
    assert_eq!(owned.len(), 1);
    assert_eq!(app.windows.window(key).unwrap().panels(), [panel]);
    (key, panel, owned[0])
}

fn panel_closed(window: WindowKey, node: NodeId) -> ShellEffect {
    ShellEffect::PanelClosed {
        window,
        node,
        plugin: "test.panel".into(),
    }
}

/// What an open panel brings that the graph and the host have.
#[derive(Debug, PartialEq)]
struct Present {
    panel: bool,
    source: bool,
    app_state: bool,
}

impl Present {
    const ALL: Self = Self {
        panel: true,
        source: true,
        app_state: true,
    };
    const NOTHING: Self = Self {
        panel: false,
        source: false,
        app_state: false,
    };

    fn of(app: &App, panel: NodeId, source: NodeId) -> Self {
        let graph = app.host.graph();
        Self {
            panel: graph.description(panel).is_some(),
            source: graph.owner(source) == Some(GraphOwner::Node(panel)),
            app_state: app.host.app_state("test.list").is_some(),
        }
    }
}

#[test]
fn one_undo_takes_back_a_panel_its_source_and_the_apps_state() {
    let mut app = App::new("shell-panel-step", true);
    let (key, panel, source) = opened_with_source(&mut app);
    let node = node_number(panel);
    let close = ShellCall::ClosePanel { node };
    assert_eq!(act(&mut app, close), Ok(ShellCallAnswer::Done));
    let effects = app.windows.take_shell_effects();
    assert_eq!(effects, [panel_closed(key, panel)]);
    in_step_of(&mut app, panel, |app| {
        assert_eq!(app.host.remove_app_state("test.list", 1), Ok(true));
    });
    assert_eq!(Present::of(&app, panel, source), Present::NOTHING);
    assert!(app.host.undo().unwrap().is_step());
    assert_eq!(Present::of(&app, panel, source), Present::ALL, "one undo");
    assert!(app.host.undo().unwrap().is_step());
    assert_eq!(
        Present::of(&app, panel, source),
        Present::NOTHING,
        "the open"
    );
    assert!(app.host.redo().unwrap().is_step());
    assert_eq!(Present::of(&app, panel, source), Present::ALL);
}

#[test]
fn the_app_hears_of_each_panel_in_a_window_the_shell_closes() {
    let mut app = App::new("shell-panel-window", true);
    let (key, panel, source) = opened_with_source(&mut app);
    let close = ShellCall::CloseWindow(WindowId(key.0));
    assert_eq!(act(&mut app, close), Ok(ShellCallAnswer::Done));
    let effects = app.windows.take_shell_effects();
    assert_eq!(
        effects,
        [panel_closed(key, panel)],
        "the source is no panel"
    );
    assert!(app.host.graph().description(source).is_none());
}

#[test]
fn a_panels_source_is_reached_through_its_window_with_no_charts_rules() {
    let mut app = App::new("shell-panel-source", true);
    let (key, _) = app.chart_window();
    let panel = app.panel(key);
    load_plugin(&mut app, "achart-plugin-sma");
    let schema = app.host.schema_of("achart.sma").unwrap().defaults();
    let source = app
        .host
        .add_node("achart.sma", schema.encode().unwrap(), YourDefaults::none())
        .unwrap();
    let open = |app: &mut App, target| {
        let call = ShellCall::OpenSettings {
            node: node_number(source),
            target,
            variant: SettingsVariant::All,
            view: FormView::Full,
        };
        act(app, call).map_err(|error| error.kind)
    };
    assert_eq!(open(&mut app, SettingsTarget::Node), Err(ErrorKind::Denied));
    let missing = Some(GraphOwner::Node(NodeId::from_index(99)));
    assert!(app.host.set_owner(Subject::Node(source), missing).is_err());
    let owner = Some(GraphOwner::Node(panel));
    app.host.set_owner(Subject::Node(source), owner).unwrap();
    assert_eq!(
        open(&mut app, SettingsTarget::Node),
        Ok(ShellCallAnswer::Done)
    );
    assert_eq!(
        open(&mut app, SettingsTarget::Chart),
        Err(ErrorKind::Malformed)
    );

    // A rule of the window reaches the panel's plugin there, and not the source.
    let rule = LayerTarget {
        plugin: "achart.sma".into(),
        scope: TargetScope::Window(WindowId(key.0)),
        variant: Variant::All,
    };
    let values = Settings::new().with("period", 7_i64);
    app.host.set_settings_layer(&rule, &values).unwrap();
    let period = |app: &App| {
        let settings = &app.host.graph().description(source).unwrap().settings;
        Settings::decode(settings).unwrap().get("period").cloned()
    };
    assert_ne!(period(&app), Some(Setting::Int(7)));
    let everywhere = LayerTarget {
        scope: TargetScope::Workspace,
        ..rule
    };
    app.host.set_settings_layer(&everywhere, &values).unwrap();
    assert_eq!(period(&app), Some(Setting::Int(7)));
}

/// Adds an SMA owned by `owner` with a layer of its own for its column, and a series on `chart`
/// that draws it.
fn drawn_on(app: &mut App, owner: GraphOwner, chart: ChartId) -> NodeId {
    let schema = app.host.schema_of("achart.sma").unwrap().defaults();
    let settings = schema.encode().unwrap();
    let sma = app
        .host
        .add_node("achart.sma", settings, YourDefaults::none())
        .unwrap();
    app.host.set_owner(Subject::Node(sma), Some(owner)).unwrap();
    let own = LayerTarget {
        plugin: "achart.sma".into(),
        scope: TargetScope::Node(sma),
        variant: Variant::All,
    };
    let column = Settings::new().with("column", "open");
    app.host.set_settings_layer(&own, &column).unwrap();
    let line = achart_chart::testing::line(sma, "sma", chart);
    app.host.graph_mut().add_series(line).unwrap();
    sma
}

#[test]
fn what_another_chart_draws_outlives_the_chart_window_or_panel_that_owned_it() {
    #[derive(Clone, Copy, Debug)]
    enum Closes {
        Chart,
        Window,
        Panel,
    }
    for closes in [Closes::Chart, Closes::Window, Closes::Panel] {
        let mut app = App::new("shell-shared-node", true);
        load_plugin(&mut app, "achart-plugin-sma");
        let (key, left, right) = app.two_charts();
        let (_, other) = app.chart_window();
        let panel = app.panel(key);
        let (owner, next, scope) = match closes {
            Closes::Chart => (GraphOwner::Chart(left), right, TargetScope::Chart(left)),
            Closes::Window => (GraphOwner::Chart(left), other, TargetScope::Chart(left)),
            Closes::Panel => (GraphOwner::Node(panel), other, TargetScope::Chart(other)),
        };
        let node = drawn_on(&mut app, owner, next);
        let rule = LayerTarget {
            plugin: "achart.sma".into(),
            scope,
            variant: Variant::All,
        };
        let seven = Settings::new().with("period", 7_i64);
        app.host.set_settings_layer(&rule, &seven).unwrap();
        let settings = |app: &App| app.host.graph().description(node).unwrap().clone();
        let before = settings(&app);
        let call = match closes {
            Closes::Chart => ShellCall::RemoveChart(left),
            Closes::Window => ShellCall::CloseWindow(WindowId(key.0)),
            Closes::Panel => ShellCall::ClosePanel {
                node: node_number(panel),
            },
        };
        assert_eq!(act(&mut app, call), Ok(ShellCallAnswer::Done), "{closes:?}");
        let passed = Some(GraphOwner::Chart(next));
        assert_eq!(app.host.graph().owner(node), passed, "{closes:?}");
        // Resolved again on its new chart, it keeps the settings it had.
        app.host.set_chart_timeframe(next, "5m".into()).unwrap();
        assert_eq!(settings(&app), before, "{closes:?}");
        assert!(app.host.undo().unwrap().is_step());
        assert!(app.host.undo().unwrap().is_step());
        assert_eq!(app.host.graph().owner(node), Some(owner), "{closes:?}");
    }
}

#[test]
fn a_chart_moved_to_another_window_keeps_a_source_that_another_draws() {
    let mut app = App::new("shell-shared-moved", true);
    load_plugin(&mut app, "achart-plugin-sma");
    let (from, moved) = app.chart_window();
    let (to, stays) = app.chart_window();
    let node = drawn_on(&mut app, GraphOwner::Chart(moved), stays);
    let call = ShellCall::MoveChart {
        chart: moved,
        window: WindowId(to.0),
    };
    assert_eq!(act(&mut app, call), Ok(ShellCallAnswer::Done));
    assert!(!app.host.graph().has_window(WindowId(from.0)), "it closed");
    let owner = app.host.graph().owner(node);
    assert_eq!(owner, Some(GraphOwner::Chart(moved)));
    assert_eq!(app.host.graph().charts_drawing(node), [stays]);
}
