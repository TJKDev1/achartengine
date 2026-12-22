//! Tests of bad viewports in `workspace.json` across every format version (#369).
//!
//! A chart's viewport object whose range is empty or whose fields don't fit reads as `None`
//! (showing every row) and records a [`ReadWarning::Viewport`] instead of failing the file.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use achart_core::{DrawingPlacement, Timestamp, WindowId};
use achart_view::{
    AxisId, AxisMargins, AxisScale, AxisSide, ChartId, ChartLayout, ChartRange, Latest, Pane,
    PaneId, PaneLayout, Span, Viewport, YAxis, YRange,
};

use super::{BASE, clean, read_clean, with, written_workspace};
use crate::read::Y_RANGE;
use crate::{ReadError, ReadWarning, ViewportProblem, Workspace, layout_from_json};

/// The viewport JSON written for chart 0 in [`written_workspace`].
const CHART_0_VIEWPORT: &str = r#""viewport": {
                "start": 1,
                "end": 2,
                "y": "auto"
              }"#;

/// Looks up `chart`'s viewport inside `window`'s layout in `workspace`.
fn chart_range(workspace: &Workspace, window: u64, chart: u64) -> ChartRange {
    workspace
        .windows
        .iter()
        .find(|saved| saved.key == window)
        .unwrap()
        .layout
        .as_ref()
        .unwrap()
        .chart(ChartId(chart))
        .unwrap()
        .range
}

