//! Tests of format version 7: layouts keyed by the graph's windows and naming its charts, how
//! versions 5 and 6 convert to it, and the placements a host drops on a pane that is gone
//! (#357, ADR 0066).

use alloc::borrow::ToOwned;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use achart_core::{
    ChartState, Drawing, DrawingPlacement, DroppedDrawing, LayerScope, Missing, Placement,
    SeriesId, Unplaced, WindowId,
};
use achart_view::{AxisId, ChartId, ChartLayout, ChartLayoutError, ChartRange, LayoutNode, PaneId};

use super::{clean, read_clean, written_layout, written_workspace};
use crate::{
    MissingPanes, ReadError, SavedTheme, StoresFolder, ThemeScope, WindowsError, Workspace,
    check_workspace, layout_from_json, layout_to_json,
};

mod fixture;

/// The last version 7 fixture, with drawing placements.
const FIXTURE: &str = include_str!("../../fixtures/version-7-drawing-placements.json");

/// The frozen fixture an engine from before #421 wrote, with no drawing placements, which reads
/// to [`fixture::before_placements`].
const THEME_LAYERS: &str = include_str!("../../fixtures/version-7-theme-layers.json");

/// The frozen fixture an engine from before #458 wrote, with its theme layers as `theme` members
/// of its layouts, which reads to the same workspace as [`THEME_LAYERS`].
const THEME_MEMBERS: &str = include_str!("../../fixtures/version-7.json");

const VERSION_8: &str = include_str!("../../fixtures/version-8.json");
const VERSION_9: &str = include_str!("../../fixtures/version-9.json");
const VERSION_10: &str = include_str!("../../fixtures/version-10.json");

#[test]
fn version_8_keeps_each_series_settings_version() {
    let mut expected = fixture::version_7();
    expected
        .graph
        .series
        .first_mut()
        .unwrap()
        .series
        .settings_version = Some(17);
    for edit in expected
        .graph
        .history
        .undo
        .iter_mut()
        .flat_map(|step| &mut step.edits)
    {
        if let achart_core::SavedEdit::AddSeries { series, .. } = edit {
            series.settings_version = Some(23);
        }
        if let achart_core::SavedEdit::SetSeries { series, .. } = edit {
            series.settings_version = Some(42);
        }
    }
    let read = read_clean(VERSION_8);
    assert_eq!(read.graph, expected.graph);
    assert_eq!(read.stores, StoresFolder::Plugins);
}

#[test]
fn version_9_still_opens() {
    let read = read_clean(VERSION_9);
    assert_eq!(read.stores, StoresFolder::Numbered(7));
    assert_eq!(read.graph, read_clean(VERSION_8).graph);
}

