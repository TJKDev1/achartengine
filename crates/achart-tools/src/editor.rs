//! The editor: turns input events into new, moved and deleted drawings (ADR 0038).

use achart_core::{AxisId, ChartId, Drawing, DrawingId, DrawingPlacement, Graph, PaneId};
use achart_draw::input::{Button, Input, Key, KeyEvent, KeyState, NamedKey, PointerAction};
use achart_draw::{Command, Point};
use achart_view::{Frame, HitShape, Target, hit_test};
use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;

use crate::{Drag, Look, Part, Tool, ToolError};

mod inspect;

pub use inspect::InspectedDrawing;
use inspect::Marked;

/// Creates, selects, drags and deletes the drawings on one pane of a chart, from input events.
///
/// Call [`handle`](Self::handle) with each event on the pane's plot, and the [`Plot`] it is. A
/// primary press on a drawing selects it and grabs the handle or body under the pointer. With a
/// tool [armed](Self::arm), a press starts a new drawing instead, which the user places by
/// dragging from one end to the other or by clicking at each end. Delete or Backspace removes
/// the selected drawing. Escape cancels the gesture under way, else the armed tool, else the
/// selection.
///
/// A gesture stays on the pane it started on. While one is under way,
/// [`captured`](Self::captured) names that pane, and the host sends every event to its plot, as
/// a pointer capture would, even when the pointer is over another pane. A pointer event with
/// another plot cancels the gesture without an edit.
///
/// During a gesture the editor draws a draft and leaves the graph alone. When the gesture ends
/// it makes one edit, adding the new drawing or setting the dragged one's new state, and none
/// if nothing changed. So each gesture is one undo step and one edit in the journal.
#[derive(Debug)]
pub struct Editor {
    /// How many pixels from a shape a press may be and still grab it.
    tolerance: f64,
    /// The tool the next press starts a drawing with.
    armed: Option<String>,
    /// The selected drawing, whose handles show.
    selected: Option<DrawingId>,
    /// The drawing being created or dragged.
    gesture: Option<Gesture>,
}

/// What the editor did with an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Response {
    /// It used the event, and the chart needs drawing again.
    Used,
    /// It had no use for the event, which the app may use to pan or move the crosshair.
    Ignored,
}

/// The pane of a chart the editor works on, with the frames of its axes (#421).
///
/// The editor draws and edits the drawings on this pane only. A drawing on no axis is placed
/// by the pane's main axis, its first, and a new drawing goes there too, so it follows
/// whichever axis is the main one.
#[derive(Clone, Copy, Debug)]
pub struct Plot<'a> {
    /// The chart.
    pub chart: ChartId,
    /// The pane of the chart.
    pub pane: PaneId,
    /// The frame of the pane's main axis.
    pub frame: &'a Frame,
    /// The frame of each axis of the pane by its id, the main axis among them or not. A
    /// drawing on an axis that isn't here isn't drawn, as one whose tool the editor wasn't
    /// given isn't.
    pub axes: &'a [(AxisId, Frame)],
}

impl<'a> Plot<'a> {
    /// The frame that places a drawing on `axis`, `None` for the main axis.
    fn frame_of(&self, axis: Option<AxisId>) -> Option<&'a Frame> {
        match axis {
            None => Some(self.frame),
            Some(axis) => self
                .axes
                .iter()
                .find(|(id, _)| *id == axis)
                .map(|(_, frame)| frame),
        }
    }
}

/// What [`Editor::draw`] draws: every drawing, and the shapes [`hit_test`] searches.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layer {
    /// The drawings' commands, in draw order, to draw over the series.
    pub commands: Vec<Command>,
    /// The drawings' shapes, tagged with their drawing and part.
    pub shapes: Vec<HitShape>,
    /// The drawings their tool failed to draw, with why. They are left out of the commands and
    /// shapes, and the others draw as usual.
    pub failed: Vec<(DrawingId, ToolError)>,
}

