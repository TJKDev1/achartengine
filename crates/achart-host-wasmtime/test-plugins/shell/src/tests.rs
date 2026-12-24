use std::cell::RefCell;
use std::rc::Rc;

use achart_host_wasmtime::testing::{
    InvokedBy, Measure, Metrics, Run, ShellActions, ShellCallError, ShellFailure, TestHost,
    TestShell, exact_text, plugin_shell_in,
};
use achart_sdk::ShellPlugin;
use achart_sdk::commands::MenuContext;
use achart_sdk::core::{ChartId, WindowId};
use achart_sdk::draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, PointerEvent,
    TextEvent, WheelDelta, WheelEvent,
};
use achart_sdk::draw::text::Boundary;
use achart_sdk::draw::theme::{ColorToken, LengthToken};
use achart_sdk::draw::{Command, Paint, Point, Rect};
use achart_sdk::host::HostError;
use achart_sdk::panel::{Cursor, Event, Handled, TextArea, ThemeValues};
use achart_sdk::shell::{
    Installed, InstalledCommand, Item, KeyboardTarget, LayoutPart, MAX_SHELL_STATE_BYTES,
    PanelPlugin, ShellCall, ShellCallAnswer, ShellCommand, ShellInput, ShellRequest, ShellResponse,
    ShellViewed, WindowChart, WindowPanel, WindowView, ZoneLabel,
};

use super::tabs;

/// Fuel for each message, far more than any of them takes.
const FUEL: u64 = 1_000_000_000;

/// The window the tests arrange.
const WINDOW: WindowId = WindowId(1);

/// Measures every character as half the size wide, as a fixed-width font would.
struct HalfEm;

impl Measure for HalfEm {
    fn measure(&self, run: &Run<'_>) -> Metrics {
        let width = run.size / 2.0;
        let mut boundaries = Vec::new();
        let mut x = 0.0;
        for (offset, _) in run.content.char_indices() {
            boundaries.push(Boundary { offset, x });
            x += width;
        }
        boundaries.push(Boundary {
            offset: run.content.len(),
            x,
        });
        Metrics {
            advance: x,
            ascent: run.size * 0.75,
            descent: run.size * 0.25,
            boundaries,
        }
    }
}

/// Carries out the shell's calls by noting each one, and answers a call that adds something
/// with 100 more than its place among the calls.
#[derive(Debug, Default)]
struct Noted {
    calls: Vec<String>,
}

impl ShellActions for Noted {
    fn act(&mut self, call: ShellCall<'_>) -> Result<ShellCallAnswer, HostError> {
        self.calls.push(format!("{call:?}"));
        let id = 100 + u64::try_from(self.calls.len()).unwrap();
        Ok(match call.answer() {
            ShellCallAnswer::Done => ShellCallAnswer::Done,
            ShellCallAnswer::Window(_) => ShellCallAnswer::Window(WindowId(id)),
            ShellCallAnswer::Node(_) => ShellCallAnswer::Node(id),
            ShellCallAnswer::Chart(_) => ShellCallAnswer::Chart(ChartId(id)),
        })
    }
}

/// The wasm shell, its native twin, the host the wasm shell logs into and its calls.
struct Shells {
    wasm: TestShell,
    native: ShellPlugin,
    host: TestHost,
    calls: Rc<RefCell<Noted>>,
}

fn shells() -> Shells {
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let host = TestHost::default();
    let calls = Rc::new(RefCell::new(Noted::default()));
    let actions: Rc<RefCell<dyn ShellActions>> = Rc::<RefCell<Noted>>::clone(&calls);
    let shell = plugin_shell_in(&host, &wasm, FUEL, Rc::new(HalfEm), actions).unwrap();
    Shells {
        wasm: shell,
        native: ShellPlugin::new(tabs).with_measure(HalfEm),
        host,
        calls,
    }
}

impl Shells {
    /// Sends `request` to both shells, checks that they answer the same to the bit, and returns
    /// the native shell's answer.
    fn both(&mut self, request: &ShellRequest) -> ShellResponse {
        let native = self.native.answer_shell(request.clone());
        let wasm = &mut self.wasm;
        let (from_wasm, fails) = match request.clone() {
            ShellRequest::Start(state) => (wasm.start(state).map(|()| ShellResponse::Done), true),
            ShellRequest::Theme(values) => (wasm.theme(values).map(|()| ShellResponse::Done), true),
            ShellRequest::Installed(installed) => (
                wasm.installed(installed).map(|()| ShellResponse::Done),
                true,
            ),
            ShellRequest::View(view) => (wasm.view(view).map(ShellResponse::Viewed), true),
            ShellRequest::Input(input) => (wasm.input(input).map(ShellResponse::Handled), false),
            ShellRequest::Command(command) => (
                wasm.command(command, InvokedBy::User)
                    .map(|()| ShellResponse::Done),
                false,
            ),
            ShellRequest::Save => (wasm.save().map(ShellResponse::Saved), false),
        };
        assert_eq!(
            exact_text(&from_wasm),
            exact_text(&as_plugin_shell(&native, fails)),
            "{request:?}"
        );
        native
    }

    /// Starts both shells with `state`, and sends them the base theme and what's installed.
    fn start(&mut self, state: Option<Vec<u8>>) {
        assert_eq!(self.both(&ShellRequest::Start(state)), ShellResponse::Done);
        let theme = ShellRequest::Theme(ThemeValues::default());
        assert_eq!(self.both(&theme), ShellResponse::Done);
        assert_eq!(self.both(&installed()), ShellResponse::Done);
    }

    /// Views the window in both shells, and returns its items.
    fn view(&mut self, panels: usize) -> ShellViewed {
        let answer = self.both(&ShellRequest::View(window(panels)));
        let ShellResponse::Viewed(viewed) = answer else {
            panic!("{answer:?}");
        };
        viewed
    }

    /// Sends both shells `event` in the window, with `chart` for a secondary-button press.
    fn input(&mut self, event: Event, chart: Option<ChartId>) -> Handled {
        self.input_in(WINDOW, event, chart)
    }

