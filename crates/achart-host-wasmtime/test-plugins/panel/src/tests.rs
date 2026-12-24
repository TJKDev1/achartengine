use std::rc::Rc;

use achart_host_wasmtime::testing::{
    Measure, Metrics, PanelCallError, Permission, Run, TestHost, TestPanel, exact_text,
    plugin_panel_in,
};
use achart_sdk::core::{
    Change, ColumnSpec, ColumnType, ColumnValues, Context, Licence, Node, Rng, Schema, Timestamp,
};
use achart_sdk::draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, PointerAction, PointerEvent, TextEvent,
};
use achart_sdk::draw::text::Boundary;
use achart_sdk::draw::theme::{LengthToken, Lengths};
use achart_sdk::draw::{Command, Length, Point, Rect};
use achart_sdk::panel::{Cursor, Event, Handled, Popover, TextArea, ThemeValues, View, Viewed};
use achart_sdk::{Panel, Settings, SettingsCodec};

use super::{Clicker, clicker, clicks_schema, contains};

/// Fuel for each request and message, far more than any of them takes.
const FUEL: u64 = 1_000_000_000;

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

fn settings(probe: bool) -> Settings {
    Settings::new().with("probe", probe)
}

/// The wasm panel and its native twin, set up with the same settings.
fn panels(probe: bool) -> (TestPanel, Clicker) {
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let settings = settings(probe);
    let encoded = settings.encode().unwrap();
    let plugin =
        plugin_panel_in(&TestHost::default(), &wasm, &encoded, FUEL, Rc::new(HalfEm)).unwrap();
    (plugin, clicker(&settings).unwrap())
}

/// A theme with a wider gap and padding than the base.
fn theme() -> ThemeValues {
    ThemeValues {
        lengths: vec![
            (LengthToken::MediumSpace.name().into(), 10.0),
            (LengthToken::SmallSpace.name().into(), 3.5),
        ],
        ..ThemeValues::default()
    }
}

fn view(focused: bool) -> View {
    View {
        width: 240.0,
        height: 80.0,
        step: 1,
        focused,
    }
}

fn press(x: f32, y: f32) -> Event {
    Event::Input(Input::Pointer(PointerEvent {
        action: PointerAction::Pressed(Button::Primary),
        point: Point::new(x, y),
        modifiers: Modifiers::NONE,
    }))
}

fn key(text: &str) -> Event {
    Event::Input(Input::Key(KeyEvent {
        key: Key::Character(text.into()),
        unmodified: Key::Character(text.into()),
        state: KeyState::Pressed,
        modifiers: Modifiers::NONE,
    }))
}

fn update(node: &mut dyn Node, now: i64) -> Vec<Vec<Change>> {
    let mut rng = Rng::new(1);
    let mut context = Context::new(Timestamp(now), &mut rng, now == 0);
    node.update(&mut context, &[]).unwrap()
}

/// A message to both panels, in order.
enum Step {
    Theme(ThemeValues),
    View(View),
    Input(Event),
    Update,
}

#[test]
fn the_plugin_answers_as_the_native_panel_to_the_bit() {
    let (mut plugin, mut native) = panels(false);
    let mut lengths = Lengths::base();
    let steps = [
        Step::Update,
        Step::View(view(true)),
        Step::Theme(theme()),
        Step::View(view(true)),
        // The button is at (10, 10) and 3.5 pixels of padding around "Clicks 0".
        Step::Input(press(20.0, 15.0)),
        Step::Input(press(1.0, 1.0)),
        Step::Update,
        Step::Input(key("m")),
        Step::View(view(true)),
        Step::View(view(false)),
        Step::Input(Event::Text(TextEvent::FocusGained)),
        Step::Input(Event::Text(TextEvent::Commit("é!".into()))),
        Step::View(view(true)),
        Step::Update,
    ];
    for (n, step) in steps.into_iter().enumerate() {
        let (from_wasm, from_native) = match step {
            Step::Theme(values) => {
                lengths = values.lengths();
                (
                    exact_text(&plugin.panel.theme(values)),
                    exact_text(&Ok::<(), PanelCallError>(())),
                )
            }
            Step::View(view) => (
                exact_text(&plugin.panel.view(view)),
                exact_text(
                    &native
                        .view(&view, &lengths, &HalfEm)
                        .map_err(PanelCallError::Plugin),
                ),
            ),
            Step::Input(event) => (
                exact_text(&plugin.panel.input(event.clone())),
                exact_text(
                    &native
                        .input(&event, &lengths, &HalfEm)
                        .map_err(PanelCallError::Plugin),
                ),
            ),
            Step::Update => {
                let now = i64::try_from(n).unwrap();
                (
                    exact_text(&update(&mut plugin.node, now)),
                    exact_text(&update(&mut native, now)),
                )
            }
        };
        assert_eq!(from_wasm, from_native, "step {n}");
    }
}