/// A drawing being created or dragged.
#[derive(Debug)]
struct Gesture {
    /// The drawing dragged, or `None` for a new one, which isn't in the graph yet.
    drawing: Option<DrawingId>,
    /// The chart of the pane it started on.
    chart: ChartId,
    /// The pane it started on, which a new drawing goes on.
    pane: PaneId,
    /// The kind of tool that made it.
    tool: String,
    /// The axis that places it, `None` for the pane's main axis.
    axis: Option<AxisId>,
    /// The part the pointer drags.
    part: Part,
    /// Where the pointer pressed. Each move drags from here and from `start`, so rounding to
    /// and from pixels doesn't add up over a long drag.
    from: Point,
    /// The state when the gesture began.
    start: Vec<u8>,
    /// The state so far, drawn in place of the graph's.
    draft: Vec<u8>,
    /// What ends the gesture.
    ends_on: Ending,
}

/// What ends a gesture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ending {
    /// Letting go of the button, at the end of a drag.
    Release,
    /// The next press, when a new drawing was started with a click.
    NextPress,
}

impl Editor {
    /// An editor where a press within `tolerance` pixels of a drawing grabs it.
    #[must_use]
    pub fn new(tolerance: f64) -> Self {
        Self {
            tolerance,
            armed: None,
            selected: None,
            gesture: None,
        }
    }

    /// Makes the next press on the plot start a drawing with the tool of kind `tool`. The tool
    /// stays armed until the drawing is made or Escape cancels it.
    pub fn arm(&mut self, tool: &str) {
        self.armed = Some(tool.to_owned());
    }

    /// The kind of tool the next press starts a drawing with, if one is armed.
    #[must_use]
    pub fn armed(&self) -> Option<&str> {
        self.armed.as_deref()
    }

    /// The selected drawing.
    ///
    /// An undo can take it out of the graph, and the editor notices at the next event. A redo
    /// that puts it back before then leaves it selected.
    #[must_use]
    pub const fn selected(&self) -> Option<DrawingId> {
        self.selected
    }

    /// The chart and pane of the gesture under way, to which the host sends every event until it
    /// ends. `None` when there is no gesture.
    #[must_use]
    pub fn captured(&self) -> Option<(ChartId, PaneId)> {
        self.gesture
            .as_ref()
            .map(|gesture| (gesture.chart, gesture.pane))
    }

    /// Acts on `input`: a press, move or release of the primary button, or Delete, Backspace or
    /// Escape. `tools` are the tools the app knows, and `plot` is the pane the event is on, with
    /// the frames that map its pixels. A new drawing goes on the main axis of the pane it was
    /// started on. During a gesture, a pointer event on another plot cancels it.
    ///
    /// # Errors
    ///
    /// A tool fails, or the drawing it needs has a tool that isn't in `tools`. The graph is
    /// left as it was.
    pub fn handle(
        &mut self,
        input: &Input,
        graph: &mut Graph,
        tools: &[&dyn Tool],
        plot: &Plot<'_>,
    ) -> Result<Response, ToolError> {
        self.selected = self.selected.filter(|&id| graph.drawing(id).is_some());
        let Input::Pointer(pointer) = input else {
            return Ok(match input {
                Input::Key(KeyEvent {
                    key: Key::Named(key),
                    state: KeyState::Pressed,
                    ..
                }) => self.key(*key, graph),
                Input::Key(_) | Input::Pointer(_) | Input::Wheel(_) | Input::Touch(_) => {
                    Response::Ignored
                }
            });
        };
        let point = pointer.point;
        match pointer.action {
            PointerAction::Pressed(Button::Primary) => self.press(point, graph, tools, plot),
            PointerAction::Moved => self.drag(point, tools, plot),
            PointerAction::Released(Button::Primary) => self.release(point, graph, tools, plot),
            PointerAction::Pressed(_) | PointerAction::Released(_) | PointerAction::Left => {
                Ok(Response::Ignored)
            }
        }
    }

    /// Draws every drawing on `plot`'s pane whose tool is in `tools`, each with the frame of
    /// its axis, the drafts in place of what they stand for, and the selected one with its
    /// handles.
    ///
    /// A drawing whose tool isn't in `tools`, such as one from a plugin that isn't installed,
    /// or whose axis isn't in `plot`, isn't drawn, and the graph keeps it as it is. A drawing
    /// its tool fails to draw goes in [`Layer::failed`]. A new drawing being placed is drawn only
    /// on the pane it was started on.
    ///
    /// # Errors
    ///
    /// The tool of a new drawing being placed fails to draw it.
    pub fn draw(
        &self,
        graph: &Graph,
        tools: &[&dyn Tool],
        plot: &Plot<'_>,
    ) -> Result<Layer, ToolError> {
        self.draw_marked(graph, tools, plot, None)
    }