    /// Sends both shells `event` in `window`, with `chart` for a secondary-button press.
    fn input_in(&mut self, window: WindowId, event: Event, chart: Option<ChartId>) -> Handled {
        let input = ShellRequest::Input(ShellInput {
            window,
            event,
            chart,
        });
        let answer = self.both(&input);
        let ShellResponse::Handled(handled) = answer else {
            panic!("{answer:?}");
        };
        handled
    }

    /// Presses the primary button in the middle of `rect`.
    fn press(&mut self, rect: Rect) -> Handled {
        self.input(
            pointer(PointerAction::Pressed(Button::Primary), middle(rect)),
            None,
        )
    }

    fn command(&mut self, command: &str) -> ShellResponse {
        self.both(&ShellRequest::Command(ShellCommand {
            command: command.into(),
            window: WINDOW,
        }))
    }

    /// The calls the wasm shell made since the last time, and empties the list.
    fn calls(&self) -> Vec<String> {
        std::mem::take(&mut self.calls.borrow_mut().calls)
    }
}

/// The native shell's answer `native` as a `PluginShell` gives it: an error answer fails the
/// shell if `fails`, and only the message otherwise.
fn as_plugin_shell(native: &ShellResponse, fails: bool) -> Result<ShellResponse, ShellCallError> {
    match native {
        ShellResponse::Error(why) if fails => {
            Err(ShellCallError::Failed(ShellFailure::Refused(why.clone())))
        }
        ShellResponse::Error(why) => Err(ShellCallError::Plugin(why.clone())),
        ShellResponse::Done
        | ShellResponse::Handled(_)
        | ShellResponse::Viewed(_)
        | ShellResponse::Saved(_) => Ok(native.clone()),
    }
}

/// The app's commands: two in a chart's menu, one in a node's only and one in no menu, and the
/// panel plugin.
fn installed() -> ShellRequest {
    let command = |id: &str, title: &str, menus| InstalledCommand {
        plugin: None,
        id: id.into(),
        title: title.into(),
        chords: Vec::new(),
        chord_labels: Vec::new(),
        menus,
        on: None,
        availability: achart_sdk::host::command::Availability::Enabled,
    };
    ShellRequest::Installed(Installed {
        panels: vec![PanelPlugin {
            plugin: "test.panel".into(),
            name: "Clicks".into(),
        }],
        commands: vec![
            command("undo", "Undo", Vec::new()),
            command("add-alert", "Add alert", vec![MenuContext::Chart]),
            command("hide", "Hide", vec![MenuContext::Node]),
            command(
                "zoom-here",
                "Zoom here",
                vec![MenuContext::Node, MenuContext::Chart],
            ),
        ],
        ..Installed::default()
    })
}

