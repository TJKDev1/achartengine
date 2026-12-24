use achart_abi::commands::{
    Availability, Command as AppCommand, Keybinding, MenuContext, MenuEntry,
};
use achart_abi::panel::{Cursor, Event};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use achart_abi::shell::{ChartHeader, Item, KeyboardTarget, ShellViewed};
use achart_chart::ChartView;
use achart_chart::testing::{key, pointer};
use achart_core::{ChartId, NodeId, WindowId};
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, TextEvent,
    TouchEvent, TouchPhase,
};
use achart_draw::theme::{ColorToken, Layer, LengthToken, Mode, Theme, Token, Value};
use achart_draw::{Command, Point, Rect};
use achart_host::{
    Chord, ChordKey, Commands, InvokeError, MemoryClipboard, PluginError, ShellFailure,
    read_manifest,
};
use achart_view::{Beside, Chart, ChartRange, Direction, PaneLayout, Place};
use winit::dpi::LogicalSize;

use super::{Arranged, Frame, Target, is_paste, is_paste_on, node_number, window_view};
use crate::YourDefaults;
use crate::host::HUNG_VIEW_TICKS;
use crate::host::tests::{host, no_settings, wasm};
use crate::keymap::PrimaryModifier;
use crate::tests::empty_folder;
use crate::{
    Appearance, CommandRef, CommandRun, DesktopError, Host, KeyOverrides, Keymap, NewChart, Owner,
    PlacedPanel, Routed, ThemeFiles, ThemeOptions, ThemeStack, WindowError, WindowKey, Windows,
};

const SIZE: LogicalSize<u32> = LogicalSize::new(800, 400);

/// The id of the test shell (`achart-test-plugin-shell`).
const SHELL: &str = "test.shell";

/// The width of the test shell's panel dock in a window of [`SIZE`].
const DOCK: f32 = 240.0;

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

/// The height of the test shell's bar of tabs, and of each panel's header, with `theme`.
fn bar(theme: &Theme) -> f32 {
    theme.length(LengthToken::TextMd) + 2.0 * theme.length(LengthToken::SmallSpace)
}

/// The test shell's state for the windows that show a chart alone.
fn alone(pairs: &[(WindowKey, ChartId)]) -> Vec<u8> {
    pairs
        .iter()
        .flat_map(|(key, chart)| key.0.to_le_bytes().into_iter().chain(chart.0.to_le_bytes()))
        .collect()
}

/// A host with the click panel and the test shell loaded, and the windows of an app on it.
struct App {
    host: Host,
    windows: Windows,
    theme: Theme,
}

impl App {
    /// The app, with the test shell started if `shell` says so.
    fn new(test: &str, shell: bool) -> Self {
        let mut host = host(&empty_folder(test));
        for package in ["achart-test-plugin-panel", "achart-test-plugin-shell"] {
            let wasm = wasm(package);
            let manifest = read_manifest(&wasm).unwrap();
            host.load_plugin(&wasm, &manifest.permissions).unwrap();
        }
        let windows = Windows::new(host.bus());
        let mut app = Self {
            host,
            windows,
            theme: Theme::new(Mode::Dark),
        };
        if shell {
            app.start(None);
        }
        app
    }

    /// Starts the test shell with `state`, and sends it the app's commands, none.
    fn start(&mut self, state: Option<Vec<u8>>) {
        self.host
            .start_shell(SHELL, state, &self.theme, None)
            .unwrap();
        self.host
            .shell_installed(&Commands::default(), &Keymap::default(), &[]);
    }

    /// Opens a window of one chart.
    fn chart_window(&mut self) -> (WindowKey, ChartId) {
        self.windows.open(&mut self.host, new_chart("BTC")).unwrap()
    }

    /// Opens a window of a BTC chart and an ETH chart side by side, and returns it with them.
    fn two_charts(&mut self) -> (WindowKey, ChartId, ChartId) {
        let (key, left) = self.chart_window();
        let beside = Beside {
            next_to: left,
            direction: Direction::LeftToRight,
            place: Place::After,
        };
        let right = self
            .windows
            .split(&mut self.host, key, beside, new_chart("ETH"))
            .unwrap();
        (key, left, right)
    }

    fn panel(&mut self, key: WindowKey) -> NodeId {
        self.windows
            .open_panel(&mut self.host, key, "test.panel", no_settings())
            .unwrap()
    }

    /// The View the shell would get of the window `key`.
    fn view(&mut self, key: WindowKey) -> achart_abi::shell::WindowView {
        let window = self.windows.window(key).unwrap();
        window_view(
            window,
            &mut self.host,
            (key, SIZE),
            self.windows.time_zone(),
        )
    }

    fn draw(&mut self, key: WindowKey) -> Vec<Command> {
        self.windows
            .draw_window(&mut self.host, key, SIZE, &self.theme)
            .unwrap()
    }

    fn input(&mut self, key: WindowKey, input: &Input) -> Routed {
        self.windows
            .input(&mut self.host, key, input, SIZE)
            .unwrap()
    }

    /// Where the window draws the text `content` now, as the shell's bar does a tab's.
    fn label(&mut self, key: WindowKey, content: &str) -> Point {
        let commands = self.draw(key);
        labels(&commands)
            .into_iter()
            .find_map(|(text, origin)| (text == content).then_some(origin))
            .unwrap_or_else(|| panic!("no {content:?} in {:?}", texts(&commands)))
    }

    /// Clicks the text `content` with the primary button.
    fn click(&mut self, key: WindowKey, content: &str) -> Routed {
        let at = self.label(key, content);
        let routed = self.input(key, &press(at.x, at.y));
        let _released = self.input(key, &release(at.x, at.y));
        routed
    }

    /// Whether the window draws the text `content` now.
    fn shows(&mut self, key: WindowKey, content: &str) -> bool {
        let commands = self.draw(key);
        texts(&commands).iter().any(|text| text == content)
    }

    /// Whether the window's charts draw a divider between them now, as a layout of two does
    /// and a chart alone doesn't.
    fn has_divider(&mut self, key: WindowKey) -> bool {
        fn any_segments(commands: &[Command]) -> bool {
            commands.iter().any(|command| match command {
                Command::Segments { .. } => true,
                Command::Clip { commands, .. } => any_segments(commands),
                Command::FillRects { .. }
                | Command::FillTriangles { .. }
                | Command::Polyline { .. }
                | Command::StrokeRects { .. }
                | Command::Shadow { .. }
                | Command::Text { .. } => false,
            })
        }
        let commands = self.draw(key);
        any_segments(&commands)
    }

    /// Clicks the tab of the chart shown alone, which makes the shell type its symbol and take
    /// the window's keyboard via its `KeyboardTarget` host call (#332).
    fn type_symbol(&mut self, key: WindowKey, tab: &str) {
        let _shown = self.click(key, tab);
        let _typing = self.click(key, tab);
        assert!(
            !self
                .windows
                .set_keyboard_target(&mut self.host, key, KeyboardTarget::Shell)
                .unwrap(),
            "the shell already took the keyboard via KeyboardTarget"
        );
        self.draw(key);
    }

    /// How many inputs the panel `node` answered since the last call.
    fn inputs(&self, node: NodeId) -> u64 {
        let usage = self.host.meter(node).unwrap().take_panel();
        usage.map_or(0, |usage| usage.inputs.count)
    }

    fn focus(&self, key: WindowKey) -> Option<ChartId> {
        self.windows.window(key).unwrap().focus()
    }

    /// What has the window's keyboard.
    fn keyboard(&self, key: WindowKey) -> Option<KeyboardTarget> {
        self.windows.window(key).unwrap().keyboard_target()
    }

    /// The messages the shell logged since the last call: each call it made, with the answer.
    fn logged(&self) -> Vec<String> {
        self.host
            .logs()
            .take()
            .into_iter()
            .map(|line| line.message)
            .collect()
    }
}

fn new_chart(symbol: &str) -> NewChart {
    NewChart {
        view: ChartView::new(),
        chart: Chart {
            range: ChartRange::All,
            panes: PaneLayout::default(),
            link: None,
        },
        symbol: symbol.into(),
        timeframe: "1h".into(),
    }
}

fn press(x: f32, y: f32) -> Input {
    pointer(PointerAction::Pressed(Button::Primary), x, y)
}

fn release(x: f32, y: f32) -> Input {
    pointer(PointerAction::Released(Button::Primary), x, y)
}

