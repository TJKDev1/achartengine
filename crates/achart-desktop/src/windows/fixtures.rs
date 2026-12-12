//! A graph and input events for the window tests, as `achart-chart`'s own tests build them.

use achart_chart::Plot;
use achart_core::{
    Change, Column, ColumnValues, Context, Dataset, Graph, Input as NodeInput, Node,
    NodeDescription, NodeError, NodeId, Schema, Timestamp,
};
use achart_draw::input::{
    Input, Key, KeyEvent, KeyState, Modifiers, PointerAction, PointerEvent, WheelDelta, WheelEvent,
};
use achart_draw::theme::{ColorToken, LengthToken};
use achart_draw::{Length, Paint, Point, Stroke};
use achart_view::Viewport;

const STROKE: Stroke = Stroke {
    color: Paint::Token(ColorToken::Line),
    width: Length::Token(LengthToken::LineWidth),
};

/// A source of `count` rows at 0, 10, 20, … ns, whose `close` is 1, 2, 3, …. It sends them all
/// in its first update.
#[derive(Debug)]
struct Rows {
    count: i32,
}

impl Rows {
    fn dataset(&self) -> Dataset {
        let times = (0..self.count)
            .map(|row| Timestamp(i64::from(row) * 10))
            .collect();
        let closes = (1..=self.count).map(f64::from).collect();
        Dataset::new(
            vec![
                Column::new("time", ColumnValues::Timestamp(times)),
                Column::new("close", ColumnValues::F64(closes)),
            ],
            Some("time"),
        )
        .unwrap()
    }
}

impl Node for Rows {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![self.dataset().schema()]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[NodeInput<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![vec![Change::Reset(self.dataset())]])
    }
}

/// A graph with a [`Rows`] source of `count` rows, stepped once if `stepped`.
pub(crate) fn graph(count: i32, stepped: bool) -> (Graph, NodeId) {
    let mut graph = Graph::new();
    let description = NodeDescription {
        kind: "rows".into(),
        settings: Vec::new(),
    };
    let rows = graph.add_node(Box::new(Rows { count }), description);
    if stepped {
        graph.step(Timestamp(0)).unwrap();
    }
    (graph, rows)
}

pub(crate) fn plot(node: NodeId, column: &str) -> Plot {
    Plot {
        port: node.output(0),
        column: column.into(),
        stroke: STROKE,
    }
}

pub(crate) fn pointer(action: PointerAction, x: f32, y: f32) -> Input {
    Input::Pointer(PointerEvent {
        action,
        point: Point::new(x, y),
        modifiers: Modifiers::default(),
    })
}

pub(crate) fn wheel(y: f32, at: f32) -> Input {
    Input::Wheel(WheelEvent {
        point: Point::new(at, 50.0),
        delta: WheelDelta::Lines { x: 0.0, y },
        modifiers: Modifiers::default(),
    })
}

pub(crate) fn key(key: Key, state: KeyState) -> Input {
    Input::Key(KeyEvent {
        key: key.clone(),
        unmodified: key,
        state,
        modifiers: Modifiers::default(),
    })
}

/// The range a viewport shows, in nanoseconds.
pub(crate) fn range(viewport: Option<Viewport>) -> Option<(i64, i64)> {
    viewport.map(|viewport| (viewport.start().0, viewport.end().0))
}