/// The window, 800 by 600 under a 30-pixel title bar, with two charts and `panels` panels.
fn window(panels: usize) -> WindowView {
    let left = LayoutPart {
        right: 0.5,
        ..LayoutPart::WHOLE
    };
    let right = LayoutPart {
        left: 0.5,
        ..LayoutPart::WHOLE
    };
    let chart = |id, symbol: &str, timeframe: &str, readout: Option<&str>, part| WindowChart {
        id: ChartId(id),
        symbol: symbol.into(),
        timeframe: timeframe.into(),
        link: None,
        readout: readout.map(|value| achart_sdk::view::Readout {
            value: value.into(),
            change: None,
        }),
        source: None,
        part,
    };
    WindowView {
        window: WINDOW,
        width: 800.0,
        height: 630.0,
        content: rect(0.0, 30.0, 800.0, 600.0),
        title_bar: Some(rect(80.0, 0.0, 640.0, 30.0)),
        charts: vec![
            chart(1, "BTCUSDT", "1h", Some("64,000.5"), left),
            chart(2, "ETHUSDT", "15m", None, right),
        ],
        panels: (0..panels)
            .map(|index| WindowPanel {
                node: 7 + u64::try_from(index).unwrap(),
                plugin: "test.panel".into(),
                title: "Clicks".into(),
            })
            .collect(),
        active: Some(ChartId(1)),
        hovered: None,
        keyboard: KeyboardTarget::Chart(ChartId(1)),
        zone: ZoneLabel::utc(),
    }
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn middle(rect: Rect) -> Point {
    Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}

fn pointer(action: PointerAction, point: Point) -> Event {
    Event::Input(Input::Pointer(PointerEvent {
        action,
        point,
        modifiers: Modifiers::NONE,
    }))
}

fn key(named: NamedKey) -> Event {
    Event::Input(Input::Key(KeyEvent {
        key: Key::Named(named),
        unmodified: Key::Named(named),
        state: KeyState::Pressed,
        modifiers: Modifiers::NONE,
    }))
}

fn commit(text: &str) -> Event {
    Event::Text(TextEvent::Commit(text.into()))
}

/// The bar's buttons, from the items of a View: All, a tab per chart, "+", Split, then a "×"
/// per panel.
fn buttons(viewed: &ShellViewed) -> Vec<Rect> {
    let Some(Item::Drawing { regions, .. }) = viewed.items.first() else {
        panic!("the bar is drawn first: {viewed:?}");
    };
    // The last region is the whole bar.
    regions[..regions.len() - 1].to_vec()
}

/// The chart a View shows alone, or `None` for the layout.
fn shown(viewed: &ShellViewed) -> Option<ChartId> {
    viewed.items.iter().find_map(|item| match item {
        Item::Charts { chart, .. } => Some(*chart),
        Item::Drawing { .. } | Item::Panel { .. } => None,
    })?
}

/// The menu a View draws over everything, as its rows.
fn menu(viewed: &ShellViewed) -> Option<Vec<Rect>> {
    let Some(Item::Drawing {
        step: 2, regions, ..
    }) = viewed.items.last()
    else {
        return None;
    };
    Some(regions.clone())
}

fn redrawn(cursor: Cursor) -> Handled {
    Handled {
        used: true,
        redraw: true,
        wake: false,
        cursor,
    }
}

#[test]
fn the_plugin_answers_as_the_native_shell_to_the_bit() {
    let mut shells = shells();
    shells.start(None);
    let viewed = shells.view(1);
    let [all, btc, eth, add, split, close] = buttons(&viewed)[..] else {
        panic!("{viewed:?}");
    };
    // Hovering a button shows a hand, and moving elsewhere the arrow.
    let hover = shells.input(pointer(PointerAction::Moved, middle(eth)), None);
    assert_eq!(hover.cursor, Cursor::Hand);
    let away = shells.input(
        pointer(PointerAction::Moved, Point::new(400.0, 400.0)),
        None,
    );
    assert_eq!(away, Handled::default());
    assert_eq!(shells.press(eth), redrawn(Cursor::Hand));
    assert_eq!(shown(&shells.view(1)), Some(ChartId(2)));
    // A second press on the tab types a symbol into it.
    assert_eq!(shells.press(eth), redrawn(Cursor::Text));
    shells.input(commit("SOLUSDTX"), None);
    shells.input(key(NamedKey::Backspace), None);
    let typing = shells.view(1);
    assert!(typing.text_area.is_some(), "the tab is a text field");
    assert_eq!(
        shells.input(key(NamedKey::Enter), None),
        redrawn(Cursor::Text)
    );
    assert_eq!(shells.view(1).text_area, None);
    shells.press(add);
    shells.press(close);
    shells.press(split);
    let secondary = pointer(
        PointerAction::Pressed(Button::Secondary),
        Point::new(200.0, 300.0),
    );
    assert_eq!(
        shells.input(secondary, Some(ChartId(1))),
        redrawn(Cursor::Arrow)
    );
    let rows = menu(&shells.view(1)).unwrap();
    assert_eq!(rows.len(), 2, "only the commands in the chart's menu");
    shells.press(rows[0]);
    assert_eq!(menu(&shells.view(1)), None, "a press closes the menu");
    shells.press(all);
    assert_eq!(shown(&shells.view(0)), None);
    shells.press(btc);
    assert_eq!(shells.command("new-window"), ShellResponse::Done);
    assert_eq!(shells.command("split"), ShellResponse::Done);
    assert_eq!(
        shells.command("fly"),
        ShellResponse::Error("the shell has no command fly".into())
    );
    assert_eq!(
        shells.both(&ShellRequest::Save),
        ShellResponse::Saved([1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0].to_vec())
    );
    assert_eq!(shells.command("break"), ShellResponse::Done);
    assert_eq!(
        shells.both(&ShellRequest::View(window(0))),
        ShellResponse::Error("the shell was broken on purpose".into())
    );
}

#[test]
fn typing_a_symbol_sets_it_and_gives_the_keyboard_back() {
    let mut shells = shells();
    shells.start(None);
    let btc = buttons(&shells.view(1))[1];
    shells.press(btc);
    shells.view(1);
    assert_eq!(
        shells.calls(),
        Vec::<String>::new(),
        "a tab only shows its chart"
    );
    shells.press(btc);
    shells.input(commit("SOL"), None);
    shells.input(key(NamedKey::Enter), None);
    shells.press(btc);
    shells.input(key(NamedKey::Escape), None);
    shells.press(btc);
    shells.input(key(NamedKey::Enter), None);
    let shell = "KeyboardTarget { window: WindowId(1), target: Shell }";
    let chart = "KeyboardTarget { window: WindowId(1), target: Chart(ChartId(1)) }";
    assert_eq!(
        shells.calls(),
        [
            shell,
            r#"SetSymbol { chart: ChartId(1), symbol: "SOL" }"#,
            chart,
            shell,
            chart,
            // Enter with nothing typed sets no symbol.
            shell,
            chart,
        ]
    );
}

#[test]
fn the_buttons_menu_and_commands_make_their_calls_and_log_the_answers() {
    let mut shells = shells();
    shells.start(None);
    let [_all, btc, _eth, add, split, close] = buttons(&shells.view(1))[..] else {
        panic!("six buttons");
    };
    shells.press(btc);
    shells.press(add);
    shells.press(close);
    shells.press(split);
    shells.input(
        pointer(
            PointerAction::Pressed(Button::Secondary),
            Point::new(200.0, 300.0),
        ),
        Some(ChartId(1)),
    );
    let rows = menu(&shells.view(1)).unwrap();
    shells.press(rows[0]);
    shells.command("new-window");
    shells.command("split");
    let split_btc = "SplitChart { chart: ChartId(1), direction: LeftToRight, place: After }";
    assert_eq!(
        shells.calls(),
        [
            r#"OpenPanel { window: WindowId(1), plugin: "test.panel" }"#,
            "ClosePanel { node: 7 }",
            split_btc,
            r#"RunCommand { window: WindowId(1), command: CommandName { plugin: None, id: "add-alert" }, node: None }"#,
            "OpenWindow",
            split_btc,
        ]
    );
    let lines: Vec<String> = shells
        .host
        .logs
        .take()
        .into_iter()
        .map(|line| line.message)
        .collect();
    assert_eq!(lines.len(), 6, "a line a call: {lines:?}");
    assert_eq!(
        lines[0],
        r#"OpenPanel { window: WindowId(1), plugin: "test.panel" }: Ok(Node(101))"#
    );
    assert_eq!(lines[2], format!("{split_btc}: Ok(Chart(ChartId(103)))"));
    assert_eq!(lines[4], "OpenWindow: Ok(Window(WindowId(105)))");
}

#[test]
fn a_moved_pointer_or_a_released_key_changes_nothing() {
    let mut shells = shells();
    shells.start(None);
    let btc = buttons(&shells.view(0))[1];
    shells.press(btc);
    shells.press(btc);
    let released = Event::Input(Input::Key(KeyEvent {
        key: Key::Named(NamedKey::Enter),
        unmodified: Key::Named(NamedKey::Enter),
        state: KeyState::Released,
        modifiers: Modifiers::NONE,
    }));
    assert_eq!(shells.input(released, None), Handled::default());
    assert_eq!(
        shells.input(
            pointer(PointerAction::Released(Button::Primary), middle(btc)),
            None
        ),
        Handled::default()
    );
    assert_eq!(
        shells.calls(),
        ["KeyboardTarget { window: WindowId(1), target: Shell }"],
        "only the press that started typing"
    );
    assert!(shells.view(0).text_area.is_some(), "still typing");
    assert_eq!(
        shells.input(Event::Text(TextEvent::FocusLost), None),
        redrawn(Cursor::Text)
    );
    assert_eq!(shells.view(0).text_area, None, "losing focus stops it");
}

#[test]
fn the_pointer_leaving_asks_for_a_redraw() {
    let mut shells = shells();
    shells.start(None);
    let left = shells.input(pointer(PointerAction::Left, Point::new(400.0, 300.0)), None);
    assert_eq!(
        left,
        Handled {
            redraw: true,
            ..Handled::default()
        }
    );
}

#[test]
fn spin_makes_every_view_run_until_the_host_stops_it() {
    // Only the wasm shell: the native one would spin for ever.
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let host = TestHost::default();
    let actions: Rc<RefCell<dyn ShellActions>> = Rc::new(RefCell::new(Noted::default()));
    let mut shell = plugin_shell_in(&host, &wasm, 10_000_000, Rc::new(HalfEm), actions).unwrap();
    shell.start(None).unwrap();
    shell.theme(ThemeValues::default()).unwrap();
    shell.view(window(0)).unwrap();
    shell
        .command(
            ShellCommand {
                command: "spin".into(),
                window: WINDOW,
            },
            InvokedBy::User,
        )
        .unwrap();
    assert!(matches!(
        shell.view(window(0)),
        Err(ShellCallError::Failed(ShellFailure::Trapped(_)))
    ));
}

#[test]
fn a_symbol_stops_at_the_most_bytes_a_call_takes() {
    let mut shells = shells();
    shells.start(None);
    let btc = buttons(&shells.view(0))[1];
    shells.press(btc);
    shells.press(btc);
    shells.input(commit(&"A".repeat(60)), None);
    shells.input(commit("BCDE"), None);
    shells.input(commit("F"), None);
    shells.input(key(NamedKey::Enter), None);
    let symbol = format!("{}BCDE", "A".repeat(60));
    assert!(
        shells.calls().contains(&format!(
            r#"SetSymbol {{ chart: ChartId(1), symbol: "{symbol}" }}"#
        )),
        "64 bytes, and the F that would pass them is dropped"
    );
}

#[test]
fn the_state_saved_starts_the_shell_with_the_same_charts_alone() {
    let mut shells = shells();
    shells.start(None);
    let eth = buttons(&shells.view(0))[2];
    shells.press(eth);
    let ShellResponse::Saved(state) = shells.both(&ShellRequest::Save) else {
        panic!("a state");
    };
    let mut again = self::shells();
    again.start(Some(state));
    assert_eq!(shown(&again.view(0)), Some(ChartId(2)));
}

#[test]
fn a_saved_chart_the_window_no_longer_lists_shows_the_layout() {
    let mut shells = shells();
    let state = [1, 0, 0, 0, 0, 0, 0, 0, 9, 0, 0, 0, 0, 0, 0, 0].to_vec();
    shells.start(Some(state));
    let viewed = shells.view(0);
    assert_eq!(shown(&viewed), None);
    shells.command("split");
    assert_eq!(
        shells.calls(),
        ["SplitChart { chart: ChartId(1), direction: LeftToRight, place: After }"],
        "the first chart is split"
    );
}

#[test]
fn a_state_that_doesnt_decode_fails_the_shell() {
    let mut shells = shells();
    let start = ShellRequest::Start(Some(vec![1, 2, 3]));
    assert_eq!(
        shells.both(&start),
        ShellResponse::Error("a saved state of 3 bytes doesn't decode".into())
    );
    assert!(shells.wasm.failed().is_some());
}

#[test]
fn save_keeps_only_the_windows_a_view_showed_since_start() {
    let mut shells = shells();
    let both = [1, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0];
    let closed = [5, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0];
    let state = [both, closed].concat();
    shells.start(Some(state.clone()));
    assert_eq!(
        shells.both(&ShellRequest::Save),
        ShellResponse::Saved(state),
        "before a View, every window"
    );
    shells.view(0);
    assert_eq!(
        shells.both(&ShellRequest::Save),
        ShellResponse::Saved(both.to_vec()),
        "window 5 got no View, so it closed before Start"
    );
}

#[test]
fn fail_save_fails_every_later_save() {
    let mut shells = shells();
    shells.start(None);
    assert_eq!(shells.command("fail-save"), ShellResponse::Done);
    for _ in 0..2 {
        assert_eq!(
            shells.both(&ShellRequest::Save),
            ShellResponse::Error("the shell fails every Save on purpose".into())
        );
    }
    assert!(shells.wasm.failed().is_none(), "only the Save fails");
}

#[test]
fn bloat_saves_one_byte_too_many_which_the_sdk_refuses() {
    let mut shells = shells();
    shells.start(None);
    assert_eq!(shells.command("bloat"), ShellResponse::Done);
    let bytes = MAX_SHELL_STATE_BYTES + 1;
    assert_eq!(
        shells.both(&ShellRequest::Save),
        ShellResponse::Error(format!(
            "the shell's state takes {bytes} bytes, more than the {MAX_SHELL_STATE_BYTES} it may"
        ))
    );
    assert!(shells.wasm.failed().is_none(), "only the Save fails");
}

#[test]
fn an_installed_with_the_marker_command_fails_the_shell() {
    let mut shells = shells();
    shells.start(None);
    let ShellRequest::Installed(mut installed) = installed() else {
        panic!("an Installed")
    };
    installed.commands.push(InstalledCommand {
        plugin: Some("test.panel".into()),
        id: "refuse-shell".into(),
        title: "Refuse".into(),
        chords: Vec::new(),
        chord_labels: Vec::new(),
        menus: Vec::new(),
        on: None,
        availability: achart_sdk::host::command::Availability::Enabled,
    });
    assert_eq!(
        shells.both(&ShellRequest::Installed(installed)),
        ShellResponse::Error("Installed lists the command refuse-shell".into())
    );
    assert!(shells.wasm.failed().is_some());
}

#[test]
fn a_press_in_another_window_leaves_the_menu_open() {
    let mut shells = shells();
    shells.start(None);
    shells.view(0);
    shells.input(
        pointer(
            PointerAction::Pressed(Button::Secondary),
            Point::new(200.0, 300.0),
        ),
        Some(ChartId(1)),
    );
    let rows = menu(&shells.view(0)).unwrap();
    let other = shells.input_in(
        WindowId(2),
        pointer(PointerAction::Pressed(Button::Primary), middle(rows[0])),
        None,
    );
    assert_eq!(other, Handled::default(), "window 2 has nothing there");
    assert_eq!(shells.calls(), Vec::<String>::new(), "no command ran");
    assert_eq!(menu(&shells.view(0)), Some(rows));
}

#[test]
fn a_call_while_the_pointer_moves_is_denied_and_logged() {
    let mut shells = shells();
    shells.start(None);
    shells.view(0);
    assert_eq!(shells.command("call-on-move"), ShellResponse::Done);
    let moved = shells.input(
        pointer(PointerAction::Moved, Point::new(400.0, 400.0)),
        None,
    );
    assert_eq!(moved, Handled::default(), "the move still gets its answer");
    assert_eq!(shells.calls(), Vec::<String>::new(), "the app saw no call");
    let lines: Vec<String> = shells
        .host
        .logs
        .take()
        .into_iter()
        .map(|line| line.message)
        .collect();
    assert_eq!(
        lines,
        [
            "OpenWindow: Err(HostError { kind: Denied, message: \"the shell changes the app only \
             while it handles a button press or release, a key press, typed text or one of its \
             commands\" })"
        ]
    );
}

#[test]
fn a_wider_theme_moves_the_buttons() {
    let mut shells = shells();
    shells.start(None);
    let before = buttons(&shells.view(0));
    let theme = ShellRequest::Theme(ThemeValues {
        lengths: vec![(LengthToken::SmallSpace.name().into(), 10.0)],
        ..ThemeValues::default()
    });
    assert_eq!(shells.both(&theme), ShellResponse::Done);
    let after = buttons(&shells.view(0));
    assert!(after[1].x > before[1].x, "{before:?} -> {after:?}");
    assert!(
        after[0].height > before[0].height,
        "{before:?} -> {after:?}"
    );
}

#[test]
fn every_message_is_refused_before_start_but_theme() {
    let mut shells = shells();
    let theme = ShellRequest::Theme(ThemeValues::default());
    assert_eq!(shells.both(&theme), ShellResponse::Done);
    assert_eq!(
        shells.both(&ShellRequest::Save),
        ShellResponse::Error("Save came before Start".into())
    );
    assert_eq!(
        shells.wasm.view(window(0)),
        Err(ShellCallError::Failed(ShellFailure::Refused(
            "View came before Start".into()
        )))
    );
}

/// What a drawing paints: each fill with its colour, and each text with where it starts.
#[derive(Debug, Default, PartialEq)]
struct Painted {
    fills: Vec<(Paint, Rect)>,
    texts: Vec<(String, Point)>,
}

fn painted(commands: &[Command]) -> Painted {
    let mut painted = Painted::default();
    for command in commands {
        match command {
            Command::FillRects { color, rects } => painted
                .fills
                .extend(rects.iter().map(|&rect| (*color, rect))),
            Command::Text {
                origin, content, ..
            } => painted.texts.push((content.clone(), *origin)),
            other @ (Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. }) => {
                panic!("the shell draws only fills and text: {other:?}")
            }
        }
    }
    painted
}

