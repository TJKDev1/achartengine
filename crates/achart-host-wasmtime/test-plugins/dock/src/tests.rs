#![expect(
    clippy::float_cmp,
    reason = "every length is a sum of small whole numbers and halves, which f32 holds exactly"
)]

use std::cell::RefCell;
use std::rc::Rc;

use achart_host_wasmtime::testing::{
    InvokedBy, Measure, Metrics, Run, ShellActions, ShellCallError, ShellFailure, TestHost,
    TestShell, exact_text, plugin_shell_in,
};
use achart_sdk::ShellPlugin;
use achart_sdk::core::{ChartId, WindowId};
use achart_sdk::draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, PointerAction, PointerEvent,
};
use achart_sdk::draw::text::Boundary;
use achart_sdk::draw::theme::{ColorToken, FontToken, LengthToken, WeightToken};
use achart_sdk::draw::{Command, Font, Length, Paint, Point, Rect, Weight};
use achart_sdk::host::HostError;
use achart_sdk::panel::{Cursor, Event, Handled, ThemeValues};
use achart_sdk::shell::{
    Installed, Item, KeyboardTarget, LayoutPart, PanelPlugin, ShellCall, ShellCallAnswer,
    ShellCommand, ShellInput, ShellRequest, ShellResponse, ShellViewed, WindowChart, WindowPanel,
    WindowView, ZoneLabel,
};

use super::{DOCK_WIDTH, GRIP, MIN_CHARTS, MIN_DOCK, dock};

/// Fuel for each message, far more than any of them takes.
const FUEL: u64 = 1_000_000_000;

/// The window the tests arrange.
const WINDOW: WindowId = WindowId(1);

/// The watchlist's node in the window.
const WATCHLIST_NODE: u64 = 7;

/// The toolbar's height with the base theme: `text.md` 12 and `space.small` 4 on each side.
const BAR_HEIGHT: f32 = 20.0;

/// The content area's top, below a 30-pixel title bar.
const CONTENT_TOP: f32 = 30.0;

/// The Watchlist button: "Watchlist" is 9 characters of 6 pixels, half of `text.md`, plus 4
/// pixels of padding each side.
const BUTTON: Rect = Rect {
    x: 0.0,
    y: CONTENT_TOP,
    width: 62.0,
    height: BAR_HEIGHT,
};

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

/// Carries out the shell's calls by noting each one, and answers Open panel with node 100.
#[derive(Debug, Default)]
struct Noted {
    calls: Vec<String>,
}

impl ShellActions for Noted {
    fn act(&mut self, call: ShellCall<'_>) -> Result<ShellCallAnswer, HostError> {
        self.calls.push(format!("{call:?}"));
        Ok(match call.answer() {
            ShellCallAnswer::Node(_) => ShellCallAnswer::Node(100),
            other @ (ShellCallAnswer::Done
            | ShellCallAnswer::Window(_)
            | ShellCallAnswer::Chart(_)) => other,
        })
    }
}

/// The wasm shell, its native twin, the host the wasm shell logs into and its calls.
struct Shells {
    wasm: TestShell,
    native: ShellPlugin,
    _host: TestHost,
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
        native: ShellPlugin::new(dock).with_measure(HalfEm),
        _host: host,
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

    /// Starts both shells with `state`, and sends them the base theme and `installed`.
    fn start(&mut self, state: Option<Vec<u8>>, installed: Installed) {
        assert_eq!(self.both(&ShellRequest::Start(state)), ShellResponse::Done);
        let theme = ShellRequest::Theme(ThemeValues::default());
        assert_eq!(self.both(&theme), ShellResponse::Done);
        assert_eq!(
            self.both(&ShellRequest::Installed(installed)),
            ShellResponse::Done
        );
    }

    /// Views `window` in both shells, and returns its items.
    fn view(&mut self, window: WindowView) -> Vec<Item> {
        let answer = self.both(&ShellRequest::View(window));
        let ShellResponse::Viewed(ShellViewed { items, text_area }) = answer else {
            panic!("{answer:?}");
        };
        assert_eq!(text_area, None, "the shell has no text field");
        items
    }

