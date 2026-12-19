use std::rc::Rc;

use achart_host_wasmtime::testing::{
    Measure, Metrics, PanelCallError, Run, TestHost, TestPanel, exact_text, plugin_panel_in,
};
use achart_sdk::core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Input, Node, Rng,
    Schema, Timestamp,
};
use achart_sdk::draw::input::{
    Button, Input as Event, Key, KeyEvent, KeyState, Modifiers, PointerAction, PointerEvent,
    TextEvent,
};
use achart_sdk::draw::text::Boundary;
use achart_sdk::draw::theme::{LengthToken, Lengths};
use achart_sdk::draw::{Command, Point, Rect};
use achart_sdk::panel::{Cursor, Event as PanelEvent, Handled, ThemeValues, View};
use achart_sdk::{Panel, Settings, SettingsCodec};

use super::{SHOWN, Sparkline, sparkline};

/// Fuel for each request and message, far more than any of them takes.
const FUEL: u64 = 1_000_000_000;

/// Measures every character as half the size wide. The sparkline measures nothing, so this
/// only fills the harness's slot.
struct HalfEm;

impl Measure for HalfEm {
    fn measure(&self, run: &Run<'_>) -> Metrics {
        let advance = run.size / 2.0 * 4.0;
        Metrics {
            advance,
            ascent: run.size * 0.75,
            descent: run.size * 0.25,
            boundaries: vec![Boundary { offset: 0, x: 0.0 }],
        }
    }
}

/// A panel where, with the base medium space of 8 pixels, the line's frame is at (8, 8),
/// 190 by 64, and its 20 closes are 10 pixels apart.
fn view(focused: bool) -> View {
    View {
        width: 206.0,
        height: 80.0,
        step: 1,
        focused,
    }
}

const FRAME: Rect = Rect {
    x: 8.0,
    y: 8.0,
    width: 190.0,
    height: 64.0,
};

/// A theme with a wider gap than the base.
fn theme() -> ThemeValues {
    ThemeValues {
        lengths: vec![(LengthToken::MediumSpace.name().into(), 10.0)],
        ..ThemeValues::default()
    }
}

fn pointer(action: PointerAction, x: f32, y: f32) -> PanelEvent {
    PanelEvent::Input(Event::Pointer(PointerEvent {
        action,
        point: Point::new(x, y),
        modifiers: Modifiers::NONE,
    }))
}

fn press(x: f32, y: f32) -> PanelEvent {
    pointer(PointerAction::Pressed(Button::Primary), x, y)
}

fn moved(x: f32, y: f32) -> PanelEvent {
    pointer(PointerAction::Moved, x, y)
}

fn release(x: f32, y: f32) -> PanelEvent {
    pointer(PointerAction::Released(Button::Primary), x, y)
}

/// Bars whose closes are `closes`, from time `first`.
fn bars(first: i64, closes: &[f64]) -> Dataset {
    let times = (first..).take(closes.len()).map(Timestamp).collect();
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("close", ColumnValues::F64(closes.to_vec())),
        ],
        Some("time"),
    )
    .unwrap()
}

/// Closes 0, 1, 2 and on, `count` of them.
fn rising(count: u32) -> Vec<f64> {
    (0..count).map(f64::from).collect()
}

/// Updates `node` with one input and returns what it wrote.
fn update(
    node: &mut dyn Node,
    now: i64,
    dataset: &Dataset,
    changes: &[Change],
) -> Vec<Vec<Change>> {
    let mut rng = Rng::new(1);
    let mut context = Context::new(Timestamp(now), &mut rng, now == 0);
    node.update(&mut context, &[Input { dataset, changes }])
        .unwrap()
}

/// How far back an update wrote that the line ends, or `None` if it wrote nothing.
fn written_back(written: &[Vec<Change>]) -> Option<i64> {
    let [changes] = written else {
        panic!("one output: {written:?}");
    };
    let Some(Change::Reset(back)) = changes.first() else {
        return None;
    };
    let Some(ColumnValues::I64(back)) = back.column("back").map(|column| &column.values) else {
        panic!("{back:?}");
    };
    back.first().copied()
}

/// A sparkline that has seen `closes` and drawn once.
fn drawn(closes: &[f64]) -> Sparkline {
    let mut native = sparkline(&Settings::new()).unwrap();
    let bars = bars(0, closes);
    update(&mut native, 0, &bars, &[Change::Reset(bars.clone())]);
    native.view(&view(true), &Lengths::base(), &HalfEm).unwrap();
    native
}