/// The base theme with 12-pixel text and 4 pixels of small space, so the bar is 20 high and a
/// character of [`HalfEm`] 6 wide.
fn round_numbers() -> ShellRequest {
    ShellRequest::Theme(ThemeValues {
        lengths: vec![
            (LengthToken::TextMd.name().into(), 12.0),
            (LengthToken::SmallSpace.name().into(), 4.0),
        ],
        ..ThemeValues::default()
    })
}

#[test]
fn the_bar_and_the_dock_are_laid_out_from_the_theme_and_the_measured_text() {
    let mut shells = shells();
    shells.start(None);
    assert_eq!(shells.both(&round_numbers()), ShellResponse::Done);
    let viewed = shells.view(2);
    let Some(Item::Drawing {
        step: 1,
        commands,
        regions,
    }) = viewed.items.first()
    else {
        panic!("{viewed:?}");
    };
    let all = rect(0.0, 30.0, 26.0, 20.0);
    // "BTCUSDT 1h 64,000.5" is 19 characters, and "ETHUSDT 15m" 11.
    let btc = rect(26.0, 30.0, 122.0, 20.0);
    let eth = rect(148.0, 30.0, 74.0, 20.0);
    let add = rect(222.0, 30.0, 14.0, 20.0);
    let split = rect(236.0, 30.0, 38.0, 20.0);
    // The dock is 240 wide, and each of the two panels gets half of the 580 below the bar.
    let close = [
        rect(786.0, 50.0, 14.0, 20.0),
        rect(786.0, 340.0, 14.0, 20.0),
    ];
    let bar = rect(0.0, 30.0, 800.0, 20.0);
    assert_eq!(
        regions,
        &[all, btc, eth, add, split, close[0], close[1], bar]
    );
    let [surface1, surface2]: [Paint; 2] =
        [ColorToken::Surface1.into(), ColorToken::Surface2.into()];
    let headers = [
        rect(560.0, 50.0, 240.0, 20.0),
        rect(560.0, 340.0, 240.0, 20.0),
    ];
    assert_eq!(
        painted(commands),
        Painted {
            fills: vec![
                (surface1, bar),
                (ColorToken::Accent.into(), all),
                (surface2, btc),
                (surface2, eth),
                (surface2, add),
                (surface2, split),
                (surface1, headers[0]),
                (surface1, close[0]),
                (surface1, headers[1]),
                (surface1, close[1]),
            ],
            // Each label sits 4 in from its button's left, with its baseline 4 + 9 down.
            texts: vec![
                ("All".into(), Point::new(4.0, 43.0)),
                ("BTCUSDT 1h 64,000.5".into(), Point::new(30.0, 43.0)),
                ("ETHUSDT 15m".into(), Point::new(152.0, 43.0)),
                ("+".into(), Point::new(226.0, 43.0)),
                ("Split".into(), Point::new(240.0, 43.0)),
                ("Clicks".into(), Point::new(564.0, 63.0)),
                ("×".into(), Point::new(790.0, 63.0)),
                ("Clicks".into(), Point::new(564.0, 353.0)),
                ("×".into(), Point::new(790.0, 353.0)),
            ],
        }
    );
}

