//! Fixtures for tests that show a chart: a graph with a source of rows keyed by time, a chart
//! in it with line series of the rows, the native series to run them, the input a user gives
//! the chart, and the range a viewport shows.
//!
//! The module needs the `testing` feature, so a host adds this crate as a dev-dependency with
//! `features = ["testing"]`. The chart's own tests use it too.

use achart_core::{
    AxisId, Change, ChartId, ChartState, Column, ColumnValues, Context, Dataset, Graph,
    Input as NodeInput, Node, NodeDescription, NodeError, NodeId, PaneId, Placement, Schema,
    Series, SeriesId, Settings, Timestamp, WindowId,
};
use achart_draw::input::{
    Input, Key, KeyEvent, KeyState, Modifiers, PointerAction, PointerEvent, TouchEvent, TouchPhase,
    WheelDelta, WheelEvent,
};
use achart_draw::{Command, Point};
use achart_series::Line;
use achart_view::Viewport;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::{NativeSeries, SeriesInstance, SeriesKinds};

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
    let mut graph = Graph::new();
    let times = (0..count).map(|row| i64::from(row) * 10).collect();
    let rows = rows(&mut graph, times)?;
    if stepped {
        graph
            .step(Timestamp(0))
            .map_err(|errors| format!("{errors:?}"))?;
    }
    Ok((graph, rows))
}

/// Adds a source to `graph` of rows at `times`, in nanoseconds, whose `close` is 1, 2, 3, …
/// and whose `half` is half of it. It sends them in its first update.
///
/// # Errors
///
/// The dataset's error as text, if `times` isn't ascending.
pub fn rows(graph: &mut Graph, times: Vec<i64>) -> Result<NodeId, String> {
    let mut close = 0.0;
    let closes: Vec<f64> = times
        .iter()
        .map(|_| {
            close += 1.0;
            close
        })
        .collect();
    let halves = closes.iter().map(|close| close / 2.0).collect();
    let dataset = Dataset::new(
        vec![
            Column::new(
                "time",
                ColumnValues::Timestamp(times.into_iter().map(Timestamp).collect()),
            ),
            Column::new("close", ColumnValues::F64(closes)),
            Column::new("half", ColumnValues::F64(halves)),
        ],
        Some("time"),
    )
    .map_err(|error| format!("{error}"))?;
    let description = NodeDescription {
        kind: "rows".into(),
        settings: Vec::new(),
        settings_version: 1,
    };
    Ok(graph.add_node(Box::new(Rows { dataset }), description))
}

/// The pane and the axis of a new chart's [`PaneLayout`](achart_view::PaneLayout), where
/// [`chart`] places its lines.
pub const PANE: PaneId = PaneId(0);
/// The axis of [`PANE`].
pub const AXIS: AxisId = AxisId(1);

/// The kind of [`chart`]'s series, which [`Kinds`] runs as `achart-series`' [`Line`].
pub const LINE: &str = "line";

/// Adds a window and a chart in it to `graph`, and a line of each of `columns` of the first
/// output of `node`, placed in the chart's [`PANE`] on its [`AXIS`]. Returns the chart and the
/// series, in the order of `columns`.
///
/// Each series' settings are its column's name, as [`decode`] reads them.
///
/// # Errors
///
/// The graph's error as text, if it refuses the window, the chart or a series.
pub fn chart(
    graph: &mut Graph,
    node: NodeId,
    columns: &[&str],
) -> Result<(ChartId, Vec<SeriesId>), String> {
    let window = WindowId(graph.windows().last().map_or(1, |last| last.0 + 1));
    if !graph.add_window(window) {
        return Err(format!("the graph has {window} already"));
    }
    let chart = graph
        .add_chart(ChartState {
            symbol: String::new(),
            timeframe: String::new(),
            window,
        })
        .map_err(|error| format!("{error}"))?;
    let mut series = Vec::new();
    for column in columns {
        let id = graph
            .add_series(line(node, column, chart))
            .map_err(|error| format!("{error}"))?;
        series.push(id);
    }
    Ok((chart, series))
}

/// A line series of `column` of `node`'s first output, placed on `chart`'s [`PANE`] and
/// [`AXIS`].
#[must_use]
pub fn line(node: NodeId, column: &str, chart: ChartId) -> Series {
    Series {
        settings_version: None,
        kind: LINE.into(),
        settings: column.as_bytes().to_vec(),
        inputs: vec![node.output(0)],
        owner: None,
        placements: vec![Placement {
            chart,
            pane: PANE,
            axis: AXIS,
        }],
    }
}

/// Reads the settings of [`chart`]'s lines: the column's name, as UTF-8.
///
/// # Errors
///
/// If the bytes aren't UTF-8.
pub fn decode(bytes: &[u8]) -> Result<Settings, String> {
    let column = core::str::from_utf8(bytes).map_err(|error| format!("{error}"))?;
    Ok(Line::SETTINGS.defaults().with("column", column))
}

/// Runs a series of kind [`LINE`] as `achart-series`' [`Line`], with settings [`decode`]
/// reads.
#[derive(Clone, Copy, Debug, Default)]
pub struct Kinds;

impl SeriesKinds for Kinds {
    fn start(&mut self, kind: &str) -> Option<Result<Box<dyn SeriesInstance>, String>> {
        if kind != LINE {
            return None;
        }
        Some(Ok(Box::new(NativeSeries::new(Box::new(Line), decode))))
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
            | Command::Text { .. }
            | Command::Shadow { .. } => leaves.push(command),
        }
    }
    leaves
}