fn moved(x: f32, y: f32) -> Input {
    pointer(PointerAction::Moved, x, y)
}

fn secondary(x: f32, y: f32) -> Input {
    pointer(PointerAction::Pressed(Button::Secondary), x, y)
}

fn touch(phase: TouchPhase, finger: u64, x: f32, y: f32) -> Input {
    Input::Touch(TouchEvent {
        phase,
        finger,
        point: Point::new(x, y),
    })
}

fn key_press(key_pressed: Key) -> Input {
    key(key_pressed, KeyState::Pressed)
}

/// The paste chord of this platform.
fn paste_chord() -> Input {
    paste_chord_on(PrimaryModifier::of_this_platform())
}

/// The paste chord of a platform whose primary modifier is `primary`.
fn paste_chord_on(primary: PrimaryModifier) -> Input {
    let modifiers = match primary {
        PrimaryModifier::Control => Modifiers {
            control: true,
            ..Modifiers::NONE
        },
        PrimaryModifier::Meta => Modifiers {
            meta: true,
            ..Modifiers::NONE
        },
    };
    Input::Key(KeyEvent {
        key: Key::Character("v".into()),
        unmodified: Key::Character("v".into()),
        state: KeyState::Pressed,
        modifiers,
    })
}

/// Each text `commands` draw, inside clips too, with its origin in window pixels.
fn labels(commands: &[Command]) -> Vec<(String, Point)> {
    labels_at(commands, Point::new(0.0, 0.0))
}

fn labels_at(commands: &[Command], base: Point) -> Vec<(String, Point)> {
    commands
        .iter()
        .flat_map(|command| match command {
            Command::Text {
                content, origin, ..
            } => vec![(
                content.clone(),
                Point::new(base.x + origin.x, base.y + origin.y),
            )],
            Command::Clip {
                offset, commands, ..
            } => labels_at(commands, Point::new(base.x + offset.x, base.y + offset.y)),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. } => Vec::new(),
        })
        .collect()
}

/// Each text `commands` draw, inside clips too.
fn texts(commands: &[Command]) -> Vec<String> {
    labels(commands).into_iter().map(|(text, _)| text).collect()
}

/// The clip `command` is, as its offset, its rectangle and its commands.
fn clip(command: &Command) -> (Point, Rect, &[Command]) {
    let Command::Clip {
        offset,
        rect,
        commands,
    } = command
    else {
        panic!("not a clip: {command:?}");
    };
    (*offset, *rect, commands)
}

#[test]
fn a_shell_plugin_starts_only_as_the_shell_with_its_state() {
    let mut app = App::new("shell-start", false);
    let (key, _, right) = app.two_charts();
    assert_eq!(app.host.shell(), None);
    assert!(matches!(
        app.host.add_node(SHELL, no_settings(), YourDefaults::none()),
        Err(DesktopError::NotANode(id)) if id == SHELL
    ));
    let theme = app.theme.clone();
    assert!(matches!(
        app.host.start_shell("test.panel", None, &theme, None),
        Err(DesktopError::NotAShell(id)) if id == "test.panel"
    ));
    assert!(matches!(
        app.host.start_shell("test.nothing", None, &theme, None),
        Err(DesktopError::UnknownPlugin(_))
    ));
    assert_eq!(app.host.shell(), None);
    assert!(app.has_divider(key), "the layout of two");
    app.start(Some(alone(&[(key, right)])));
    assert_eq!(app.host.shell(), Some(SHELL));
    assert_eq!(app.host.shell_failure(), None);
    assert!(!app.has_divider(key), "Start had the state: ETH alone");
    app.input(key, &press(100.0, 200.0));
    assert_eq!(app.focus(key), Some(right));
}

#[test]
fn a_shell_whose_start_fails_stays_the_shell_and_failed() {
    let mut app = App::new("shell-start-fails", false);
    let (key, _) = app.chart_window();
    let theme = app.theme.clone();
    app.host
        .start_shell(SHELL, Some(vec![0; 3]), &theme, None)
        .unwrap();
    assert_eq!(app.host.shell(), Some(SHELL));
    assert!(matches!(
        app.host.shell_failure(),
        Some(ShellFailure::Refused(_))
    ));
    let commands = app.draw(key);
    assert!(
        !texts(&commands).contains(&"All".to_owned()),
        "no bar: {commands:#?}"
    );
}

#[test]
fn the_window_draws_the_shells_items_in_order_each_in_its_clip() {
    let mut app = App::new("shell-draw", true);
    let (key, _) = app.chart_window();
    let node = app.panel(key);
    let commands = app.draw(key);
    let bar = bar(&app.theme);
    assert_eq!(commands.len(), 3, "{commands:#?}");
    let (offset, area, drawing) = clip(&commands[0]);
    assert_eq!(
        (offset, area),
        (Point::new(0.0, 0.0), rect(0.0, 0.0, 800.0, 400.0)),
        "the bar's drawing, clipped to the content area"
    );
    assert!(texts(drawing).contains(&"BTC 1h".to_owned()));
    let (offset, area, charts) = clip(&commands[1]);
    assert_eq!(
        (offset, area),
        (
            Point::new(0.0, 0.0),
            rect(0.0, bar, 800.0 - DOCK, 400.0 - bar)
        )
    );
    assert!(!charts.is_empty(), "the chart draws in the charts' area");
    let (offset, area, _) = clip(&commands[2]);
    assert_eq!(
        (offset, area),
        (
            Point::new(800.0 - DOCK, 2.0 * bar),
            rect(0.0, 0.0, DOCK, 400.0 - 2.0 * bar)
        ),
        "the panel draws in its area, under its header"
    );
    assert!(app.windows.window(key).unwrap().panels().contains(&node));
    let without = app
        .windows
        .draw_panels(&mut app.host, key, SIZE, &app.theme);
    assert_eq!(
        without,
        vec![commands[2].clone()],
        "the panel the items place"
    );
}

#[test]
fn the_shell_is_asked_for_a_view_only_when_something_changed() {
    let mut app = App::new("shell-view-cache", true);
    let (key, _) = app.chart_window();
    app.draw(key);
    assert_eq!(app.host.shell_views(), 1);
    app.draw(key);
    assert_eq!(app.host.shell_views(), 1, "nothing changed");
    let at = app.label(key, "All");
    let routed = app.input(key, &moved(at.x, at.y));
    assert!(!routed.redraw, "a move asks for no redraw");
    app.draw(key);
    assert_eq!(app.host.shell_views(), 1);
    let routed = app.click(key, "BTC 1h");
    assert!(routed.redraw && routed.used);
    app.draw(key);
    assert_eq!(app.host.shell_views(), 2, "a redraw asks again");
    app.host.fonts_changed();
    app.draw(key);
    assert_eq!(app.host.shell_views(), 3, "a Theme asks again");
    let resized = LogicalSize::new(700, 400);
    app.windows
        .draw_window(&mut app.host, key, resized, &app.theme)
        .unwrap();
    assert_eq!(app.host.shell_views(), 4);
    let chart = app.focus(key).unwrap();
    app.windows
        .set_symbol(&mut app.host, key, chart, "ETH")
        .unwrap();
    assert!(app.shows(key, "ETH 1h"), "the View lists symbols");
    assert_eq!(app.host.shell_views(), 5);
}

#[test]
fn the_shells_drawings_resolve_again_with_a_new_theme() {
    let mut app = App::new("shell-theme", true);
    let (key, _) = app.chart_window();
    let dark = app.draw(key);
    app.theme = Theme::new(Mode::Light);
    let light = app.draw(key);
    assert_ne!(
        dark.first(),
        light.first(),
        "the bar resolved in the new colours"
    );
    assert_eq!(
        app.host.shell_views(),
        1,
        "the Theme carries lengths alone, which are the same"
    );
    let mut lit = app.theme.clone();
    lit.set_mode(Mode::Dark);
    app.theme = lit;
    let back = app.draw(key);
    assert_eq!(
        back.first(),
        dark.first(),
        "the mode alone changes the colours"
    );
    let mut surface = Layer::new("surface");
    let red = Token::Color(ColorToken::Surface1);
    surface.set(red, Value::parse_for(red.kind(), "#ff0000").unwrap());
    app.theme = app.theme.with(surface);
    let layered = app.draw(key);
    assert_ne!(
        layered.first(),
        dark.first(),
        "a new layer changes the colours"
    );
}