#[test]
fn the_charts_fill_the_room_the_dock_leaves_and_the_panels_split_it() {
    let mut shells = shells();
    shells.start(None);
    assert_eq!(shells.both(&round_numbers()), ShellResponse::Done);
    let viewed = shells.view(2);
    assert_eq!(
        viewed.items[1..],
        [
            Item::Charts {
                area: rect(0.0, 50.0, 560.0, 580.0),
                chart: None,
                legend: None,
                header_width: None,
                by_chart: Vec::new(),
            },
            Item::Panel {
                node: 7,
                area: rect(560.0, 70.0, 240.0, 270.0),
                step: 1,
            },
            Item::Panel {
                node: 8,
                area: rect(560.0, 360.0, 240.0, 270.0),
                step: 1,
            },
        ]
    );
}

#[test]
fn the_menu_and_the_typed_symbol_are_laid_out_where_the_user_pressed() {
    let mut shells = shells();
    shells.start(None);
    assert_eq!(shells.both(&round_numbers()), ShellResponse::Done);
    shells.view(0);
    let btc = rect(26.0, 30.0, 122.0, 20.0);
    shells.press(btc);
    let lit = shells.view(0);
    let Some(Item::Drawing { commands, .. }) = lit.items.first() else {
        panic!("{lit:?}");
    };
    let fills = painted(commands).fills;
    assert_eq!(
        fills[1].0,
        ColorToken::Surface2.into(),
        "All is no longer lit"
    );
    assert_eq!(
        fills[2],
        (ColorToken::Accent.into(), btc),
        "the tab shown is"
    );
    shells.press(btc);
    shells.input(commit("SOL"), None);
    let typing = shells.view(0);
    // The tab holds "SOL", 18 wide, and the caret sits after it.
    assert_eq!(
        typing.text_area,
        Some(TextArea {
            field: rect(26.0, 30.0, 26.0, 20.0),
            caret: rect(48.0, 34.0, 1.0, 12.0),
        })
    );
    shells.input(key(NamedKey::Escape), None);
    let at = Point::new(200.0, 300.0);
    let secondary = pointer(PointerAction::Pressed(Button::Secondary), at);
    shells.input(secondary, Some(ChartId(1)));
    let viewed = shells.view(0);
    let rows = [
        rect(200.0, 300.0, 120.0, 20.0),
        rect(200.0, 320.0, 120.0, 20.0),
    ];
    let Some(Item::Drawing {
        step: 2,
        commands,
        regions,
    }) = viewed.items.last()
    else {
        panic!("the menu is drawn last: {viewed:?}");
    };
    assert_eq!(regions, &rows);
    let surface2: Paint = ColorToken::Surface2.into();
    assert_eq!(
        painted(commands),
        Painted {
            fills: vec![(surface2, rows[0]), (surface2, rows[1])],
            texts: vec![
                ("Add alert".into(), Point::new(204.0, 313.0)),
                ("Zoom here".into(), Point::new(204.0, 333.0)),
            ],
        }
    );
}

