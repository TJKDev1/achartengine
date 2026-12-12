//! Tests of the editor: creating, selecting, dragging and deleting drawings, and undoing it.

use super::{Editor, Response};
use crate::tests::{at, frame};
use crate::{Look, Tool, ToolError, Trendline, TrendlineState};
use achart_core::{Drawing, DrawingId, Graph, Node, NodeDescription, NodeError};
use achart_draw::Point;
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, PointerEvent,
    WheelDelta, WheelEvent,
};
use achart_view::Target;
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// A pointer event at `(x, y)`.
fn pointer(action: PointerAction, x: f32, y: f32) -> Input {
    Input::Pointer(PointerEvent {
        action,
        point: Point::new(x, y),
        modifiers: Modifiers::default(),
    })
}

fn press(x: f32, y: f32) -> Input {
    pointer(PointerAction::Pressed(Button::Primary), x, y)
}

fn move_to(x: f32, y: f32) -> Input {
    pointer(PointerAction::Moved, x, y)
}

fn release(x: f32, y: f32) -> Input {
    pointer(PointerAction::Released(Button::Primary), x, y)
}

fn key(key: NamedKey) -> Input {
    Input::Key(KeyEvent {
        key: Key::Named(key),
        unmodified: Key::Named(key),
        state: KeyState::Pressed,
        modifiers: Modifiers::default(),
    })
}

/// A factory for undos, which never need to build a node here.
fn no_nodes(description: &NodeDescription) -> Result<Box<dyn Node>, NodeError> {
    Err(NodeError {
        message: description.kind.clone(),
    })
}

/// An editor with a tolerance of 5 pixels, a graph and the trendline tool.
struct Chart {
    editor: Editor,
    graph: Graph,
    trendline: Trendline,
}

impl Chart {
    fn new() -> Self {
        Self {
            editor: Editor::new(5.0),
            graph: Graph::new(),
            trendline: Trendline,
        }
    }

    /// A chart with the line from (100, 200) to (300, 400) on it, which is at pixels
    /// (100, 800) to (300, 600), and nothing to undo.
    fn with_line() -> (Self, DrawingId) {
        let mut chart = Self::new();
        let id = chart
            .graph
            .add_drawing(line(at(100, 200.0), at(300, 400.0)));
        chart.graph.set_undo_limit(0);
        chart.graph.set_undo_limit(10);
        (chart, id)
    }

    fn send(&mut self, input: &Input) -> Result<Response, ToolError> {
        let tools: [&dyn Tool; 1] = [&self.trendline];
        self.editor.handle(input, &mut self.graph, &tools, &frame())
    }

    /// Sends each of `inputs`, which must all succeed, and returns the last response.
    fn send_all(&mut self, inputs: &[Input]) -> Response {
        let mut last = Response::Ignored;
        for input in inputs {
            last = self.send(input).unwrap();
        }
        last
    }

    /// Each trendline in the graph, in draw order.
    fn lines(&self) -> Vec<TrendlineState> {
        self.graph
            .drawings()
            .map(|(_, drawing)| TrendlineState::decode(&drawing.state).unwrap())
            .collect()
    }

    fn undo(&mut self) -> bool {
        self.graph.undo(&mut no_nodes).unwrap().is_step()
    }

    fn draw(&self) -> super::Layer {
        let tools: [&dyn Tool; 1] = [&self.trendline];
        self.editor.draw(&self.graph, &tools, &frame()).unwrap()
    }
}

/// A trendline drawing from `start` to `end`.
fn line(start: crate::ChartPoint, end: crate::ChartPoint) -> Drawing {
    Drawing {
        tool: Trendline::KIND.to_owned(),
        state: TrendlineState {
            start,
            end,
            color: None,
        }
        .encode(),
    }
}