#[test]
fn a_click_wakes_the_node_which_writes_the_count() {
    let (mut plugin, _native) = panels(false);
    let first = update(&mut plugin.node, 0);
    let Some(Change::Reset(clicks)) = first.first().and_then(|changes| changes.first()) else {
        panic!("the first update writes the count: {first:?}");
    };
    assert_eq!(clicks.row_count(), 1);
    // With the base lengths the button is at (8, 8), 4 pixels of padding around its label.
    let handled = plugin.panel.input(press(9.0, 9.0)).unwrap();
    assert_eq!(
        handled,
        Handled {
            used: true,
            redraw: true,
            wake: true,
            cursor: Cursor::Hand,
        }
    );
    let second = update(&mut plugin.node, 1);
    assert_eq!(
        exact_text(&second),
        exact_text(&update(&mut clicked_once(), 1)),
        "the count after one click"
    );
    assert_eq!(update(&mut plugin.node, 2), [Vec::new()], "nothing new");
}

/// A native panel that was clicked once after its first update.
fn clicked_once() -> Clicker {
    let mut native = clicker(&settings(false)).unwrap();
    update(&mut native, 0);
    native
        .input(&press(9.0, 9.0), &Lengths::base(), &HalfEm)
        .unwrap();
    native
}

#[test]
fn the_view_lays_out_with_the_measured_label() {
    let (mut plugin, _native) = panels(false);
    let Viewed {
        commands, title, ..
    } = plugin.panel.view(view(true)).unwrap();
    assert_eq!(title, "Clicks");
    // "Clicks 0" is 8 characters of 6 pixels at the base text size of 12.
    let Some(Command::FillRects { rects, .. }) = commands.first() else {
        panic!("{commands:?}");
    };
    assert_eq!(
        rects,
        &[Rect {
            x: 8.0,
            y: 8.0,
            width: 56.0,
            height: 20.0,
        }]
    );
}

/// The probe panel in `host`, after an update, an Input and a View, and the title that lists
/// what the host answered its calls.
fn probed(host: &TestHost) -> String {
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let encoded = settings(true).encode().unwrap();
    let mut plugin = plugin_panel_in(host, &wasm, &encoded, FUEL, Rc::new(HalfEm)).unwrap();
    // An update that read rows whose licence allows a copy, as a graph's does, so the Input's
    // clipboard write passes the licence check.
    let mut rng = Rng::new(1);
    let mut context =
        Context::new(Timestamp(0), &mut rng, true).with_read_licence(Licence::default());
    plugin.node.update(&mut context, &[]).unwrap();
    plugin.panel.input(key("q")).unwrap();
    plugin.panel.view(view(true)).unwrap().title
}

#[test]
fn which_calls_a_panel_may_make_in_each_message() {
    let host = TestHost::default();
    let view_refusal = "a panel makes only log, measure and `can_order` calls while it lays out, draws or takes app data";
    assert_eq!(
        probed(&host),
        format!(
            "update: the host measures text only for a panel's Theme, View, Input and App data; \
             update copy: the host writes the clipboard only while a panel handles an Input; \
             input: took the call; \
             input copy: copied; \
             view: {view_refusal}; \
             view copy: {view_refusal}"
        )
    );
    assert_eq!(
        host.clipboard.borrow().text.as_deref(),
        Some("Clicks"),
        "the Input's copy"
    );
}

#[test]
fn without_the_clipboard_permission_an_input_copies_nothing() {
    let host = TestHost {
        approved: Some(vec![Permission::Storage]),
        ..TestHost::default()
    };
    let title = probed(&host);
    assert!(
        title.contains(
            "input: took the call; \
             input copy: the plugin wasn't granted the clipboard permission;"
        ),
        "{title}"
    );
    assert_eq!(host.clipboard.borrow().text, None);
}

