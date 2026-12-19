//! Tests of Inspect on a pane's drawings: from a point to the drawing, its tool, its tokens
//! and the colour the user picked for it (ADR 0093).

use achart_core::{Drawing, DrawingId, Graph};
use achart_draw::input::{Button, Input, Modifiers, PointerAction, PointerEvent};
use achart_draw::inspect::Probe;
use achart_draw::text::{Measure, Metrics, Run};
use achart_draw::theme::{ColorToken, DashToken, LengthToken, Mode, Theme, Token};
use achart_draw::{Color, Point};
use alloc::borrow::ToOwned;
use alloc::vec::Vec;

use super::super::Editor;
use super::{InspectedDrawing, Marked, drawing_at};
use crate::tests::{PANE_0, at, charted, frame, plot};
use crate::{ChartPoint, Tool, Trendline, TrendlineState};

/// A colour no token has, as a user picks one.
const PICKED: Color = Color::rgb(3, 4, 5);

/// Measures nothing: trendlines draw no text.
struct NoText;

impl Measure for NoText {
    fn measure(&self, _run: &Run<'_>) -> Metrics {
        Metrics {
            advance: 0.0,
            ascent: 0.0,
            descent: 0.0,
            boundaries: Vec::new(),
        }
    }
}

/// A trendline from `start` to `end`, in `color` if given.
fn line(start: ChartPoint, end: ChartPoint, color: Option<Color>) -> Drawing {
    Drawing {
        tool: Trendline::KIND.to_owned(),
        state: TrendlineState { start, end, color }.encode(),
        placement: PANE_0,
    }
}

/// What `editor` finds at `(x, y)` of the graph's drawings, drawn with the trendline tool.
fn inspect(editor: &Editor, graph: &Graph, (x, y): (f32, f32)) -> Option<InspectedDrawing> {
    let theme = Theme::new(Mode::Dark);
    let probe = Probe {
        theme: &theme,
        measure: &NoText,
        tolerance: 2.0,
    };
    let tools: [&dyn Tool; 1] = [&Trendline];
    let frame = frame();
    editor
        .inspect(graph, &tools, (&plot(&frame), Point::new(x, y)), &probe)
        .unwrap()
}

/// The drawing tokens a plain trendline draws with after its colour.
fn width_and_dash() -> [Token; 2] {
    [LengthToken::DrawingWidth.into(), DashToken::Drawing.into()]
}

/// A graph with the line from pixel (100, 800) to (300, 600), in `color` if given.
fn one_line(color: Option<Color>) -> (Graph, DrawingId) {
    let mut graph = charted(0);
    let id = graph
        .add_drawing(line(at(100, 200.0), at(300, 400.0), color))
        .unwrap();
    (graph, id)
}

#[test]
fn a_drawing_pixel_names_the_drawing_its_tool_and_its_tokens() {
    let (graph, id) = one_line(None);
    let editor = Editor::new(5.0);
    let found = inspect(&editor, &graph, (200.0, 700.0)).unwrap();
    assert_eq!(found.drawing, Some(id));
    assert_eq!(found.tool, Trendline::KIND);
    let [width, dash] = width_and_dash();
    assert_eq!(found.tokens, [ColorToken::Drawing.into(), width, dash]);
    assert_eq!(found.picked, None, "the theme's colour");
    assert_eq!(
        inspect(&editor, &graph, (200.0, 600.0)),
        None,
        "off the line"
    );
}

#[test]
fn a_colour_the_user_picked_is_named_in_place_of_a_token() {
    let (graph, id) = one_line(Some(PICKED));
    let found = inspect(&Editor::new(5.0), &graph, (200.0, 700.0)).unwrap();
    assert_eq!(found.drawing, Some(id));
    assert_eq!(found.picked, Some(PICKED));
    assert_eq!(found.tokens, width_and_dash(), "no colour token");
}

#[test]
fn the_drawing_drawn_last_is_on_top_where_two_cross() {
    let (mut graph, _first) = one_line(None);
    let second = graph
        .add_drawing(line(at(100, 400.0), at(300, 200.0), Some(PICKED)))
        .unwrap();
    let found = inspect(&Editor::new(5.0), &graph, (200.0, 700.0)).unwrap();
    assert_eq!(found.drawing, Some(second), "the later drawing");
    assert_eq!(found.picked, Some(PICKED));
}