#[test]
fn a_press_on_the_edge_between_two_buttons_takes_the_right_one() {
    let mut shells = shells();
    shells.start(None);
    assert_eq!(shells.both(&round_numbers()), ShellResponse::Done);
    shells.view(0);
    // All ends where the BTC tab starts, at x 26.
    shells.press(rect(26.0, 32.0, 0.0, 0.0));
    assert_eq!(shown(&shells.view(0)), Some(ChartId(1)));
    // The bar ends at y 50, so a press there under All takes nothing.
    shells.press(rect(10.0, 50.0, 0.0, 0.0));
    assert_eq!(shown(&shells.view(0)), Some(ChartId(1)));
}

#[test]
fn the_dock_takes_a_third_of_a_narrow_window() {
    let mut shells = shells();
    shells.start(None);
    let view = WindowView {
        content: rect(0.0, 0.0, 600.0, 400.0),
        title_bar: None,
        ..window(1)
    };
    let ShellResponse::Viewed(viewed) = shells.both(&ShellRequest::View(view)) else {
        panic!("a View is answered with the items");
    };
    let Some(Item::Panel { area, .. }) = viewed.items.last() else {
        panic!("{viewed:?}");
    };
    assert_eq!((area.x, area.width), (400.0, 200.0));
}

#[test]
fn alternate_shows_a_chart_alone_that_isnt_active() {
    /// The chart shown alone while `active` is the active one, or `None` for the whole layout.
    fn alone(shells: &mut Shells, active: u64) -> Option<ChartId> {
        let view = WindowView {
            active: Some(ChartId(active)),
            ..window(0)
        };
        let ShellResponse::Viewed(viewed) = shells.both(&ShellRequest::View(view)) else {
            panic!("a View is answered with the items");
        };
        let charts = viewed.items.iter().find_map(|item| match item {
            Item::Charts { chart, .. } => Some(*chart),
            Item::Drawing { .. } | Item::Panel { .. } => None,
        });
        charts.expect("the charts")
    }
    let mut shells = shells();
    shells.start(None);
    assert_eq!(alone(&mut shells, 1), None);
    assert_eq!(shells.command("alternate"), ShellResponse::Done);
    assert_eq!(alone(&mut shells, 1), Some(ChartId(2)));
    assert_eq!(alone(&mut shells, 2), Some(ChartId(1)));
}