/// A native panel after the first update, laid out with [`theme`]: its button is at (10, 10),
/// 55 by 19, 3.5 pixels of padding around "Clicks 0", whose 8 characters are 6 pixels wide.
fn themed() -> (Clicker, Lengths) {
    let mut native = clicker(&settings(false)).unwrap();
    update(&mut native, 0);
    (native, theme().lengths())
}

const BUTTON: Rect = Rect {
    x: 10.0,
    y: 10.0,
    width: 55.0,
    height: 19.0,
};

fn moved(x: f32, y: f32) -> Event {
    Event::Input(Input::Pointer(PointerEvent {
        action: PointerAction::Moved,
        point: Point::new(x, y),
        modifiers: Modifiers::NONE,
    }))
}

#[test]
fn a_point_is_on_the_button_from_its_top_left_edge_up_to_its_far_edges() {
    let inside = [(10.0, 10.0), (64.9, 28.9), (30.0, 20.0)];
    let outside = [
        (9.9, 20.0),
        (65.0, 20.0),
        (30.0, 9.9),
        (30.0, 29.0),
        (70.0, 5.0),
    ];
    for (x, y) in inside {
        assert!(contains(BUTTON, Point::new(x, y)), "({x}, {y})");
    }
    for (x, y) in outside {
        assert!(!contains(BUTTON, Point::new(x, y)), "({x}, {y})");
    }
}

#[test]
fn after_a_theme_the_button_and_the_caret_take_its_lengths() {
    let (mut native, lengths) = themed();
    let focus = Event::Text(TextEvent::FocusGained);
    native.input(&focus, &lengths, &HalfEm).unwrap();
    let viewed = native.view(&view(true), &lengths, &HalfEm).unwrap();
    let Some(Command::FillRects { rects, .. }) = viewed.commands.first() else {
        panic!("{viewed:?}");
    };
    assert_eq!(rects, &[BUTTON]);
    let Some(Command::Text {
        origin, content, ..
    }) = viewed.commands.get(1)
    else {
        panic!("{viewed:?}");
    };
    // The baseline is the padding and the ascent, 9 of the 12 pixels, below the top.
    assert_eq!(
        (*origin, content.as_str()),
        (Point::new(13.5, 22.5), "Clicks 0")
    );
    assert_eq!(
        viewed.text_area,
        Some(TextArea {
            field: BUTTON,
            caret: Rect {
                x: 61.5,
                y: 13.5,
                width: 1.0,
                height: 12.0,
            },
        })
    );
    native
        .input(&Event::Text(TextEvent::FocusLost), &lengths, &HalfEm)
        .unwrap();
    let viewed = native.view(&view(true), &lengths, &HalfEm).unwrap();
    assert_eq!(viewed.text_area, None, "no field has focus");
}

#[test]
fn only_a_press_on_the_button_counts_and_two_make_two() {
    let (mut native, lengths) = themed();
    let outside = native.input(&press(65.0, 15.0), &lengths, &HalfEm).unwrap();
    assert_eq!(outside, Handled::default(), "just past the right edge");
    for _ in 0..2 {
        let pressed = native.input(&press(64.0, 15.0), &lengths, &HalfEm).unwrap();
        assert_eq!(
            pressed,
            Handled {
                used: true,
                redraw: true,
                wake: true,
                cursor: Cursor::Hand,
            }
        );
    }
    let written = update(&mut native, 1);
    let Some(Some(Change::Reset(clicks))) = written.first().map(|changes| changes.first()) else {
        panic!("{written:?}");
    };
    assert_eq!(
        clicks.column("clicks").map(|column| &column.values),
        Some(&ColumnValues::F64(vec![2.0]))
    );
    let label = native.view(&view(true), &lengths, &HalfEm).unwrap();
    let Some(Command::Text { content, .. }) = label.commands.get(1) else {
        panic!("{label:?}");
    };
    assert_eq!(content, "Clicks 2");
}

#[test]
fn the_pointer_over_the_button_shows_a_hand_without_using_the_move() {
    let (mut native, lengths) = themed();
    let over = native.input(&moved(20.0, 15.0), &lengths, &HalfEm).unwrap();
    assert_eq!(
        over,
        Handled {
            cursor: Cursor::Hand,
            ..Handled::default()
        }
    );
    let off = native.input(&moved(80.0, 15.0), &lengths, &HalfEm).unwrap();
    assert_eq!(off, Handled::default(), "the arrow, off the button");
}