    /// As [`draw`](Self::draw), noting in `marks`, if given, the index of each drawing's first
    /// command and which drawing it is. A normal draw passes `None` and records nothing
    /// (ADR 0093).
    fn draw_marked(
        &self,
        graph: &Graph,
        tools: &[&dyn Tool],
        plot: &Plot<'_>,
        mut marks: Option<&mut Vec<(usize, Marked)>>,
    ) -> Result<Layer, ToolError> {
        let mut layer = Layer::default();
        let mut mark = |layer: &Layer, drawing| {
            if let Some(marks) = marks.as_deref_mut() {
                marks.push((layer.commands.len(), drawing));
            }
        };
        for (id, axis, drawing) in graph.drawings_in_pane(plot.chart, plot.pane) {
            let (Some(tool), Some(frame)) = (find(tools, &drawing.tool), plot.frame_of(axis))
            else {
                continue;
            };
            let state = match &self.gesture {
                Some(gesture) if gesture.drawing == Some(id) => &gesture.draft,
                Some(_) | None => &drawing.state,
            };
            let look = if self.selected == Some(id) {
                Look::Selected
            } else {
                Look::Plain
            };
            match tool.draw(state, frame, look) {
                Ok(drawn) => {
                    mark(&layer, Marked::Drawing(id));
                    layer.commands.extend(drawn.commands);
                    layer.shapes.extend(drawn.parts.iter().map(|part| HitShape {
                        target: target(id, part.part),
                        shape: part.shape,
                    }));
                }
                Err(error) => layer.failed.push((id, error)),
            }
        }
        let placing = self
            .gesture
            .as_ref()
            .filter(|gesture| gesture.drawing.is_none() && gesture.is_on(plot));
        if let Some(gesture) = placing {
            let tool = find_known(tools, &gesture.tool)?;
            // A new drawing can't be hit until it is made, so its shapes are left out.
            let drawn = tool.draw(&gesture.draft, plot.frame, Look::Selected)?;
            mark(&layer, Marked::Placing);
            layer.commands.extend(drawn.commands);
        }
        Ok(layer)
    }

    /// A primary press at `point`: ends a drawing placed by clicks, starts one with the armed
    /// tool, or grabs what is under the pointer.
    fn press(
        &mut self,
        point: Point,
        graph: &mut Graph,
        tools: &[&dyn Tool],
        plot: &Plot<'_>,
    ) -> Result<Response, ToolError> {
        match self.gesture.as_ref().map(|gesture| gesture.ends_on) {
            Some(Ending::NextPress) => return self.finish(point, graph, tools, plot),
            // A second press during a drag can only come from a lost release; the drag goes on
            // until the next one.
            Some(Ending::Release) => return Ok(Response::Used),
            None => {}
        }
        if let Some(kind) = self.armed.clone() {
            return self.start_new(kind, point, tools, plot);
        }
        self.grab(point, graph, tools, plot)
    }

    /// Starts a drawing with the tool of kind `kind` where the user pressed, at `point`.
    fn start_new(
        &mut self,
        kind: String,
        point: Point,
        tools: &[&dyn Tool],
        plot: &Plot<'_>,
    ) -> Result<Response, ToolError> {
        let created = find_known(tools, &kind)?.create(point, plot.frame)?;
        self.gesture = Some(Gesture {
            drawing: None,
            chart: plot.chart,
            pane: plot.pane,
            tool: kind,
            axis: None,
            part: created.dragging,
            from: point,
            start: created.state.clone(),
            draft: created.state,
            ends_on: Ending::Release,
        });
        Ok(Response::Used)
    }