#[test]
fn the_pointer_goes_to_the_topmost_item_and_the_shell_takes_the_rest() {
    let mut app = App::new("shell-pointer", true);
    let (key, _, right) = app.two_charts();
    let node = app.panel(key);
    assert!(app.has_divider(key));
    let routed = app.click(key, "ETH 1h");
    assert!(routed.used, "the bar's region");
    assert!(!app.has_divider(key), "the shell shows ETH alone");
    assert_eq!(
        app.focus(key),
        Some(right),
        "the chart shown alone has the keys"
    );
    let _pressed = app.input(key, &press(100.0, 200.0));
    let _released = app.input(key, &release(100.0, 200.0));
    assert_eq!(app.focus(key), Some(right), "the charts' area, ETH alone");
    app.inputs(node);
    let _pressed = app.input(key, &press(700.0, 200.0));
    assert!(app.inputs(node) > 0, "the panel's area");
    let _released = app.input(key, &release(700.0, 200.0));
    let routed = app.click(key, "All");
    assert!(routed.used);
    assert!(app.has_divider(key), "the layout again");
}

#[test]
fn a_press_on_the_shell_keeps_the_pointer_for_it_until_the_release() {
    let mut app = App::new("shell-capture", true);
    let (key, left, right) = app.two_charts();
    let at = app.label(key, "All");
    let _pressed = app.input(key, &press(at.x, at.y));
    let _dragged = app.input(key, &moved(600.0, 200.0));
    let _released = app.input(key, &release(600.0, 200.0));
    assert_eq!(app.focus(key), Some(left), "the drag stayed with the shell");
    let _pressed = app.input(key, &press(600.0, 200.0));
    assert_eq!(app.focus(key), Some(right));
}

#[test]
fn a_move_over_the_shell_takes_its_cursor() {
    let mut app = App::new("shell-cursor", true);
    let (key, _) = app.chart_window();
    let at = app.label(key, "All");
    let _moved = app.input(key, &moved(at.x, at.y));
    assert_eq!(app.windows.cursor(key), Cursor::Hand);
    let _moved = app.input(key, &moved(400.0, 200.0));
    assert_ne!(app.windows.cursor(key), Cursor::Hand);
}

#[test]
fn a_secondary_press_on_a_chart_goes_to_the_shell_with_the_chart() {
    let mut app = App::new("shell-context", true);
    let (key, left, right) = app.two_charts();
    let commands = Commands {
        commands: vec![AppCommand::new("toggle", "Toggle")],
        keybindings: Vec::new(),
        menu: vec![MenuEntry {
            context: MenuContext::Chart,
            command: "toggle".into(),
        }],
    };
    let keymap = Keymap::new(&commands, &[], &KeyOverrides::default());
    app.host.shell_installed(&commands, &keymap, &[]);
    app.draw(key);
    let _moved = app.input(key, &moved(600.0, 200.0));
    let routed = app.input(key, &secondary(600.0, 200.0));
    assert!(routed.used && routed.redraw);
    assert!(app.shows(key, "Toggle"), "the shell's menu");
    assert_eq!(app.focus(key), Some(left), "the chart didn't get the press");
    let context = app.windows.context_press(key).unwrap();
    assert_eq!(context.chart, right);
    assert_eq!(context.point, Point::new(600.0, 200.0));
    assert_eq!(context.time, None, "the chart has no rows");
    let up = pointer(PointerAction::Released(Button::Secondary), 600.0, 200.0);
    let _released = app.input(key, &up);
    // A secondary press on the shell's own region carries no chart.
    let at = app.label(key, "All");
    let _pressed = app.input(key, &secondary(at.x, at.y));
    assert_eq!(app.windows.context_press(key).unwrap().chart, right);
    app.logged();
    let _picked = app.click(key, "Toggle");
    let logged = app.logged();
    assert!(
        logged.iter().any(|line| line.contains("RunCommand")),
        "the shell asked to run it: {logged:?}"
    );
}

#[test]
fn keys_and_text_go_to_the_shell_while_it_has_the_keyboard() {
    let mut app = App::new("shell-keys", true);
    let (key, chart) = app.chart_window();
    app.draw(key);
    assert_eq!(app.windows.text_area(&app.host, key), None);
    app.type_symbol(key, "BTC 1h");
    let again = app
        .windows
        .set_keyboard_target(&mut app.host, key, KeyboardTarget::Shell)
        .unwrap();
    assert!(!again);
    assert!(app.windows.text_area(&app.host, key).is_some());
    let routed = app.input(key, &key_press(Key::Character("a".into())));
    assert!(
        !routed.used,
        "the shell didn't use it, so the keymap gets it"
    );
    let routed = app
        .windows
        .text(&mut app.host, key, TextEvent::Commit("hi".into()));
    assert!(routed.used);
    assert!(app.shows(key, "hi"), "the shell's tab");
    let routed = app.input(key, &key_press(Key::Named(NamedKey::Backspace)));
    assert!(routed.used && routed.redraw);
    assert!(app.shows(key, "h"));
    assert!(app.windows.set_focused(&mut app.host, key, false));
    assert_eq!(app.windows.text_area(&app.host, key), None);
    assert!(app.shows(key, "BTC 1h"), "the field lost the keys");
    assert!(app.windows.set_focused(&mut app.host, key, true));
    assert_eq!(
        app.windows.window(key).unwrap().panel_focus(),
        None,
        "the shell kept the keys"
    );
    let view = app.view(key);
    assert_eq!(view.keyboard, KeyboardTarget::Shell);
    let _pressed = app.input(key, &press(400.0, 200.0));
    let view = app.view(key);
    assert_eq!(
        view.keyboard,
        KeyboardTarget::Chart(chart),
        "a chart took them"
    );
}

#[test]
fn a_chart_taking_the_keys_ends_the_shells_field() {
    let mut app = App::new("shell-keys-lost", true);
    let (key, _) = app.chart_window();
    app.type_symbol(key, "BTC 1h");
    let _typed = app
        .windows
        .text(&mut app.host, key, TextEvent::Commit("xy".into()));
    assert!(app.shows(key, "xy"));
    let _pressed = app.input(key, &press(400.0, 200.0));
    assert!(app.shows(key, "BTC 1h"), "the shell got Focus lost");
    assert_eq!(app.windows.text_area(&app.host, key), None);
}

#[test]
fn the_paste_chord_in_the_shells_field_pastes_the_clipboard() {
    let mut app = App::new("shell-paste", true);
    let clipboard = MemoryClipboard {
        text: Some("xy".into()),
    };
    app.host.set_clipboard(Rc::new(RefCell::new(clipboard)));
    let (key, _) = app.chart_window();
    let chart = app.focus(key).unwrap();
    app.windows
        .set_keyboard_target(&mut app.host, key, KeyboardTarget::Shell)
        .unwrap();
    app.draw(key);
    let _routed = app.input(key, &paste_chord());
    app.draw(key);
    assert!(!app.shows(key, "xy"), "the shell has the keys but no field");
    app.windows
        .set_keyboard_target(&mut app.host, key, KeyboardTarget::Chart(chart))
        .unwrap();
    app.type_symbol(key, "BTC 1h");
    let _copy = app.input(key, &key_press(Key::Character("c".into())));
    assert!(
        !app.shows(key, "xy"),
        "another key in the field doesn't paste"
    );
    let routed = app.input(key, &paste_chord());
    assert!(routed.used);
    assert!(app.shows(key, "xy"), "pasted as typed text");
}

#[test]
fn the_paste_chord_is_the_primary_modifier_and_v_alone() {
    assert!(is_paste(&paste_chord()));
    for primary in [PrimaryModifier::Control, PrimaryModifier::Meta] {
        let Input::Key(chord) = paste_chord_on(primary) else {
            panic!("a key");
        };
        let with = |change: fn(&mut KeyEvent)| {
            let mut event = chord.clone();
            change(&mut event);
            is_paste_on(&Input::Key(event), primary)
        };
        assert!(with(|_| {}), "{primary:?}");
        assert!(with(|event| event.unmodified = Key::Character("V".into())));
        assert!(!with(|event| event.unmodified = Key::Character("c".into())));
        assert!(!with(|event| event.state = KeyState::Released));
        assert!(!with(|event| event.modifiers.shift = true));
        assert!(!with(|event| event.modifiers.alt = true));
        assert!(!with(|event| {
            event.modifiers.control = true;
            event.modifiers.meta = true;
        }));
        assert!(!with(|event| event.modifiers = Modifiers::NONE));
    }
    assert!(!is_paste(&press(0.0, 0.0)));
}