#[test]
fn hide_panels_and_call_on_wheel_faults() {
    let mut shells = shells();
    shells.start(None);
    assert!(
        shells
            .view(1)
            .items
            .iter()
            .any(|item| matches!(item, Item::Panel { .. })),
        "normal View docks panels"
    );
    assert_eq!(shells.command("hide-panels"), ShellResponse::Done);
    assert!(
        !shells
            .view(1)
            .items
            .iter()
            .any(|item| matches!(item, Item::Panel { .. })),
        "hide-panels leaves panels out of View"
    );
    assert_eq!(shells.command("show-panels"), ShellResponse::Done);
    assert!(
        shells
            .view(1)
            .items
            .iter()
            .any(|item| matches!(item, Item::Panel { .. })),
        "show-panels docks panels again"
    );
    let wheel = Event::Input(Input::Wheel(WheelEvent {
        point: Point::new(100.0, 100.0),
        delta: WheelDelta::Lines { x: 0.0, y: 1.0 },
        modifiers: Modifiers::NONE,
    }));
    // Wheel does nothing before call-on-wheel is armed.
    assert_eq!(shells.input(wheel.clone(), None), Handled::default());
    assert!(shells.host.logs.take().is_empty(), "no call before arming");
    assert_eq!(shells.command("call-on-wheel"), ShellResponse::Done);
    // Non-wheel input doesn't trigger CallOnWheel.
    assert_eq!(
        shells.input(Event::Text(TextEvent::FocusGained), None),
        Handled::default()
    );
    assert!(
        shells.host.logs.take().is_empty(),
        "non-wheel ignores call-on-wheel"
    );
    assert_eq!(shells.input(wheel, None), Handled::default());
    assert!(shells.calls().is_empty(), "host refused wheel call");
    assert!(
        shells
            .host
            .logs
            .take()
            .iter()
            .any(|line| line.message.contains("Denied")),
        "wheel call refusal logged"
    );
}

#[test]
fn self_run_command_act_then_err_and_trap_after_open() {
    let mut shells = shells();
    shells.start(None);
    assert_eq!(
        shells.command("act-then-err"),
        ShellResponse::Error("failed after acting".into())
    );
    assert_eq!(shells.calls(), ["OpenWindow"]);
    let ShellRequest::Installed(mut inst) = installed() else {
        panic!("expected Installed");
    };
    inst.commands.push(InstalledCommand {
        plugin: Some("test.shell".into()),
        id: "new-window".into(),
        title: "New window".into(),
        chords: Vec::new(),
        chord_labels: Vec::new(),
        menus: Vec::new(),
        on: None,
        availability: achart_sdk::host::command::Availability::Enabled,
    });
    assert_eq!(
        shells.both(&ShellRequest::Installed(inst)),
        ShellResponse::Done
    );
    assert_eq!(shells.command("run-self-in-cmd"), ShellResponse::Done);
    let expected = r#"RunCommand { window: WindowId(1), command: CommandName { plugin: Some("test.shell"), id: "new-window" }, node: None }"#;
    assert_eq!(shells.calls(), [expected]);
    assert_eq!(shells.command("run-self-on-press"), ShellResponse::Done);
    let press_event = pointer(
        PointerAction::Pressed(Button::Primary),
        Point::new(10.0, 10.0),
    );
    assert_eq!(shells.input(press_event.clone(), None), Handled::default());
    assert_eq!(shells.calls(), [expected]);
    assert_eq!(shells.command("run-two-self-on-press"), ShellResponse::Done);
    assert_eq!(shells.input(press_event.clone(), None), Handled::default());
    assert_eq!(shells.calls(), [expected, expected]);
    assert_eq!(shells.command("run-self-then-close"), ShellResponse::Done);
    assert_eq!(shells.input(press_event.clone(), None), Handled::default());
    assert_eq!(shells.calls(), [expected, "CloseWindow(WindowId(1))"]);
    // trap-after-open opens a window then traps in wasm and errors natively.
    assert_eq!(shells.command("trap-after-open"), ShellResponse::Done);
    let request = ShellInput {
        window: WINDOW,
        event: press_event,
        chart: None,
    };
    assert_eq!(
        shells
            .native
            .answer_shell(ShellRequest::Input(request.clone())),
        ShellResponse::Error("trapped on purpose".into())
    );
    assert!(matches!(
        shells.wasm.input(request),
        Err(ShellCallError::Failed(ShellFailure::Trapped(_)))
    ));
    assert_eq!(shells.calls(), ["OpenWindow"]);
}

#[test]
fn cover_all_and_fail_input() {
    let mut pair = shells();
    pair.start(None);
    assert_eq!(pair.command("cover-all"), ShellResponse::Done);
    let view = WindowView {
        title_bar: Some(Rect {
            x: 100.0,
            y: 0.0,
            width: 400.0,
            height: 30.0,
        }),
        ..window(0)
    };
    let ShellResponse::Viewed(viewed) = pair.both(&ShellRequest::View(view)) else {
        panic!("expected Viewed");
    };
    assert_eq!(viewed.items.len(), 1);
    let press_event = pointer(
        PointerAction::Pressed(Button::Primary),
        Point::new(10.0, 10.0),
    );
    assert_eq!(
        pair.input(press_event.clone(), None),
        Handled {
            used: true,
            redraw: false,
            wake: false,
            cursor: Cursor::Arrow,
        }
    );
    assert_eq!(pair.command("fail-input"), ShellResponse::Done);
    let req = ShellInput {
        window: WINDOW,
        event: press_event,
        chart: None,
    };
    assert_eq!(
        pair.both(&ShellRequest::Input(req)),
        ShellResponse::Error("the shell fails input on purpose".into())
    );
    assert_eq!(pair.wasm.failed(), None);
}

