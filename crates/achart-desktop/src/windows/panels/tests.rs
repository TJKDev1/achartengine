#![expect(clippy::float_cmp, reason = "the values compared are exact in f32")]

use achart_abi::panel::Cursor;
use achart_abi::{Settings, SettingsCodec};
use achart_chart::ChartView;
use achart_chart::testing::{key, pointer, touch, wheel};
use achart_core::{NodeId, Owner, Timestamp, Walked, WindowId};
use achart_draw::input::{
    Button, Input, Key, KeyState, Modifiers, NamedKey, PointerAction, TextEvent, TouchPhase,
};
use achart_draw::text::{Measure, Metrics, Run};

use crate::host::Estimate;
use achart_draw::theme::{ColorToken, LengthToken, Mode, Theme};
use achart_draw::{Command, Paint, Point, Rect};
use achart_host::{StopReason, read_manifest};
use achart_view::{Chart, ChartRange, PaneLayout};
use winit::dpi::LogicalSize;

use super::{
    Captor, NoticeButton, PanelState, PlacedPanel, Placement, Routed, has_area, notice, on_step,
    panel_list, pointer_target,
};
use crate::host::tests::{form_settings, host, no_settings, wasm};
use crate::tests::empty_folder;
use crate::{Host, NewChart, WindowError, WindowKey, Windows};

pub(super) const SIZE: LogicalSize<u32> = LogicalSize::new(496, 148);

/// Where the tests put a panel: right of a chart 190 pixels wide.
pub(super) const AREA: Rect = Rect {
    x: 200.0,
    y: 10.0,
    width: 260.0,
    height: 120.0,
};

pub(super) fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn placed(node: usize, area: Rect) -> PlacedPanel {
    PlacedPanel {
        node: NodeId::from_index(node),
        area,
        step: 1,
    }
}

#[test]
fn the_pointer_goes_to_the_capture_then_the_popover_then_the_topmost_panel() {
    let shown = [
        placed(1, rect(0.0, 0.0, 100.0, 100.0)),
        placed(2, rect(50.0, 50.0, 100.0, 100.0)),
    ];
    let at = |x, y| Point::new(x, y);
    let node = NodeId::from_index;
    assert_eq!(
        pointer_target(at(10.0, 10.0), &shown, None, None),
        Some(node(1))
    );
    assert_eq!(
        pointer_target(at(60.0, 60.0), &shown, None, None),
        Some(node(2)),
        "the later panel is on top"
    );
    assert_eq!(
        pointer_target(at(160.0, 10.0), &shown, None, None),
        None,
        "the charts"
    );
    assert_eq!(
        pointer_target(at(100.0, 10.0), &shown, None, None),
        None,
        "a right edge isn't inside"
    );
    assert_eq!(
        pointer_target(at(0.0, 0.0), &shown, None, None),
        Some(node(1)),
        "a corner is"
    );
    let popover = Some((node(1), rect(55.0, 55.0, 20.0, 20.0)));
    assert_eq!(
        pointer_target(at(60.0, 60.0), &shown, popover, None),
        Some(node(1)),
        "the popover is above every panel"
    );
    assert_eq!(
        pointer_target(at(160.0, 10.0), &shown, popover, Some(node(2))),
        Some(node(2)),
        "a captured pointer goes to its panel wherever it is"
    );
}

#[test]
fn a_panel_with_no_area_isnt_shown() {
    assert!(has_area(rect(0.0, 0.0, 1.0, 1.0)));
    assert!(!has_area(rect(0.0, 0.0, 0.0, 1.0)));
    assert!(!has_area(rect(0.0, 0.0, 1.0, -1.0)));
    assert!(!has_area(rect(0.0, 0.0, 1.0, 0.0)), "no height");
    assert!(!has_area(rect(f32::NAN, 0.0, 1.0, 1.0)));
    assert!(!has_area(rect(0.0, 0.0, f32::INFINITY, 1.0)));
}

#[test]
fn forgetting_a_panel_takes_its_focus_pointer_capture_and_notice() {
    let (one, two) = (NodeId::from_index(1), NodeId::from_index(2));
    let theme = Theme::new(Mode::Dark);
    let mut state = PanelState {
        focus: Some(one),
        pointer: Some(two),
        captured: Some(Captor::Panel(one)),
        cursor: Cursor::Hand,
        ..PanelState::default()
    };
    state
        .notices
        .insert(one, notice(CRASHED, 400.0, &theme, &Estimate, None).1);
    state.keep(&[one]);
    assert_eq!(state.cursor, Cursor::Arrow, "the pointer's panel went");
    assert_eq!(state.pointer, None);
    state.pointer = Some(two);
    state.keep(&[two]);
    assert_eq!(
        (state.focus, state.pointer, state.captured),
        (None, Some(two), None)
    );
    assert!(state.notices.is_empty());
}

/// Measures each character as 10 pixels wide, with a line 20 high.
struct Tens;

impl Measure for Tens {
    #[expect(clippy::cast_precision_loss, reason = "short test strings")]
    fn measure(&self, run: &Run<'_>) -> Metrics {
        Metrics {
            advance: 10.0 * run.content.len() as f32,
            ascent: 15.0,
            descent: 5.0,
            boundaries: Vec::new(),
        }
    }
}

/// A failed panel's plugin and why it stopped.
const CRASHED: (&str, StopReason) = ("a.b", StopReason::Crashed);

