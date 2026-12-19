use std::rc::Rc;

use achart_host_wasmtime::testing::{
    Measure, Metrics, PanelCallError, Run, TestHost, TestPanel, exact_text, plugin_panel_in,
};
use achart_sdk::core::{
    Change, ColumnSpec, ColumnType, ColumnValues, Context, Node, Rng, Schema, Timestamp,
};
use achart_sdk::draw::input::{
    Input, Key as KeyName, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, PointerEvent,
    TextEvent,
};
use achart_sdk::draw::text::Boundary;
use achart_sdk::draw::theme::ColorToken;
use achart_sdk::draw::theme::{LengthToken, Lengths};
use achart_sdk::draw::{Color, Command, Paint, Point, Rect};
use achart_sdk::panel::{Cursor, Event, Handled, ThemeValues, View};
use achart_sdk::{Panel, Settings, SettingsCodec};

use super::{Form, SETTINGS, form};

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

/// The wasm panel and its native twin.
fn panels() -> (TestPanel, Form) {
    (panel_in(&TestHost::default()), form(&settings()).unwrap())
}

/// The form's settings, with a swatch of `#102030`.
fn settings() -> Settings {
    SETTINGS.defaults().with("swatch", "#102030")
}

/// The wasm panel in `host`.
fn panel_in(host: &TestHost) -> TestPanel {
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let encoded = settings().encode().unwrap();
    plugin_panel_in(host, &wasm, &encoded, FUEL, Rc::new(HalfEm)).unwrap()
}

/// A theme with wider gaps and less padding than the base.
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
        width: 320.0,
        height: 240.0,
        step: 1,
        focused,
    }
}

fn key_with(named: NamedKey, modifiers: Modifiers) -> Event {
    Event::Input(Input::Key(KeyEvent {
        key: KeyName::Named(named),
        unmodified: KeyName::Named(named),
        state: KeyState::Pressed,
        modifiers,
    }))
}

fn key(named: NamedKey) -> Event {
    key_with(named, Modifiers::NONE)
}

fn moved(x: f32, y: f32) -> Event {
    Event::Input(Input::Pointer(PointerEvent {
        action: PointerAction::Moved,
        point: Point::new(x, y),
        modifiers: Modifiers::NONE,
    }))
}