#[test]
fn m_opens_the_menu_which_shows_only_while_the_panel_has_focus() {
    let (mut native, lengths) = themed();
    let typed_q = native.input(&key("q"), &lengths, &HalfEm).unwrap();
    assert_eq!(typed_q, Handled::default(), "another key");
    let mut released = KeyEvent {
        key: Key::Character("m".into()),
        unmodified: Key::Character("m".into()),
        state: KeyState::Released,
        modifiers: Modifiers::NONE,
    };
    let up = native
        .input(
            &Event::Input(Input::Key(released.clone())),
            &lengths,
            &HalfEm,
        )
        .unwrap();
    assert_eq!(up, Handled::default(), "a release");
    released.state = KeyState::Pressed;
    let opened = native
        .input(&Event::Input(Input::Key(released)), &lengths, &HalfEm)
        .unwrap();
    assert_eq!(
        opened,
        Handled {
            used: true,
            redraw: true,
            wake: false,
            cursor: Cursor::Arrow,
        }
    );
    let menu = Rect {
        x: 10.0,
        y: 29.0,
        width: 55.0,
        height: 24.0,
    };
    let focused = native.view(&view(true), &lengths, &HalfEm).unwrap();
    assert_eq!(
        focused.popover.map(|popover: Popover| popover.rect),
        Some(menu)
    );
    let unfocused = native.view(&view(false), &lengths, &HalfEm).unwrap();
    assert_eq!(unfocused.popover, None);
    native.input(&key("m"), &lengths, &HalfEm).unwrap();
    let closed = native.view(&view(true), &lengths, &HalfEm).unwrap();
    assert_eq!(closed.popover, None, "a second m closes it");
}

#[test]
fn committed_text_goes_onto_the_label() {
    let (mut native, lengths) = themed();
    let commit = Event::Text(TextEvent::Commit("é".into()));
    let handled = native.input(&commit, &lengths, &HalfEm).unwrap();
    assert_eq!(handled.cursor, Cursor::Text);
    let viewed = native.view(&view(true), &lengths, &HalfEm).unwrap();
    let Some(Command::Text { content, .. }) = viewed.commands.get(1) else {
        panic!("{viewed:?}");
    };
    assert_eq!(content, "Clicksé 0");
    let preedit = Event::Text(TextEvent::Preedit {
        text: "x".into(),
        cursor: None,
    });
    assert_eq!(
        native.input(&preedit, &lengths, &HalfEm),
        Ok(Handled::default())
    );
}

#[test]
fn the_node_has_one_output_of_clicks_and_no_inputs() {
    let native = clicker(&settings(false)).unwrap();
    let expected = Schema {
        columns: vec![ColumnSpec::new("clicks", ColumnType::F64)],
        key: None,
        tags: Vec::new(),
    };
    assert_eq!(native.outputs(), core::slice::from_ref(&expected));
    assert_eq!(clicks_schema(), expected);
    assert!(native.inputs().is_empty());
}

#[test]
fn a_probe_that_isnt_a_bool_refuses_the_settings() {
    let refused = clicker(&Settings::new().with("probe", 1_i64));
    assert!(refused.is_err());
}