/// The texts in `commands`, with their origins.
fn texts_at(commands: &[Command]) -> Vec<(&str, Point)> {
    commands
        .iter()
        .filter_map(|command| match command {
            Command::Text {
                content, origin, ..
            } => Some((content.as_str(), *origin)),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .collect()
}

#[test]
fn a_notice_too_wide_for_its_panel_has_the_reason_on_a_line_of_its_own() {
    let theme = Theme::new(Mode::Dark);
    let gap = theme.length(LengthToken::MediumSpace);
    let slow = ("a.b", StopReason::OutOfMemory);
    // "a.b ran out of memory" is 21 characters of 10 pixels.
    let fits = 210.0 + 2.0 * gap;
    let (commands, one_line) = notice(slow, fits, &theme, &Tens, None);
    let first = Point::new(gap, gap + 15.0);
    assert_eq!(texts_at(&commands)[0], ("a.b ran out of memory", first));

    let (commands, two_lines) = notice(slow, fits - 1.0, &theme, &Tens, None);
    let second = Point::new(gap, gap + 20.0 + 15.0);
    assert_eq!(
        texts_at(&commands)[..2],
        [("a.b", first), ("ran out of memory", second)]
    );
    let below = |rect: Rect| Rect {
        y: rect.y + 20.0,
        ..rect
    };
    assert_eq!(two_lines.restart, below(one_line.restart));
    assert_eq!(two_lines.close, below(one_line.close));
}

#[test]
fn a_notice_says_why_the_plugin_stopped_over_its_restart_and_close_buttons() {
    let theme = Theme::new(Mode::Dark);
    let gap = theme.length(LengthToken::MediumSpace);
    let padding = theme.length(LengthToken::SmallSpace);
    let (commands, buttons) = notice(CRASHED, 400.0, &theme, &Tens, None);
    let texts = texts_at(&commands);
    assert_eq!(
        texts,
        [
            ("a.b crashed", Point::new(gap, gap + 15.0)),
            (
                "Restart",
                Point::new(gap + padding, 2.0 * gap + 20.0 + padding + 15.0)
            ),
            (
                "Close",
                Point::new(
                    gap + 70.0 + 3.0 * padding + gap,
                    2.0 * gap + 20.0 + padding + 15.0
                )
            ),
        ]
    );
    let top = 2.0 * gap + 20.0;
    assert_eq!(
        buttons.restart,
        rect(gap, top, 70.0 + 2.0 * padding, 20.0 + 2.0 * padding)
    );
    assert_eq!(
        buttons.close,
        rect(
            gap + 70.0 + 2.0 * padding + gap,
            top,
            50.0 + 2.0 * padding,
            20.0 + 2.0 * padding
        )
    );
}

#[test]
fn a_notice_button_is_pressed_inside_it_and_text_is_estimated_without_a_measurer() {
    let theme = Theme::new(Mode::Dark);
    let (_, buttons) = notice(CRASHED, 400.0, &theme, &Tens, None);
    let inside = |rect: Rect| Point::new(rect.x + 1.0, rect.y + 1.0);
    assert_eq!(
        buttons.hit(inside(buttons.restart)),
        Some(NoticeButton::Restart)
    );
    assert_eq!(
        buttons.hit(inside(buttons.close)),
        Some(NoticeButton::Close)
    );
    assert_eq!(buttons.hit(Point::new(0.0, 0.0)), None);
    let estimate = Estimate.measure(&Run {
        content: "abé",
        ..super::run("", 10.0)
    });
    assert_eq!(
        (estimate.advance, estimate.ascent, estimate.descent),
        (18.0, 8.0, 2.0)
    );
    let boundaries: Vec<(usize, f32)> = estimate
        .boundaries
        .iter()
        .map(|boundary| (boundary.offset, boundary.x))
        .collect();
    assert_eq!(
        boundaries,
        [(0, 0.0), (1, 6.0), (2, 12.0), (4, 18.0)],
        "one after each character, at its byte offset"
    );
}

#[test]
fn a_panel_draws_its_surface_its_list_and_an_error_mark_inside_its_clip() {
    let theme = Theme::new(Mode::Dark);
    let drawn = Command::FillRects {
        color: ColorToken::Text.into(),
        rects: vec![rect(1.0, 1.0, 2.0, 2.0)],
    };
    let list = panel_list(AREA, std::slice::from_ref(&drawn), false, &theme);
    assert_eq!(list.len(), 2);
    assert_eq!(
        list[0],
        Command::FillRects {
            color: Paint::Surface(0),
            rects: vec![rect(0.0, 0.0, AREA.width, AREA.height)],
        },
        "the surface first"
    );
    assert_eq!(list[1], drawn);
    let marked = panel_list(AREA, std::slice::from_ref(&drawn), true, &theme);
    let side = theme.length(LengthToken::SmallSpace);
    assert_eq!(
        marked.last(),
        Some(&Command::FillRects {
            color: ColorToken::Danger.into(),
            rects: vec![rect(AREA.width - 2.0 * side, side, side, side)],
        }),
        "the mark in the top right corner"
    );
    let raised = PlacedPanel {
        step: 2,
        ..placed(1, AREA)
    };
    let Command::Clip {
        offset,
        rect: clip,
        commands,
    } = on_step(raised, list, &theme)
    else {
        panic!("a clip");
    };
    assert_eq!(offset, Point::new(AREA.x, AREA.y));
    assert_eq!(clip, rect(0.0, 0.0, AREA.width, AREA.height));
    let Some(Command::FillRects { color, .. }) = commands.first() else {
        panic!("the surface");
    };
    assert_eq!(
        *color,
        Paint::Color(theme.color(ColorToken::Surface2)),
        "drawn on its step"
    );
}

/// A host with the click, form and watchlist panels loaded, and the windows of an app on it.
pub(super) struct App {
    pub(super) host: Host,
    pub(super) windows: Windows,
    theme: Theme,
}

impl App {
    pub(super) fn new(test: &str) -> Self {
        let mut host = host(&empty_folder(test));
        for package in [
            "achart-test-plugin-panel",
            "achart-test-plugin-form",
            "achart-test-plugin-watchlist",
        ] {
            let wasm = wasm(package);
            let manifest = read_manifest(&wasm).unwrap();
            host.load_plugin(&wasm, &manifest.permissions).unwrap();
        }
        let windows = Windows::new(host.bus());
        Self {
            host,
            windows,
            theme: Theme::new(Mode::Dark),
        }
    }

    /// Opens a window of one chart.
    pub(super) fn chart_window(&mut self) -> WindowKey {
        let new = NewChart {
            view: ChartView::new(),
            chart: Chart {
                range: ChartRange::All,
                panes: PaneLayout::default(),
                link: None,
            },
            symbol: String::new(),
            timeframe: String::new(),
        };
        self.windows.open(&mut self.host, new).unwrap().0
    }

    /// Opens a panel of `plugin` in the window `key`, beside its chart, at [`AREA`].
    pub(super) fn panel(&mut self, key: WindowKey, plugin: &str) -> NodeId {
        let node = self
            .windows
            .open_panel(&mut self.host, key, plugin, panel_settings(plugin))
            .unwrap();
        let placement = Placement {
            charts: Some(rect(0.0, 0.0, 190.0, 148.0)),
            panels: vec![placed(node.index(), AREA)],
        };
        self.windows.place(&mut self.host, key, placement).unwrap();
        node
    }

    fn failing_panel(&mut self, key: WindowKey) -> NodeId {
        let settings = Settings::new().with("fail", "trap").encode().unwrap();
        let node = self
            .windows
            .open_panel(&mut self.host, key, "test.panel", settings)
            .unwrap();
        let placement = Placement {
            charts: None,
            panels: vec![placed(node.index(), AREA)],
        };
        self.windows.place(&mut self.host, key, placement).unwrap();
        node
    }

    pub(super) fn draw(&mut self, key: WindowKey) -> Vec<Command> {
        self.windows
            .draw_panels(&mut self.host, key, SIZE, &self.theme)
    }

    pub(super) fn input(&mut self, key: WindowKey, input: &Input) -> Routed {
        self.windows
            .input(&mut self.host, key, input, SIZE)
            .unwrap()
    }

    fn walked(&mut self, walked: Walked) {
        let Walked::Step { app_edits, .. } = walked else {
            panic!("nothing to walk");
        };
        let others = self
            .windows
            .walked(&self.host, &app_edits, |_, _, _| ChartView::new());
        assert!(others.is_empty());
    }

    pub(super) fn undo(&mut self) {
        let walked = self.host.undo().unwrap();
        self.walked(walked);
    }

    fn redo(&mut self) {
        let walked = self.host.redo().unwrap();
        self.walked(walked);
    }

    fn panels(&self, key: WindowKey) -> Vec<NodeId> {
        self.windows
            .window(key)
            .map(|window| window.panels().to_vec())
            .unwrap_or_default()
    }

    /// How many Inputs the panel `node` answered since the last call.
    pub(super) fn inputs(&self, node: NodeId) -> u64 {
        let usage = self.host.meter(node).unwrap().take_panel();
        usage.map_or(0, |usage| usage.inputs.count)
    }

    /// A point inside the click panel's button, in the window's pixels.
    fn on_button(&self) -> (f32, f32) {
        let gap = self.theme.length(LengthToken::MediumSpace);
        (AREA.x + gap + 2.0, AREA.y + gap + 2.0)
    }
}

pub(super) fn press(x: f32, y: f32) -> Input {
    pointer(PointerAction::Pressed(Button::Primary), x, y)
}

pub(super) fn release(x: f32, y: f32) -> Input {
    pointer(PointerAction::Released(Button::Primary), x, y)
}

pub(super) fn moved(x: f32, y: f32) -> Input {
    pointer(PointerAction::Moved, x, y)
}

fn character(text: &str) -> Input {
    key(Key::Character(text.into()), KeyState::Pressed)
}

/// The text each command of `commands` draws, inside clips too.
pub(super) fn texts(commands: &[Command]) -> Vec<String> {
    commands
        .iter()
        .flat_map(|command| match command {
            Command::Text { content, .. } => vec![content.clone()],
            Command::Clip { commands, .. } => texts(commands),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. } => Vec::new(),
        })
        .collect()
}

#[test]
fn closing_a_panel_and_undoing_it_puts_it_back_in_its_window() {
    let mut app = App::new("panels-close-undo");
    let key = app.chart_window();
    let other = app.chart_window();
    let node = app.panel(key, "test.panel");
    let window = WindowId(key.0);
    assert_eq!(app.host.graph().owner(node), Some(Owner::Window(window)));
    assert_eq!(app.panels(key), [node]);
    assert_eq!(app.panels(other), []);
    assert_eq!(
        app.windows.close_panel(&mut app.host, key, node),
        Ok(None),
        "the window keeps its chart"
    );
    assert!(
        app.host.graph().description(node).is_none(),
        "the node is gone"
    );
    assert_eq!(app.panels(key), []);
    app.undo();
    assert_eq!(
        app.host.graph().owner(node),
        Some(Owner::Window(window)),
        "the owner it had"
    );
    assert_eq!(
        app.panels(key),
        [node],
        "back in the window it was closed from"
    );
    assert_eq!(app.panels(other), []);
    assert_eq!(app.host.panel_title(node), Some(""), "a panel again");
    app.redo();
    assert_eq!(app.panels(key), []);
    assert_eq!(
        app.windows.close_panel(&mut app.host, other, node),
        Err(WindowError::NoSuchPanel(node))
    );
}

#[test]
fn a_save_after_undoing_a_panels_close_reopens_it_in_its_window() {
    let mut app = App::new("panels-close-undo-save");
    let key = app.chart_window();
    let other = app.chart_window();
    let node = app.panel(key, "test.panel");
    assert_eq!(app.windows.close_panel(&mut app.host, key, node), Ok(None));
    app.undo();
    let folder = empty_folder("panels-close-undo-saved");
    app.host
        .save_workspace(&folder, &app.windows.saved())
        .unwrap();

    let mut reopened = App::new("panels-close-undo-reopen");
    let opened = reopened.host.open_workspace(&folder).unwrap();
    let panels: Vec<_> = opened
        .windows
        .iter()
        .map(|window| (window.key, window.panels.clone()))
        .collect();
    assert_eq!(
        panels,
        [(key.0, vec![node]), (other.0, vec![])],
        "the panel is back in the window that owns it"
    );
    assert_eq!(
        reopened.host.graph().owner(node),
        Some(Owner::Window(WindowId(key.0)))
    );
}

#[test]
fn a_window_of_a_panel_alone_opens_and_closes_with_it() {
    let mut app = App::new("panels-window-alone");
    let (key, node) = app
        .windows
        .open_panel_window(&mut app.host, "test.panel", no_settings())
        .unwrap();
    assert_eq!(app.panels(key), [node]);
    assert!(app.windows.window(key).unwrap().layout().is_none());
    assert_eq!(
        app.windows.close_panel(&mut app.host, key, node),
        Ok(Some(key))
    );
    assert!(app.windows.window(key).is_none(), "nothing was left in it");
    assert!(!app.host.graph().has_window(WindowId(key.0)));
    app.undo();
    assert_eq!(app.panels(key), [node], "one undo brings both back");
    assert_eq!(
        app.host.graph().owner(node),
        Some(Owner::Window(WindowId(key.0)))
    );
    assert!(matches!(
        app.windows
            .open_panel_window(&mut app.host, "test.nothing", no_settings()),
        Err(crate::DesktopError::UnknownPlugin(_))
    ));
    assert_eq!(app.windows.keys(), [key], "a refused panel opens no window");
}

#[test]
fn closing_a_window_removes_its_panels_in_the_same_group() {
    let mut app = App::new("panels-window-close");
    let key = app.chart_window();
    let node = app.panel(key, "test.panel");
    assert!(app.windows.close(&mut app.host, key));
    assert!(
        app.host.graph().description(node).is_none(),
        "the panel went with it"
    );
    app.undo();
    assert_eq!(app.panels(key), [node], "one undo brings both back");
    assert!(app.windows.window(key).unwrap().layout().is_some());
    assert_eq!(
        app.host.graph().owner(node),
        Some(Owner::Window(WindowId(key.0)))
    );
}

#[test]
fn only_placed_panels_draw_in_their_clips_beside_the_charts() {
    let mut app = App::new("panels-draw");
    let key = app.chart_window();
    let node = app.panel(key, "test.panel");
    let drawn = app.draw(key);
    assert_eq!(drawn.len(), 1, "one panel, no popover");
    let Command::Clip {
        offset, rect: clip, ..
    } = &drawn[0]
    else {
        panic!("a clip");
    };
    assert_eq!(*offset, Point::new(AREA.x, AREA.y));
    assert_eq!(*clip, rect(0.0, 0.0, AREA.width, AREA.height));
    assert_eq!(texts(&drawn), ["Clicks 0"]);
    assert_eq!(app.host.panel_title(node), Some("Clicks"));
    let window = app.windows.window(key).unwrap();
    assert_eq!(
        window.charts_shown(SIZE).unwrap().0.x.max(),
        190.0,
        "the charts' area"
    );
    app.windows
        .place(&mut app.host, key, Placement::default())
        .unwrap();
    assert!(app.draw(key).is_empty(), "a panel not placed is hidden");
    assert_eq!(app.panels(key), [node], "and keeps its node");
    assert_eq!(
        app.windows
            .window(key)
            .unwrap()
            .charts_shown(SIZE)
            .unwrap()
            .0
            .x
            .max(),
        496.0,
        "the charts fill the window"
    );
    let stranger = Placement {
        charts: None,
        panels: vec![placed(77, AREA)],
    };
    app.windows.place(&mut app.host, key, stranger).unwrap();
    assert!(app.draw(key).is_empty(), "a node the window doesn't own");
    assert_eq!(
        app.windows
            .place(&mut app.host, WindowKey(99), Placement::default()),
        Err(WindowError::NoSuchWindow(WindowKey(99)))
    );
}

#[test]
fn a_press_on_a_panel_reaches_it_focuses_it_and_captures_the_pointer() {
    let mut app = App::new("panels-press");
    let key = app.chart_window();
    let node = app.panel(key, "test.panel");
    app.draw(key);
    app.host.step(Timestamp(1)).unwrap();
    let (x, y) = app.on_button();
    let routed = app.input(key, &press(x, y));
    assert_eq!(
        routed,
        Routed {
            redraw: true,
            used: true,
        }
    );
    assert_eq!(app.windows.cursor(key), Cursor::Hand);
    assert_eq!(app.windows.window(key).unwrap().panel_focus(), Some(node));
    // The press, and the focus it gained.
    assert_eq!(app.inputs(node), 2);
    app.host.step(Timestamp(2)).unwrap();
    assert_eq!(
        crate::host::tests::f64s(&app.host, node, "clicks"),
        [1.0],
        "the press woke the node"
    );
    app.input(key, &moved(50.0, 50.0));
    assert_eq!(
        app.inputs(node),
        1,
        "the captured pointer stays with the panel"
    );
    app.input(key, &release(50.0, 50.0));
    assert_eq!(app.inputs(node), 1, "the release ends the capture");
    app.input(key, &moved(60.0, 50.0));
    assert_eq!(
        app.inputs(node),
        1,
        "the panel the pointer left hears of it"
    );
    assert_eq!(app.windows.cursor(key), Cursor::Arrow);
    app.input(key, &moved(70.0, 50.0));
    assert_eq!(app.inputs(node), 0, "the charts have the pointer");
    app.input(key, &moved(x, y));
    assert_eq!(app.inputs(node), 1, "back over the panel");
    let routed = app.input(key, &press(50.0, 50.0));
    assert!(routed.redraw, "the focus moved");
    assert_eq!(app.windows.window(key).unwrap().panel_focus(), None);
    // The pointer left, and the focus went.
    assert_eq!(app.inputs(node), 2);
}

#[test]
fn keys_go_to_the_focused_panel_and_its_popover_shows_only_while_it_has_focus() {
    let mut app = App::new("panels-keys");
    let key = app.chart_window();
    let node = app.panel(key, "test.panel");
    app.draw(key);
    let routed = app.input(key, &character("m"));
    assert!(!routed.used, "the chart has the keys");
    assert_eq!(app.inputs(node), 0);
    let (x, y) = app.on_button();
    app.input(key, &press(x, y));
    app.input(key, &release(x, y));
    let routed = app.input(key, &character("m"));
    assert_eq!(
        routed,
        Routed {
            redraw: true,
            used: true,
        },
        "the menu opens"
    );
    assert_eq!(
        app.windows.cursor(key),
        Cursor::Hand,
        "a key leaves the cursor the pointer asked for"
    );
    let unused = app.input(key, &character("x"));
    assert_eq!(
        unused,
        Routed::default(),
        "a key the panel doesn't use goes on to the keymap, not the chart"
    );
    assert_eq!(app.draw(key).len(), 2, "the panel and its popover");
}

#[test]
fn a_letter_typed_in_the_watchlists_field_goes_to_the_panel_and_not_the_keymap() {
    let mut app = App::new("panels-watchlist-keys");
    let key = app.chart_window();
    let node = app.panel(key, "test.watchlist");
    app.draw(key);
    // The field is the watchlist's first row, from 2 to 22 pixels down its area; its table
    // starts at 30.
    let (field_x, field_y) = (AREA.x + 50.0, AREA.y + 12.0);
    let (table_x, table_y) = (AREA.x + 50.0, AREA.y + 40.0);
    app.input(key, &press(table_x, table_y));
    app.input(key, &release(table_x, table_y));
    assert_eq!(app.windows.window(key).unwrap().panel_focus(), Some(node));
    assert_eq!(
        app.input(key, &character("k")),
        Routed::default(),
        "the table doesn't type, so the keymap gets the letter"
    );
    app.input(key, &press(field_x, field_y));
    app.input(key, &release(field_x, field_y));
    app.inputs(node);
    let typed = app.input(key, &character("k"));
    assert!(typed.used, "the field keeps the letter: {typed:?}");
    assert_eq!(app.inputs(node), 1, "the panel got it");
    let escape = app.input(key, &key_named(NamedKey::Escape));
    assert!(!escape.used, "a key that doesn't type goes on");
}

#[test]
fn a_popover_shows_above_the_panels_only_while_its_panel_has_focus() {
    let mut app = App::new("panels-popover");
    let key = app.chart_window();
    let node = app.panel(key, "test.panel");
    app.windows
        .focus_panel(&mut app.host, key, Some(node))
        .unwrap();
    app.draw(key);
    app.input(key, &character("m"));
    let drawn = app.draw(key);
    assert_eq!(drawn.len(), 2, "the panel and its popover");
    let Command::Clip {
        offset,
        rect: clip,
        commands,
    } = &drawn[1]
    else {
        panic!("the popover's clip");
    };
    assert_eq!(*offset, Point::new(AREA.x, AREA.y));
    assert_eq!(
        *clip,
        rect(-AREA.x, -AREA.y, 496.0, 148.0),
        "clipped to the window"
    );
    let Some(Command::FillRects { color, rects }) = commands.first() else {
        panic!("the popover's fill");
    };
    assert_eq!(*color, Paint::Color(app.theme.color(ColorToken::Surface2)));
    let popover = rects[0];
    // A press in the popover goes to the panel, wherever the popover reaches.
    let inside = (AREA.x + popover.x + 1.0, AREA.y + popover.y + 1.0);
    app.inputs(node);
    app.input(key, &press(inside.0, inside.1));
    assert_eq!(app.windows.window(key).unwrap().panel_focus(), Some(node));
    assert_eq!(app.inputs(node), 1);
    app.input(key, &release(inside.0, inside.1));
    app.input(key, &press(50.0, 50.0));
    assert_eq!(app.windows.window(key).unwrap().panel_focus(), None);
    assert_eq!(app.draw(key).len(), 1, "no popover without focus");
    assert_eq!(
        app.windows.focus_panel(&mut app.host, key, Some(node)),
        Ok(true)
    );
    assert_eq!(app.draw(key).len(), 2, "focus brings the popover back");
    assert_eq!(
        app.windows.focus_panel(&mut app.host, key, Some(node)),
        Ok(false),
        "it has focus already"
    );
    assert_eq!(
        app.windows
            .focus_panel(&mut app.host, key, Some(NodeId::from_index(77))),
        Err(WindowError::NoSuchPanel(NodeId::from_index(77)))
    );
}

#[test]
fn text_goes_to_the_focused_panel_and_its_caret_places_the_input_method() {
    let mut app = App::new("panels-text");
    let key = app.chart_window();
    let node = app.panel(key, "test.panel");
    assert_eq!(
        app.windows
            .text(&mut app.host, key, TextEvent::Commit("!".into())),
        Routed::default(),
        "no panel has focus"
    );
    app.windows
        .focus_panel(&mut app.host, key, Some(node))
        .unwrap();
    app.draw(key);
    let area = app.windows.text_area(&app.host, key).unwrap();
    let viewed = app.host.panel_viewed(node).unwrap().text_area.unwrap();
    assert_eq!(
        area.caret.x,
        viewed.caret.x + AREA.x,
        "in the window's pixels"
    );
    assert_eq!(area.caret.y, viewed.caret.y + AREA.y);
    assert_eq!(area.field.x, viewed.field.x + AREA.x);
    let routed = app
        .windows
        .text(&mut app.host, key, TextEvent::Commit("!".into()));
    assert_eq!(
        routed,
        Routed {
            redraw: true,
            used: true,
        }
    );
    assert_eq!(texts(&app.draw(key)), ["Clicks! 0"]);
    app.windows.focus_panel(&mut app.host, key, None).unwrap();
    app.draw(key);
    assert_eq!(
        app.windows.text_area(&app.host, key),
        None,
        "no field has focus"
    );
}

#[test]
fn a_focused_text_field_keeps_the_letters_a_command_is_bound_to() {
    let mut app = App::new("panels-form");
    let key = app.chart_window();
    let node = app.panel(key, "test.form");
    app.windows
        .focus_panel(&mut app.host, key, Some(node))
        .unwrap();
    app.draw(key);
    let tab = key_named(NamedKey::Tab);
    assert!(app.input(key, &tab).used, "Tab moves to the name field");
    app.draw(key);
    assert!(app.windows.text_area(&app.host, key).is_some());
    // Plain typing: the key, then its text, which the event loop sends as committed text.
    let typed = app.input(key, &character("s"));
    assert!(typed.used, "the field keeps the letter");
    let routed = app
        .windows
        .text(&mut app.host, key, TextEvent::Commit("s".into()));
    assert!(routed.used && routed.redraw);
    let drawn = texts(&app.draw(key));
    assert!(drawn.contains(&"s".to_owned()), "{drawn:?}");
}

pub(super) fn key_named(named: NamedKey) -> Input {
    key(Key::Named(named), KeyState::Pressed)
}

#[test]
fn cycle_focus_wraps_between_panels_without_a_chart() {
    let mut app = App::new("cycle-focus-panel-only");
    let (key, first) = app
        .windows
        .open_panel_window(&mut app.host, "test.panel", no_settings())
        .unwrap();
    let second = app.panel(key, "test.panel");
    let placement = Placement {
        charts: None,
        panels: vec![placed(first.index(), AREA), placed(second.index(), AREA)],
    };
    app.windows.place(&mut app.host, key, placement).unwrap();
    for node in [first, second, first] {
        assert!(app.input(key, &key_named(NamedKey::F6)).redraw);
        assert_eq!(app.windows.window(key).unwrap().panel_focus(), Some(node));
    }
}

#[test]
fn cycle_focus_visits_each_shown_panel_once_in_placement_order() {
    let mut app = App::new("cycle-focus");
    let window = app.chart_window();
    let forward = key_named(NamedKey::F6);
    assert_eq!(
        app.input(window, &forward),
        Routed {
            used: true,
            redraw: false
        }
    );
    let last = app.panel(window, "test.panel");
    let hidden = app.panel(window, "test.panel");
    let first = app.panel(window, "test.panel");
    let placement = Placement {
        charts: None,
        panels: vec![
            placed(77, AREA),
            placed(first.index(), AREA),
            placed(hidden.index(), rect(0.0, 0.0, 0.0, 10.0)),
            placed(last.index(), AREA),
            placed(first.index(), AREA),
        ],
    };
    app.windows.place(&mut app.host, window, placement).unwrap();
    let mut backward = forward.clone();
    if let Input::Key(event) = &mut backward {
        event.modifiers = Modifiers::SHIFT;
    }
    for (input, a, b) in [(&forward, first, last), (&backward, last, first)] {
        for target in [Some(a), Some(b), None] {
            let routed = app.input(window, input);
            assert!(routed.used && routed.redraw);
            assert_eq!(app.windows.window(window).unwrap().panel_focus(), target);
        }
        assert_eq!(app.inputs(first), 2, "focus gained and lost");
        assert_eq!(app.inputs(last), 2);
        assert_eq!(app.inputs(hidden), 0);
    }
}

#[test]
fn a_failed_panel_shows_a_notice_whose_buttons_restart_and_close_it() {
    let mut app = App::new("panels-failed");
    let key = app.chart_window();
    let node = app.failing_panel(key);
    let drawn = app.draw(key);
    assert_eq!(texts(&drawn), ["test.panel crashed", "Restart", "Close"]);
    assert!(app.host.panel_failed(node));
    let buttons = app.windows.window(key).unwrap().panel_state.notices[&node];
    let at = |rect: Rect| (AREA.x + rect.x + 1.0, AREA.y + rect.y + 1.0);
    let (x, y) = at(buttons.restart);
    app.windows
        .focus_panel(&mut app.host, key, Some(node))
        .unwrap();
    app.input(key, &key_named(NamedKey::Tab));
    notice_ring(&mut app, key, Some(buttons.close));
    app.input(key, &moved(x, y));
    assert_eq!(app.windows.cursor(key), Cursor::Hand, "over a button");
    app.input(key, &moved(AREA.x + 1.0, AREA.y + AREA.height - 1.0));
    assert_eq!(app.windows.cursor(key), Cursor::Arrow, "off the buttons");
    let routed = app.input(key, &press(x, y));
    assert!(routed.redraw);
    assert!(!app.host.panel_failed(node), "restarted");
    app.input(key, &release(x, y));
    app.draw(key);
    assert!(app.host.panel_failed(node), "the new instance traps too");
    notice_ring(&mut app, key, Some(buttons.restart));
    app.input(key, &key_named(NamedKey::Enter));
    assert_eq!(app.panels(key), [node], "Enter retries the clicked button");
    assert!(!app.host.panel_failed(node));
    app.draw(key);
    let (x, y) = at(buttons.close);
    app.input(key, &moved(x, y));
    assert!(
        app.host.graph().description(node).is_some(),
        "a move closes nothing"
    );
    app.input(key, &press(x, y));
    assert_eq!(app.panels(key), [], "closed");
    assert!(app.host.graph().description(node).is_none());
    let effects = app.windows.take_shell_effects();
    assert!(
        matches!(effects.as_slice(), [crate::ShellEffect::PanelClosed { node: closed, .. }] if *closed == node),
        "{effects:?}"
    );
}

fn notice_ring(app: &mut App, key: WindowKey, button: Option<Rect>) {
    let drawn = app.draw(key);
    let [Command::Clip { commands, .. }] = drawn.as_slice() else {
        panic!("one panel");
    };
    let rings: Vec<_> = commands
        .iter()
        .filter(|command| matches!(command, Command::StrokeRects { .. }))
        .collect();
    let Some(button) = button else {
        assert!(rings.is_empty());
        return;
    };
    let [Command::StrokeRects { stroke, rects }] = rings.as_slice() else {
        panic!("one focus ring: {rings:?}");
    };
    let width = app.theme.length(LengthToken::FocusWidth);
    assert_eq!(
        stroke.color,
        Paint::Color(app.theme.color(ColorToken::Focus))
    );
    assert_eq!(stroke.width, achart_draw::Length::Pixels(width));
    assert_eq!(
        rects,
        &[rect(
            button.x - width,
            button.y - width,
            button.width + 2.0 * width,
            button.height + 2.0 * width
        )]
    );
}

#[test]
fn the_notice_draws_the_button_that_has_the_keyboard() {
    let mut app = App::new("notice-focus");
    let mut layer = achart_draw::theme::Layer::new("ring");
    layer.set(
        LengthToken::FocusWidth,
        achart_draw::theme::Value::parse("3").unwrap(),
    );
    app.theme = app.theme.with(layer);
    let key = app.chart_window();
    let node = app.failing_panel(key);
    notice_ring(&mut app, key, None);
    let buttons = app.windows.window(key).unwrap().panel_state.notices[&node];
    app.windows
        .focus_panel(&mut app.host, key, Some(node))
        .unwrap();
    notice_ring(&mut app, key, Some(buttons.restart));
    let tab = key_named(NamedKey::Tab);
    let handled = Routed {
        used: true,
        redraw: true,
    };
    assert_eq!(app.input(key, &tab), handled);
    notice_ring(&mut app, key, Some(buttons.close));
    let x = AREA.x + buttons.close.x - app.theme.length(LengthToken::FocusWidth);
    let y = AREA.y + buttons.close.y + 5.0;
    let ring = app.inspect(key, (x, y)).unwrap();
    assert!(inspected_tokens(&ring).contains(&ColorToken::Focus.into()));
    assert!(inspected_tokens(&ring).contains(&LengthToken::FocusWidth.into()));
    app.windows.set_focused(&mut app.host, key, false);
    notice_ring(&mut app, key, None);
    assert_eq!(
        app.input(key, &key_named(NamedKey::Enter)),
        Routed::default()
    );
    app.windows.set_focused(&mut app.host, key, true);
    notice_ring(&mut app, key, Some(buttons.close));
    let Input::Key(mut back) = tab else {
        panic!("Tab")
    };
    back.modifiers = Modifiers::SHIFT;
    assert_eq!(app.input(key, &Input::Key(back)), handled);
    notice_ring(&mut app, key, Some(buttons.restart));
    app.input(key, &key_named(NamedKey::Tab));
    app.windows.focus_panel(&mut app.host, key, None).unwrap();
    app.windows
        .focus_panel(&mut app.host, key, Some(node))
        .unwrap();
    notice_ring(&mut app, key, Some(buttons.restart));
}

#[test]
fn notice_keys_act_on_press_without_waiting_for_a_draw() {
    let mut app = App::new("notice-keys");
    let window = app.chart_window();
    let node = app.failing_panel(window);
    app.draw(window);
    let handled = Routed {
        used: true,
        redraw: true,
    };
    assert_eq!(app.input(window, &key_named(NamedKey::F6)), handled);
    assert_eq!(
        app.windows.window(window).unwrap().panel_focus(),
        Some(node)
    );
    for named in [NamedKey::Enter, NamedKey::Space] {
        assert_eq!(app.input(window, &key_named(named)), handled);
        assert!(!app.host.panel_failed(node));
        assert_eq!(app.panels(window), [node]);
        app.draw(window);
        assert!(app.host.panel_failed(node));
    }
    assert_eq!(app.input(window, &key_named(NamedKey::Tab)), handled);
    for state in [KeyState::Repeated, KeyState::Released] {
        assert_eq!(
            app.input(window, &key(Key::Named(NamedKey::Enter), state)),
            Routed::default()
        );
    }
    for named in [NamedKey::Tab, NamedKey::Enter] {
        let Input::Key(mut chord) = key_named(named) else {
            panic!("key")
        };
        chord.modifiers.control = true;
        assert_eq!(app.input(window, &Input::Key(chord)), Routed::default());
    }
    assert_eq!(app.input(window, &character("x")), Routed::default());
    assert_eq!(app.panels(window), [node]);
    assert_eq!(app.input(window, &key_named(NamedKey::Space)), handled);
    assert!(app.panels(window).is_empty());
    assert!(app.host.graph().description(node).is_none());
}

#[test]
fn the_wheel_and_touches_go_to_the_panel_under_them() {
    let mut app = App::new("panels-wheel");
    let key = app.chart_window();
    let node = app.panel(key, "test.panel");
    app.draw(key);
    // The test helpers put the wheel and a finger at y = 50.
    let over_panel = AREA.x + 10.0;
    assert!(!app.input(key, &wheel(1.0, over_panel)).used);
    assert_eq!(app.inputs(node), 1, "the wheel over the panel");
    app.input(key, &wheel(1.0, 50.0));
    assert_eq!(app.inputs(node), 0, "the wheel over the chart");
    app.input(key, &touch(TouchPhase::Started, 1, over_panel));
    assert_eq!(app.windows.window(key).unwrap().panel_focus(), Some(node));
    // The focus it gained, and the touch.
    assert_eq!(app.inputs(node), 2);
    app.input(key, &touch(TouchPhase::Ended, 1, over_panel));
    app.input(key, &touch(TouchPhase::Started, 2, 50.0));
    assert_eq!(
        app.windows.window(key).unwrap().panel_focus(),
        None,
        "a touch on the chart takes the focus back"
    );
}

#[test]
fn a_drag_on_a_chart_stays_with_the_chart_across_a_panel() {
    let mut app = App::new("panels-chart-drag");
    let key = app.chart_window();
    let node = app.panel(key, "test.panel");
    app.draw(key);
    let over_panel = (AREA.x + 10.0, AREA.y + 40.0);
    app.input(key, &press(50.0, 50.0));
    app.inputs(node);
    app.input(key, &moved(over_panel.0, over_panel.1));
    app.input(key, &release(over_panel.0, over_panel.1));
    assert_eq!(app.inputs(node), 0, "the charts held the pointer");
    app.input(key, &moved(over_panel.0 + 1.0, over_panel.1));
    assert_eq!(app.inputs(node), 1, "after the release the panel gets it");
}

#[test]
fn a_panel_hidden_while_it_holds_the_pointer_lets_it_go() {
    let mut app = App::new("panels-hidden-capture");
    let key = app.chart_window();
    let node = app.panel(key, "test.panel");
    app.draw(key);
    let (x, y) = app.on_button();
    app.input(key, &press(x, y));
    app.inputs(node);
    let charts_only = Placement {
        charts: Some(rect(0.0, 0.0, 190.0, 148.0)),
        panels: Vec::new(),
    };
    app.windows.place(&mut app.host, key, charts_only).unwrap();
    assert_eq!(app.inputs(node), 1, "it lost the focus");
    assert_eq!(app.windows.window(key).unwrap().panel_focus(), None);
    app.input(key, &moved(50.0, 50.0));
    assert!(
        app.windows.window(key).unwrap().hovered.is_some(),
        "the charts have the pointer"
    );
    app.input(key, &release(50.0, 50.0));
    assert_eq!(app.inputs(node), 0, "a hidden panel gets nothing");
}

#[test]
fn points_and_rects_move_between_window_and_panel_pixels() {
    let area = rect(30.0, 40.0, 100.0, 50.0);
    assert_eq!(
        super::local(Point::new(35.0, 47.0), area),
        Point::new(5.0, 7.0)
    );
    assert_eq!(
        super::moved(rect(5.0, 7.0, 3.0, 4.0), area),
        rect(35.0, 47.0, 3.0, 4.0)
    );
    let inside = |x, y| super::contains(area, Point::new(x, y));
    assert!(
        inside(30.0, 40.0) && inside(129.9, 89.9),
        "the top left edges are in"
    );
    assert!(!inside(130.0, 60.0), "the right edge isn't");
    assert!(!inside(60.0, 90.0), "the bottom edge isn't");
    assert!(
        !inside(29.9, 60.0) && !inside(60.0, 39.9),
        "nor what lies before"
    );
}

#[test]
fn the_charts_area_comes_from_the_placement() {
    let mut app = App::new("panels-charts-area");
    let key = app.chart_window();
    let placement = Placement {
        charts: Some(rect(10.0, 20.0, 100.0, 50.0)),
        panels: Vec::new(),
    };
    app.windows
        .place(&mut app.host, key, placement.clone())
        .unwrap();
    let window = app.windows.window(key).unwrap();
    assert_eq!(window.placement(), &placement);
    let area = window.charts_shown(SIZE).unwrap().0;
    assert_eq!((area.x.start, area.x.end), (10.0, 110.0));
    assert_eq!((area.y.start, area.y.end), (20.0, 70.0));
}

#[test]
fn forgetting_one_panel_keeps_what_the_others_hold() {
    let (one, two) = (NodeId::from_index(1), NodeId::from_index(2));
    let state = || PanelState {
        focus: Some(one),
        pointer: Some(two),
        captured: Some(Captor::Panel(two)),
        cursor: Cursor::Hand,
        ..PanelState::default()
    };
    let mut kept = state();
    kept.touches.insert(7, Captor::Panel(two));
    kept.touches.insert(8, Captor::Charts);
    kept.keep(&[two]);
    assert_eq!(kept.focus, None);
    assert_eq!(kept.pointer, Some(two));
    assert_eq!(kept.captured, Some(Captor::Panel(two)));
    assert_eq!(kept.cursor, Cursor::Hand, "the pointer's panel stays");
    assert_eq!(kept.touches.len(), 2);
    let mut kept = state();
    kept.touches.insert(7, Captor::Panel(two));
    kept.touches.insert(8, Captor::Charts);
    kept.keep(&[one]);
    assert_eq!(kept.focus, Some(one));
    assert_eq!(kept.pointer, None);
    assert_eq!(kept.captured, None);
    assert_eq!(
        kept.touches.into_iter().collect::<Vec<_>>(),
        [(8, Captor::Charts)],
        "a finger on the charts stays"
    );
}

#[test]
fn a_panel_with_no_area_or_another_owner_takes_no_pointer() {
    let mut app = App::new("panels-not-shown");
    let key = app.chart_window();
    let node = app.panel(key, "test.panel");
    let hidden = Placement {
        charts: None,
        panels: vec![
            placed(node.index(), rect(AREA.x, AREA.y, 0.0, AREA.height)),
            placed(77, AREA),
        ],
    };
    app.windows.place(&mut app.host, key, hidden).unwrap();
    assert!(app.draw(key).is_empty());
    app.inputs(node);
    app.input(key, &moved(AREA.x + 10.0, AREA.y + 10.0));
    assert_eq!(app.inputs(node), 0);
    assert!(
        app.windows.window(key).unwrap().hovered.is_some(),
        "the chart under them has the pointer"
    );
}

#[test]
fn the_chart_under_a_panel_loses_the_pointer_to_it() {
    let mut app = App::new("panels-chart-left");
    let key = app.chart_window();
    let node = app.panel(key, "test.panel");
    let over_chart = Placement {
        charts: None,
        panels: vec![placed(node.index(), AREA)],
    };
    app.windows.place(&mut app.host, key, over_chart).unwrap();
    app.draw(key);
    app.input(key, &moved(50.0, 50.0));
    assert!(app.windows.window(key).unwrap().hovered.is_some());
    let routed = app.input(key, &moved(AREA.x + 10.0, AREA.y + 10.0));
    assert!(!routed.used, "the panel doesn't use a move off its button");
    assert_eq!(
        app.windows.window(key).unwrap().hovered,
        None,
        "the chart got the leave"
    );
}

#[test]
fn a_panel_hears_where_the_pointer_left_it() {
    let mut app = App::new("panels-left-at");
    let key = app.chart_window();
    let settings = Settings::new().with("probe", true).encode().unwrap();
    let node = app
        .windows
        .open_panel(&mut app.host, key, "test.panel", settings)
        .unwrap();
    let placement = Placement {
        charts: Some(rect(0.0, 0.0, 190.0, 148.0)),
        panels: vec![placed(node.index(), AREA)],
    };
    app.windows.place(&mut app.host, key, placement).unwrap();
    app.draw(key);
    app.input(key, &moved(AREA.x + 10.0, AREA.y + 10.0));
    let routed = app.input(key, &moved(50.0, 60.0));
    assert!(
        routed.redraw,
        "the probe asks for a redraw when the pointer leaves"
    );
    // The probe asks the panel to draw again after its storage calls, so it views again.
    app.windows
        .place(
            &mut app.host,
            key,
            Placement {
                charts: None,
                panels: vec![placed(
                    node.index(),
                    rect(AREA.x, AREA.y, 250.0, AREA.height),
                )],
            },
        )
        .unwrap();
    app.draw(key);
    let title = app.host.panel_title(node).unwrap();
    let local = format!("left at {} {}", 50.0 - AREA.x, 60.0 - AREA.y);
    assert!(title.contains(&local), "{title}");
}

/// Leaves a probe panel for the gap between the chart and the panel, where nothing else asks
/// for a redraw, so only the panel's answer to the leave can.
fn leave_for_the_gap(probe: bool) -> bool {
    let mut app = App::new(if probe {
        "panels-leave-probe"
    } else {
        "panels-leave-plain"
    });
    let key = app.chart_window();
    let settings = Settings::new().with("probe", probe).encode().unwrap();
    let node = app
        .windows
        .open_panel(&mut app.host, key, "test.panel", settings)
        .unwrap();
    let placement = Placement {
        charts: Some(rect(0.0, 0.0, 190.0, 148.0)),
        panels: vec![placed(node.index(), AREA)],
    };
    app.windows.place(&mut app.host, key, placement).unwrap();
    app.draw(key);
    app.input(key, &moved(AREA.x + 10.0, AREA.y + 10.0));
    app.input(key, &moved(195.0, 60.0)).redraw
}

#[test]
fn a_panel_that_redraws_on_leave_gets_its_redraw() {
    assert!(
        !leave_for_the_gap(false),
        "a plain panel's leave asks for nothing"
    );
    assert!(
        leave_for_the_gap(true),
        "the probe asks for a redraw when the pointer leaves"
    );
}

#[test]
fn a_press_in_a_popover_past_its_panel_goes_to_the_panel() {
    let mut app = App::new("panels-popover-outside");
    let key = app.chart_window();
    let node = app.panel(key, "test.panel");
    let gap = app.theme.length(LengthToken::MediumSpace);
    // Just tall enough for the button, so the menu below it hangs out of the panel.
    let short = rect(AREA.x, AREA.y, AREA.width, 2.0 * gap + 20.0);
    let placement = Placement {
        charts: None,
        panels: vec![placed(node.index(), short)],
    };
    app.windows.place(&mut app.host, key, placement).unwrap();
    app.windows
        .focus_panel(&mut app.host, key, Some(node))
        .unwrap();
    app.draw(key);
    app.input(key, &character("m"));
    app.draw(key);
    let viewed = app.host.panel_viewed(node).unwrap().clone();
    let popover = viewed.popover.unwrap().rect;
    let bottom = popover.y + popover.height - 1.0;
    assert!(bottom > short.height, "the menu reaches past the panel");
    app.inputs(node);
    app.input(key, &press(short.x + popover.x + 1.0, short.y + bottom));
    assert_eq!(app.inputs(node), 1, "the press went to the panel");
    assert_eq!(app.windows.window(key).unwrap().panel_focus(), Some(node));
}

#[test]
fn a_finger_stays_with_what_it_landed_on() {
    let mut app = App::new("panels-touch");
    let key = app.chart_window();
    let node = app.panel(key, "test.panel");
    app.draw(key);
    let over_panel = AREA.x + 10.0;
    let routed = app.input(key, &touch(TouchPhase::Started, 1, over_panel));
    assert!(routed.redraw, "the focus moved");
    app.inputs(node);
    app.input(key, &touch(TouchPhase::Moved, 1, 50.0));
    assert_eq!(
        app.inputs(node),
        1,
        "the finger left the panel and stays with it"
    );
    app.input(key, &touch(TouchPhase::Ended, 1, 50.0));
    assert_eq!(app.inputs(node), 1);
    app.input(key, &touch(TouchPhase::Started, 2, 50.0));
    app.inputs(node);
    app.input(key, &touch(TouchPhase::Moved, 2, over_panel));
    app.input(key, &touch(TouchPhase::Cancelled, 2, over_panel));
    assert_eq!(
        app.inputs(node),
        0,
        "a finger on the chart stays with the chart"
    );
    app.input(key, &touch(TouchPhase::Moved, 2, over_panel));
    assert_eq!(app.inputs(node), 0, "a finger that ended captures nothing");
}

#[test]
fn a_window_that_loses_the_keyboard_tells_its_focused_panel() {
    let mut app = App::new("panels-window-focus");
    let key = app.chart_window();
    let node = app.panel(key, "test.panel");
    app.windows
        .focus_panel(&mut app.host, key, Some(node))
        .unwrap();
    app.draw(key);
    app.input(key, &character("m"));
    assert_eq!(app.draw(key).len(), 2, "the popover");
    assert!(app.windows.text_area(&app.host, key).is_some());
    app.inputs(node);
    assert!(app.windows.set_focused(&mut app.host, key, false));
    assert!(
        !app.windows.set_focused(&mut app.host, key, false),
        "no change"
    );
    assert_eq!(app.inputs(node), 1, "the focus went");
    assert_eq!(
        app.windows.window(key).unwrap().panel_focus(),
        Some(node),
        "kept"
    );
    assert_eq!(app.draw(key).len(), 1, "no popover");
    assert_eq!(
        app.windows.text_area(&app.host, key),
        None,
        "the input method is off"
    );
    assert!(app.windows.set_focused(&mut app.host, key, true));
    assert_eq!(app.inputs(node), 1, "the focus came back");
    assert_eq!(app.draw(key).len(), 2, "with the popover");
    app.windows.focus_panel(&mut app.host, key, None).unwrap();
    app.inputs(node);
    assert!(
        !app.windows.set_focused(&mut app.host, key, false),
        "no panel to tell"
    );
    assert_eq!(app.inputs(node), 0);
    assert!(!app.windows.set_focused(&mut app.host, WindowKey(9), false));
}

#[test]
fn a_panel_list_is_resolved_again_only_when_it_or_the_theme_changes() {
    let mut app = App::new("panels-cache");
    let key = app.chart_window();
    let node = app.panel(key, "test.panel");
    let first = app.draw(key);
    let messages = |app: &App| {
        let usage = app.host.meter(node).unwrap().take_panel();
        usage.map_or([0; 2], |usage| [usage.themes.count, usage.views.count])
    };
    assert_eq!(messages(&app), [1, 1]);
    assert_eq!(app.draw(key), first, "the same list");
    assert_eq!(messages(&app), [0, 0], "no Theme and no View");
    app.theme = Theme::new(Mode::Light);
    let light = app.draw(key);
    assert_eq!(
        messages(&app),
        [0, 0],
        "the modes share their lengths and fonts, so the panel's list stands"
    );
    let surface = |drawn: &[Command]| match drawn.first() {
        Some(Command::Clip { commands, .. }) => commands.first().cloned(),
        _ => None,
    };
    assert_ne!(surface(&light), surface(&first), "the light surface");
    assert_eq!(
        surface(&light),
        Some(Command::FillRects {
            color: Paint::Color(app.theme.color(ColorToken::Surface1)),
            rects: vec![rect(0.0, 0.0, AREA.width, AREA.height)],
        })
    );
}

#[test]
fn a_windows_theme_is_made_again_only_when_its_theme_or_measurer_changes() {
    let mut sent = None;
    let dark = Theme::new(Mode::Dark);
    let version = |sent: &mut Option<_>, theme: &Theme, generation| {
        super::sent_theme(sent, theme, generation).version
    };
    assert_eq!(version(&mut sent, &dark, 0), 0, "the first");
    assert_eq!(version(&mut sent, &dark, 0), 0, "kept");
    assert_eq!(version(&mut sent, &dark, 1), 1, "the measurer moved on");
    assert_eq!(
        version(&mut sent, &Theme::new(Mode::Light), 1),
        2,
        "another mode"
    );
    let layered = Theme::new(Mode::Light).with(achart_draw::theme::Layer::new("mine"));
    assert_eq!(version(&mut sent, &layered, 1), 3, "another layer");
    assert_eq!(version(&mut sent, &layered, 1), 3, "kept");
}

/// The settings `plugin`'s panel opens with: the form's swatch, one port and link group 1 for
/// the watchlist, and none for the click panel.
fn panel_settings(plugin: &str) -> Vec<u8> {
    match plugin {
        "test.form" => form_settings(),
        "test.watchlist" => Settings::new()
            .with("ports", 1_i64)
            .with("group", 1_i64)
            .encode()
            .unwrap(),
        _ => no_settings(),
    }
}

impl App {
    fn inspect(&mut self, key: WindowKey, (x, y): (f32, f32)) -> Option<crate::Inspection> {
        self.windows
            .inspect(&mut self.host, (key, SIZE), Point::new(x, y), &self.theme)
            .unwrap()
    }
}

/// The tokens of what Inspect found, without their layers.
fn inspected_tokens(found: &crate::Inspection) -> Vec<achart_draw::theme::Token> {
    found.tokens.iter().map(|token| token.token).collect()
}

#[test]
fn inspect_finds_a_popover_above_the_panels_only_while_it_shows() {
    let mut app = App::new("inspect-popover");
    let key = app.chart_window();
    let node = app.panel(key, "test.panel");
    app.windows
        .focus_panel(&mut app.host, key, Some(node))
        .unwrap();
    app.draw(key);
    app.input(key, &character("m"));
    let drawn = app.draw(key);
    let Some(Command::Clip { commands, .. }) = drawn.get(1) else {
        panic!("the popover's clip");
    };
    let Some(Command::FillRects { rects, .. }) = commands.first() else {
        panic!("the popover's fill");
    };
    let popover = rects[0];
    let inside = (AREA.x + popover.x + 1.0, AREA.y + popover.y + 1.0);
    let found = app.inspect(key, inside).unwrap();
    let panel = crate::InspectedObject::Panel {
        node,
        plugin: "test.panel".into(),
    };
    assert_eq!(found.object, panel);
    assert_eq!(
        inspected_tokens(&found),
        [ColorToken::Surface2.into()],
        "the popover's fill"
    );
    app.windows.focus_panel(&mut app.host, key, None).unwrap();
    app.draw(key);
    let found = app.inspect(key, inside).unwrap();
    assert_ne!(
        inspected_tokens(&found),
        [ColorToken::Surface2.into()],
        "no popover without focus"
    );
}

#[test]
fn a_narrow_failed_panels_notice_goes_by_the_panels_width() {
    let mut app = App::new("panels-failed-narrow");
    let key = app.chart_window();
    let node = app.failing_panel(key);
    app.draw(key);
    let button = |app: &App| {
        let window = app.windows.window(key).unwrap();
        window.panel_state.notices[&node].restart
    };
    let on_one_line = button(&app);
    let area = Rect {
        width: 90.0,
        ..AREA
    };
    let placement = Placement {
        charts: None,
        panels: vec![placed(node.index(), area)],
    };
    app.windows.place(&mut app.host, key, placement).unwrap();
    let drawn = texts(&app.draw(key));
    assert_eq!(drawn[..2], ["test.panel", "crashed"], "on two lines");
    let restart = button(&app);
    assert!(restart.y > on_one_line.y, "below both");
    // Inspect finds the button where the window drew it, and nothing above it.
    let fill = |app: &mut App, y| {
        let found = app.inspect(key, (area.x + restart.x + 1.0, y)).unwrap();
        inspected_tokens(&found).first().copied()
    };
    let top = area.y + restart.y;
    let accent = Some(ColorToken::Accent.into());
    assert_eq!(fill(&mut app, top + 1.0), accent);
    assert_ne!(fill(&mut app, top - 1.0), accent);
}

#[test]
fn inspect_names_a_failed_panel_by_its_notice() {
    let mut app = App::new("inspect-failed");
    let key = app.chart_window();
    let node = app.failing_panel(key);
    app.draw(key);
    let buttons = app.windows.window(key).unwrap().panel_state.notices[&node];
    let restart = buttons.restart;
    let on_restart = (AREA.x + restart.x + 1.0, AREA.y + restart.y + 1.0);
    let found = app.inspect(key, on_restart).unwrap();
    assert_eq!(
        found.object,
        crate::InspectedObject::Panel {
            node,
            plugin: "test.panel".into(),
        }
    );
    assert_eq!(
        inspected_tokens(&found).first(),
        Some(&ColorToken::Accent.into()),
        "the restart button's fill"
    );
    assert!(found.settings.is_empty(), "the click panel has no schema");
}

#[test]
fn inspect_finds_a_panel_over_the_charts_and_the_charts_beside_it() {
    let mut app = App::new("inspect-panel-over-charts");
    let key = app.chart_window();
    let node = app
        .windows
        .open_panel(&mut app.host, key, "test.panel", no_settings())
        .unwrap();
    let placement = Placement {
        charts: Some(rect(0.0, 0.0, 496.0, 148.0)),
        panels: vec![placed(node.index(), AREA)],
    };
    app.windows.place(&mut app.host, key, placement).unwrap();
    app.draw(key);
    let over_charts = (AREA.x + AREA.width - 2.0, AREA.y + AREA.height - 2.0);
    let found = app.inspect(key, over_charts).unwrap();
    assert_eq!(
        found.object,
        crate::InspectedObject::Panel {
            node,
            plugin: "test.panel".into(),
        },
        "the panel drawn over the charts"
    );
    let found = app.inspect(key, (20.0, 140.0)).unwrap();
    assert!(
        matches!(found.object, crate::InspectedObject::Chart { .. }),
        "beside the panel: {:?}",
        found.object
    );
}

#[test]
fn inspect_finds_the_error_mark_only_on_a_panel_drawn_with_it() {
    let mut app = App::new("inspect-error-mark");
    let key = app.chart_window();
    let node = app.panel(key, "test.panel");
    app.draw(key);
    let side = app.theme.length(LengthToken::SmallSpace);
    let on_mark = (AREA.x + AREA.width - 2.0 * side + 1.0, AREA.y + side + 1.0);
    let found = app.inspect(key, on_mark).unwrap();
    assert_eq!(
        inspected_tokens(&found),
        [ColorToken::Surface1.into()],
        "no mark: the panel's surface"
    );
    let window = app.windows.open.get_mut(&key).unwrap();
    let drawn = window.panel_state.drawn.get_mut(&node).unwrap();
    drawn.key.error = true;
    let found = app.inspect(key, on_mark).unwrap();
    assert_eq!(
        inspected_tokens(&found),
        [ColorToken::Danger.into()],
        "the mark of a View that failed"
    );
}