/// The points of the line the sparkline draws.
fn line(native: &mut Sparkline, lengths: &Lengths) -> Vec<Point> {
    let viewed = native.view(&view(true), lengths, &HalfEm).unwrap();
    let Some(Command::Polyline { points, .. }) = viewed.commands.get(1) else {
        panic!("{viewed:?}");
    };
    points.clone()
}

fn input(native: &mut Sparkline, event: &PanelEvent) -> Handled {
    native.input(event, &Lengths::base(), &HalfEm).unwrap()
}

/// A message to both panels, in order.
enum Step {
    Theme(ThemeValues),
    View(View),
    Input(PanelEvent),
    Update(Dataset, Vec<Change>),
}

/// The wasm panel and its native twin, and the lengths of the last Theme.
struct Twins {
    plugin: TestPanel,
    native: Sparkline,
    lengths: Lengths,
}

impl Twins {
    fn new() -> Self {
        let wasm = achart_host_wasmtime::build_plugin!().unwrap();
        let encoded = Settings::new().encode().unwrap();
        let host = TestHost::default();
        Self {
            plugin: plugin_panel_in(&host, &wasm, &encoded, FUEL, Rc::new(HalfEm)).unwrap(),
            native: sparkline(&Settings::new()).unwrap(),
            lengths: Lengths::base(),
        }
    }

    /// What each panel answers to `step`, the `n`th, as text.
    fn answer(&mut self, n: usize, step: Step) -> (String, String) {
        let Self {
            plugin,
            native,
            lengths,
        } = self;
        match step {
            Step::Theme(values) => {
                *lengths = values.lengths();
                (
                    exact_text(&plugin.panel.theme(values)),
                    exact_text(&Ok::<(), PanelCallError>(())),
                )
            }
            Step::View(view) => (
                exact_text(&plugin.panel.view(view)),
                exact_text(
                    &native
                        .view(&view, lengths, &HalfEm)
                        .map_err(PanelCallError::Plugin),
                ),
            ),
            Step::Input(event) => (
                exact_text(&plugin.panel.input(event.clone())),
                exact_text(
                    &native
                        .input(&event, lengths, &HalfEm)
                        .map_err(PanelCallError::Plugin),
                ),
            ),
            Step::Update(dataset, changes) => {
                let now = i64::try_from(n).unwrap();
                (
                    exact_text(&update(&mut plugin.node, now, &dataset, &changes)),
                    exact_text(&update(native, now, &dataset, &changes)),
                )
            }
        }
    }
}

/// Bars, a drag that pans back and past the first close, a theme change, a drag past the
/// latest, and another bar.
fn steps() -> Vec<Step> {
    let first = bars(0, &rising(30));
    let longer = bars(0, &rising(31));
    vec![
        Step::Update(first.clone(), vec![Change::Reset(first)]),
        Step::View(view(true)),
        Step::Input(moved(50.0, 40.0)),
        Step::Input(press(50.0, 40.0)),
        Step::Input(moved(83.0, 40.0)),
        Step::View(view(true)),
        Step::Input(moved(500.0, 90.0)),
        Step::Input(release(500.0, 90.0)),
        Step::View(view(true)),
        Step::Theme(theme()),
        Step::View(view(false)),
        Step::Input(press(20.0, 20.0)),
        Step::Input(moved(-200.0, 20.0)),
        Step::Input(release(-200.0, 20.0)),
        Step::Update(longer, vec![Change::Append(bars(30, &[30.0]))]),
        Step::View(view(true)),
        Step::Input(PanelEvent::Text(TextEvent::FocusGained)),
    ]
}

#[test]
fn the_plugin_answers_as_the_native_panel_to_the_bit() {
    let mut twins = Twins::new();
    for (n, step) in steps().into_iter().enumerate() {
        let (from_wasm, from_native) = twins.answer(n, step);
        assert_eq!(from_wasm, from_native, "step {n}");
    }
    assert_eq!(twins.native.back, 0, "panned back to the latest");
    assert_eq!(twins.native.closes.len(), 31);
}