#[test]
fn the_keyboard_target_is_checked_and_moves_between_panels_charts_and_the_shell() {
    let mut app = App::new("shell-target", true);
    let (key, left, right) = app.two_charts();
    let node = app.panel(key);
    app.draw(key);
    let number = u64::try_from(node.index()).unwrap();
    assert!(matches!(
        app.windows
            .set_keyboard_target(&mut app.host, key, KeyboardTarget::Panel(number + 1)),
        Err(WindowError::NoSuchPanel(_))
    ));
    assert!(matches!(
        app.windows
            .set_keyboard_target(&mut app.host, key, KeyboardTarget::Chart(ChartId(99))),
        Err(WindowError::Layout(_))
    ));
    assert!(matches!(
        app.windows
            .set_keyboard_target(&mut app.host, WindowKey(99), KeyboardTarget::Shell),
        Err(WindowError::NoSuchWindow(_))
    ));
    let target = |app: &mut App, target| {
        app.windows
            .set_keyboard_target(&mut app.host, key, target)
            .unwrap()
    };
    assert!(target(&mut app, KeyboardTarget::Panel(number)));
    assert_eq!(app.windows.window(key).unwrap().panel_focus(), Some(node));
    let views = app.host.shell_views();
    app.draw(key);
    assert_eq!(
        app.host.shell_views(),
        views + 1,
        "the View lists the keyboard"
    );
    assert_eq!(
        app.windows.window(key).unwrap().panel_focus(),
        Some(node),
        "the new items show the panel, which keeps the keys"
    );
    assert!(target(&mut app, KeyboardTarget::Shell));
    assert_eq!(app.windows.window(key).unwrap().panel_focus(), None);
    assert!(target(&mut app, KeyboardTarget::Chart(right)));
    assert_eq!(app.focus(key), Some(right));
    let view = app.view(key);
    assert_eq!(view.keyboard, KeyboardTarget::Chart(right));
    assert!(!target(&mut app, KeyboardTarget::Chart(right)));
    assert!(target(&mut app, KeyboardTarget::Chart(left)));
    let mut plain_app = App::new("shell-target-none", false);
    let (plain, _) = plain_app.chart_window();
    assert!(
        !plain_app
            .windows
            .set_keyboard_target(&mut plain_app.host, plain, KeyboardTarget::Shell)
            .unwrap(),
        "no running shell takes the keyboard"
    );
    assert_eq!(
        plain_app.keyboard(plain),
        Some(KeyboardTarget::Chart(plain_app.focus(plain).unwrap()))
    );
}

#[test]
fn the_title_bar_moves_the_window_where_the_shell_claims_no_region() {
    let mut app = App::new("shell-title-bar", true);
    let (key, _) = app.chart_window();
    let title_bar = rect(100.0, 0.0, 400.0, 30.0);
    app.windows.set_title_bar(key, Some(title_bar)).unwrap();
    assert!(matches!(
        app.windows.set_title_bar(WindowKey(99), None),
        Err(WindowError::NoSuchWindow(_))
    ));
    let commands = app.draw(key);
    let content = rect(0.0, 30.0, 800.0, 370.0);
    let bar = bar(&app.theme);
    let shells_btn = app.windows.title_bar_shells_rect(key).unwrap();
    assert!(
        shells_btn.x >= title_bar.x + title_bar.width,
        "host title-bar Shells entry sits outside the shell's title bar: {shells_btn:?}"
    );
    let clips: Vec<(Point, Rect)> = commands
        .iter()
        .map(|command| {
            let (offset, local, _) = clip(command);
            (offset, local)
        })
        .collect();
    assert_eq!(
        clips,
        vec![
            (Point::new(0.0, 0.0), content),
            (Point::new(0.0, 0.0), title_bar),
            (
                Point::new(0.0, 0.0),
                rect(0.0, 30.0 + bar, 800.0, 370.0 - bar)
            ),
            (
                Point::new(shells_btn.x, shells_btn.y),
                rect(0.0, 0.0, shells_btn.width, shells_btn.height),
            ),
        ],
        "the bar in the content and the title bar, then the charts, then the host Shells entry"
    );
    let _pressed = app.input(key, &press(400.0, 10.0));
    assert!(app.windows.take_title_bar_press(key));
    assert!(!app.windows.take_title_bar_press(key), "taken");
    let _released = app.input(key, &release(400.0, 10.0));
    let _pressed = app.input(key, &press(50.0, 10.0));
    assert!(
        !app.windows.take_title_bar_press(key),
        "off the title-bar area"
    );
    let _released = app.input(key, &release(50.0, 10.0));
    let _pressed = app.input(key, &secondary(400.0, 10.0));
    assert!(
        !app.windows.take_title_bar_press(key),
        "only the primary button"
    );
    assert!(!app.windows.take_title_bar_press(WindowKey(99)));
    let view = app.view(key);
    assert_eq!((view.content, view.title_bar), (content, Some(title_bar)));
}

/// Items of a shell in a window of [`SIZE`] with `title_bar`, bottom first: the charts in
/// `charts` if there is one, the panel of node 1 on the right, and a drawing with `regions`.
fn arranged(regions: Vec<Rect>, charts: Option<Rect>, title_bar: Option<Rect>) -> Arranged {
    let top = title_bar.map_or(0.0, |bar| bar.y + bar.height);
    let mut items: Vec<Item> = charts
        .map(|area| Item::Charts {
            area,
            chart: None,
            legend: None,
            header_width: None,
            by_chart: Vec::new(),
        })
        .into_iter()
        .collect();
    items.push(Item::Panel {
        node: 1,
        area: rect(600.0, 0.0, 200.0, 400.0),
        step: 1,
    });
    items.push(Item::Drawing {
        step: 1,
        commands: Vec::new(),
        regions,
    });
    Arranged {
        items,
        text_area: None,
        version: 1,
        frame: Frame {
            content: rect(0.0, top, 800.0, 400.0 - top),
            title_bar,
        },
    }
}

#[test]
fn the_topmost_item_holding_a_point_takes_it() {
    let panel = PlacedPanel {
        node: NodeId::from_index(1),
        area: rect(600.0, 0.0, 200.0, 400.0),
        step: 1,
    };
    let shown = [panel];
    let items = arranged(
        vec![rect(0.0, 0.0, 800.0, 40.0)],
        Some(rect(0.0, 0.0, 800.0, 400.0)),
        None,
    );
    let at = |x, y| Point::new(x, y);
    assert_eq!(
        items.target(at(700.0, 10.0), &shown),
        Target::Shell,
        "the region"
    );
    assert_eq!(
        items.target(at(700.0, 200.0), &shown),
        Target::Panel(panel.node)
    );
    assert_eq!(items.target(at(10.0, 200.0), &shown), Target::Charts);
    assert_eq!(
        items.target(at(700.0, 200.0), &[]),
        Target::Charts,
        "a panel the window doesn't show"
    );
    let hidden = arranged(Vec::new(), None, None);
    assert_eq!(
        hidden.target(at(10.0, 200.0), &shown),
        Target::Shell,
        "no item holds it"
    );
    assert_eq!(hidden.charts(), None);
    let alone = Item::Charts {
        area: rect(0.0, 0.0, 10.0, 10.0),
        chart: Some(ChartId(3)),
        legend: None,
        header_width: None,
        by_chart: Vec::new(),
    };
    let mut shown_alone = arranged(Vec::new(), None, None);
    shown_alone.items.push(alone);
    assert_eq!(
        shown_alone.charts(),
        Some((rect(0.0, 0.0, 10.0, 10.0), Some(ChartId(3))))
    );
    let empty = arranged(Vec::new(), Some(rect(0.0, 0.0, 0.0, 400.0)), None);
    assert_eq!(empty.target(at(0.0, 200.0), &[]), Target::Shell);
    assert_eq!(
        items.panels(&[NodeId::from_index(1), NodeId::from_index(2)]),
        vec![panel]
    );
    assert_eq!(items.panels(&[NodeId::from_index(2)]), Vec::new());
    assert_eq!(node_number(NodeId::from_index(7)), 7);
}