#[test]
fn dragging_with_the_tool_armed_creates_a_line() {
    let mut chart = Chart::new();
    chart.editor.arm(Trendline::KIND);
    assert_eq!(chart.editor.armed(), Some("trendline"), "armed");
    assert_eq!(
        chart.send_all(&[press(100.0, 800.0), move_to(200.0, 700.0)]),
        Response::Used,
        "the press and the move are the editor's"
    );
    assert_eq!(
        chart.lines(),
        vec![],
        "nothing in the graph during the drag"
    );
    let draft = chart.draw();
    assert_eq!(
        draft.commands,
        chart
            .trendline
            .draw(
                &TrendlineState {
                    start: at(100, 200.0),
                    end: at(200, 300.0),
                    color: None,
                }
                .encode(),
                &frame(),
                Look::Selected,
            )
            .unwrap()
            .commands,
        "the draft is drawn selected"
    );
    assert_eq!(draft.shapes, vec![], "a draft can't be hit");
    assert_eq!(
        chart.send(&release(300.0, 600.0)),
        Ok(Response::Used),
        "released"
    );
    assert_eq!(
        chart.lines(),
        vec![TrendlineState {
            start: at(100, 200.0),
            end: at(300, 400.0),
            color: None,
        }],
        "the line ends where the drag did"
    );
    assert_eq!(
        chart.editor.selected(),
        Some(DrawingId(0)),
        "and is selected"
    );
    assert_eq!(chart.editor.armed(), None, "the tool makes one line");
    assert!(chart.undo(), "the add is one step");
    assert_eq!(chart.lines(), vec![], "and the undo takes it away");
    assert!(!chart.graph.can_undo(), "nothing else was recorded");
}

#[test]
fn two_clicks_create_a_line() {
    let mut chart = Chart::new();
    chart.editor.arm(Trendline::KIND);
    // The release is within the tolerance of the press, so it's a click.
    let first_click = [press(100.0, 800.0), release(103.0, 796.0)];
    assert_eq!(chart.send_all(&first_click), Response::Used, "first click");
    assert_eq!(chart.lines(), vec![], "the line follows the pointer");
    chart.send_all(&[move_to(250.0, 650.0), press(300.0, 600.0)]);
    assert_eq!(
        chart.lines(),
        vec![TrendlineState {
            start: at(100, 200.0),
            end: at(300, 400.0),
            color: None,
        }],
        "the second click places the end"
    );
    assert_eq!(
        chart.send(&release(300.0, 600.0)),
        Ok(Response::Ignored),
        "the second release ends nothing"
    );
}

#[test]
fn a_release_beyond_the_tolerance_ends_a_new_line() {
    let mut chart = Chart::new();
    chart.editor.arm(Trendline::KIND);
    chart.send_all(&[press(100.0, 800.0), release(104.0, 797.0)]);
    assert_eq!(chart.lines().len(), 0, "5 px away is a click");
    let mut chart = Chart::new();
    chart.editor.arm(Trendline::KIND);
    chart.send_all(&[press(100.0, 800.0), release(104.0, 796.0)]);
    assert_eq!(chart.lines().len(), 1, "over 5 px away is a drag");
}

#[test]
fn grabbing_a_handle_moves_that_end_in_one_step() {
    let (mut chart, id) = Chart::with_line();
    let drag = [
        press(302.0, 601.0),
        move_to(305.0, 590.0),
        move_to(312.0, 581.0),
    ];
    assert_eq!(chart.send_all(&drag), Response::Used, "the editor's drag");
    let tools: [&dyn Tool; 1] = [&chart.trendline];
    let layer = chart.editor.draw(&chart.graph, &tools, &frame()).unwrap();
    assert_eq!(
        layer.shapes.get(2).map(|shape| shape.target),
        Some(Target::Handle {
            drawing: id,
            handle: 1
        }),
        "shapes name the drawing and its part"
    );
    chart.send(&release(312.0, 581.0)).unwrap();
    assert_eq!(
        chart.lines(),
        vec![TrendlineState {
            start: at(100, 200.0),
            end: at(310, 420.0),
            color: None,
        }],
        "the end moved as the pointer did, from where it pressed"
    );
    assert_eq!(chart.editor.selected(), Some(id), "the line is selected");
    assert!(chart.undo(), "one step");
    assert_eq!(
        chart.lines(),
        vec![TrendlineState {
            start: at(100, 200.0),
            end: at(300, 400.0),
            color: None,
        }],
        "back where it was"
    );
    assert!(
        !chart.graph.can_undo(),
        "the moves made no steps of their own"
    );
}

