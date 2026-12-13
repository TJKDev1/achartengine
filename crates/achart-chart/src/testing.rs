//! Fixtures for tests that show a chart: a graph with a source of rows keyed by time, the
//! input a user gives the chart, and the range a viewport shows.
//!
//! The module needs the `testing` feature, so a host adds this crate as a dev-dependency with
//! `features = ["testing"]`. The chart's own tests use it too.

use achart_core::{
    Change, Column, ColumnValues, Context, Dataset, Graph, Input as NodeInput, Node,
    NodeDescription, NodeError, NodeId, Schema, Timestamp,
};
use achart_draw::input::{
    Input, Key, KeyEvent, KeyState, Modifiers, PointerAction, PointerEvent, TouchEvent, TouchPhase,
    WheelDelta, WheelEvent,
};
use achart_draw::theme::{ColorToken, LengthToken};
use achart_draw::{Command, Dash, Length, Paint, Point, Stroke};
use achart_view::Viewport;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::Plot;

const STROKE: Stroke = Stroke {
    color: Paint::Token(ColorToken::Line),
    width: Length::Token(LengthToken::LineWidth),
    dash: Dash::SOLID,
};

/// A source that sends its rows in its first update.
#[derive(Debug)]
struct Rows {
    dataset: Dataset,
}

impl Node for Rows {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![self.dataset.schema()]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[NodeInput<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![vec![Change::Reset(self.dataset.clone())]])
    }
}

/// A graph with a source of `count` rows at 0, 10, 20, … ns, whose `close` is 1, 2, 3, … and
/// whose `half` is half of it, stepped once at 0 if `stepped`. The source is the returned node.
///
/// # Errors
///
/// Never, for these rows. It returns the dataset's or the step's error as text instead of
/// panicking, because the module ships under a feature and library code can't panic.
pub fn graph(count: i32, stepped: bool) -> Result<(Graph, NodeId), String> {
    let times = (0..count)
        .map(|row| Timestamp(i64::from(row) * 10))
        .collect();
    let closes: Vec<f64> = (1..=count).map(f64::from).collect();
    let halves = closes.iter().map(|close| close / 2.0).collect();
    let dataset = Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("close", ColumnValues::F64(closes)),
            Column::new("half", ColumnValues::F64(halves)),
        ],
        Some("time"),
    )
    .map_err(|error| format!("{error}"))?;
    let mut graph = Graph::new();
    let description = NodeDescription {
        kind: "rows".into(),
        settings: Vec::new(),
        settings_version: 1,
    };
    let rows = graph.add_node(Box::new(Rows { dataset }), description);
    if stepped {
        graph
            .step(Timestamp(0))
            .map_err(|errors| format!("{errors:?}"))?;
    }
    Ok((graph, rows))
}

/// A line of `column` from the first output of `node`.
#[must_use]
pub fn plot(node: NodeId, column: &str) -> Plot {
    Plot {
        port: node.output(0),
        column: column.into(),
        stroke: STROKE,
    }
}

/// The pointer doing `action` at (`x`, `y`).
#[must_use]
pub fn pointer(action: PointerAction, x: f32, y: f32) -> Input {
    Input::Pointer(PointerEvent {
        action,
        point: Point::new(x, y),
        modifiers: Modifiers::default(),
    })
}

/// `finger` doing `phase` at (`x`, 50).
#[must_use]
pub fn touch(phase: TouchPhase, finger: u64, x: f32) -> Input {
    Input::Touch(TouchEvent {
        phase,
        finger,
        point: Point::new(x, 50.0),
    })
}

/// The wheel turning `y` notches with the pointer at (`at`, 50).
#[must_use]
pub fn wheel(y: f32, at: f32) -> Input {
    wheel_by(WheelDelta::Lines { x: 0.0, y }, at)
}

/// The wheel or a touchpad scrolling by `delta` with the pointer at (`at`, 50).
#[must_use]
pub fn wheel_by(delta: WheelDelta, at: f32) -> Input {
    Input::Wheel(WheelEvent {
        point: Point::new(at, 50.0),
        delta,
        modifiers: Modifiers::default(),
    })
}

/// `key` going to `state`, with no modifiers.
#[must_use]
pub fn key(key: Key, state: KeyState) -> Input {
    Input::Key(KeyEvent {
        key: key.clone(),
        unmodified: key,
        state,
        modifiers: Modifiers::default(),
    })
}

/// The range a viewport shows, in nanoseconds.
#[must_use]
pub fn range(viewport: Option<Viewport>) -> Option<(i64, i64)> {
    viewport.map(|viewport| (viewport.start().0, viewport.end().0))
}

/// The commands in `commands` that draw, with the commands inside each clip in place of the
/// clip.
#[must_use]
pub fn leaves(commands: &[Command]) -> Vec<&Command> {
    let mut leaves = Vec::new();
    for command in commands {
        match command {
            Command::Clip { commands, .. } => leaves.extend(self::leaves(commands)),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Text { .. } => leaves.push(command),
        }
    }
    leaves
}