    /// Sends both shells a pointer event at `point` in the window.
    fn pointer(&mut self, action: PointerAction, point: Point) -> Handled {
        self.input(Event::Input(Input::Pointer(PointerEvent {
            action,
            point,
            modifiers: Modifiers::NONE,
        })))
    }

    fn input(&mut self, event: Event) -> Handled {
        let input = ShellRequest::Input(ShellInput {
            window: WINDOW,
            event,
            chart: None,
        });
        let answer = self.both(&input);
        let ShellResponse::Handled(handled) = answer else {
            panic!("{answer:?}");
        };
        handled
    }

    fn press(&mut self, point: Point) -> Handled {
        self.pointer(PointerAction::Pressed(Button::Primary), point)
    }

    /// Drags the divider from `from` to `to` and lets go.
    fn drag(&mut self, from: Point, to: Point) {
        assert_eq!(self.press(from), used(Cursor::ResizeLeftRight));
        assert_eq!(
            self.pointer(PointerAction::Moved, to),
            redrawn(Cursor::ResizeLeftRight)
        );
        assert_eq!(
            self.pointer(PointerAction::Released(Button::Primary), to),
            used(Cursor::ResizeLeftRight)
        );
    }

    fn command(&mut self, command: &str) -> ShellResponse {
        self.both(&ShellRequest::Command(ShellCommand {
            command: command.into(),
            window: WINDOW,
        }))
    }