#[test]
fn grabbing_the_line_moves_all_of_it() {
    let (mut chart, _) = Chart::with_line();
    chart.send_all(&[press(201.0, 699.0), release(211.0, 689.0)]);
    assert_eq!(
        chart.lines(),
        vec![TrendlineState {
            start: at(110, 210.0),
            end: at(310, 410.0),
            color: None,
        }],
        "both ends moved"
    );
}

#[test]
fn a_click_on_a_line_selects_it_without_an_edit() {
    let (mut chart, id) = Chart::with_line();
    assert_eq!(
        chart.send_all(&[press(200.0, 700.0), release(200.0, 700.0)]),
        Response::Used,
        "the click is the editor's"
    );
    assert_eq!(chart.editor.selected(), Some(id), "selected");
    assert!(!chart.graph.can_undo(), "no edit");
    let layer = chart.draw();
    assert_eq!(
        layer.commands.len(),
        3,
        "a selected line draws its handles too, outlines and fills"
    );
}

#[test]
fn a_press_away_from_every_drawing_is_the_apps() {
    let (mut chart, _) = Chart::with_line();
    assert_eq!(
        chart.send(&press(600.0, 100.0)),
        Ok(Response::Ignored),
        "for panning"
    );
    assert_eq!(
        chart.send(&move_to(610.0, 100.0)),
        Ok(Response::Ignored),
        "moves without a drag are the app's"
    );
}

#[test]
fn a_press_away_from_the_selected_line_unselects_it() {
    let (mut chart, _) = Chart::with_line();
    chart.send_all(&[press(200.0, 700.0), release(200.0, 700.0)]);
    assert_eq!(
        chart.send(&press(600.0, 100.0)),
        Ok(Response::Used),
        "the handles need drawing away"
    );
    assert_eq!(chart.editor.selected(), None, "nothing selected");
    assert_eq!(chart.draw().commands.len(), 1, "the line draws plain");
}

#[test]
fn a_line_its_tool_cannot_read_leaves_the_others_working() {
    let (mut chart, _) = Chart::with_line();
    let broken = chart.graph.add_drawing(Drawing {
        tool: Trendline::KIND.to_owned(),
        state: vec![0xc3],
    });
    let layer = chart.draw();
    assert_eq!(layer.commands.len(), 1, "the good line draws");
    assert_eq!(
        layer.failed,
        vec![(
            broken,
            ToolError::Malformed {
                expected: "an array",
                at: 0
            }
        )],
        "the broken one is reported"
    );
    chart.send_all(&[press(200.0, 700.0), release(200.0, 700.0)]);
    assert_eq!(
        chart.editor.selected(),
        Some(DrawingId(0)),
        "the good one can be grabbed"
    );
}

#[test]
fn two_clicks_on_one_pixel_make_no_line() {
    let mut chart = Chart::new();
    chart.editor.arm(Trendline::KIND);
    chart.send_all(&[
        press(100.0, 800.0),
        release(100.0, 800.0),
        press(100.0, 800.0),
    ]);
    assert_eq!(chart.lines(), vec![], "no line of no length");
    assert_eq!(
        chart.editor.armed(),
        Some("trendline"),
        "the tool stays armed"
    );
    assert!(!chart.graph.can_undo(), "no edit");
}