    /// Selects the drawing under `point` and grabs the part hit. A press on no drawing clears
    /// the selection.
    fn grab(
        &mut self,
        point: Point,
        graph: &Graph,
        tools: &[&dyn Tool],
        plot: &Plot<'_>,
    ) -> Result<Response, ToolError> {
        // The shapes come from drawing the pane, so a press hits what is on screen.
        let shapes = self.draw(graph, tools, plot)?.shapes;
        let hit = hit_test(&shapes, point, self.tolerance).map(|hit| hit.target);
        let (id, part) = match hit {
            Some(Target::Handle { drawing, handle }) => (drawing, Part::Handle(handle)),
            Some(Target::Drawing(drawing)) => (drawing, Part::Body),
            Some(Target::Series { .. } | Target::Control(_)) | None => {
                // The handles of a drawing that was selected have to disappear.
                return Ok(response(self.selected.take().is_some()));
            }
        };
        let Some(Drawing {
            tool,
            state,
            placement,
        }) = graph.drawing(id).cloned()
        else {
            return Ok(Response::Ignored);
        };
        self.selected = Some(id);
        self.gesture = Some(Gesture {
            drawing: Some(id),
            chart: plot.chart,
            pane: plot.pane,
            tool,
            axis: placement.axis,
            part,
            from: point,
            start: state.clone(),
            draft: state,
            ends_on: Ending::Release,
        });
        Ok(Response::Used)
    }

    /// A pointer move to `point`, which drags the part grabbed, if any.
    fn drag(
        &mut self,
        point: Point,
        tools: &[&dyn Tool],
        plot: &Plot<'_>,
    ) -> Result<Response, ToolError> {
        let Some(gesture) = &mut self.gesture else {
            return Ok(Response::Ignored);
        };
        let Some(frame) = gesture.frame_on(plot) else {
            return Ok(self.cancel());
        };
        gesture.draft = gesture.dragged_to(point, tools, frame)?;
        Ok(Response::Used)
    }

    /// Drops the gesture under way without an edit, as when the axis it drags on is gone or the
    /// event is on another pane.
    fn cancel(&mut self) -> Response {
        self.gesture = None;
        Response::Used
    }

    /// A primary release at `point`, which ends a drag. A release where a new drawing was
    /// started is a click, after which the drawing follows the pointer until the next press.
    fn release(
        &mut self,
        point: Point,
        graph: &mut Graph,
        tools: &[&dyn Tool],
        plot: &Plot<'_>,
    ) -> Result<Response, ToolError> {
        let Some(gesture) = &mut self.gesture else {
            return Ok(Response::Ignored);
        };
        if !gesture.is_on(plot) {
            return Ok(self.cancel());
        }
        let clicked = within(gesture.from, point, self.tolerance);
        if gesture.drawing.is_none() && gesture.ends_on == Ending::Release && clicked {
            gesture.ends_on = Ending::NextPress;
            return Ok(Response::Used);
        }
        self.finish(point, graph, tools, plot)
    }

    /// Ends the gesture with the pointer at `point`, and makes its edit. A new drawing goes on
    /// the main axis of the pane the gesture started on.
    ///
    /// A new drawing still as it was created, such as a line whose two clicks landed on the
    /// same pixel, isn't added, and its tool stays armed. One `graph` refuses, since it lacks
    /// the gesture's chart, isn't added either.
    fn finish(
        &mut self,
        point: Point,
        graph: &mut Graph,
        tools: &[&dyn Tool],
        plot: &Plot<'_>,
    ) -> Result<Response, ToolError> {
        let Some(gesture) = &self.gesture else {
            return Ok(Response::Ignored);
        };
        let Some(frame) = gesture.frame_on(plot) else {
            return Ok(self.cancel());
        };
        let state = gesture.dragged_to(point, tools, frame)?;
        let Some(gesture) = self.gesture.take() else {
            return Ok(Response::Ignored);
        };
        match gesture.drawing {
            None if state == gesture.start => {}
            None => {
                let placement = DrawingPlacement {
                    chart: gesture.chart,
                    pane: gesture.pane,
                    axis: None,
                };
                let tool = gesture.tool;
                if let Ok(id) = graph.add_drawing(Drawing {
                    tool,
                    state,
                    placement,
                }) {
                    self.selected = Some(id);
                    self.armed = None;
                }
            }
            Some(id) => {
                let changed = graph.drawing(id).is_some_and(|old| old.state != state);
                if changed {
                    graph.set_drawing_state(id, state);
                }
            }
        }
        Ok(Response::Used)
    }