/// Sends `input` to `editor` on the graph's pane, with the trendline tool.
fn send(editor: &mut Editor, graph: &mut Graph, input: &Input) {
    let tools: [&dyn Tool; 1] = [&Trendline];
    let frame = frame();
    editor.handle(input, graph, &tools, &plot(&frame)).unwrap();
}

/// A primary press, then its release, at `(x, y)`.
fn click(x: f32, y: f32) -> [Input; 2] {
    [
        pointer(PointerAction::Pressed(Button::Primary), x, y),
        pointer(PointerAction::Released(Button::Primary), x, y),
    ]
}

#[test]
fn a_selected_drawings_handle_names_the_drawing() {
    let (mut graph, id) = one_line(Some(PICKED));
    let mut editor = Editor::new(5.0);
    // A click on the line selects it, and its handles show.
    for input in click(200.0, 700.0) {
        send(&mut editor, &mut graph, &input);
    }
    let handle = inspect(&editor, &graph, (100.0, 800.0)).unwrap();
    assert_eq!(handle.drawing, Some(id));
    assert_eq!(handle.tokens, [ColorToken::HandleFill.into()]);
    assert_eq!(handle.picked, None, "a handle has the theme's colours");
}

#[test]
fn a_new_drawing_being_placed_names_its_tool_and_no_drawing() {
    let (mut graph, _) = one_line(None);
    let mut editor = Editor::new(5.0);
    editor.arm(Trendline::KIND);
    let press = pointer(PointerAction::Pressed(Button::Primary), 400.0, 300.0);
    send(&mut editor, &mut graph, &press);
    send(
        &mut editor,
        &mut graph,
        &pointer(PointerAction::Moved, 500.0, 300.0),
    );
    let placing = inspect(&editor, &graph, (450.0, 300.0)).unwrap();
    assert_eq!(placing.drawing, None, "not in the graph yet");
    assert_eq!(placing.tool, Trendline::KIND);
}

#[test]
fn an_inspect_draw_draws_what_a_normal_draw_draws_and_marks_each_drawing() {
    let (mut graph, first) = one_line(None);
    let second = graph
        .add_drawing(line(at(100, 400.0), at(300, 200.0), None))
        .unwrap();
    let editor = Editor::new(5.0);
    let tools: [&dyn Tool; 1] = [&Trendline];
    let frame = frame();
    let plot = plot(&frame);
    let drawn = editor.draw(&graph, &tools, &plot).unwrap();
    let mut marks = Vec::new();
    let inspected = editor
        .draw_marked(&graph, &tools, &plot, Some(&mut marks))
        .unwrap();
    assert_eq!(inspected, drawn, "the same layer");
    assert_eq!(
        marks,
        [(0, Marked::Drawing(first)), (1, Marked::Drawing(second))]
    );
}

#[test]
fn a_drawing_that_drew_nothing_gives_way_to_the_next_at_its_index() {
    let marks = [
        (0, Marked::Drawing(DrawingId(1))),
        (0, Marked::Drawing(DrawingId(2))),
        (3, Marked::Placing),
    ];
    let cases = [
        (
            0,
            Some(Marked::Drawing(DrawingId(2))),
            "the later of two at one index",
        ),
        (
            2,
            Some(Marked::Drawing(DrawingId(2))),
            "before the next mark",
        ),
        (3, Some(Marked::Placing), "the drawing being placed"),
    ];
    for (index, expected, case) in cases {
        assert_eq!(drawing_at(&marks, index), expected, "{case}");
    }
    assert_eq!(
        drawing_at(&[(1, Marked::Placing)], 0),
        None,
        "before every mark"
    );
}

/// A pointer event of `action` at `(x, y)`.
fn pointer(action: PointerAction, x: f32, y: f32) -> Input {
    Input::Pointer(PointerEvent {
        action,
        point: Point::new(x, y),
        modifiers: Modifiers::default(),
    })
}