#[test]
fn delete_removes_the_selected_line_in_one_step() {
    let (mut chart, _) = Chart::with_line();
    assert_eq!(
        chart.send(&key(NamedKey::Delete)),
        Ok(Response::Ignored),
        "nothing selected"
    );
    chart.send_all(&[press(200.0, 700.0), release(200.0, 700.0)]);
    assert_eq!(
        chart.send(&key(NamedKey::Backspace)),
        Ok(Response::Used),
        "Backspace deletes too"
    );
    assert_eq!(chart.lines(), vec![], "gone");
    assert_eq!(chart.editor.selected(), None, "and no longer selected");
    assert!(chart.undo(), "one step");
    assert_eq!(chart.lines().len(), 1, "back");
}

#[test]
fn delete_waits_for_a_drag_to_end() {
    let (mut chart, _) = Chart::with_line();
    chart.send(&press(200.0, 700.0)).unwrap();
    assert_eq!(
        chart.send(&key(NamedKey::Delete)),
        Ok(Response::Ignored),
        "during the drag"
    );
    assert_eq!(chart.lines().len(), 1, "the line stays");
}

#[test]
fn escape_cancels_the_drag_then_the_tool_then_the_selection() {
    let (mut chart, id) = Chart::with_line();
    chart.send_all(&[press(200.0, 700.0), move_to(250.0, 650.0)]);
    chart.editor.arm(Trendline::KIND);
    assert_eq!(
        chart.send(&key(NamedKey::Escape)),
        Ok(Response::Used),
        "drag"
    );
    chart.send(&release(250.0, 650.0)).unwrap();
    assert_eq!(chart.lines().len(), 1, "one line");
    assert_eq!(
        chart.lines().first().map(|line| line.start),
        Some(at(100, 200.0)),
        "where it was"
    );
    assert_eq!(chart.editor.armed(), Some("trendline"), "the tool stays");
    assert_eq!(
        chart.send(&key(NamedKey::Escape)),
        Ok(Response::Used),
        "tool"
    );
    assert_eq!(chart.editor.armed(), None, "the tool is put away");
    assert_eq!(chart.editor.selected(), Some(id), "the line stays selected");
    assert_eq!(
        chart.send(&key(NamedKey::Escape)),
        Ok(Response::Used),
        "selection"
    );
    assert_eq!(chart.editor.selected(), None, "nothing selected");
    assert_eq!(
        chart.send(&key(NamedKey::Escape)),
        Ok(Response::Ignored),
        "nothing left to cancel"
    );
}

#[test]
fn escape_cancels_a_new_line() {
    let mut chart = Chart::new();
    chart.editor.arm(Trendline::KIND);
    chart.send_all(&[press(100.0, 800.0), move_to(200.0, 700.0)]);
    chart.send(&key(NamedKey::Escape)).unwrap();
    assert_eq!(chart.draw().commands, vec![], "no draft");
    chart.send(&release(200.0, 700.0)).unwrap();
    assert_eq!(chart.lines(), vec![], "no line");
}

#[test]
fn an_undone_line_is_no_longer_selected() {
    let (mut chart, _) = Chart::with_line();
    chart.graph.set_undo_limit(10);
    chart.send_all(&[press(200.0, 700.0), release(200.0, 700.0)]);
    chart.graph.remove_drawing(DrawingId(0));
    chart.send(&move_to(1.0, 1.0)).unwrap();
    assert_eq!(chart.editor.selected(), None, "after any event");
}

#[test]
fn a_press_during_a_drag_keeps_dragging() {
    let (mut chart, _) = Chart::with_line();
    chart.send(&press(200.0, 700.0)).unwrap();
    assert_eq!(
        chart.send(&press(220.0, 700.0)),
        Ok(Response::Used),
        "taken"
    );
    chart.send(&release(210.0, 700.0)).unwrap();
    assert_eq!(
        chart.lines().first().map(|line| line.start),
        Some(at(110, 200.0)),
        "the drag from the first press"
    );
}