#[test]
fn version_10_lets_a_node_own_a_node() {
    let mut expected = read_clean(VERSION_9);
    let (panel, note) = (
        achart_core::NodeId::from_index(3),
        achart_core::NodeId::from_index(5),
    );
    let owner = Some(achart_core::Owner::Node(panel));
    expected
        .graph
        .owners
        .insert(note, achart_core::Owner::Node(panel));
    let step = expected.graph.history.undo.last_mut().unwrap();
    step.edits
        .push(achart_core::SavedEdit::SetOwner { node: note, owner });
    assert_eq!(expected.to_json(), VERSION_10);
    assert_eq!(read_clean(VERSION_10).graph, expected.graph);
    let bad = VERSION_10.replacen(r#""node": 3"#, r#""node": -3"#, 1);
    assert!(
        matches!(Workspace::from_json(&bad), Err(ReadError::Field { path, .. }) if path == "nodes[3].owner"),
    );
}

#[test]
fn version_9_names_a_stores_folder_and_older_versions_ignore_one() {
    let member = r#""stores": "stores-7""#;
    let with = |stores: &str| VERSION_9.replacen(member, &format!(r#""stores": {stores}"#), 1);
    assert_eq!(
        read_clean(&with(r#""plugins""#)).stores,
        StoresFolder::Plugins
    );
    for bad in [
        r#""stores-""#,
        r#""stores-07""#,
        r#""stores-+7""#,
        r#""stores-4294967296""#,
        r#""stores-7/..""#,
        r#""../plugins""#,
        r#""Plugins""#,
        "7",
        "null",
    ] {
        assert!(
            matches!(Workspace::from_json(&with(bad)), Err(ReadError::Field { path, .. }) if path == "stores"),
            "{bad}"
        );
    }
    let missing = VERSION_9.replacen(&format!("  {member},\n"), "", 1);
    assert!(Workspace::from_json(&missing).is_err(), "missing");
    let older = VERSION_9.replacen(r#""version": 9"#, r#""version": 8"#, 1);
    assert_eq!(read_clean(&older).stores, StoresFolder::Plugins);
}

#[test]
fn a_stores_folder_reads_back_from_its_name() {
    for folder in [
        StoresFolder::Plugins,
        StoresFolder::Numbered(0),
        StoresFolder::Numbered(10),
        StoresFolder::Numbered(u32::MAX),
    ] {
        assert_eq!(StoresFolder::from_name(&folder.to_string()), Some(folder));
    }
}

#[test]
fn a_legacy_series_has_no_known_version_even_after_a_save() {
    let expected = fixture::version_7();
    for text in [
        FIXTURE.to_owned(),
        VERSION_8.replacen(r#""version": 8"#, r#""version": 7"#, 1),
    ] {
        let read = read_clean(&text);
        assert_eq!(read.graph, expected.graph);
        let written = read.to_json();
        assert_eq!(written.matches(r#""settings_version": null"#).count(), 4);
        assert_eq!(read_clean(&written).graph, expected.graph);
    }
}

#[test]
fn version_8_requires_a_nullable_u32_on_live_and_historical_series() {
    for version in [17, 23, 42] {
        let member = format!(r#""settings_version": {version},"#);
        for bad in ["", "-1", "4294967296", "1.5", r#""1""#] {
            let replacement = if bad.is_empty() {
                String::new()
            } else {
                format!(r#""settings_version": {bad},"#)
            };
            let text = VERSION_8.replacen(&member, &replacement, 1);
            assert!(
                matches!(Workspace::from_json(&text), Err(ReadError::Field {path, ..}) if path.ends_with(".settings_version")),
                "{version} replaced with {bad}"
            );
        }
    }
}

#[test]
fn version_7_still_opens() {
    let placed = fixture::version_7();
    let unplaced = fixture::before_placements();
    for (text, name, expected) in [
        (FIXTURE, "drawing placements", &placed),
        (THEME_LAYERS, "theme layers", &unplaced),
        (THEME_MEMBERS, "theme members", &unplaced),
    ] {
        let read = read_clean(text);
        assert_eq!(read.graph, expected.graph, "the graph, from {name}");
        assert_eq!(read.shells, expected.shells, "the shells, from {name}");
        // The layout holds a NaN, which no `PartialEq` finds equal to itself.
        assert_eq!(
            format!("{:?}", read.windows),
            format!("{:?}", expected.windows),
            "the windows, from {name}"
        );
    }
}

/// A version 6 file whose history names chart 7, with layouts under three keys:
///
/// - 1, which the graph has no window for;
/// - 2, a window of the graph's chart 3, and a layout of one chart, which pair up;
/// - 4, a window of the graph's charts 5 and 6, and a layout of one chart with a symbol, a theme
///   and a log axis, which don't.
const VERSION_6: &str = r#"{"version": 6, "seed": 0, "nodes": [], "connections": [],
    "drawings": [], "windows": [2, 4],
    "charts": [{"chart": 3, "window": 2, "symbol": "SOL", "timeframe": "1d"},
        {"chart": 5, "window": 4, "symbol": "BTC", "timeframe": "1h"},
        {"chart": 6, "window": 4, "symbol": "BTC", "timeframe": "1h"}],
    "series": [], "layers": [],
    "history": {"undo": [[{"edit": "remove-chart", "chart": 7}]], "redo": []},
    "layouts": [
        {"window": 4, "layout": {"chart": 0, "viewport": null,
            "panes": [{"id": 0, "height": 1.0,
                "axes": [{"id": 1, "side": "right", "y": "auto", "scale": "log"}]}],
            "link": null, "symbol": "ETH", "theme": {"values": {"knob.weight": "2"}}}},
        {"window": 2, "layout": {"chart": 0, "viewport": null,
            "panes": [{"id": 0, "height": 1.0, "axes": [{"id": 1, "side": "right", "y": "auto"}]}],
            "link": null, "symbol": "DOGE"}},
        {"window": 1, "layout": {"chart": 0, "viewport": null,
            "panes": [{"id": 0, "height": 1.0, "axes": [{"id": 1, "side": "right", "y": "auto"}]}],
            "link": null, "symbol": null}}],
    "shells": {}}"#;

#[test]
fn a_version_6_layout_becomes_its_graph_window_s() {
    let read = read_clean(VERSION_6);
    assert_eq!(
        read.graph.windows,
        BTreeSet::from([WindowId(1), WindowId(2), WindowId(4)]),
        "a key the graph has names its window, and one it hasn't adds a window"
    );
    let chart = |window, symbol: &str, timeframe: &str| ChartState {
        symbol: symbol.to_owned(),
        timeframe: timeframe.to_owned(),
        window: WindowId(window),
    };
    assert_eq!(
        read.graph.charts,
        BTreeMap::from([
            (ChartId(3), chart(2, "SOL", "1d")),
            (ChartId(5), chart(4, "BTC", "1h")),
            (ChartId(6), chart(4, "BTC", "1h")),
            (ChartId(8), chart(1, "", "")),
            (ChartId(9), chart(4, "ETH", "")),
        ]),
        "window 2's layout takes the graph's chart 3 as it is, and the others' charts are new, \
         above 7, in the order of the keys, with their symbols"
    );
    let ids: Vec<(u64, Vec<ChartId>)> = read
        .windows
        .iter()
        .map(|window| {
            let charts = window.layout.iter().flat_map(ChartLayout::charts);
            (window.key, charts.map(|(id, _)| id).collect())
        })
        .collect();
    assert_eq!(
        ids,
        [
            (1, vec![ChartId(8)]),
            (2, vec![ChartId(3)]),
            (4, vec![ChartId(9)])
        ]
    );
    assert_eq!(check_workspace(&read), Ok(()));
    let again = read.to_json();
    assert!(again.starts_with("{\n  \"version\": 10,"), "{again}");
    let layouts = again.split("\"layouts\"").nth(1).unwrap();
    assert!(
        !layouts.contains("symbol"),
        "a layout has no symbol: {layouts}"
    );
    assert_eq!(
        Workspace::from_json(&again),
        Ok(clean(read)),
        "saved again, it is version 10 and reads back the same"
    );
}

#[test]
fn a_layout_pairs_with_as_many_graph_charts_in_reading_order() {
    let text = VERSION_6
        .replacen(
            r#"{"window": 4, "layout": {"chart": 0,"#,
            r#"{"window": 4, "layout": {"split": 1, "direction": "left-to-right", "children": [
                {"share": 1.0, "node": {"chart": 2, "viewport": null, "link": null,
                    "panes": [{"id": 0, "height": 1.0,
                        "axes": [{"id": 1, "side": "right", "y": "auto"}]}]}},
                {"share": 1.0, "node": {"chart": 0,"#,
            1,
        )
        .replacen(
            r#""theme": {"values": {"knob.weight": "2"}}}},"#,
            r#""theme": {"values": {"knob.weight": "2"}}}}]}},"#,
            1,
        );
    let read = read_clean(&text);
    let window = read.windows.iter().find(|window| window.key == 4).unwrap();
    let ids: Vec<ChartId> = window
        .layout
        .iter()
        .flat_map(ChartLayout::charts)
        .map(|(id, _)| id)
        .collect();
    assert_eq!(
        ids,
        [ChartId(5), ChartId(6)],
        "the graph's charts in order of id are the layout's in reading order"
    );
    assert_eq!(
        themed_charts(&read),
        [ChartId(6)],
        "a theme follows its chart"
    );
    assert_eq!(read.graph.charts.len(), 4, "only window 1 got a new chart");
    assert_eq!(read.unshown_charts(), [], "every chart shows");
}

#[test]
fn a_converted_chart_keeps_its_theme_and_axes() {
    let read = read_clean(VERSION_6);
    let themed = read.windows.get(2).unwrap();
    let axis = themed
        .layout
        .as_ref()
        .unwrap()
        .chart(ChartId(9))
        .unwrap()
        .panes
        .panes()[0]
        .axes[0]
        .scale;
    assert_eq!(
        axis,
        achart_view::AxisScale::Log,
        "the axis keeps its scale"
    );
    assert_eq!(
        themed_charts(&read),
        [ChartId(9)],
        "the chart's theme follows its new id"
    );
}

/// The charts that have a theme layer in `read`'s graph, in order of key.
fn themed_charts(read: &Workspace) -> Vec<ChartId> {
    read.graph
        .layers
        .iter()
        .filter_map(|(key, layer)| match layer.scope {
            LayerScope::Chart(chart) if *key == ThemeScope::Chart(chart).key() => Some(chart),
            LayerScope::Chart(_)
            | LayerScope::Workspace
            | LayerScope::Window(_)
            | LayerScope::Node(_)
            | LayerScope::Series(_) => None,
        })
        .collect()
}

#[test]
fn a_conversion_that_runs_out_of_chart_ids_is_refused() {
    let text = VERSION_6.replacen(r#""chart": 7}"#, r#""chart": 9007199254740990}"#, 1);
    assert_eq!(
        Workspace::from_json(&text),
        Err(ReadError::Field {
            path: String::from("layouts"),
            expected: "layouts whose charts fit below 2^53 with the graph's",
        }),
        "the second chart would get 2^53"
    );
    let last = VERSION_6.replacen(r#""chart": 7}"#, r#""chart": 9007199254740989}"#, 1);
    let read = read_clean(&last);
    assert_eq!(
        read.graph.charts.keys().last(),
        Some(&ChartId(9_007_199_254_740_991)),
        "the last chart below 2^53 fits"
    );
}

#[test]
fn a_version_7_layout_names_the_graph_s_window_and_charts() {
    let mut workspace = written_workspace();
    assert_eq!(check_workspace(&workspace), Ok(()));
    workspace.graph.windows.remove(&WindowId(9));
    assert_eq!(
        check_workspace(&workspace),
        Err(WindowsError::NoGraphWindow(9)),
        "a key the graph has no window for"
    );
    let mut workspace = written_workspace();
    workspace.graph.charts.remove(&ChartId(2));
    assert_eq!(
        check_workspace(&workspace),
        Err(WindowsError::ChartNotInWindow {
            window: 4,
            chart: ChartId(2),
        }),
        "a chart the graph doesn't have"
    );
    let mut workspace = written_workspace();
    if let Some(chart) = workspace.graph.charts.get_mut(&ChartId(3)) {
        chart.window = WindowId(9);
    }
    assert_eq!(
        check_workspace(&workspace),
        Err(WindowsError::ChartNotInWindow {
            window: 4,
            chart: ChartId(3),
        }),
        "a chart in another window"
    );
    let text = written_workspace().to_json().replacen(
        "\"window\": 4,\n      \"layout\"",
        "\"window\": 5,\n      \"layout\"",
        1,
    );
    assert_eq!(
        Workspace::from_json(&text),
        Err(ReadError::Windows(WindowsError::NoGraphWindow(5))),
        "a read checks them"
    );
    assert_eq!(
        WindowsError::NoGraphWindow(5).to_string(),
        "window 5 has a layout, and the graph has no such window"
    );
    assert_eq!(
        WindowsError::ChartNotInWindow {
            window: 4,
            chart: ChartId(3),
        }
        .to_string(),
        "window 4's layout has chart 3, which the graph doesn't have in it"
    );
}

#[test]
fn a_graph_chart_needs_no_layout() {
    let mut workspace = written_workspace();
    workspace.graph.charts.insert(
        ChartId(6),
        ChartState {
            symbol: String::new(),
            timeframe: String::new(),
            window: WindowId(9),
        },
    );
    assert_eq!(check_workspace(&workspace), Ok(()), "as in a headless run");
    let read = read_clean(&workspace.to_json());
    assert_eq!(read.graph, workspace.graph);
}

#[test]
fn placements_on_a_pane_that_is_gone_are_dropped_and_reported() {
    let mut workspace = written_workspace();
    let placed = |chart, pane| Placement {
        chart: ChartId(chart),
        pane: PaneId(pane),
        axis: AxisId(1),
    };
    workspace.graph.charts.insert(
        ChartId(6),
        ChartState {
            symbol: String::new(),
            timeframe: String::new(),
            window: WindowId(9),
        },
    );
    let line = workspace.graph.series.first_mut().unwrap();
    line.series.placements = vec![placed(0, 5), placed(0, 0), placed(6, 5), placed(2, 3)];
    let other = workspace.graph.series.get_mut(1).unwrap();
    other.series.placements = vec![placed(3, 0), placed(3, 9)];
    let dropped = workspace.drop_missing_panes();
    assert_eq!(dropped.drawings, [], "no drawing is on a pane that is gone");
    assert_eq!(
        dropped.placements,
        [
            Unplaced {
                series: SeriesId(3),
                placement: placed(0, 5),
                missing: Missing::Pane,
            },
            Unplaced {
                series: SeriesId(3),
                placement: placed(2, 3),
                missing: Missing::Pane,
            },
            Unplaced {
                series: SeriesId(1),
                placement: placed(3, 9),
                missing: Missing::Pane,
            },
        ],
        "in the order of the series and their placements"
    );
    let kept: Vec<Vec<Placement>> = workspace
        .graph
        .series
        .iter()
        .map(|saved| saved.series.placements.clone())
        .collect();
    assert_eq!(
        kept,
        [vec![placed(0, 0), placed(6, 5)], vec![placed(3, 0)]],
        "a pane its chart has, and any pane of a chart in no layout, stay"
    );
    assert_eq!(
        workspace.drop_missing_panes(),
        MissingPanes::default(),
        "nothing left to drop"
    );
}

#[test]
fn drawings_on_a_pane_that_is_gone_are_dropped_and_reported() {
    let mut workspace = written_workspace();
    workspace.graph.charts.insert(
        ChartId(6),
        ChartState {
            symbol: String::new(),
            timeframe: String::new(),
            window: WindowId(9),
        },
    );
    let drawing = |chart, pane| Drawing {
        tool: String::from("line"),
        state: Vec::new(),
        placement: DrawingPlacement {
            chart: ChartId(chart),
            pane: PaneId(pane),
            axis: None,
        },
    };
    workspace.graph.drawings = vec![drawing(2, 3), drawing(2, 0), drawing(6, 5), drawing(3, 9)];
    let dropped = workspace.drop_missing_panes();
    assert_eq!(dropped.placements, [], "every series' placement stays");
    assert_eq!(
        dropped.drawings,
        [
            DroppedDrawing {
                drawing: drawing(2, 3),
                missing: Missing::Pane,
            },
            DroppedDrawing {
                drawing: drawing(3, 9),
                missing: Missing::Pane,
            },
        ],
        "the drawings on a pane their chart's layout lacks, in drawing order"
    );
    assert_eq!(
        workspace.graph.drawings,
        [drawing(2, 0), drawing(6, 5)],
        "a pane its chart has, and any pane of a chart in no layout, keep theirs"
    );
}

#[test]
fn a_layout_reads_back_from_its_json() {
    let layout = written_layout();
    let text = layout_to_json(&layout);
    assert!(text.starts_with("{\n  \"split\": 1,"), "{text}");
    // The layout holds a NaN, which no `PartialEq` finds equal to itself.
    assert_eq!(
        format!("{:?}", layout_from_json(&text)),
        format!("{:?}", Ok::<_, ReadError>(layout)),
    );
    assert!(
        matches!(layout_from_json("{"), Err(ReadError::Syntax(_))),
        "text that isn't JSON"
    );
    let lonely = r#"{"split": 3, "direction": "left-to-right", "children": [{"share": 1.0,
        "node": {"chart": 0, "viewport": null, "link": null, "panes": [{"id": 0,
            "height": 1.0, "axes": [{"id": 1, "side": "right", "y": "auto"}]}]}}]}"#;
    assert_eq!(
        layout_from_json(lonely),
        Err(ReadError::Layout(ChartLayoutError::LonelySplit(
            achart_view::SplitId(3)
        ))),
        "a layout that breaks a rule"
    );
    let root = LayoutNode::Chart {
        id: ChartId(4),
        chart: achart_view::Chart {
            range: ChartRange::All,
            panes: achart_view::PaneLayout::default(),
            link: None,
        },
    };
    let single = ChartLayout::new(root).unwrap();
    assert_eq!(layout_from_json(&layout_to_json(&single)), Ok(single));
    assert!(SavedTheme::new().is_empty());
}