#[test]
fn the_view_draws_the_frame_and_the_last_closes_from_bottom_to_top() {
    let mut native = drawn(&rising(30));
    let viewed = native.view(&view(true), &Lengths::base(), &HalfEm).unwrap();
    assert_eq!(viewed.title, "Sparkline");
    assert_eq!((&viewed.text_area, &viewed.popover), (&None, &None));
    let Some(Command::StrokeRects { rects, .. }) = viewed.commands.first() else {
        panic!("{viewed:?}");
    };
    assert_eq!(rects, &[FRAME]);
    let points = line(&mut native, &Lengths::base());
    assert_eq!(points.len(), SHOWN);
    assert_eq!(points.first(), Some(&Point::new(8.0, 72.0)), "close 10");
    assert_eq!(
        points.get(1),
        Some(&Point::new(18.0, 68.631_58)),
        "close 11"
    );
    assert_eq!(points.last(), Some(&Point::new(198.0, 8.0)), "close 29");
}

#[test]
fn equal_closes_run_across_the_middle() {
    let mut native = drawn(&[5.0, 5.0, 5.0]);
    let points = line(&mut native, &Lengths::base());
    assert_eq!(
        points,
        [
            Point::new(8.0, 40.0),
            Point::new(18.0, 40.0),
            Point::new(28.0, 40.0)
        ]
    );
}

#[test]
fn a_drag_pans_a_bar_a_step_and_stops_at_the_first_and_the_latest() {
    let mut native = drawn(&rising(30));
    assert_eq!(
        input(&mut native, &press(50.0, 40.0)),
        Handled {
            used: true,
            redraw: false,
            wake: false,
            cursor: Cursor::ResizeLeftRight,
        }
    );
    let small = input(&mut native, &moved(59.0, 40.0));
    assert!(small.used && !small.redraw, "less than a step: {small:?}");
    assert_eq!(native.back, 0);
    let two = input(&mut native, &moved(75.0, 0.0));
    assert!(two.used && two.redraw, "{two:?}");
    assert_eq!(native.back, 2, "two and a half steps right");
    assert_eq!(native.shown().first(), Some(&8.0));
    input(&mut native, &moved(1000.0, 40.0));
    assert_eq!(native.back, 10, "as far as the first close");
    assert_eq!(native.shown(), rising(20));
    input(&mut native, &moved(-1000.0, 40.0));
    assert_eq!(native.back, 0, "as far as the latest");
    input(&mut native, &moved(75.0, 40.0));
    assert_eq!(
        input(&mut native, &release(75.0, 40.0)),
        Handled {
            used: true,
            wake: true,
            ..Handled::default()
        },
        "the line moved, so the node writes where"
    );
    let after = input(&mut native, &moved(200.0, 40.0));
    assert_eq!(after, Handled::default(), "off the line with no drag");
    assert_eq!(native.back, 2, "a move after the release doesn't pan");
}

#[test]
fn only_a_primary_press_on_the_line_starts_a_drag() {
    let mut native = drawn(&rising(30));
    let over = input(&mut native, &moved(8.0, 8.0));
    assert_eq!(over.cursor, Cursor::ResizeLeftRight, "the frame's corner");
    assert!(!over.used);
    for outside in [(7.9, 40.0), (198.0, 40.0), (50.0, 7.9), (50.0, 72.0)] {
        let pressed = input(&mut native, &press(outside.0, outside.1));
        assert_eq!(pressed, Handled::default(), "{outside:?}");
    }
    let secondary = pointer(PointerAction::Pressed(Button::Secondary), 50.0, 40.0);
    assert_eq!(input(&mut native, &secondary), Handled::default());
    input(&mut native, &moved(150.0, 40.0));
    assert_eq!(native.back, 0, "no drag started");
    let stray = input(&mut native, &release(50.0, 40.0));
    assert_eq!(stray, Handled::default(), "a release without a drag");
    let mut unseen = sparkline(&Settings::new()).unwrap();
    assert_eq!(
        input(&mut unseen, &press(50.0, 40.0)),
        Handled::default(),
        "before its first View it doesn't know where the line is"
    );
}

#[test]
fn a_press_during_a_drag_starts_another_whose_release_was_lost() {
    let mut native = drawn(&rising(30));
    input(&mut native, &press(50.0, 40.0));
    input(&mut native, &moved(70.0, 40.0));
    assert_eq!(native.back, 2);
    let again = input(&mut native, &press(100.0, 40.0));
    assert!(again.used, "{again:?}");
    input(&mut native, &moved(130.0, 40.0));
    assert_eq!(
        native.back, 5,
        "three steps on from where the second drag started"
    );
}