#[test]
fn a_region_counts_only_in_the_content_and_title_bar_areas() {
    let title_bar = rect(100.0, 0.0, 400.0, 30.0);
    let items = arranged(
        vec![rect(0.0, 0.0, 800.0, 400.0)],
        Some(rect(0.0, 0.0, 600.0, 400.0)),
        Some(title_bar),
    );
    let at = |x, y| Point::new(x, y);
    assert_eq!(
        items.target(at(50.0, 10.0), &[]),
        Target::Charts,
        "beside the title bar, above the content"
    );
    assert_eq!(items.target(at(200.0, 10.0), &[]), Target::Shell);
    assert_eq!(items.target(at(10.0, 200.0), &[]), Target::Shell);
}

#[test]
fn the_bare_title_bar_is_where_no_region_is() {
    let title_bar = rect(100.0, 0.0, 400.0, 30.0);
    let tab = rect(100.0, 0.0, 200.0, 30.0);
    let items = arranged(vec![tab], None, Some(title_bar));
    assert!(!items.on_bare_title_bar(Point::new(150.0, 10.0)), "the tab");
    assert!(items.on_bare_title_bar(Point::new(400.0, 10.0)));
    assert!(!items.on_bare_title_bar(Point::new(50.0, 10.0)), "off it");
    let without = arranged(vec![tab], None, None);
    assert!(!without.on_bare_title_bar(Point::new(400.0, 10.0)));
}

#[test]
fn a_view_lists_the_windows_frame_charts_panels_and_keyboard() {
    let mut app = App::new("shell-view", true);
    let (key, left, right) = app.two_charts();
    let node = app.panel(key);
    app.draw(key);
    let view = app.view(key);
    assert_eq!(view.window, WindowId(key.0));
    assert_eq!((view.width, view.height), (800.0, 400.0));
    assert_eq!(view.content, rect(0.0, 0.0, 800.0, 400.0));
    assert_eq!(view.title_bar, None);
    let charts: Vec<(ChartId, &str, &str)> = view
        .charts
        .iter()
        .map(|chart| (chart.id, chart.symbol.as_str(), chart.timeframe.as_str()))
        .collect();
    assert_eq!(charts, vec![(left, "BTC", "1h"), (right, "ETH", "1h")]);
    assert_eq!(view.charts[0].readout, None, "no series");
    assert_eq!(view.panels.len(), 1);
    assert_eq!(view.panels[0].node, u64::try_from(node.index()).unwrap());
    assert_eq!(view.panels[0].plugin, "test.panel");
    assert_eq!(
        Some(view.panels[0].title.as_str()),
        app.host.panel_title(node)
    );
    assert_eq!(view.keyboard, KeyboardTarget::Chart(left));
    app.windows
        .set_keyboard_target(&mut app.host, key, KeyboardTarget::Shell)
        .unwrap();
    let view = app.view(key);
    assert_eq!(view.keyboard, KeyboardTarget::Shell);
    let number = u64::try_from(node.index()).unwrap();
    app.windows
        .set_keyboard_target(&mut app.host, key, KeyboardTarget::Panel(number))
        .unwrap();
    let view = app.view(key);
    assert_eq!(view.keyboard, KeyboardTarget::Panel(number));
}

#[test]
fn a_window_of_panels_alone_gives_the_shell_its_keyboard() {
    let mut app = App::new("shell-panels-alone", true);
    let (key, _) = app
        .windows
        .open_panel_window(&mut app.host, "test.panel", no_settings())
        .unwrap();
    assert_eq!(app.keyboard(key), None, "nothing has the keys yet");
    app.host.take_shell_inputs();
    let commands = app.draw(key);
    assert_eq!(
        commands.len(),
        3,
        "the bar, the empty charts' area and the panel: {commands:#?}"
    );
    let view = app.view(key);
    assert!(view.charts.is_empty());
    assert_eq!(view.keyboard, KeyboardTarget::Shell);
    let escape = key_press(Key::Named(NamedKey::Escape));
    app.input(key, &escape);
    assert_eq!(
        app.host.take_shell_inputs(),
        vec![Event::Text(TextEvent::FocusGained), Event::Input(escape)],
        "the shell has the keys it is told it has"
    );
}

#[test]
fn a_shell_that_fails_leaves_each_window_to_its_placement() {
    let mut app = App::new("shell-fails", true);
    let (key, _, right) = app.two_charts();
    app.windows
        .set_keyboard_target(&mut app.host, key, KeyboardTarget::Shell)
        .unwrap();
    app.draw(key);
    let window = WindowId(key.0);
    assert!(
        !app.host.shell_command(window, "nothing"),
        "an error answer fails only the command"
    );
    assert_eq!(app.host.shell_failure(), None);
    assert!(app.host.shell_command(window, "break"));
    let commands = app.draw(key);
    assert!(matches!(
        app.host.shell_failure(),
        Some(ShellFailure::Refused(_))
    ));
    let charts = {
        let (graph, series) = app.host.draw_parts();
        app.windows.draw(graph, series, key, SIZE).unwrap()
    };
    assert_eq!(
        &commands[..charts.len()],
        charts.as_slice(),
        "the charts fill the content area below the host bar"
    );
    let labels = texts(&commands);
    assert!(labels.contains(&"Charts".to_owned()), "{labels:?}");
    assert!(
        labels.contains(&format!("{SHELL} crashed")),
        "names the failed shell and why: {labels:?}"
    );
    assert!(labels.contains(&"Restart".to_owned()), "{labels:?}");
    assert!(labels.contains(&"Reset layout".to_owned()), "{labels:?}");
    assert_eq!(app.windows.text_area(&app.host, key), None);
    let view = app.view(key);
    assert_ne!(
        view.keyboard,
        KeyboardTarget::Shell,
        "the charts took its keys"
    );
    let _pressed = app.input(key, &press(600.0, 200.0));
    assert_eq!(
        app.focus(key),
        Some(right),
        "the charts below the bar take the pointer"
    );
    assert!(!app.host.shell_command(window, "split"));
}

#[test]
fn an_installed_the_shell_refuses_fails_it() {
    let mut app = App::new("shell-installed-fails", true);
    let commands = Commands {
        commands: vec![AppCommand::new("refuse-shell", "Refuse")],
        keybindings: Vec::new(),
        menu: Vec::new(),
    };
    let keymap = Keymap::new(&commands, &[], &KeyOverrides::default());
    app.host.shell_installed(&commands, &keymap, &[]);
    assert!(matches!(
        app.host.shell_failure(),
        Some(ShellFailure::Refused(_))
    ));
}

#[test]
fn the_shells_command_runs_in_it_and_asks_for_views() {
    let mut app = App::new("shell-command", true);
    let (key, _) = app.chart_window();
    app.draw(key);
    assert_eq!(app.host.shell_views(), 1);
    app.logged();
    assert!(app.host.shell_command(WindowId(key.0), "split"));
    let logged = app.logged();
    assert!(
        logged.iter().any(|line| line.contains("SplitChart")),
        "{logged:?}"
    );
    app.draw(key);
    assert_eq!(app.host.shell_views(), 2);
    let mut none = App::new("shell-command-none", false);
    assert!(!none.host.shell_command(WindowId(0), "split"));
    assert_eq!(none.host.shell_views(), 0);
}

#[test]
fn installed_lists_the_panels_and_the_commands_the_shell_may_offer() {
    let mut app = App::new("shell-installed", true);
    let toggle = Chord {
        modifiers: Modifiers::NONE,
        primary: true,
        key: ChordKey::Character("t".into()),
    };
    let commands = Commands {
        commands: vec![
            AppCommand::new("save", "Save"),
            AppCommand::new("toggle", "Toggle"),
        ],
        keybindings: vec![Keybinding {
            chord: toggle.clone(),
            command: "toggle".into(),
        }],
        menu: vec![MenuEntry {
            context: MenuContext::Chart,
            command: "toggle".into(),
        }],
    };
    let keymap = Keymap::new(&commands, &[], &KeyOverrides::default());
    let installed = app.host.installed(&commands, &keymap, &["save"]);
    assert_eq!(installed.panels.len(), 1);
    assert_eq!(installed.panels[0].plugin, "test.panel");
    assert_eq!(
        installed
            .commands
            .iter()
            .filter(|command| command.plugin.is_none())
            .count(),
        1,
        "save is the host's: {installed:?}"
    );
    let listed = &installed.commands[0];
    assert_eq!(listed.plugin, None);
    assert_eq!(
        (listed.id.as_str(), listed.title.as_str()),
        ("toggle", "Toggle")
    );
    assert_eq!(listed.chords, vec![toggle]);
    assert_eq!(listed.menus, vec![MenuContext::Chart]);
    let (key, _) = app.chart_window();
    app.draw(key);
    assert_eq!(app.host.shell_views(), 1);
    app.host.shell_installed(&commands, &keymap, &["save"]);
    app.draw(key);
    assert_eq!(app.host.shell_views(), 2, "a new Installed asks again");
    app.host.shell_installed(&commands, &keymap, &["save"]);
    app.draw(key);
    assert_eq!(app.host.shell_views(), 2, "nothing changed");
}