#[test]
fn more_buttons_draw_in_rows_and_take_the_pointer() {
    let settings = Settings::new().with("buttons", 22_i64);
    let mut native = clicker(&settings).unwrap();
    let lengths = Lengths::base();
    let viewed = native.view(&view(true), &lengths, &HalfEm).unwrap();
    // A fill and a label for each of the 22 buttons.
    assert_eq!(viewed.commands.len(), 44, "two commands a button");
    let (Some(Command::FillRects { rects, .. }), Some(Command::Text { origin, size, .. })) =
        (viewed.commands.get(42), viewed.commands.get(43))
    else {
        panic!("the last button: {:?}", viewed.commands.get(42..));
    };
    let (rect, first) = (rects[0], native.placed[0]);
    let padding = lengths.length(LengthToken::SmallSpace);
    let Length::Pixels(size) = *size else {
        panic!("the label's size: {size:?}");
    };
    let close = |a: f32, b: f32| (a - b).abs() < 1e-3;
    // Button 21 is the second of the third row of ten.
    assert!(close(rect.x, first.x + 160.0), "one cell across");
    assert!(
        close(rect.y, first.y + 2.0 * (first.height + padding)),
        "two rows down"
    );
    // The label sits inside the padding, on the baseline of HalfEm's ascent.
    assert!(close(origin.x, rect.x + padding), "the label's x");
    assert!(
        close(origin.y, rect.y + padding + 0.75 * size),
        "the label's baseline"
    );
    // "Button 21" is nine characters of half an em each, with the padding on both sides.
    assert!(
        close(rect.width, 9.0 * size / 2.0 + 2.0 * padding),
        "as wide as its label"
    );
    let over = Point::new(rect.x + 1.0, rect.y + 1.0);
    let moved = Event::Input(Input::Pointer(PointerEvent {
        action: PointerAction::Moved,
        point: over,
        modifiers: Modifiers::NONE,
    }));
    let handled = native.input(&moved, &lengths, &HalfEm).unwrap();
    assert_eq!(handled.cursor, Cursor::Hand, "a hand over another button");
    assert!(!handled.used, "only the first button counts");
}

#[test]
fn buttons_must_be_from_1_to_10000() {
    for buttons in [0_i64, 10_001] {
        let settings = Settings::new().with("buttons", buttons);
        assert_eq!(
            clicker(&settings).err().as_deref(),
            Some("buttons must be from 1 to 10,000"),
            "{buttons} buttons"
        );
    }
    let one = clicker(&Settings::new().with("buttons", 1_i64)).unwrap();
    assert_eq!(one.buttons, 1, "one button");
}

#[test]
fn a_view_fails_as_the_settings_say() {
    let settings = |fail: &str| Settings::new().with("fail", fail);
    assert_eq!(
        clicker(&settings("melt")).err().as_deref(),
        Some("fail must be trap or spin")
    );
    let mut native = clicker(&settings("trap")).unwrap();
    assert!(native.view(&view(true), &Lengths::base(), &HalfEm).is_err());
    assert!(
        native
            .input(&press(9.0, 9.0), &Lengths::base(), &HalfEm)
            .is_err()
    );
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let start = |fail: &str, fuel| {
        let encoded = settings(fail).encode().unwrap();
        plugin_panel_in(&TestHost::default(), &wasm, &encoded, fuel, Rc::new(HalfEm)).unwrap()
    };
    let mut trapping = start("trap", FUEL);
    let Err(PanelCallError::Failed(trapped)) = trapping.panel.view(view(true)) else {
        panic!("the View traps");
    };
    let mut spinning = start("spin", 1_000_000);
    let Err(PanelCallError::Failed(spun)) = spinning.panel.view(view(true)) else {
        panic!("the View spins until its fuel runs out");
    };
    assert_ne!(trapped, spun, "a trap, and running out of fuel");
    assert!(spun.to_string().contains("fuel"), "{spun}");
}

#[test]
fn the_probe_notes_where_the_pointer_left() {
    let mut native = clicker(&settings(true)).unwrap();
    let left = Event::Input(Input::Pointer(PointerEvent {
        action: PointerAction::Left,
        point: Point::new(3.0, -4.5),
        modifiers: Modifiers::default(),
    }));
    let handled = native.input(&left, &Lengths::base(), &HalfEm).unwrap();
    assert!(handled.redraw && !handled.used, "{handled:?}");
    assert!(
        native.answers.contains(&"left at 3 -4.5".to_owned()),
        "{:?}",
        native.answers
    );
    let mut quiet = clicker(&settings(false)).unwrap();
    let handled = quiet.input(&left, &Lengths::base(), &HalfEm).unwrap();
    assert!(!handled.redraw, "no probe, no redraw");
    assert!(quiet.answers.is_empty());
    let moved = Event::Input(Input::Pointer(PointerEvent {
        action: PointerAction::Moved,
        point: Point::new(3.0, -4.5),
        modifiers: Modifiers::default(),
    }));
    native.input(&moved, &Lengths::base(), &HalfEm).unwrap();
    let leaves = native
        .answers
        .iter()
        .filter(|answer| answer.starts_with("left at"));
    assert_eq!(leaves.count(), 1, "a move isn't a leave");
}