#[test]
fn keys_and_text_go_on() {
    let mut native = drawn(&rising(30));
    let key = PanelEvent::Input(Event::Key(KeyEvent {
        key: Key::Character("k".into()),
        unmodified: Key::Character("k".into()),
        state: KeyState::Pressed,
        modifiers: Modifiers::NONE,
    }));
    assert_eq!(input(&mut native, &key), Handled::default());
    let commit = PanelEvent::Text(TextEvent::Commit("k".into()));
    assert_eq!(input(&mut native, &commit), Handled::default());
}

#[test]
fn a_theme_lays_the_line_out_again_from_the_closes_it_has() {
    let mut native = drawn(&rising(30));
    input(&mut native, &press(50.0, 40.0));
    input(&mut native, &moved(70.0, 40.0));
    let base = line(&mut native, &Lengths::base());
    let themed = line(&mut native, &theme().lengths());
    assert_eq!(themed.first(), Some(&Point::new(10.0, 70.0)));
    assert_eq!(themed.last(), Some(&Point::new(196.0, 10.0)));
    assert_ne!(base, themed);
    assert_eq!((native.closes.len(), native.back), (30, 2));
}

#[test]
fn an_update_without_changes_keeps_the_closes_and_fewer_closes_bring_the_line_forward() {
    let mut native = drawn(&rising(30));
    input(&mut native, &press(50.0, 40.0));
    input(&mut native, &moved(200.0, 40.0));
    assert_eq!(native.back, 10);
    update(&mut native, 1, &bars(0, &[1.0]), &[]);
    assert_eq!(native.closes.len(), 30, "nothing changed");
    let fewer = bars(0, &rising(25));
    update(&mut native, 2, &fewer, &[Change::Reset(fewer.clone())]);
    assert_eq!(native.back, 5, "as far back as 25 closes go");
    let other = Dataset::new(
        vec![Column::new("open", ColumnValues::F64(vec![1.0]))],
        None,
    )
    .unwrap();
    update(&mut native, 3, &other, &[Change::Reset(other.clone())]);
    assert!(native.closes.is_empty(), "bars without closes");
}

#[test]
fn the_node_takes_bars_and_writes_how_far_back_the_line_ends() {
    let native = sparkline(&Settings::new()).unwrap();
    assert_eq!(
        native.inputs(),
        [Schema {
            columns: vec![ColumnSpec::new("close", ColumnType::F64)],
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        }]
    );
    assert_eq!(
        native.outputs(),
        [Schema {
            columns: vec![ColumnSpec::new("back", ColumnType::I64)],
            key: None,
            tags: Vec::new(),
        }]
    );
}

#[test]
fn a_drag_that_moved_the_line_wakes_the_node_to_write_where_it_ends() {
    let mut native = sparkline(&Settings::new()).unwrap();
    let closes = bars(0, &rising(30));
    let first = update(&mut native, 0, &closes, &[Change::Reset(closes.clone())]);
    assert_eq!(
        written_back(&first),
        Some(0),
        "the first update writes the latest"
    );
    assert_eq!(
        written_back(&update(&mut native, 1, &closes, &[])),
        None,
        "once"
    );
    native.view(&view(true), &Lengths::base(), &HalfEm).unwrap();
    for (x, wakes) in [(50.0, false), (80.0, true)] {
        input(&mut native, &press(50.0, 40.0));
        input(&mut native, &moved(x, 40.0));
        assert_eq!(input(&mut native, &release(x, 40.0)).wake, wakes, "to {x}");
    }
    let written = update(&mut native, 2, &closes, &[]);
    assert_eq!(written_back(&written), Some(3), "three steps right");
    let fewer = bars(0, &rising(21));
    let written = update(&mut native, 3, &fewer, &[Change::Reset(fewer.clone())]);
    assert_eq!(
        written_back(&written),
        Some(1),
        "as far back as 21 closes go"
    );
}

#[test]
fn a_line_with_no_width_doesnt_pan() {
    let mut native = drawn(&rising(30));
    input(&mut native, &press(50.0, 40.0));
    // The panel shrinks to its margins during the drag, so the line's steps have no width.
    let narrow = View {
        width: 16.0,
        ..view(true)
    };
    native.view(&narrow, &Lengths::base(), &HalfEm).unwrap();
    let moved = input(&mut native, &moved(80.0, 40.0));
    assert!(moved.used && !moved.redraw, "{moved:?}");
    assert_eq!(native.back, 0);
}