fn text(event: TextEvent) -> Event {
    Event::Text(event)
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

/// Every kind of widget, focus by Tab, the input method, the popover and a theme change.
fn steps() -> Vec<Step> {
    let preedit = TextEvent::Preedit {
        text: "ka".into(),
        cursor: Some((1, 1)),
    };
    vec![
        Step::Update,
        Step::View(view(true)),
        Step::Theme(theme()),
        Step::View(view(true)),
        Step::Input(key(NamedKey::Tab)),
        Step::Input(text(TextEvent::FocusGained)),
        Step::Input(text(preedit)),
        Step::View(view(true)),
        Step::Input(text(TextEvent::Commit("か".into()))),
        Step::Input(key_with(NamedKey::ArrowLeft, Modifiers::SHIFT)),
        Step::View(view(true)),
        Step::Input(key(NamedKey::Tab)),
        Step::Input(text(TextEvent::Commit("21".into()))),
        Step::View(view(true)),
        Step::Input(key(NamedKey::Enter)),
        Step::Input(key(NamedKey::ArrowUp)),
        Step::Input(key(NamedKey::Tab)),
        Step::Input(key(NamedKey::Space)),
        Step::Input(key(NamedKey::Tab)),
        Step::Input(key(NamedKey::ArrowRight)),
        Step::Input(key(NamedKey::Tab)),
        Step::Input(key(NamedKey::Enter)),
        Step::Input(key(NamedKey::ArrowDown)),
        Step::View(view(true)),
        Step::Input(key(NamedKey::Enter)),
        Step::Input(key(NamedKey::Tab)),
        Step::Input(key(NamedKey::Space)),
        Step::Input(moved(60.0, 20.0)),
        Step::View(view(false)),
        Step::Update,
    ]
}

#[test]
fn the_plugin_answers_as_the_native_panel_to_the_bit() {
    let (mut plugin, mut native) = panels();
    let mut lengths = Lengths::base();
    for (n, step) in steps().into_iter().enumerate() {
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

/// The native panel after every step but the last update.
fn driven() -> Form {
    let mut native = form(&Settings::new()).unwrap();
    let mut lengths = Lengths::base();
    for step in steps() {
        match step {
            Step::Theme(values) => lengths = values.lengths(),
            Step::View(view) => {
                native.view(&view, &lengths, &HalfEm).unwrap();
            }
            Step::Input(event) => {
                native.input(&event, &lengths, &HalfEm).unwrap();
            }
            Step::Update => {}
        }
    }
    native
}

#[test]
fn the_steps_fill_in_the_form_and_apply_wakes_the_node_with_the_period() {
    let mut native = driven();
    let values = &native.values;
    assert_eq!(values.name, "か", "composed and committed");
    assert_eq!(
        values.period.to_bits(),
        22.0_f64.to_bits(),
        "typed 21, then up one"
    );
    assert!(values.bands, "ticked");
    assert_eq!((values.timeframe, values.source), (1, 1), "chosen");
    let written = update(&mut native, 1);
    let Some(Some(Change::Reset(period))) = written.first().map(|changes| changes.first()) else {
        panic!("{written:?}");
    };
    assert_eq!(
        period.column("period").map(|column| &column.values),
        Some(&ColumnValues::F64(vec![22.0]))
    );
    assert_eq!(update(&mut native, 2), [Vec::new()], "nothing new");
}

#[test]
fn space_on_apply_wakes_the_node_and_nothing_else_does() {
    let mut native = form(&Settings::new()).unwrap();
    let lengths = Lengths::base();
    native.view(&view(true), &lengths, &HalfEm).unwrap();
    assert_eq!(update(&mut native, 0), [Vec::new()], "nothing applied yet");
    for _ in 0..6 {
        let tabbed = native
            .input(&key(NamedKey::Tab), &lengths, &HalfEm)
            .unwrap();
        assert!(!tabbed.wake, "moving focus");
    }
    let applied = native
        .input(&key(NamedKey::Space), &lengths, &HalfEm)
        .unwrap();
    assert_eq!(
        applied,
        Handled {
            used: true,
            redraw: true,
            wake: true,
            cursor: Cursor::Arrow,
        }
    );
    let viewed = native.view(&view(true), &lengths, &HalfEm).unwrap();
    assert_eq!(viewed.title, "Form");
    let labels: Vec<&str> = viewed
        .commands
        .iter()
        .filter_map(|command| {
            if let Command::Text { content, .. } = command {
                Some(content.as_str())
            } else {
                None
            }
        })
        .collect();
    assert!(
        labels.contains(&"Apply") && labels.contains(&"Period"),
        "{labels:?}"
    );
}

#[test]
fn the_cursor_follows_the_widget_under_the_pointer() {
    let mut native = form(&Settings::new()).unwrap();
    let lengths = Lengths::base();
    native.view(&view(true), &lengths, &HalfEm).unwrap();
    // The labels are 54 wide at most, so the controls start at 62.
    let over = |native: &mut Form, x, y| native.input(&moved(x, y), &lengths, &HalfEm).unwrap();
    assert_eq!(
        over(&mut native, 100.0, 10.0).cursor,
        Cursor::Text,
        "the name field"
    );
    assert_eq!(
        over(&mut native, 70.0, 66.0).cursor,
        Cursor::Hand,
        "the checkbox"
    );
    assert_eq!(
        over(&mut native, 5.0, 10.0).cursor,
        Cursor::Arrow,
        "a label"
    );
    assert_eq!(
        super::abi_cursor(achart_ui::Cursor::ResizeLeftRight),
        Cursor::ResizeLeftRight,
        "column resize cursor"
    );
}

#[test]
fn the_node_has_one_output_of_the_period_and_no_inputs() {
    let native = form(&Settings::new()).unwrap();
    let expected = Schema {
        columns: vec![ColumnSpec::new("period", ColumnType::F64)],
        key: None,
        tags: Vec::new(),
    };
    assert_eq!(native.outputs(), [expected]);
    assert!(native.inputs().is_empty());
}

#[test]
fn the_swatch_takes_the_colour_of_its_setting_in_the_bottom_right_corner() {
    let swatch = |settings: &Settings| {
        let mut native = form(settings).unwrap();
        let viewed = native.view(&view(true), &Lengths::base(), &HalfEm).unwrap();
        viewed.commands.last().cloned().unwrap()
    };
    let corner = vec![Rect {
        x: 308.0,
        y: 228.0,
        width: 12.0,
        height: 12.0,
    }];
    let cases = [
        (
            Settings::new(),
            Paint::Token(ColorToken::Accent),
            "no setting",
        ),
        (
            Settings::new().with("swatch", "#102030"),
            Paint::Color(Color::rgb(0x10, 0x20, 0x30)),
            "a hex colour",
        ),
    ];
    for (settings, color, case) in cases {
        let expected = Command::FillRects {
            color,
            rects: corner.clone(),
        };
        assert_eq!(swatch(&settings), expected, "{case}");
    }
    let refused = form(&Settings::new().with("swatch", "teal")).map(|_| ());
    assert_eq!(refused, Err("swatch isn't a colour".into()));
}

/// The primary modifier of every platform with the letter `letter`, as `achart-ui` reads a
/// copy or a cut.
fn primary_chord(letter: &str) -> Event {
    let modifiers = Modifiers {
        control: true,
        meta: true,
        ..Modifiers::NONE
    };
    Event::Input(Input::Key(KeyEvent {
        key: KeyName::Character(letter.into()),
        unmodified: KeyName::Character(letter.into()),
        state: KeyState::Pressed,
        modifiers,
    }))
}

/// Types "btc" into the name field of the panel in `host`, selects it and presses the
/// command key with `letter`, and returns the panel.
fn select_all_and_press(host: &TestHost, letter: &str) -> TestPanel {
    let mut plugin = panel_in(host);
    plugin.panel.view(view(true)).unwrap();
    for event in [
        key(NamedKey::Tab),
        text(TextEvent::FocusGained),
        text(TextEvent::Commit("btc".into())),
        primary_chord("a"),
        primary_chord(letter),
    ] {
        plugin.panel.input(event).unwrap();
    }
    plugin
}

#[test]
fn a_copy_or_a_cut_in_the_field_goes_to_the_clipboard() {
    for letter in ["c", "x"] {
        let host = TestHost::default();
        let _plugin = select_all_and_press(&host, letter);
        assert_eq!(
            host.clipboard.borrow().text.as_deref(),
            Some("btc"),
            "the command key with {letter}"
        );
    }
}

#[test]
fn without_the_clipboard_permission_a_copy_is_logged_and_the_clipboard_left_alone() {
    let host = TestHost {
        approved: Some(Vec::new()),
        ..TestHost::default()
    };
    let _plugin = select_all_and_press(&host, "c");
    assert_eq!(host.clipboard.borrow().text, None);
    let logged: Vec<String> = host
        .logs
        .take()
        .into_iter()
        .map(|line| line.message)
        .collect();
    assert_eq!(
        logged,
        ["couldn't copy: the plugin wasn't granted the clipboard permission"]
    );
}
