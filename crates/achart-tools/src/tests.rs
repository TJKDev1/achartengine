//! Tests of the errors, and the frame, the chart and the pane the other tests use.

use super::{Part, Plot, ToolError};
use achart_core::{ChartId, ChartState, DrawingPlacement, Graph, PaneId, Timestamp, WindowId};
use achart_view::{ChartPoint, Frame, LinearScale, Span, TimeScale, XScale, YScale};
use alloc::string::{String, ToString};

/// The chart the tests draw on.
pub(crate) const CHART: ChartId = ChartId(0);

/// Pane 0 of [`CHART`], on its main axis.
pub(crate) const PANE_0: DrawingPlacement = DrawingPlacement {
    chart: CHART,
    pane: PaneId(0),
    axis: None,
};

/// Pane 0 of [`CHART`] with `frame` as its main axis's, and no other axes.
pub(crate) fn plot(frame: &Frame) -> Plot<'_> {
    Plot {
        chart: CHART,
        pane: PaneId(0),
        frame,
        axes: &[],
    }
}

/// A graph seeded with `seed` with [`CHART`] in window 0, and nothing to undo.
pub(crate) fn charted(seed: u64) -> Graph {
    let mut graph = Graph::with_seed(seed);
    assert!(graph.add_window(WindowId(0)));
    let chart = ChartState {
        symbol: String::new(),
        timeframe: String::new(),
        window: WindowId(0),
    };
    assert_eq!(graph.add_chart(chart), Ok(CHART));
    graph.set_undo_limit(0);
    graph.set_undo_limit(10);
    graph
}

/// A 1000-pixel square plot over times 0 to 1000 ns and values 0 to 1000, with values growing
/// upward, so time `t` is at x `t` and value `v` at y `1000 - v`.
pub(crate) fn frame() -> Frame {
    Frame {
        x: XScale::Time(
            TimeScale::new(Timestamp(0), Timestamp(1000), Span::new(0.0, 1000.0)).unwrap(),
        ),
        y: YScale::Linear(
            LinearScale::new(Span::new(0.0, 1000.0), Span::new(1000.0, 0.0)).unwrap(),
        ),
    }
}

/// The chart point at time `time` and value `value`.
pub(crate) fn at(time: i64, value: f64) -> ChartPoint {
    ChartPoint {
        time: Timestamp(time),
        value,
    }
}

#[test]
fn errors_explain_themselves() {
    let cases = [
        (
            ToolError::Malformed {
                expected: "an f64 value",
                at: 3,
            },
            "expected an f64 value at byte 3 of the drawing's state",
        ),
        (ToolError::NoSuchPart(Part::Body), "the drawing has no body"),
        (
            ToolError::NoSuchPart(Part::Handle(2)),
            "the drawing has no handle 2",
        ),
        (
            ToolError::UnknownTool(String::from("fibonacci")),
            "there is no fibonacci tool",
        ),
        (
            ToolError::Plugin(String::from("plugin ran out of fuel")),
            "the tool plugin failed: plugin ran out of fuel",
        ),
    ];
    for (error, message) in cases {
        assert_eq!(error.to_string(), message, "message for {error:?}");
    }
}