/// [`written_workspace`]'s JSON with chart 0's viewport replaced by `viewport`.
fn version_7_with_viewport(viewport: &str) -> String {
    let text = written_workspace().to_json();
    assert!(
        text.contains(CHART_0_VIEWPORT),
        "version 7 fixture has chart 0's viewport"
    );
    text.replacen(CHART_0_VIEWPORT, &format!(r#""viewport": {viewport}"#), 1)
}

/// Bad viewport objects: the JSON, the warning's path, the problem and the case.
const BAD_VIEWPORTS: &[(&str, &str, ViewportProblem, &str)] = &[
    (
        r#"{"start": 2, "end": 2, "y": "auto"}"#,
        "layouts[0].layout.children[0].node.viewport",
        ViewportProblem::EmptyRange,
        "equal start and end",
    ),
    (
        r#"{"start": 5, "end": 2, "y": "auto"}"#,
        "layouts[0].layout.children[0].node.viewport",
        ViewportProblem::EmptyRange,
        "inverted range",
    ),
    (
        r#"{"start": 9223372036854775807, "end": 9223372036854775807, "y": "auto"}"#,
        "layouts[0].layout.children[0].node.viewport",
        ViewportProblem::EmptyRange,
        "equal at i64::MAX",
    ),
    (
        r#"{"start": 0.5, "end": 1, "y": "auto"}"#,
        "layouts[0].layout.children[0].node.viewport.start",
        ViewportProblem::Field {
            expected: "an integer of nanoseconds",
        },
        "non-integer start",
    ),
    (
        r#"{"start": 9223372036854775808, "end": 1, "y": "auto"}"#,
        "layouts[0].layout.children[0].node.viewport.start",
        ViewportProblem::Field {
            expected: "an integer of nanoseconds",
        },
        "start above i64::MAX",
    ),
    (
        r#"{"start": -9223372036854775809, "end": 1, "y": "auto"}"#,
        "layouts[0].layout.children[0].node.viewport.start",
        ViewportProblem::Field {
            expected: "an integer of nanoseconds",
        },
        "start below i64::MIN",
    ),
    (
        r#"{"start": 0, "end": "1", "y": "auto"}"#,
        "layouts[0].layout.children[0].node.viewport.end",
        ViewportProblem::Field {
            expected: "an integer of nanoseconds",
        },
        "string end",
    ),
    (
        r#"{"start": 0, "end": 9223372036854775808, "y": "auto"}"#,
        "layouts[0].layout.children[0].node.viewport.end",
        ViewportProblem::Field {
            expected: "an integer of nanoseconds",
        },
        "end above i64::MAX",
    ),
    (
        "{}",
        "layouts[0].layout.children[0].node.viewport.start",
        ViewportProblem::Field {
            expected: "an integer of nanoseconds",
        },
        "empty viewport object",
    ),
    (
        r#"{"start": 0, "end": 1}"#,
        "layouts[0].layout.children[0].node.viewport.y",
        ViewportProblem::Field { expected: Y_RANGE },
        "missing y",
    ),
    (
        r#"{"start": 0, "end": 1, "y": "fixed"}"#,
        "layouts[0].layout.children[0].node.viewport.y",
        ViewportProblem::Field { expected: Y_RANGE },
        "string fixed",
    ),
    (
        r#"{"start": 0, "end": 1, "y": {"fixed": {"start": 1.0}}}"#,
        "layouts[0].layout.children[0].node.viewport.y",
        ViewportProblem::Field { expected: Y_RANGE },
        "fixed without end",
    ),
    (
        r#"{"start": 0, "end": 1, "y": {"fixed": {"end": 1.0}}}"#,
        "layouts[0].layout.children[0].node.viewport.y",
        ViewportProblem::Field { expected: Y_RANGE },
        "fixed without start",
    ),
    (
        r#"{"start": 0, "end": 1, "y": {"fixed": [1.0, 2.0]}}"#,
        "layouts[0].layout.children[0].node.viewport.y",
        ViewportProblem::Field { expected: Y_RANGE },
        "fixed as array",
    ),
    (
        r#"{"start": 0, "end": 1, "y": {"fixed": {"start": 0.0, "end": 1.0}, "x": 1}}"#,
        "layouts[0].layout.children[0].node.viewport.y",
        ViewportProblem::Field { expected: Y_RANGE },
        "fixed with extra member",
    ),
    (
        r#"{"start": 0, "end": 1, "y": {"range": {"start": 0.0, "end": 1.0}}}"#,
        "layouts[0].layout.children[0].node.viewport.y",
        ViewportProblem::Field { expected: Y_RANGE },
        "unknown y tag",
    ),
    (
        r#"{"start": 0, "end": 1, "y": null}"#,
        "layouts[0].layout.children[0].node.viewport.y",
        ViewportProblem::Field { expected: Y_RANGE },
        "null y",
    ),
];

#[test]
fn bad_viewport_values_read_as_none_with_warning_in_version_7() {
    let expected_workspace = written_workspace();
    for &(viewport, path, reason, case) in BAD_VIEWPORTS {
        let text = version_7_with_viewport(viewport);
        let read = Workspace::from_json(&text).unwrap();
        assert_eq!(
            read.warnings,
            [ReadWarning::Viewport {
                window: WindowId(4),
                chart: ChartId(0),
                path: String::from(path),
                reason,
            }],
            "{case}"
        );
        assert_eq!(
            chart_range(&read.workspace, 4, 0),
            ChartRange::All,
            "{case}"
        );
        assert_eq!(
            read.workspace.graph, expected_workspace.graph,
            "{case}: graph stays intact"
        );
        assert_eq!(
            read.workspace.shells, expected_workspace.shells,
            "{case}: shells stay intact"
        );
        assert_eq!(
            read.workspace.windows[1], expected_workspace.windows[1],
            "{case}: other windows stay intact"
        );
        let round_trip = read_clean(&read.workspace.to_json());
        assert_eq!(
            chart_range(&round_trip, 4, 0),
            ChartRange::All,
            "{case}: saved again with null viewport and no warnings"
        );
    }
}

#[test]
fn valid_extreme_viewports_load_without_warnings() {
    let cases = [
        (
            r#"{"start": -9223372036854775808, "end": 9223372036854775807, "y": "auto"}"#,
            Viewport::new(Timestamp(i64::MIN), Timestamp(i64::MAX)).unwrap(),
            "full i64 range",
        ),
        (
            r#"{"start": 0, "end": 1, "y": "auto"}"#,
            Viewport::new(Timestamp(0), Timestamp(1)).unwrap(),
            "1 ns wide",
        ),
    ];
    for (viewport, expected, case) in cases {
        let workspace = read_clean(&version_7_with_viewport(viewport));
        assert_eq!(
            chart_range(&workspace, 4, 0),
            ChartRange::Fixed(expected),
            "{case}: viewport loads identically"
        );
    }
}

#[test]
fn the_newest_rows_at_a_bar_width_save_and_open() {
    let mut workspace = written_workspace();
    let latest = ChartRange::Latest(Latest::new(7.5, 4.0).unwrap());
    let layout = workspace.windows[0].layout.as_mut().unwrap();
    layout.chart_mut(ChartId(0)).unwrap().range = latest;
    let text = workspace.to_json();
    let written = r#""viewport": {
                "bar_width": 7.5,
                "room": 4.0
              }"#;
    assert!(text.contains(written), "{text}");
    assert_eq!(chart_range(&read_clean(&text), 4, 0), latest);
}

#[test]
fn a_bad_bar_width_or_room_shows_every_row_with_a_warning() {
    const NODE: &str = "layouts[0].layout.children[0].node.viewport";
    let (width, room) = ("a number above zero", "a number, at least zero");
    let cases = [
        (r#"{"bar_width": 0, "room": 4}"#, "bar_width", width),
        (r#"{"bar_width": "7", "room": 4}"#, "bar_width", width),
        (r#"{"bar_width": 7, "room": -1}"#, "room", room),
        (r#"{"bar_width": 7}"#, "room", room),
    ];
    for (viewport, field, expected) in cases {
        let read = Workspace::from_json(&version_7_with_viewport(viewport)).unwrap();
        assert_eq!(
            chart_range(&read.workspace, 4, 0),
            ChartRange::All,
            "{viewport}"
        );
        assert_eq!(
            read.warnings,
            [ReadWarning::Viewport {
                window: WindowId(4),
                chart: ChartId(0),
                path: format!("{NODE}.{field}"),
                reason: ViewportProblem::Field { expected },
            }],
            "{viewport}"
        );
    }
}

#[test]
fn multiple_charts_keep_valid_viewports_and_report_bad_ones_in_order() {
    let mut workspace = written_workspace();
    let mut fixed = Viewport::new(Timestamp(100), Timestamp(200)).unwrap();
    fixed.y = YRange::Fixed(Span::new(10.0, 20.0));
    let layout = workspace.windows[0].layout.as_mut().unwrap();
    layout.chart_mut(ChartId(0)).unwrap().range =
        ChartRange::Fixed(Viewport::new(Timestamp(10), Timestamp(20)).unwrap());
    layout.chart_mut(ChartId(2)).unwrap().range = ChartRange::Fixed(fixed);
    layout.chart_mut(ChartId(3)).unwrap().range =
        ChartRange::Fixed(Viewport::new(Timestamp(30), Timestamp(40)).unwrap());

    let before = workspace.to_json();
    let text = before
        .replacen("\"start\": 10", "\"start\": 25", 1)
        .replacen("\"start\": 30", "\"start\": 40", 1);
    assert_ne!(text, before, "both viewports were damaged");
    let read = Workspace::from_json(&text).unwrap();
    assert_eq!(
        chart_range(&read.workspace, 4, 0),
        ChartRange::All,
        "inverted chart 0 reads as None"
    );
    assert_eq!(
        chart_range(&read.workspace, 4, 2),
        ChartRange::Fixed(fixed),
        "valid chart 2 keeps its viewport"
    );
    assert_eq!(
        chart_range(&read.workspace, 4, 3),
        ChartRange::All,
        "equal chart 3 reads as None"
    );
    assert_eq!(
        read.warnings,
        [
            ReadWarning::Viewport {
                window: WindowId(4),
                chart: ChartId(0),
                path: String::from("layouts[0].layout.children[0].node.viewport"),
                reason: ViewportProblem::EmptyRange,
            },
            ReadWarning::Viewport {
                window: WindowId(4),
                chart: ChartId(3),
                path: String::from("layouts[0].layout.children[1].node.children[1].node.viewport"),
                reason: ViewportProblem::EmptyRange,
            },
        ],
        "warnings follow windows and reading order"
    );
}

/// Bad viewport cases for versions 1 to 3: the JSON, the path, the problem and the case.
const OLD_VERSION_BAD_VIEWPORTS: &[(&str, &str, ViewportProblem, &str)] = &[
    (
        r#"{"start": 5, "end": 5, "y": "auto"}"#,
        "viewport",
        ViewportProblem::EmptyRange,
        "equal range",
    ),
    (
        r#"{"start": 9, "end": 5, "y": "auto"}"#,
        "viewport",
        ViewportProblem::EmptyRange,
        "inverted range",
    ),
    (
        r#"{"start": 0, "end": "1", "y": "auto"}"#,
        "viewport.end",
        ViewportProblem::Field {
            expected: "an integer of nanoseconds",
        },
        "bad end",
    ),
];

#[test]
fn versions_1_to_3_keep_the_chart_and_panes_on_a_bad_viewport() {
    let panes_json =
        r#"[{"id": 3, "height": 1.0, "axes": [{"id": 4, "side": "left", "y": "auto"}]}]"#;
    let saved_panes = PaneLayout::new(vec![Pane {
        id: PaneId(3),
        height: 1.0,
        axes: vec![YAxis {
            id: AxisId(4),
            side: AxisSide::Left,
            y: YRange::Auto,
            scale: AxisScale::Linear,
            margins: AxisMargins::default(),
        }],
    }])
    .unwrap();
    let versions = [
        (1, ""),
        (2, ""),
        (3, r#""history": {"undo": [], "redo": []},"#),
    ];
    for (version, history) in versions {
        for &(viewport, path, reason, case) in OLD_VERSION_BAD_VIEWPORTS {
            let text = format!(
                r#"{{"version": {version}, "seed": 7, "nodes": [], "connections": [],
                "drawings": [{{"tool": "line", "state": "92"}}], {history}
                "viewport": {viewport}, "panes": {panes_json}}}"#
            );
            let read = Workspace::from_json(&text).unwrap();
            assert_eq!(
                read.warnings,
                [ReadWarning::Viewport {
                    window: WindowId(0),
                    chart: ChartId(0),
                    path: String::from(path),
                    reason,
                }],
                "version {version}, {case}"
            );
            let chart = read.workspace.windows[0]
                .layout
                .as_ref()
                .unwrap()
                .chart(ChartId(0))
                .unwrap();
            assert_eq!(
                chart.range,
                ChartRange::All,
                "version {version}, {case}: viewport"
            );
            assert_eq!(chart.panes, saved_panes, "version {version}, {case}: panes");
            assert_eq!(
                read.workspace.graph.drawings[0].placement,
                DrawingPlacement {
                    chart: ChartId(0),
                    pane: PaneId(3),
                    axis: None,
                },
                "version {version}, {case}: drawing goes on the chart's pane"
            );
        }
    }
}

#[test]
fn version_4_adopts_chart_ids_for_bad_viewport_warnings() {
    // `fixtures/version-4.json` has charts 0, 2 and 4 in a split, adopted as graph charts 0, 1
    // and 2 in window 0.
    let text = include_str!("../../fixtures/version-4.json")
        .replacen(
            r#""start": 0, "end": 86400000000000, "y": "auto""#,
            r#""start": 10, "end": 10, "y": "auto""#,
            1,
        )
        .replacen(
            r#""y": {"fixed": {"start": 10.0, "end": 20.0}}"#,
            r#""y": "bad""#,
            1,
        );
    let read = Workspace::from_json(&text).unwrap();
    assert_eq!(
        chart_range(&read.workspace, 0, 0),
        ChartRange::Fixed(Viewport::new(Timestamp(0), Timestamp(3_600_000_000_000)).unwrap()),
        "chart 0 keeps its valid viewport"
    );
    assert_eq!(
        chart_range(&read.workspace, 0, 1),
        ChartRange::All,
        "chart 1's empty range reads as None"
    );
    assert_eq!(
        chart_range(&read.workspace, 0, 2),
        ChartRange::All,
        "chart 2's bad y reads as None"
    );
    assert_eq!(
        read.warnings,
        [
            ReadWarning::Viewport {
                window: WindowId(0),
                chart: ChartId(1),
                path: String::from("layout.children[1].node.children[0].node.viewport"),
                reason: ViewportProblem::EmptyRange,
            },
            ReadWarning::Viewport {
                window: WindowId(0),
                chart: ChartId(2),
                path: String::from("layout.children[1].node.children[1].node.viewport.y"),
                reason: ViewportProblem::Field { expected: Y_RANGE },
            },
        ],
        "warnings name the adopted graph chart ids"
    );
}

#[test]
fn version_5_adopts_chart_ids_and_keeps_valid_viewports() {
    // In `BASE`, window 2 has charts 0 (0..1) and 2 (5..9), adopted as graph charts 0 and 1.
    let text = with(r#""end": 9"#, r#""end": 5"#);
    let read = Workspace::from_json(&text).unwrap();
    assert_eq!(
        chart_range(&read.workspace, 2, 0),
        ChartRange::Fixed(Viewport::new(Timestamp(0), Timestamp(1)).unwrap()),
        "first chart keeps its valid viewport"
    );
    assert_eq!(
        chart_range(&read.workspace, 2, 1),
        ChartRange::All,
        "second chart's empty viewport reads as None"
    );
    assert_eq!(
        read.warnings,
        [ReadWarning::Viewport {
            window: WindowId(2),
            chart: ChartId(1),
            path: String::from("windows[0].layout.children[1].node.viewport"),
            reason: ViewportProblem::EmptyRange,
        }],
        "chart 2 in JSON becomes graph chart 1"
    );
    let inverted = with(r#""end": 1"#, r#""end": 0"#);
    let read = Workspace::from_json(&inverted).unwrap();
    assert_eq!(
        chart_range(&read.workspace, 2, 0),
        ChartRange::All,
        "first chart reads as None"
    );
    assert_eq!(
        chart_range(&read.workspace, 2, 1),
        ChartRange::Fixed(Viewport::new(Timestamp(5), Timestamp(9)).unwrap()),
        "second chart keeps its valid viewport"
    );
    assert_eq!(
        read.warnings,
        [ReadWarning::Viewport {
            window: WindowId(2),
            chart: ChartId(0),
            path: String::from("windows[0].layout.children[0].node.viewport"),
            reason: ViewportProblem::EmptyRange,
        }],
        "warning points to the first chart"
    );
    assert!(BASE.contains("\"version\": 5"), "BASE is version 5");
}

#[test]
fn version_6_maps_warnings_for_paired_and_fresh_charts_in_key_order() {
    // Window 4 is listed before window 2 in JSON. Window 2 pairs layout chart 0 with graph
    // chart 3; window 4 doesn't pair (2 graph charts vs 1 layout chart) and gets fresh chart 9.
    let text = r#"{"version": 6, "seed": 0, "nodes": [], "connections": [],
        "drawings": [], "windows": [2, 4],
        "charts": [{"chart": 3, "window": 2, "symbol": "SOL", "timeframe": "1d"},
            {"chart": 5, "window": 4, "symbol": "BTC", "timeframe": "1h"},
            {"chart": 6, "window": 4, "symbol": "BTC", "timeframe": "1h"}],
        "series": [], "layers": [],
        "history": {"undo": [[{"edit": "remove-chart", "chart": 7}]], "redo": []},
        "layouts": [
            {"window": 4, "layout": {"chart": 0, "viewport": {"start": 9, "end": 3, "y": "auto"},
                "panes": [{"id": 0, "height": 1.0,
                    "axes": [{"id": 1, "side": "right", "y": "auto"}]}],
                "link": null, "symbol": "ETH"}},
            {"window": 2, "layout": {"chart": 0, "viewport": {"start": 1.5, "end": 2, "y": "auto"},
                "panes": [{"id": 0, "height": 1.0,
                    "axes": [{"id": 1, "side": "right", "y": "auto"}]}],
                "link": null, "symbol": "DOGE"}},
            {"window": 1, "layout": {"chart": 0, "viewport": {"start": 1, "end": 2, "y": "auto"},
                "panes": [{"id": 0, "height": 1.0,
                    "axes": [{"id": 1, "side": "right", "y": "auto"}]}],
                "link": null, "symbol": null}}],
        "shells": {}}"#;
    let read = Workspace::from_json(text).unwrap();
    assert_eq!(
        chart_range(&read.workspace, 1, 8),
        ChartRange::Fixed(Viewport::new(Timestamp(1), Timestamp(2)).unwrap()),
        "window 1's valid viewport stays"
    );
    assert_eq!(
        chart_range(&read.workspace, 2, 3),
        ChartRange::All,
        "paired chart 3 reads as None"
    );
    assert_eq!(
        chart_range(&read.workspace, 4, 9),
        ChartRange::All,
        "fresh chart 9 reads as None"
    );
    assert_eq!(
        read.warnings,
        [
            ReadWarning::Viewport {
                window: WindowId(2),
                chart: ChartId(3),
                path: String::from("layouts[1].layout.viewport.start"),
                reason: ViewportProblem::Field {
                    expected: "an integer of nanoseconds",
                },
            },
            ReadWarning::Viewport {
                window: WindowId(4),
                chart: ChartId(9),
                path: String::from("layouts[0].layout.viewport"),
                reason: ViewportProblem::EmptyRange,
            },
        ],
        "warnings follow sorted window keys and carry adopted graph ids"
    );
}

#[test]
fn layout_from_json_reads_a_bad_viewport_as_none() {
    let text = r#"{"chart": 4, "viewport": {"start": 8, "end": 3, "y": "auto"},
        "panes": [{"id": 0, "height": 1.0, "axes": [{"id": 1, "side": "right", "y": "auto"}]}],
        "link": null}"#;
    let layout = layout_from_json(text).unwrap();
    assert_eq!(
        layout.chart(ChartId(4)).unwrap().range,
        ChartRange::All,
        "an inverted viewport reads as None"
    );
    let non_object = r#"{"chart": 4, "viewport": [],
        "panes": [{"id": 0, "height": 1.0, "axes": [{"id": 1, "side": "right", "y": "auto"}]}],
        "link": null}"#;
    assert_eq!(
        layout_from_json(non_object),
        Err(ReadError::Field {
            path: String::from("viewport"),
            expected: "an object",
        }),
        "a non-object viewport is still refused"
    );
    let round_trip = Workspace::from_json(&written_workspace().to_json());
    assert!(
        round_trip.is_ok_and(|read| read.warnings.is_empty()),
        "clean workspace leaves no warnings"
    );
    let empty_layout = ChartLayout::single(
        ChartId(4),
        achart_view::Chart {
            range: ChartRange::All,
            panes: PaneLayout::default(),
            link: None,
        },
    );
    assert_eq!(
        layout, empty_layout,
        "everything besides the bad viewport matches"
    );
}

#[test]
fn read_warnings_and_viewport_problems_explain_themselves() {
    assert_eq!(
        ViewportProblem::EmptyRange.to_string(),
        "the viewport's end must be after its start",
        "empty range problem"
    );
    assert_eq!(
        ViewportProblem::Field {
            expected: "an integer of nanoseconds",
        }
        .to_string(),
        "must be an integer of nanoseconds",
        "field problem"
    );
    let empty = ReadWarning::Viewport {
        window: WindowId(4),
        chart: ChartId(2),
        path: String::from("layouts[0].layout.viewport"),
        reason: ViewportProblem::EmptyRange,
    };
    assert_eq!(
        empty.to_string(),
        "chart 2 in window 4 (layouts[0].layout.viewport): \
         the viewport's end must be after its start; showing every row",
        "empty range warning"
    );
    let field = ReadWarning::Viewport {
        window: WindowId(9),
        chart: ChartId(0),
        path: String::from("layouts[1].layout.viewport.start"),
        reason: ViewportProblem::Field {
            expected: "an integer of nanoseconds",
        },
    };
    assert_eq!(
        field.to_string(),
        "chart 0 in window 9: layouts[1].layout.viewport.start must be an integer of nanoseconds; \
         showing every row",
        "field warning"
    );
    // Sanity check that `clean` pairs a workspace with an empty warning list.
    assert_eq!(
        clean(written_workspace()).warnings,
        Vec::new(),
        "clean helper sets empty warnings"
    );
}