#[test]
fn installed_lists_the_plugins_commands_with_their_plugin() {
    let mut app = App::new("shell-installed-plugins", true);
    let wasm = wasm("achart-test-plugin-marker");
    let manifest = read_manifest(&wasm).unwrap();
    app.host.load_plugin(&wasm, &manifest.permissions).unwrap();
    let keymap = Keymap::new(
        &Commands::default(),
        &app.host.bus().commands(),
        &KeyOverrides::default(),
    );
    let installed = app.host.installed(&Commands::default(), &keymap, &[]);
    assert!(!installed.commands.is_empty());
    assert!(
        installed
            .commands
            .iter()
            .filter(|command| command.plugin.as_deref() != Some(SHELL))
            .all(|command| command.plugin.as_deref() == Some(manifest.id.as_str()))
    );
    assert!(
        installed
            .commands
            .iter()
            .any(|command| !command.chords.is_empty())
    );
}

#[test]
fn without_a_shell_the_window_draws_the_charts_then_the_panels() {
    let mut app = App::new("shell-none", false);
    let (key, _) = app.chart_window();
    let node = app.panel(key);
    let placement = crate::Placement {
        charts: None,
        panels: vec![PlacedPanel {
            node,
            area: rect(600.0, 0.0, 200.0, 400.0),
            step: 1,
        }],
    };
    app.windows.place(&mut app.host, key, placement).unwrap();
    let commands = app.draw(key);
    let charts = {
        let (graph, series) = app.host.draw_parts();
        app.windows.draw(graph, series, key, SIZE).unwrap()
    };
    let panels = app
        .windows
        .draw_panels(&mut app.host, key, SIZE, &app.theme);
    assert_eq!(commands, [charts, panels].concat());
    let _pressed = app.input(key, &press(10.0, 10.0));
    assert_eq!(app.windows.text_area(&app.host, key), None);
}