    /// A key pressed: Delete and Backspace remove the selected drawing, and Escape cancels the
    /// gesture, else the armed tool, else the selection.
    fn key(&mut self, key: NamedKey, graph: &mut Graph) -> Response {
        response(match key {
            NamedKey::Delete | NamedKey::Backspace => {
                self.gesture.is_none()
                    && self
                        .selected
                        .take()
                        .and_then(|id| graph.remove_drawing(id))
                        .is_some()
            }
            NamedKey::Escape => {
                self.gesture.take().is_some()
                    || self.armed.take().is_some()
                    || self.selected.take().is_some()
            }
            NamedKey::Enter
            | NamedKey::Tab
            | NamedKey::Space
            | NamedKey::ArrowLeft
            | NamedKey::ArrowRight
            | NamedKey::ArrowUp
            | NamedKey::ArrowDown
            | NamedKey::Home
            | NamedKey::End
            | NamedKey::PageUp
            | NamedKey::PageDown
            | NamedKey::Shift
            | NamedKey::Control
            | NamedKey::Alt
            | NamedKey::Meta
            | NamedKey::F1
            | NamedKey::F2
            | NamedKey::F3
            | NamedKey::F4
            | NamedKey::F5
            | NamedKey::F6
            | NamedKey::F7
            | NamedKey::F8
            | NamedKey::F9
            | NamedKey::F10
            | NamedKey::F11
            | NamedKey::F12
            | NamedKey::ContextMenu => false,
        })
    }
}

impl Gesture {
    /// Whether `plot` is the pane the gesture started on.
    fn is_on(&self, plot: &Plot<'_>) -> bool {
        (plot.chart, plot.pane) == (self.chart, self.pane)
    }

    /// The frame that maps the gesture's pixels on `plot`, `None` if `plot` is another pane or
    /// lacks the gesture's axis.
    fn frame_on<'a>(&self, plot: &Plot<'a>) -> Option<&'a Frame> {
        plot.frame_of(self.axis).filter(|_| self.is_on(plot))
    }

    /// The state with the grabbed part dragged from where the gesture began to `point`.
    fn dragged_to(
        &self,
        point: Point,
        tools: &[&dyn Tool],
        frame: &Frame,
    ) -> Result<Vec<u8>, ToolError> {
        // No move leaves the state as it was, without a round trip through pixels that could
        // round it, so a click on a drawing doesn't make an edit.
        if point == self.from {
            return Ok(self.start.clone());
        }
        let drag = Drag {
            part: self.part,
            from: self.from,
            to: point,
        };
        find_known(tools, &self.tool)?.drag(&self.start, drag, frame)
    }
}

/// [`Response::Used`] if the editor `used` the event, else [`Response::Ignored`].
const fn response(used: bool) -> Response {
    if used {
        Response::Used
    } else {
        Response::Ignored
    }
}

/// The tool of kind `kind` in `tools`.
fn find<'a>(tools: &[&'a dyn Tool], kind: &str) -> Option<&'a dyn Tool> {
    tools.iter().copied().find(|tool| tool.kind() == kind)
}

/// [`find`], with an error if there is no such tool.
fn find_known<'a>(tools: &[&'a dyn Tool], kind: &str) -> Result<&'a dyn Tool, ToolError> {
    find(tools, kind).ok_or_else(|| ToolError::UnknownTool(kind.to_owned()))
}

/// What a hit on `part` of drawing `id` means.
const fn target(id: DrawingId, part: Part) -> Target {
    match part {
        Part::Body => Target::Drawing(id),
        Part::Handle(handle) => Target::Handle {
            drawing: id,
            handle,
        },
    }
}

/// Whether `a` and `b` are at most `tolerance` pixels apart.
fn within(a: Point, b: Point, tolerance: f64) -> bool {
    let (x, y) = (f64::from(a.x - b.x), f64::from(a.y - b.y));
    x * x + y * y <= tolerance * tolerance
}

#[cfg(test)]
mod tests;