#[test]
fn other_buttons_keys_and_wheels_are_the_apps() {
    let (mut chart, _) = Chart::with_line();
    let wheel = Input::Wheel(WheelEvent {
        point: Point::new(200.0, 700.0),
        delta: WheelDelta::Lines { x: 0.0, y: 1.0 },
        modifiers: Modifiers::default(),
    });
    let typed = Input::Key(KeyEvent {
        key: Key::Character(String::from("t")),
        unmodified: Key::Character(String::from("t")),
        state: KeyState::Pressed,
        modifiers: Modifiers::default(),
    });
    let released_delete = Input::Key(KeyEvent {
        key: Key::Named(NamedKey::Delete),
        unmodified: Key::Named(NamedKey::Delete),
        state: KeyState::Released,
        modifiers: Modifiers::default(),
    });
    let inputs = [
        pointer(PointerAction::Pressed(Button::Secondary), 200.0, 700.0),
        pointer(PointerAction::Released(Button::Secondary), 200.0, 700.0),
        pointer(PointerAction::Left, 200.0, 700.0),
        release(200.0, 700.0),
        wheel,
        typed,
        released_delete,
        key(NamedKey::Enter),
    ];
    for input in inputs {
        assert_eq!(chart.send(&input), Ok(Response::Ignored), "{input:?}");
    }
    assert_eq!(chart.editor.selected(), None, "nothing selected");
}

#[test]
fn a_tool_the_editor_was_not_given_fails_or_is_skipped() {
    let mut chart = Chart::new();
    chart.editor.arm("fibonacci");
    assert_eq!(
        chart.send(&press(100.0, 800.0)),
        Err(ToolError::UnknownTool(String::from("fibonacci"))),
        "it can't create"
    );
    chart.graph.add_drawing(Drawing {
        tool: String::from("fibonacci"),
        state: vec![1, 2, 3],
    });
    assert_eq!(chart.draw().commands, vec![], "it isn't drawn");
}

#[test]
fn a_drawing_in_progress_needs_its_tool() {
    let (mut chart, _) = Chart::with_line();
    chart.send(&press(200.0, 700.0)).unwrap();
    let tools: [&dyn Tool; 0] = [];
    assert_eq!(
        chart
            .editor
            .handle(&move_to(210.0, 700.0), &mut chart.graph, &tools, &frame()),
        Err(ToolError::UnknownTool(String::from("trendline"))),
        "the drag can't move it"
    );
}

#[test]
fn the_draft_is_drawn_in_place_of_the_line() {
    let (mut chart, _) = Chart::with_line();
    let second = chart.graph.add_drawing(line(at(0, 0.0), at(10, 10.0)));
    chart.send_all(&[press(200.0, 700.0), move_to(220.0, 700.0)]);
    let tools: [&dyn Tool; 1] = [&chart.trendline];
    let layer = chart.editor.draw(&chart.graph, &tools, &frame()).unwrap();
    let moved = chart
        .trendline
        .draw(
            &TrendlineState {
                start: at(120, 200.0),
                end: at(320, 400.0),
                color: None,
            }
            .encode(),
            &frame(),
            Look::Selected,
        )
        .unwrap();
    assert_eq!(
        layer.commands.get(..moved.commands.len()),
        Some(moved.commands.as_slice()),
        "the dragged line first, moved and selected"
    );
    let other = chart
        .trendline
        .draw(
            &TrendlineState {
                start: at(0, 0.0),
                end: at(10, 10.0),
                color: None,
            }
            .encode(),
            &frame(),
            Look::Plain,
        )
        .unwrap();
    assert_eq!(
        layer.commands.get(moved.commands.len()..),
        Some(other.commands.as_slice()),
        "then the other line, plain and where it was"
    );
    assert_eq!(
        layer.shapes.last().map(|shape| shape.target),
        Some(Target::Handle {
            drawing: second,
            handle: 1
        }),
        "each line's shapes carry its id"
    );
}