    fn save(&mut self) -> Vec<u8> {
        let answer = self.both(&ShellRequest::Save);
        let ShellResponse::Saved(state) = answer else {
            panic!("{answer:?}");
        };
        state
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

/// What the app installed: the watchlist and another panel if `watchlist`, the other alone if
/// not.
fn installed(watchlist: bool) -> Installed {
    let panel = |plugin: &str, name: &str| PanelPlugin {
        plugin: plugin.into(),
        name: name.into(),
    };
    let mut panels = vec![panel("test.panel", "Clicks")];
    if watchlist {
        panels.push(panel("test.watchlist", "Watchlist"));
    }
    Installed {
        panels,
        ..Installed::default()
    }
}

/// The window, 800 by 600 under a 30-pixel title bar, with one chart, the click panel, and the
/// watchlist if `watchlist`.
fn window(watchlist: bool) -> WindowView {
    window_of(800.0, watchlist)
}

/// The window of [`window`], `width` wide.
fn window_of(width: f32, watchlist: bool) -> WindowView {
    let panel = |node, plugin: &str, title: &str| WindowPanel {
        node,
        plugin: plugin.into(),
        title: title.into(),
    };
    let mut panels = vec![panel(3, "test.panel", "Clicks")];
    if watchlist {
        panels.push(panel(WATCHLIST_NODE, "test.watchlist", "Watchlist"));
    }
    WindowView {
        window: WINDOW,
        width,
        height: CONTENT_TOP + 600.0,
        content: rect(0.0, CONTENT_TOP, width, 600.0),
        title_bar: Some(rect(80.0, 0.0, width - 160.0, CONTENT_TOP)),
        charts: vec![WindowChart {
            id: ChartId(1),
            symbol: "BTCUSDT".into(),
            timeframe: "1h".into(),
            link: None,
            readout: None,
            source: None,
            part: LayoutPart::WHOLE,
        }],
        panels,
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

fn used(cursor: Cursor) -> Handled {
    Handled {
        used: true,
        redraw: false,
        wake: false,
        cursor,
    }
}

fn redrawn(cursor: Cursor) -> Handled {
    Handled {
        redraw: true,
        ..used(cursor)
    }
}

/// The room below the toolbar of [`window_of`] `width` wide.
fn room(width: f32) -> Rect {
    rect(0.0, CONTENT_TOP + BAR_HEIGHT, width, 600.0 - BAR_HEIGHT)
}

/// Where a View put the charts, the divider and the watchlist.
#[derive(Debug, PartialEq)]
struct Laid {
    charts: Rect,
    divider: Option<Rect>,
    dock: Option<Rect>,
}

/// Where `items` put the charts, the divider's region and the watchlist, after the toolbar's
/// drawing.
fn split(items: &[Item]) -> Laid {
    let Some(Item::Drawing { regions, .. }) = items.first() else {
        panic!("the toolbar is drawn first: {items:?}");
    };
    assert_eq!(
        regions.first(),
        Some(&rect(0.0, CONTENT_TOP, 800.0, BAR_HEIGHT))
    );
    let Some(&Item::Charts {
        area,
        chart: None,
        legend: None,
        header_width: None,
        ..
    }) = items.get(1)
    else {
        panic!("the layout comes next: {items:?}");
    };
    let panel = items.get(2).map(|item| {
        let &Item::Panel {
            node: WATCHLIST_NODE,
            area,
            step: 1,
        } = item
        else {
            panic!("the watchlist comes last: {items:?}");
        };
        area
    });
    assert_eq!(items.len(), 2 + usize::from(panel.is_some()), "{items:?}");
    Laid {
        charts: area,
        divider: regions.get(1).copied(),
        dock: panel,
    }
}

/// A saved layout: the dock's width as a little-endian `f32`, then whether it shows.
fn layout_state(width: f32, shown: u8) -> Vec<u8> {
    let mut state = width.to_le_bytes().to_vec();
    state.push(shown);
    state
}

/// The dock's width in the 800-pixel window.
fn dock_width(items: &[Item]) -> f32 {
    split(items).dock.unwrap().width
}

/// The divider of a dock `dock` pixels wide in the 800-pixel window.
fn divider(dock: f32) -> Rect {
    rect(
        800.0 - dock - GRIP,
        CONTENT_TOP + BAR_HEIGHT,
        GRIP,
        600.0 - BAR_HEIGHT,
    )
}

/// The fill of the Watchlist button in `items`.
fn button_fill(items: &[Item]) -> Option<Paint> {
    let Some(Item::Drawing { commands, .. }) = items.first() else {
        panic!("{items:?}");
    };
    commands.iter().find_map(|command| match command {
        Command::FillRects { color, rects } if rects == &[BUTTON] => Some(*color),
        Command::FillRects { .. }
        | Command::Text { .. }
        | Command::FillTriangles { .. }
        | Command::Segments { .. }
        | Command::Polyline { .. }
        | Command::StrokeRects { .. }
        | Command::Shadow { .. }
        | Command::Clip { .. } => None,
    })
}

#[test]
fn the_plugin_answers_as_the_native_shell_to_the_bit() {
    let mut shells = shells();
    shells.start(None, installed(true));
    shells.view(window(false));
    assert_eq!(shells.press(middle(BUTTON)), redrawn(Cursor::Hand));
    shells.view(window(true));
    let grip = middle(divider(DOCK_WIDTH));
    shells.pointer(PointerAction::Moved, grip);
    shells.drag(grip, Point::new(grip.x - 60.0, grip.y));
    shells.view(window(true));
    assert_eq!(shells.command("toggle-dock"), ShellResponse::Done);
    shells.view(window(true));
    shells.press(middle(BUTTON));
    shells.view(window(true));
    shells.press(middle(BUTTON));
    shells.view(window(false));
    let state = shells.save();
    shells.start(Some(state), installed(true));
    shells.view(window(true));
    assert_eq!(
        shells.command("fly"),
        ShellResponse::Error("the shell has no command fly".into())
    );
    assert_eq!(
        shells.calls(),
        [
            "OpenPanel { window: WindowId(1), plugin: \"test.watchlist\" }",
            "ClosePanel { node: 7 }",
        ]
    );
}

#[test]
fn the_toolbar_charts_divider_and_dock_are_laid_out_from_the_theme_and_the_text() {
    let mut shells = shells();
    shells.start(None, installed(true));
    let items = shells.view(window(true));
    let room = room(800.0);
    let laid = Laid {
        charts: Rect {
            width: 552.0,
            ..room
        },
        divider: Some(divider(DOCK_WIDTH)),
        dock: Some(Rect {
            x: 560.0,
            width: 240.0,
            ..room
        }),
    };
    assert_eq!(split(&items), laid);
    let Some(Item::Drawing {
        step: 1, commands, ..
    }) = items.first()
    else {
        panic!("{items:?}");
    };
    assert_eq!(
        commands,
        &[
            Command::FillRects {
                color: ColorToken::Surface1.into(),
                rects: vec![rect(0.0, CONTENT_TOP, 800.0, BAR_HEIGHT)],
            },
            Command::FillRects {
                color: ColorToken::Accent.into(),
                rects: vec![BUTTON],
            },
            Command::Text {
                origin: Point::new(4.0, CONTENT_TOP + 4.0 + 9.0),
                content: "Watchlist".into(),
                size: Length::Pixels(12.0),
                color: ColorToken::Text.into(),
                font: Font::Token(FontToken::Ui),
                weight: Weight::Token(WeightToken::Text),
            },
            Command::FillRects {
                color: ColorToken::Divider.into(),
                rects: vec![rect(
                    555.5,
                    CONTENT_TOP + BAR_HEIGHT,
                    1.0,
                    600.0 - BAR_HEIGHT
                )],
            },
        ]
    );
}

#[test]
fn larger_theme_lengths_make_the_toolbar_taller() {
    let mut shells = shells();
    shells.start(None, installed(true));
    let theme = ThemeValues {
        lengths: vec![
            (LengthToken::TextMd.name().into(), 20.0),
            (LengthToken::SmallSpace.name().into(), 5.0),
        ],
        ..ThemeValues::default()
    };
    assert_eq!(
        shells.both(&ShellRequest::Theme(theme)),
        ShellResponse::Done
    );
    let items = shells.view(window(true));
    let Some(Item::Drawing { regions, .. }) = items.first() else {
        panic!("{items:?}");
    };
    assert_eq!(
        regions,
        &[
            rect(0.0, CONTENT_TOP, 800.0, 30.0),
            rect(552.0, CONTENT_TOP + 30.0, GRIP, 570.0)
        ]
    );
}

#[test]
fn a_toolbar_taller_than_the_window_takes_all_of_it() {
    let mut shells = shells();
    shells.start(None, installed(true));
    let mut view = window(false);
    view.content.height = 12.0;
    let items = shells.view(view);
    let Some(Item::Drawing {
        regions, commands, ..
    }) = items.first()
    else {
        panic!("{items:?}");
    };
    assert_eq!(regions, &[rect(0.0, CONTENT_TOP, 800.0, 12.0)]);
    assert!(
        commands.contains(&Command::FillRects {
            color: ColorToken::Surface2.into(),
            rects: vec![Rect {
                height: 12.0,
                ..BUTTON
            }],
        }),
        "{commands:?}"
    );
    assert!(matches!(
        items.get(1),
        Some(Item::Charts { area, .. }) if *area == rect(0.0, CONTENT_TOP + 12.0, 800.0, 0.0)
    ));
}

#[test]
fn without_the_watchlist_the_charts_fill_the_room_and_the_button_is_unlit() {
    let mut shells = shells();
    shells.start(None, installed(true));
    let items = shells.view(window(false));
    assert_eq!(
        split(&items),
        Laid {
            charts: room(800.0),
            divider: None,
            dock: None
        }
    );
    assert_eq!(button_fill(&items), Some(ColorToken::Surface2.into()));
    assert_eq!(
        shells.press(middle(divider(DOCK_WIDTH))),
        Handled::default(),
        "no divider to drag"
    );
}

#[test]
fn the_button_shows_only_while_the_watchlist_is_installed_or_open() {
    let mut shells = shells();
    shells.start(None, installed(false));
    let items = shells.view(window(false));
    assert_eq!(button_fill(&items), None);
    assert_eq!(shells.press(middle(BUTTON)), Handled::default());
    assert_eq!(shells.calls(), Vec::<String>::new());
    let open = shells.view(window(true));
    assert_eq!(
        button_fill(&open),
        Some(ColorToken::Accent.into()),
        "open anyway"
    );
    assert_eq!(
        shells.both(&ShellRequest::Installed(installed(true))),
        ShellResponse::Done
    );
    assert_eq!(
        button_fill(&shells.view(window(false))),
        Some(ColorToken::Surface2.into())
    );
}

#[test]
fn the_button_opens_the_watchlist_closes_it_and_shows_a_hidden_dock() {
    let mut shells = shells();
    shells.start(None, installed(true));
    shells.view(window(false));
    assert_eq!(shells.press(middle(BUTTON)), redrawn(Cursor::Hand));
    assert_eq!(
        shells.calls(),
        ["OpenPanel { window: WindowId(1), plugin: \"test.watchlist\" }"]
    );
    shells.view(window(true));
    shells.press(middle(BUTTON));
    assert_eq!(shells.calls(), ["ClosePanel { node: 7 }"]);
    // After `toggle-dock` hides the dock, a press shows it again without a call.
    shells.command("toggle-dock");
    let hidden = shells.view(window(true));
    assert_eq!(
        split(&hidden),
        Laid {
            charts: room(800.0),
            divider: None,
            dock: None
        }
    );
    assert_eq!(button_fill(&hidden), Some(ColorToken::Surface2.into()));
    shells.press(middle(BUTTON));
    assert_eq!(shells.calls(), Vec::<String>::new());
    assert_eq!(dock_width(&shells.view(window(true))), DOCK_WIDTH);
    // Opening it while the dock is hidden shows the dock too.
    shells.command("toggle-dock");
    shells.view(window(false));
    shells.press(middle(BUTTON));
    assert_eq!(shells.calls().len(), 1);
    assert_eq!(dock_width(&shells.view(window(true))), DOCK_WIDTH);
}

#[test]
fn the_divider_follows_the_pointer_from_where_it_was_grabbed() {
    let mut shells = shells();
    shells.start(None, installed(true));
    shells.view(window(true));
    let grab = Point::new(divider(DOCK_WIDTH).x + 2.0, 300.0);
    shells.drag(grab, Point::new(grab.x - 50.0, 100.0));
    assert_eq!(dock_width(&shells.view(window(true))), DOCK_WIDTH + 50.0);
    // After the release a move changes nothing.
    assert_eq!(
        shells.pointer(PointerAction::Moved, Point::new(10.0, 300.0)),
        Handled::default()
    );
    assert_eq!(dock_width(&shells.view(window(true))), DOCK_WIDTH + 50.0);
    assert_eq!(
        shells.pointer(PointerAction::Released(Button::Primary), grab),
        Handled::default(),
        "a release with no drag"
    );
}

#[test]
fn the_divider_stops_at_the_narrowest_dock_and_the_narrowest_charts() {
    let mut shells = shells();
    shells.start(None, installed(true));
    shells.view(window(true));
    let grip = middle(divider(DOCK_WIDTH));
    shells.drag(grip, Point::new(790.0, grip.y));
    assert_eq!(dock_width(&shells.view(window(true))), MIN_DOCK);
    let grip = middle(divider(MIN_DOCK));
    shells.drag(grip, Point::new(10.0, grip.y));
    let widest = 800.0 - GRIP - MIN_CHARTS;
    let items = shells.view(window(true));
    assert_eq!(split(&items).charts.width, MIN_CHARTS);
    assert_eq!(dock_width(&items), widest);
    // A narrower window clamps the shared width without changing it, so the 800-pixel window
    // shows the whole width again.
    let narrow = shells.view(window_of(500.0, true));
    let Some(Item::Panel { area, .. }) = narrow.get(2) else {
        panic!("{narrow:?}");
    };
    assert_eq!(area.width, 500.0 - GRIP - MIN_CHARTS);
    assert_eq!(dock_width(&shells.view(window(true))), widest);
}

#[test]
fn a_window_too_narrow_for_both_keeps_the_narrowest_dock() {
    let mut shells = shells();
    shells.start(None, installed(true));
    let items = shells.view(window_of(200.0, true));
    let Some(&Item::Charts { area, .. }) = items.get(1) else {
        panic!("{items:?}");
    };
    assert_eq!(area.width, 200.0 - MIN_DOCK - GRIP);
    let Some(&Item::Panel { area, .. }) = items.get(2) else {
        panic!("{items:?}");
    };
    assert_eq!((area.x, area.width), (200.0 - MIN_DOCK, MIN_DOCK));
    let tiny = shells.view(window_of(100.0, true));
    let Some(&Item::Charts { area, .. }) = tiny.get(1) else {
        panic!("{tiny:?}");
    };
    assert_eq!(area.width, 0.0, "the charts' width stops at 0");
}

#[test]
fn the_cursor_shows_what_a_press_would_do() {
    let mut shells = shells();
    shells.start(None, installed(true));
    // Before a View the shell knows of no window.
    assert_eq!(shells.press(middle(BUTTON)), Handled::default());
    assert_eq!(
        shells.pointer(PointerAction::Moved, middle(BUTTON)),
        Handled::default()
    );
    shells.view(window(true));
    let moved = |shells: &mut Shells, point| shells.pointer(PointerAction::Moved, point).cursor;
    assert_eq!(moved(&mut shells, middle(BUTTON)), Cursor::Hand);
    assert_eq!(
        moved(&mut shells, middle(divider(DOCK_WIDTH))),
        Cursor::ResizeLeftRight
    );
    assert_eq!(moved(&mut shells, Point::new(300.0, 40.0)), Cursor::Arrow);
    // Other buttons, the pointer leaving and keys do nothing.
    let grip = middle(divider(DOCK_WIDTH));
    for action in [
        PointerAction::Pressed(Button::Secondary),
        PointerAction::Released(Button::Secondary),
        PointerAction::Left,
    ] {
        assert_eq!(
            shells.pointer(action, grip),
            Handled::default(),
            "{action:?}"
        );
    }
    let key = Event::Input(Input::Key(KeyEvent {
        key: Key::Character("d".into()),
        unmodified: Key::Character("d".into()),
        state: KeyState::Pressed,
        modifiers: Modifiers::NONE,
    }));
    assert_eq!(shells.input(key), Handled::default());
    assert_eq!(
        shells.pointer(PointerAction::Moved, Point::new(10.0, 300.0)),
        Handled::default(),
        "no drag started"
    );
}

#[test]
fn the_layout_saves_and_starts_again() {
    let mut shells = shells();
    shells.start(None, installed(true));
    assert_eq!(shells.save(), layout_state(240.0, 1));
    shells.view(window(true));
    let grip = middle(divider(DOCK_WIDTH));
    shells.drag(grip, Point::new(grip.x - 60.0, grip.y));
    shells.command("toggle-dock");
    let state = shells.save();
    assert_eq!(state, layout_state(300.0, 0));
    shells.start(Some(state.clone()), installed(true));
    assert_eq!(split(&shells.view(window(true))).dock, None, "still hidden");
    shells.command("toggle-dock");
    assert_eq!(dock_width(&shells.view(window(true))), 300.0);
}

#[test]
fn a_state_that_doesnt_decode_fails_start() {
    for (saved, error) in [
        (vec![0; 4], "a saved state of 4 bytes doesn't decode"),
        (vec![0; 6], "a saved state of 6 bytes doesn't decode"),
        (layout_state(0.0, 1), "a dock 0 wide doesn't decode"),
        (layout_state(-5.0, 1), "a dock -5 wide doesn't decode"),
        (layout_state(f32::NAN, 1), "a dock NaN wide doesn't decode"),
        (
            layout_state(f32::INFINITY, 0),
            "a dock inf wide doesn't decode",
        ),
        (
            layout_state(200.0, 2),
            "the dock-shown byte is 2, not 0 or 1",
        ),
    ] {
        let mut shells = shells();
        assert_eq!(
            shells.both(&ShellRequest::Start(Some(saved))),
            ShellResponse::Error(error.into())
        );
    }
    let mut shells = shells();
    shells.start(Some(layout_state(0.5, 0)), installed(true));
    assert_eq!(
        shells.save(),
        layout_state(0.5, 0),
        "any positive width decodes"
    );
}

#[test]
fn a_point_on_an_edge_belongs_to_the_rect_that_starts_there() {
    let mut shells = shells();
    shells.start(None, installed(true));
    shells.view(window(true));
    let divider = divider(DOCK_WIDTH);
    for (point, cursor) in [
        (Point::new(BUTTON.x, BUTTON.y), Cursor::Hand),
        (
            Point::new(BUTTON.x + BUTTON.width, CONTENT_TOP + 1.0),
            Cursor::Arrow,
        ),
        (Point::new(10.0, CONTENT_TOP + BAR_HEIGHT), Cursor::Arrow),
        (Point::new(divider.x, 300.0), Cursor::ResizeLeftRight),
        (Point::new(divider.x + GRIP, 300.0), Cursor::Arrow),
    ] {
        assert_eq!(
            shells.pointer(PointerAction::Moved, point).cursor,
            cursor,
            "{point:?}"
        );
    }
}

#[test]
fn the_trap_command_traps_the_wasm_shell() {
    let mut shells = shells();
    shells.start(None, installed(true));
    let trap = ShellCommand {
        command: "trap".into(),
        window: WINDOW,
    };
    assert!(matches!(
        shells.wasm.command(trap.clone(), InvokedBy::User),
        Err(ShellCallError::Failed(ShellFailure::Trapped(_)))
    ));
    assert_eq!(
        shells.native.answer_shell(ShellRequest::Command(trap)),
        ShellResponse::Error("trapped on purpose".into())
    );
}

#[test]
fn the_charts_and_the_dock_follow_a_content_area_that_doesnt_start_at_the_left() {
    let mut shells = shells();
    shells.start(None, installed(true));
    let mut view = window(true);
    view.content.x = 100.0;
    view.content.width = 700.0;
    let items = shells.view(view);
    let Some(&Item::Charts { area, .. }) = items.get(1) else {
        panic!("{items:?}");
    };
    assert_eq!(
        area,
        rect(100.0, CONTENT_TOP + BAR_HEIGHT, 452.0, 600.0 - BAR_HEIGHT)
    );
    let Some(Item::Drawing { regions, .. }) = items.first() else {
        panic!("{items:?}");
    };
    assert_eq!(regions.get(1), Some(&divider(DOCK_WIDTH)));
}

#[test]
fn any_release_another_press_or_the_pointer_leaving_ends_a_drag() {
    for ends in [
        PointerAction::Released(Button::Secondary),
        PointerAction::Pressed(Button::Secondary),
        PointerAction::Left,
    ] {
        let mut shells = shells();
        shells.start(None, installed(true));
        shells.view(window(true));
        let grip = middle(divider(DOCK_WIDTH));
        shells.press(grip);
        assert_eq!(
            shells.pointer(ends, grip),
            used(Cursor::ResizeLeftRight),
            "{ends:?}"
        );
        shells.pointer(PointerAction::Moved, Point::new(grip.x - 50.0, grip.y));
        assert_eq!(
            dock_width(&shells.view(window(true))),
            DOCK_WIDTH,
            "{ends:?}"
        );
    }
    // A primary press elsewhere, after a release the shell never got, ends the drag too.
    let mut shells = shells();
    shells.start(None, installed(true));
    shells.view(window(true));
    let grip = middle(divider(DOCK_WIDTH));
    shells.press(grip);
    assert_eq!(shells.press(Point::new(10.0, 300.0)), Handled::default());
    shells.pointer(PointerAction::Moved, Point::new(grip.x - 50.0, grip.y));
    assert_eq!(dock_width(&shells.view(window(true))), DOCK_WIDTH);
}

#[test]
fn a_move_in_another_window_leaves_the_divider_where_it_is() {
    let mut shells = shells();
    shells.start(None, installed(true));
    shells.view(window(true));
    let grip = middle(divider(DOCK_WIDTH));
    shells.press(grip);
    let elsewhere = ShellRequest::Input(ShellInput {
        window: WindowId(2),
        event: Event::Input(Input::Pointer(PointerEvent {
            action: PointerAction::Moved,
            point: Point::new(grip.x - 50.0, grip.y),
            modifiers: Modifiers::NONE,
        })),
        chart: None,
    });
    assert_eq!(
        shells.both(&elsewhere),
        ShellResponse::Handled(Handled::default())
    );
    assert_eq!(dock_width(&shells.view(window(true))), DOCK_WIDTH);
}

#[test]
fn a_second_press_before_the_next_view_closes_the_watchlist_the_first_opened() {
    let mut shells = shells();
    shells.start(None, installed(true));
    shells.view(window(false));
    shells.press(middle(BUTTON));
    shells.press(middle(BUTTON));
    assert_eq!(
        shells.calls(),
        [
            "OpenPanel { window: WindowId(1), plugin: \"test.watchlist\" }",
            "ClosePanel { node: 100 }",
        ]
    );
}