#[test]
fn the_shell_hears_the_pointer_leave_it_for_an_item() {
    let mut app = App::new("shell-leave", true);
    let (key, _) = app.chart_window();
    let at = app.label(key, "All");
    app.host.take_shell_inputs();
    let _over = app.input(key, &moved(at.x, at.y));
    let left_window = app.input(key, &pointer(PointerAction::Left, at.x, at.y));
    assert!(
        left_window.redraw,
        "leaving the window redraws without a chart changing"
    );
    app.host.take_shell_inputs();
    let _over = app.input(key, &moved(at.x, at.y));
    let _again = app.input(key, &moved(at.x + 1.0, at.y));
    let chart = app.input(key, &moved(400.0, 200.0));
    assert!(
        chart.redraw,
        "the shell asked for a redraw as the pointer left it"
    );
    let _still = app.input(key, &moved(401.0, 200.0));
    let actions: Vec<(PointerAction, Point)> = app
        .host
        .take_shell_inputs()
        .into_iter()
        .filter_map(|event| {
            if let Event::Input(Input::Pointer(pointer)) = event {
                Some((pointer.action, pointer.point))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        actions,
        vec![
            (PointerAction::Moved, at),
            (PointerAction::Moved, Point::new(at.x + 1.0, at.y)),
            (PointerAction::Left, Point::new(400.0, 200.0)),
        ]
    );
}

#[test]
fn a_press_in_a_popover_over_the_shell_goes_to_its_panel() {
    let mut app = App::new("shell-popover", true);
    let (key, _) = app.chart_window();
    let node = app.panel(key);
    let bar = bar(&app.theme);
    let gap = app.theme.length(LengthToken::MediumSpace);
    // Just tall enough for the panel's button, so its menu hangs out of the window.
    let height = f64::from(2.0 * bar + 2.0 * gap + 20.0);
    let short = LogicalSize::new(800, (1..400).find(|&h| f64::from(h) >= height).unwrap());
    let draw = |app: &mut App| {
        app.windows
            .draw_window(&mut app.host, key, short, &app.theme)
            .unwrap()
    };
    draw(&mut app);
    app.windows
        .focus_panel(&mut app.host, key, Some(node))
        .unwrap();
    draw(&mut app);
    app.windows
        .input(
            &mut app.host,
            key,
            &key_press(Key::Character("m".into())),
            short,
        )
        .unwrap();
    draw(&mut app);
    let popover = app
        .host
        .panel_viewed(node)
        .unwrap()
        .popover
        .clone()
        .unwrap()
        .rect;
    let point = Point::new(
        800.0 - DOCK + popover.x + 1.0,
        2.0 * bar + popover.y + popover.height - 1.0,
    );
    assert!(
        f64::from(point.y) > f64::from(short.height),
        "past the window"
    );
    app.inputs(node);
    app.windows
        .input(&mut app.host, key, &press(point.x, point.y), short)
        .unwrap();
    assert_eq!(app.inputs(node), 1, "the press went to the panel");
}

#[test]
fn a_chart_shown_alone_is_the_only_one_with_an_area() {
    let mut app = App::new("shell-alone-areas", false);
    let (key, left, right) = app.two_charts();
    let window = app.windows.open.get_mut(&key).unwrap();
    let show = |window: &mut super::ChartWindow, chart| {
        let mut items = arranged(Vec::new(), None, None);
        items.items.push(Item::Charts {
            area: rect(100.0, 50.0, 400.0, 300.0),
            chart: Some(chart),
            legend: None,
            header_width: None,
            by_chart: Vec::new(),
        });
        window.panel_state.shell.arranged = Some(items);
    };
    show(window, right);
    let areas = window.chart_areas(SIZE);
    assert_eq!(areas.len(), 1);
    assert_eq!(areas[0].0, right);
    let at = |x, y| window.chart_at(Point::new(x, y), SIZE).map(|(id, _)| id);
    assert_eq!(at(100.0, 50.0), Some(right));
    assert_eq!(at(499.0, 349.0), Some(right));
    assert_eq!(at(500.0, 200.0), None, "the right edge");
    assert_eq!(at(200.0, 350.0), None, "the bottom edge");
    assert_eq!(at(99.0, 200.0), None);
    assert_eq!(at(200.0, 49.0), None);
    assert_eq!(at(600.0, 200.0), None, "beside it");
    assert_eq!(at(200.0, 380.0), None, "below it");
    show(window, ChartId(left.0 + right.0 + 1));
    assert!(window.chart_areas(SIZE).is_empty(), "no such chart");
}

#[test]
fn the_charts_item_moves_each_shown_chart_s_legend() {
    let mut app = App::new("shell-legend-origin", false);
    let (key, left, right) = app.two_charts();
    let place = |app: &mut App, (legend, header_width)| {
        let window = app.windows.open.get_mut(&key).unwrap();
        let mut items = arranged(Vec::new(), None, None);
        items.items.push(Item::Charts {
            area: rect(0.0, 0.0, 800.0, 400.0),
            chart: None,
            legend,
            header_width,
            by_chart: Vec::new(),
        });
        window.panel_state.shell.arranged = Some(items);
    };
    let origins = |app: &App| {
        let window = app.windows.open.get(&key).unwrap();
        [left, right].map(|chart| {
            let view = window.views.get(&chart).unwrap();
            (view.legend_origin(), view.header_width())
        })
    };
    let moved = (Some(Point::new(16.0, 64.0)), Some(210.0));
    let own = (None, None);
    place(&mut app, moved);
    let _drawn = app.draw(key);
    assert_eq!(origins(&app), [moved, moved], "every chart the item shows");
    let (exported, ..) = app.windows.export_view(key, left).unwrap();
    assert_eq!(
        (exported.legend_origin(), exported.header_width()),
        (moved.0, None),
        "a picture has no header"
    );
    let window = app.windows.open.get_mut(&key).unwrap();
    assert!(window.panel_state.plain.follow(true));
    assert_eq!(
        window.legend_place(left),
        own,
        "the plain window shows no shell drawing over the corner"
    );
    assert!(window.panel_state.plain.follow(false));
    place(&mut app, own);
    let _drawn = app.draw(key);
    assert_eq!(origins(&app), [own, own], "back where each chart puts it");

    // The host shows the first Charts item, so a later item's legend doesn't count.
    let window = app.windows.open.get_mut(&key).unwrap();
    let mut items = arranged(Vec::new(), None, None);
    for (chart, (legend, header_width)) in [(left, own), (right, moved)] {
        items.items.push(Item::Charts {
            area: rect(0.0, 0.0, 800.0, 400.0),
            chart: Some(chart),
            legend,
            header_width,
            by_chart: Vec::new(),
        });
    }
    window.panel_state.shell.arranged = Some(items);
    assert_eq!(window.legend_place(left), own, "the shown item's legend");
}

#[test]
fn a_new_shell_replaces_the_items_and_input_of_the_one_before() {
    let mut app = App::new("shell-swap", true);
    let (key, left, right) = app.two_charts();
    let title_bar = rect(100.0, 0.0, 400.0, 30.0);
    app.windows.set_title_bar(key, Some(title_bar)).unwrap();
    assert!(app.has_divider(key));
    app.type_symbol(key, "BTC 1h");
    let _bar_press = app.input(key, &press(400.0, 10.0));
    let _bar_release = app.input(key, &release(400.0, 10.0));
    let _menu = app.input(key, &secondary(600.0, 200.0));
    assert!(app.windows.context_press(key).is_some());
    assert!(app.windows.text_area(&app.host, key).is_some());
    app.start(Some(alone(&[(key, right)])));
    assert_eq!(
        app.windows.text_area(&app.host, key),
        None,
        "the replaced shell's field is gone even before follow_shell runs"
    );
    assert!(
        app.windows.follow_shell(&app.host),
        "every window draws again"
    );
    assert!(!app.windows.follow_shell(&app.host), "once");
    assert_eq!(app.windows.context_press(key), None);
    assert!(
        !app.windows.take_title_bar_press(key),
        "the old shell's title-bar press ended with it"
    );
    let view = app.view(key);
    assert_eq!(
        view.title_bar,
        Some(title_bar),
        "the app's title-bar area stays"
    );
    assert_eq!(
        view.keyboard,
        KeyboardTarget::Chart(left),
        "the new shell never got the keys"
    );
    assert!(!app.has_divider(key), "the new shell's items: ETH alone");
    let _pressed = app.input(key, &press(100.0, 200.0));
    assert_eq!(
        app.focus(key),
        Some(right),
        "the press the old shell captured ended with it"
    );
}

#[test]
fn a_shell_started_again_after_failing_starts_from_its_own_items() {
    let mut app = App::new("shell-restart", true);
    let (key, _, right) = app.two_charts();
    let (other, _) = app.chart_window();
    assert!(app.has_divider(key));
    assert!(app.host.shell_command(WindowId(other.0), "break"));
    app.draw(other);
    assert!(app.host.shell_failure().is_some());
    app.start(Some(alone(&[(key, right)])));
    assert_eq!(app.host.shell_failure(), None);
    assert!(!app.has_divider(key), "the new shell's items: ETH alone");
}

#[test]
fn a_shell_that_fails_in_one_window_fails_in_every_window() {
    let mut app = App::new("shell-fails-everywhere", true);
    let (key, _, right) = app.two_charts();
    let (other, _) = app.chart_window();
    let (third, _) = app.chart_window();
    for window in [key, other, third] {
        app.draw(window);
    }
    assert!(
        !app.windows.follow_shell(&app.host),
        "every window has drawn with this shell"
    );
    app.windows
        .set_keyboard_target(&mut app.host, key, KeyboardTarget::Shell)
        .unwrap();
    for window in [key, third] {
        let _menu = app.input(window, &secondary(400.0, 200.0));
        assert!(app.windows.context_press(window).is_some());
    }
    assert!(app.host.shell_command(WindowId(other.0), "break"));
    app.draw(other);
    assert!(app.host.shell_failure().is_some());
    assert_eq!(
        app.windows.text_area(&app.host, key),
        None,
        "a failed shell has no field"
    );
    assert_eq!(
        app.windows.context_press(third),
        None,
        "failing in one window clears every other window at once"
    );
    let _pressed = app.input(key, &press(600.0, 200.0));
    assert_eq!(
        app.focus(key),
        Some(right),
        "the charts below the host bar take the press after the shell failed"
    );
    let view = app.view(key);
    assert_eq!(view.keyboard, KeyboardTarget::Chart(right));
    assert_eq!(app.windows.context_press(key), None);
    assert!(
        app.windows.follow_shell(&app.host),
        "the windows that haven't drawn since draw again"
    );
    assert!(!app.windows.follow_shell(&app.host));
    assert!(
        !app.windows
            .set_keyboard_target(&mut app.host, key, KeyboardTarget::Shell)
            .unwrap(),
        "a failed shell can't take the keyboard"
    );
}

#[test]
fn a_shell_that_fails_clears_its_title_bar_press_cursor_and_touch_captures() {
    let mut app = App::new("shell-fails-captures", true);
    let (other, _) = app.chart_window();
    let (third, _) = app.chart_window();
    let node = app.panel(third);
    let placement = crate::Placement {
        charts: None,
        panels: vec![PlacedPanel {
            node,
            area: rect(800.0 - DOCK, 0.0, DOCK, 400.0),
            step: 1,
        }],
    };
    app.windows.place(&mut app.host, third, placement).unwrap();
    app.windows
        .set_title_bar(third, Some(rect(100.0, 0.0, 400.0, 30.0)))
        .unwrap();
    app.draw(other);
    app.draw(third);
    let tab = app.label(third, "All");
    let _touch_shell = app.input(third, &touch(TouchPhase::Started, 1, tab.x, tab.y));
    let _touch_panel = app.input(third, &touch(TouchPhase::Started, 2, 700.0, 200.0));
    let _bar_press = app.input(third, &press(400.0, 10.0));
    let _bar_release = app.input(third, &release(400.0, 10.0));
    let _hover = app.input(third, &moved(tab.x, tab.y));
    assert_eq!(app.windows.cursor(third), Cursor::Hand);
    assert!(app.host.shell_command(WindowId(other.0), "break"));
    app.draw(other);
    assert!(!app.windows.take_title_bar_press(third));
    assert_eq!(app.windows.cursor(third), Cursor::Arrow);
    app.draw(third);
    app.inputs(node);
    // Switching to plain-window mode clears stale touches and shows the Charts tab until the
    // panel's tab is selected.
    let _finger_1 = app.input(third, &touch(TouchPhase::Started, 1, 700.0, 200.0));
    assert_eq!(
        app.inputs(node),
        0,
        "Charts tab is active in the plain window"
    );
    let panel_tab = app.label(third, "Clicks");
    let _pick_panel = app.input(third, &press(panel_tab.x, panel_tab.y));
    let _release_panel = app.input(third, &release(panel_tab.x, panel_tab.y));
    app.draw(third);
    app.inputs(node);
    let _finger_2 = app.input(third, &touch(TouchPhase::Started, 2, 100.0, 200.0));
    assert_eq!(
        app.inputs(node),
        1,
        "the panel tab receives touch input across the content area"
    );
}

#[test]
fn follow_shell_asks_for_a_redraw_only_for_windows_that_have_not_drawn_since() {
    let mut single = App::new("shell-fail-single", true);
    let (only, _) = single.chart_window();
    single.draw(only);
    assert!(single.host.shell_command(WindowId(only.0), "break"));
    single.draw(only);
    assert!(
        !single.windows.follow_shell(&single.host),
        "the only window already drew its fallback"
    );

    let mut pair = App::new("shell-fail-pair", true);
    let (first, _) = pair.chart_window();
    let (second, _) = pair.chart_window();
    pair.draw(first);
    pair.draw(second);
    assert!(pair.host.shell_command(WindowId(first.0), "break"));
    pair.draw(first);
    pair.draw(second);
    assert!(
        !pair.windows.follow_shell(&pair.host),
        "both windows already drew after the failure"
    );
}

#[test]
fn a_late_view_keeps_the_shell_and_is_logged() {
    let mut app = App::new("shell-late", true);
    let (key, _) = app.chart_window();
    app.host.tick_during_views(HUNG_VIEW_TICKS - 1);
    app.draw(key);
    assert_eq!(app.host.shell_failure(), None, "one tick short");
    let logged = app.logged();
    assert!(
        logged
            .iter()
            .any(|line| line.contains("late Views so far: 1")),
        "{logged:?}"
    );
}

#[test]
fn a_hung_view_fails_the_shell() {
    let mut app = App::new("shell-deadline", true);
    let (key, _) = app.chart_window();
    app.draw(key);
    app.host.tick_during_views(HUNG_VIEW_TICKS);
    assert!(app.host.shell_command(WindowId(key.0), "spin"));
    app.draw(key);
    assert_eq!(
        app.host.shell_failure(),
        Some(&ShellFailure::Trapped(PluginError::DeadlineExceeded)),
        "the watch stopped it, not its fuel"
    );
    let logged = app.logged();
    assert!(
        logged
            .iter()
            .any(|line| line.contains("past its deadline of 2000 ms")),
        "the log says why: {logged:?}"
    );
}

#[test]
fn the_press_that_picks_a_command_is_no_answer_to_it() {
    let clock = Rc::new(Cell::new(0));
    let reads = Rc::clone(&clock);
    let mut app = App::new("shell-command-press", true);
    app.host = app.host.with_press_clock(Rc::new(move || reads.get()));
    let (key, _) = app.chart_window();
    app.draw(key);
    app.host.note_window_active(key, true);
    clock.set(1_000_000_000);
    let App { host, windows, .. } = &mut app;
    let split = CommandRef {
        owner: Owner::Plugin(SHELL.into()),
        command: "split".into(),
    };
    host.with_input(key, &press(1.0, 1.0), |host| {
        assert!(host.press_counts_at_once());
        let through_windows = windows.run_command(host, key, &split);
        let through_host = host.run_command(WindowId(key.0), &split);
        for ran in [through_windows, through_host] {
            assert_eq!(ran, Ok(CommandRun::Shell { redraw: true }));
        }
        assert!(!windows.shell_command(host, key, "nothing"));
        assert!(host.press_counts_at_once(), "the input goes on after them");
    });
    assert_eq!(host.presses.in_commands, [false; 3]);
}

#[test]
fn run_command_gives_the_shells_own_commands_to_the_shell() {
    let mut app = App::new("shell-run-command", true);
    let wasm = wasm("achart-test-plugin-marker");
    let manifest = read_manifest(&wasm).unwrap();
    app.host.load_plugin(&wasm, &manifest.permissions).unwrap();
    let (key, _) = app.chart_window();
    app.draw(key);
    let window = WindowId(key.0);
    let of = |owner: Owner, id: &str| CommandRef {
        owner,
        command: id.into(),
    };
    let shell = |id: &str| of(Owner::Plugin(SHELL.into()), id);
    app.logged();
    assert_eq!(
        app.host.run_command(window, &shell("split")),
        Ok(CommandRun::Shell { redraw: true })
    );
    let logged = app.logged();
    assert!(
        logged.iter().any(|line| line.contains("SplitChart")),
        "{logged:?}"
    );
    assert_eq!(
        app.host.run_command(window, &shell("nothing")),
        Ok(CommandRun::Shell { redraw: false }),
        "an error answer fails only the command"
    );
    assert_eq!(
        app.host.run_command(window, &shell("disable-split")),
        Ok(CommandRun::Shell { redraw: true })
    );
    assert_eq!(
        app.host.run_command(window, &shell("split")),
        Err(InvokeError::Unavailable(Availability::Disabled)),
        "the shell disabled its own command"
    );
    assert_eq!(
        app.windows.run_command(&mut app.host, key, &shell("split")),
        Err(InvokeError::Unavailable(Availability::Disabled)),
        "through the windows too"
    );
    let marker = |id: &str| of(Owner::Plugin("test.marker".into()), id);
    assert_eq!(
        app.host.run_command(window, &marker("mark")),
        Ok(CommandRun::Queued)
    );
    assert_eq!(
        app.host.run_command(window, &marker("nothing")),
        Err(InvokeError::UnknownCommand)
    );
    assert_eq!(
        app.host.run_command(window, &of(Owner::App, "save")),
        Ok(CommandRun::App)
    );
}

#[test]
fn the_shells_drawings_resolve_with_the_apps_theme_not_the_windows_layer() {
    let mut app = App::new("shell-window-layer", true);
    let folder = empty_folder("shell-window-layer-theme");
    let files = ThemeFiles::beside(&folder.join("preferences.toml"), None);
    let stack = ThemeStack::build(&Appearance::default(), &files, ThemeOptions::default());
    app.theme = stack.theme();
    app.windows.set_theme(stack);
    let (key, _) = app.chart_window();
    let plain = app.draw(key);
    let mut layer = Layer::new("w");
    let surface = Token::Color(ColorToken::Surface1);
    layer.set(
        surface,
        Value::parse_for(surface.kind(), "#ff0000").unwrap(),
    );
    let text = Token::Length(LengthToken::TextMd);
    layer.set(text, Value::parse_for(text.kind(), "40").unwrap());
    app.windows
        .set_window_theme(&mut app.host, key, layer)
        .unwrap();
    assert!(app.windows.theme(key).is_some(), "the window has a layer");
    let layered = app.draw(key);
    assert_eq!(
        layered.first(),
        plain.first(),
        "the bar, laid out with the lengths of the app's theme"
    );
    assert_eq!(app.host.shell_views(), 1, "the shell's Theme is the same");
}

#[test]
fn a_panel_and_the_charts_stay_in_the_content_and_title_bar_areas() {
    let frame = Frame {
        content: rect(0.0, 30.0, 800.0, 370.0),
        title_bar: Some(rect(0.0, 0.0, 600.0, 30.0)),
    };
    let clamped = |area| frame.clamp(area);
    assert_eq!(
        clamped(rect(-10.0, 0.0, 900.0, 500.0)),
        rect(0.0, 30.0, 800.0, 370.0),
        "cut to the content area"
    );
    assert_eq!(
        clamped(rect(-5.0, 10.0, 50.0, 50.0)),
        rect(0.0, 30.0, 45.0, 30.0),
        "the part in the content area"
    );
    assert_eq!(
        clamped(rect(10.0, 5.0, 100.0, 20.0)),
        rect(10.0, 5.0, 100.0, 20.0),
        "in the title-bar area"
    );
    assert_eq!(
        clamped(rect(550.0, -5.0, 100.0, 20.0)),
        rect(550.0, 0.0, 50.0, 15.0),
        "the part in the title-bar area"
    );
    assert!(
        !super::has_area(clamped(rect(700.0, 5.0, 50.0, 20.0))),
        "over the host's title-bar controls"
    );
    assert!(!super::has_area(clamped(rect(900.0, 100.0, 50.0, 20.0))));
    assert!(
        !super::has_area(clamped(rect(f32::NAN, 0.0, 100.0, 100.0))),
        "NaN never becomes a valid area"
    );
    assert!(!super::has_area(clamped(rect(
        0.0,
        0.0,
        f32::INFINITY,
        100.0
    ))));
    assert!(!super::has_area(clamped(rect(10.0, 40.0, -50.0, 100.0))));
}

#[test]
fn the_items_areas_are_cut_to_the_frame() {
    let frame = Frame {
        content: rect(0.0, 30.0, 800.0, 370.0),
        title_bar: Some(rect(0.0, 0.0, 600.0, 30.0)),
    };
    let viewed = ShellViewed {
        items: vec![
            Item::Charts {
                area: rect(0.0, 0.0, 800.0, 400.0),
                chart: None,
                legend: None,
                header_width: None,
                by_chart: vec![ChartHeader {
                    chart: ChartId(4),
                    legend: Some(Point::new(16.0, 40.0)),
                    header_width: None,
                }],
            },
            Item::Panel {
                node: 1,
                area: rect(700.0, 0.0, 200.0, 400.0),
                step: 1,
            },
        ],
        text_area: None,
    };
    let items = Arranged::new(viewed, 1, frame);
    assert_eq!(items.charts(), Some((rect(0.0, 30.0, 800.0, 370.0), None)));
    let by_entry = (Some(Point::new(16.0, 40.0)), None);
    assert_eq!(items.legend(ChartId(4)), by_entry);
    assert_eq!(items.legend(ChartId(5)), (None, None));
    let panels = items.panels(&[NodeId::from_index(1)]);
    assert_eq!(panels[0].area, rect(700.0, 30.0, 100.0, 370.0));
}

mod calls;
mod chart_places;
mod dividers;
mod dock;
mod hidden;
mod hidden_charts;
mod hovered;
mod inspect;
mod palette;
mod plain;
mod removed;
mod swap;
mod view_data;