#[test]
fn trap_save_and_burn_fuel() {
    let mut pair = shells();
    pair.start(None);
    assert_eq!(pair.command("trap-save"), ShellResponse::Done);
    assert_eq!(
        pair.native.answer_shell(ShellRequest::Save),
        ShellResponse::Error("trapped on purpose".into())
    );
    assert!(matches!(
        pair.wasm.save(),
        Err(ShellCallError::Failed(ShellFailure::Trapped(_)))
    ));

    let mut fuel_shells = shells();
    fuel_shells.start(None);
    let view = window(0);
    assert_eq!(fuel_shells.command("burn-fuel"), ShellResponse::Done);
    assert_eq!(
        fuel_shells
            .native
            .answer_shell(ShellRequest::View(view.clone())),
        ShellResponse::Error("burned fuel on purpose".into())
    );
    assert!(matches!(
        fuel_shells.wasm.view(view),
        Err(ShellCallError::Failed(ShellFailure::Trapped(_)))
    ));
}

#[test]
fn open_palette_works_in_command_and_press_and_is_denied_on_move_and_view() {
    let mut shells = shells();
    shells.start(None);
    shells.view(0);
    assert_eq!(shells.command("open-palette"), ShellResponse::Done);
    assert_eq!(shells.command("open-palette-scoped"), ShellResponse::Done);
    assert_eq!(shells.command("open-palette-on-press"), ShellResponse::Done);
    assert_eq!(
        shells.input(
            pointer(
                PointerAction::Pressed(Button::Primary),
                Point::new(50.0, 60.0),
            ),
            None,
        ),
        Handled::default()
    );
    assert_eq!(
        shells.calls(),
        [
            "OpenPalette { window: WindowId(1), scope: None, anchor: None }",
            "OpenPalette { window: WindowId(1), scope: Some(Symbols), anchor: Some(Rect { x: 16.0, y: 24.0, width: 200.0, height: 28.0 }) }",
            "OpenPalette { window: WindowId(1), scope: Some(Commands), anchor: Some(Rect { x: 50.0, y: 60.0, width: 120.0, height: 24.0 }) }",
        ],
        "acting Command and Input calls reached the host"
    );
    let _cleared = shells.host.logs.take();
    assert_eq!(shells.command("open-palette-on-move"), ShellResponse::Done);
    assert_eq!(
        shells.input(
            pointer(PointerAction::Moved, Point::new(400.0, 400.0)),
            None
        ),
        Handled::default()
    );
    assert_eq!(shells.command("open-palette-in-view"), ShellResponse::Done);
    let _viewed = shells.view(0);
    assert_eq!(
        shells.calls(),
        Vec::<String>::new(),
        "hover and View calls never reached ShellActions"
    );
    let denied: Vec<String> = shells
        .host
        .logs
        .take()
        .into_iter()
        .map(|line| line.message)
        .collect();
    assert_eq!(
        denied.len(),
        2,
        "both hover and View logged Denied: {denied:?}"
    );
    assert!(
        denied.iter().all(|line| line.contains("Denied")),
        "both hover and View were denied: {denied:?}"
    );
}

#[test]
fn report_logs_what_installed_gave() {
    let mut shells = shells();
    shells.start(None);
    let ShellRequest::Installed(mut installed) = installed() else {
        panic!("an Installed")
    };
    // An owned chord, from the shell's own keybinding of `new-window`.
    let chord = crate::COMMANDS.to_commands().unwrap().keybindings[0]
        .chord
        .clone();
    installed.commands[0].chords = vec![chord];
    installed.commands[0].chord_labels = vec!["⇧⌘N".into()];
    installed.tools = vec![achart_sdk::shell::ToolPlugin {
        plugin: "achart.trendline".into(),
        name: "Trend line".into(),
        icon: Some("trend-line".into()),
    }];
    installed.active_tool = Some("achart.trendline".into());
    assert_eq!(
        shells.both(&ShellRequest::Installed(installed)),
        ShellResponse::Done
    );
    let _cleared = shells.host.logs.take();
    assert_eq!(shells.command("report"), ShellResponse::Done);
    let logged: Vec<String> = shells
        .host
        .logs
        .take()
        .into_iter()
        .map(|line| line.message)
        .collect();
    assert_eq!(
        logged,
        [
            "tools: achart.trendline=Trend line trend-line; active: achart.trendline; shortcuts: undo=⇧⌘N"
        ]
    );
}

#[test]
fn report_logs_the_last_views_zone_and_readouts() {
    let mut shells = shells();
    shells.start(None);
    let mut view = window(0);
    view.zone = ZoneLabel {
        name: "Europe/Berlin".into(),
        offset: "UTC+01:00".into(),
    };
    view.charts[0].readout = Some(achart_sdk::view::Readout {
        value: "64,000.5".into(),
        change: Some(achart_sdk::view::ReadoutChange {
            amount: "-12.5".into(),
            percent: None,
            direction: achart_sdk::view::ChangeDirection::Down,
            since: achart_sdk::view::ChangeSince::SessionClose,
        }),
    });
    view.charts[0].source = Some(achart_sdk::shell::ChartSource {
        name: "Kraken".into(),
        connection: Some(achart_sdk::host::source::ConnectionState::Reconnecting),
        timeframes: vec!["1h".into()],
    });
    let _viewed = shells.both(&ShellRequest::View(view));
    let _cleared = shells.host.logs.take();
    assert_eq!(shells.command("report"), ShellResponse::Done);
    let logged: Vec<String> = shells
        .host
        .logs
        .take()
        .into_iter()
        .map(|line| line.message)
        .collect();
    assert_eq!(
        logged,
        [
            "tools: ; active: -; shortcuts: ; zone: Europe/Berlin UTC+01:00; readouts: \
          BTCUSDT=64,000.5 -12.5 - Down since SessionClose from Kraken Reconnecting, ETHUSDT=- from -"
        ]
    );
}
