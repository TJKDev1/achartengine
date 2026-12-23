//! Tests of the graph's windows, charts, owners, series, settings layers and settings versions,
//! which format version 6 added and version 7 keeps, the history's edits of them, and opening
//! version 5 and 6 files (#296, #315, #317, #327). The seeded session saves as the current version, with a
//! layout of the graph's charts for each of its windows (#357).

use achart_abi::SettingsCodec;
use alloc::borrow::ToOwned;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::Settings;
use achart_core::{
    AppEdit, ChartState, Drawing, DrawingId, DrawingPlacement, Graph, LayerScope, NodeId, Owner,
    Placement, Rng, SavedEdit, SavedGraph, Series, SeriesId, SettingsLayer, Timestamp, WindowId,
};
use achart_view::{
    AxisId, AxisMargins, AxisScale, AxisSide, Chart, ChartId, ChartLayout, ChartRange, Direction,
    LayoutNode, Pane, PaneId, PaneLayout, Split, SplitChild, SplitId, YAxis, YRange,
};

use super::{BASE, clean, describe, factory, read_clean, with, written_workspace};
use crate::{MissingPanes, ReadError, SavedWindow, WindowsError, Workspace, check_workspace};

mod fixture;

#[test]
fn version_6_still_opens() {
    // This file is frozen: this engine reads it as version 6 defines it; version 7 converts it
    // (ADR 0066).
    let text = include_str!("../../fixtures/version-6.json");
    let read = read_clean(text);
    let expected = fixture::version_6();
    assert_eq!(read.graph, expected.graph, "the graph");
    assert_eq!(read.shells, expected.shells, "the shells");
    assert_eq!(
        read.unshown_charts(),
        [ChartId(0)],
        "the graph's chart 0 is one, and window 4's layout three, so no window shows chart 0"
    );
    // The layout holds a NaN, which no `PartialEq` finds equal to itself, so the windows are
    // compared as their debug text, which writes a NaN as `NaN`.
    assert_eq!(
        format!("{:?}", read.windows),
        format!("{:?}", expected.windows),
        "the windows"
    );
}

#[test]
fn a_version_6_axis_reads_its_scale() {
    let part = "\"side\": \"left\",\n                            \"y\": \"auto\"";
    let text = include_str!("../../fixtures/version-6.json");
    assert!(text.contains(part), "the fixture has a left axis");
    let log = text.replacen(part, &format!("{part}, \"scale\": \"log\""), 1);
    let scales = |text: &str| -> Vec<(AxisId, AxisScale)> {
        let read = read_clean(text);
        let mut scales = Vec::new();
        for window in &read.windows {
            for (_, chart) in window.layout.iter().flat_map(ChartLayout::charts) {
                for pane in chart.panes.panes() {
                    scales.extend(pane.axes.iter().map(|axis| (axis.id, axis.scale)));
                }
            }
        }
        scales
    };
    let before = scales(text);
    let after = scales(&log);
    assert!(
        before.iter().all(|&(_, scale)| scale == AxisScale::Linear),
        "every axis of the fixture is linear: {before:?}"
    );
    let changed: Vec<_> = after
        .iter()
        .zip(&before)
        .filter(|(after, before)| after != before)
        .map(|(after, _)| *after)
        .collect();
    assert_eq!(
        changed,
        [(AxisId(2), AxisScale::Log)],
        "the left axis is on a log scale, and only it"
    );
}

#[test]
fn a_version_5_file_opens_with_its_panels_as_owners() {
    let text = include_str!("../../fixtures/version-5.json");
    let read = read_clean(text);
    assert_eq!(
        read.graph.windows.iter().copied().collect::<Vec<_>>(),
        [WindowId(0), WindowId(1), WindowId(2)],
        "each window, the one with a panel among them, under its key"
    );
    assert_eq!(
        read.graph.owners,
        BTreeMap::from([(NodeId::from_index(0), Owner::Window(WindowId(2)))]),
        "its panel, owned by it"
    );
    assert_eq!(check_workspace(&read), Ok(()));
    let again = read.to_json();
    assert!(again.starts_with("{\n  \"version\": 10,"), "{again}");
    assert_eq!(
        Workspace::from_json(&again),
        Ok(clean(read)),
        "saved again, it is version 10 and reads back the same"
    );
}

#[test]
fn a_version_5_panel_of_no_saved_node_is_dropped() {
    let text = with(
        r#"{"window": 5, "layout": {"chart": 0, "viewport": null,"#,
        r#"{"window": 4, "layout": null, "panels": [9]},
           {"window": 5, "layout": {"chart": 0, "viewport": null,"#,
    );
    let read = read_clean(&text);
    let keys: Vec<u64> = read.windows.iter().map(|window| window.key).collect();
    assert_eq!(
        keys,
        [2, 5],
        "window 4, left with nothing once node 9's panel goes, goes too"
    );
    assert_eq!(
        read.windows.first().map(|window| window.panels.clone()),
        Some(vec![NodeId::from_index(0)]),
        "window 2 keeps node 0's panel and loses node 7's, since node 7 isn't saved"
    );
    assert!(
        !read.graph.owners.contains_key(&NodeId::from_index(9)),
        "nothing owns a node that isn't saved"
    );
    assert_eq!(check_workspace(&read), Ok(()));
}

#[test]
fn panels_are_what_the_owners_put_in_a_window() {
    let mut workspace = written_workspace();
    assert_eq!(check_workspace(&workspace), Ok(()));
    let window = workspace.windows.first_mut().unwrap();
    window.panels.push(NodeId::from_index(1));
    assert_eq!(
        check_workspace(&workspace),
        Err(WindowsError::PanelsNotOwned(4)),
        "a panel no owner puts there"
    );
    let mut unlisted = written_workspace();
    unlisted
        .graph
        .owners
        .insert(NodeId::from_index(1), Owner::Window(WindowId(4)));
    assert_eq!(
        check_workspace(&unlisted),
        Err(WindowsError::PanelsNotOwned(4)),
        "a node owned by the window that isn't among its panels"
    );
    let text = unlisted.to_json();
    let read = read_clean(&text);
    assert_eq!(
        read.windows.first().map(|window| window.panels.clone()),
        Some(vec![NodeId::from_index(1), NodeId::from_index(2)]),
        "a read gives a window the nodes its owners put in it, in order of id"
    );
    let listed = written_with(
        "\"window\": 4,\n      \"layout\"",
        "\"window\": 4, \"panels\": [1],\n      \"layout\"",
    );
    assert_eq!(
        read_clean(&listed).windows.first().unwrap().panels,
        [NodeId::from_index(2)],
        "a read past version 5 reads past a panels member and takes the owners'"
    );
    assert!(
        !WindowsError::PanelsNotOwned(4).to_string().is_empty(),
        "the error has a message"
    );
}

/// The text of [`written_workspace`] with its first `part` replaced by `by`.
fn written_with(part: &str, by: &str) -> String {
    let text = written_workspace().to_json();
    assert!(text.contains(part), "the written text has {part}");
    text.replacen(part, by, 1)
}

#[test]
fn ids_of_windows_charts_and_series_stay_below_2_to_the_53() {
    let cases = [
        (
            "\"windows\": [4, 9]",
            "\"windows\": [9007199254740992, 9]",
            "windows[0]",
        ),
        (
            "\"chart\": 0,\n      \"window\": 4",
            "\"chart\": 9007199254740992,\n      \"window\": 4",
            "charts[0].chart",
        ),
        (
            "\"id\": 3,\n      \"kind\": \"chart.line\"",
            "\"id\": 9007199254740992,\n      \"kind\": \"chart.line\"",
            "series[0].id",
        ),
    ];
    for (part, by, path) in cases {
        assert_eq!(
            Workspace::from_json(&written_with(part, by)),
            Err(ReadError::Field {
                path: String::from(path),
                expected: "an unsigned integer below 2^53",
            }),
            "{path}"
        );
    }
    let below = written_with(
        "\"windows\": [4, 9]",
        "\"windows\": [4, 9, 9007199254740991]",
    );
    assert!(
        Workspace::from_json(&below).is_ok(),
        "2^53 - 1 is the highest id"
    );
}

#[test]
fn a_window_a_chart_or_a_layer_twice_is_refused() {
    let cases = [
        ("\"windows\": [4, 9]", "\"windows\": [4, 4, 9]", "windows"),
        (
            "\"charts\": [",
            r#""charts": [{"chart": 0, "window": 4, "symbol": "ETH", "timeframe": ""},"#,
            "charts",
        ),
        (
            "\"layers\": [",
            r#""layers": [{"key_hex": "ff01", "scope": "workspace", "settings_version": 1,
                "values": {}},"#,
            "layers",
        ),
    ];
    for (part, by, path) in cases {
        assert_eq!(
            Workspace::from_json(&written_with(part, by)),
            Err(ReadError::Field {
                path: String::from(path),
                expected: "an array with each id or key once",
            }),
            "{path}: keeping either would drop the other"
        );
    }
}

#[test]
fn version_6_edits_are_refused_before_version_6() {
    let text = with(
        r#""history": {"undo": [], "redo": []}"#,
        r#""history": {"undo": [[{"edit": "add-window", "window": 1}]], "redo": []}"#,
    );
    assert!(
        matches!(
            Workspace::from_json(&text),
            Err(ReadError::Field { ref path, .. }) if path == "history.undo[0][0].edit"
        ),
        "version 5 has no window edits"
    );
    assert!(BASE.contains("\"version\": 5"));
}

/// Changes to the written text that make a value wrong: the part, what replaces it, the
/// error's path and what the error says was expected.
const BAD_VALUES: &[(&str, &str, &str, &str)] = &[
    (
        "\"settings_version\": 3",
        "\"settings_version\": -3",
        "nodes[0].settings_version",
        "an unsigned 32-bit integer",
    ),
    (
        "\"owner\": {\n        \"window\": 4\n      }",
        "\"owner\": {\"window\": 4, \"chart\": 0}",
        "nodes[1].owner",
        r#"{"chart": an id}, {"window": an id} or {"node": an id}"#,
    ),
    (
        "\"owner\": {\n        \"window\": 4\n      }",
        "\"owner\": {\"window\": 9007199254740992}",
        "nodes[1].owner",
        r#"{"chart": an id}, {"window": an id} or {"node": an id}"#,
    ),
    (
        "\"owner\": {\n        \"window\": 4\n      }",
        "\"owner\": {\"series\": 2}",
        "nodes[1].owner",
        r#"{"chart": an id}, {"window": an id} or {"node": an id}"#,
    ),
    (
        "\"scope\": \"workspace\"",
        "\"scope\": \"everywhere\"",
        "layers[5].scope",
        r#""workspace", or {"chart": an id}, {"window": an id}, {"node": an id} or {"series": an id}"#,
    ),
    (
        "\"timeframe\": \"1h\"",
        "\"timeframe\": null",
        "charts[0].timeframe",
        "a string",
    ),
    (
        "\"chart\": 0,\n          \"pane\": 0",
        "\"chart\": 0,\n          \"pane\": \"0\"",
        "series[0].placements[0].pane",
        "an unsigned integer",
    ),
    (
        "\"chart\": 2,\n        \"pane\": 0",
        "\"chart\": 2,\n        \"pane\": \"0\"",
        "drawings[0].placement.pane",
        "an unsigned integer",
    ),
    (
        "\"chart\": 2,\n        \"pane\": 0",
        "\"chart\": 9007199254740992,\n        \"pane\": 0",
        "drawings[0].placement.chart",
        "an unsigned integer below 2^53",
    ),
    (
        "\"pane\": 0,\n        \"axis\": 1",
        "\"pane\": 0,\n        \"axis\": -1",
        "drawings[0].placement.axis",
        "an unsigned integer",
    ),
    (
        "\"state\": \"9201\",\n      \"placement\": {",
        "\"state\": \"9201\",\n      \"placement\": 3, \"x\": {",
        "drawings[0].placement",
        "an object",
    ),
    (
        "\"edit\": \"set-owner\",\n          \"node\": 2,\n          \"owner\": null",
        "\"edit\": \"set-owner\",\n          \"node\": 2",
        "history.undo[2][5].owner",
        r#"{"chart": an id}, {"window": an id}, {"node": an id} or null"#,
    ),
    (
        "\"edit\": \"app\",\n          \"apply\": \"01\"",
        "\"edit\": \"app\",\n          \"apply\": \"1\"",
        "history.undo[2][8].apply",
        "a string of hex digits",
    ),
    (
        "\"edit\": \"move-series\"",
        "\"edit\": \"jump-series\"",
        "history.undo[2][12].edit",
        crate::read::EDIT_KINDS_6,
    ),
];

#[test]
fn a_bad_version_6_value_is_reported_with_its_path() {
    for &(part, by, path, expected) in BAD_VALUES {
        assert_eq!(
            Workspace::from_json(&written_with(part, by)),
            Err(ReadError::Field {
                path: String::from(path),
                expected,
            }),
            "{path}"
        );
    }
}

/// The ids, kinds of edit and counts a [`session`] draws from.
struct Session {
    graph: Graph,
    rng: Rng,
    next_window: u64,
}

impl Session {
    fn below(&mut self, count: usize) -> usize {
        usize::try_from(self.rng.next_u64() % u64::try_from(count.max(1)).unwrap()).unwrap()
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> Option<T> {
        let at = self.below(items.len());
        items.get(at).copied()
    }

    fn windows(&self) -> Vec<WindowId> {
        self.graph.windows().collect()
    }

    fn charts(&self) -> Vec<ChartId> {
        self.graph.charts().map(|(id, _)| id).collect()
    }

    fn nodes(&self) -> Vec<NodeId> {
        self.graph.save().nodes.iter().map(|node| node.id).collect()
    }

    fn series(&self) -> Vec<SeriesId> {
        self.graph.series_in_order().map(|(id, _)| id).collect()
    }

    fn owner(&mut self) -> Option<Owner> {
        let charts = self.charts();
        let windows = self.windows();
        match self.below(3) {
            0 => self.pick(&charts).map(Owner::Chart),
            1 => self.pick(&windows).map(Owner::Window),
            _ => None,
        }
    }

    fn line(&mut self) -> Series {
        let nodes = self.nodes();
        let charts = self.charts();
        let input = self.pick(&nodes).unwrap_or(NodeId::from_index(0));
        let placements = self
            .pick(&charts)
            .map(|chart| Placement {
                chart,
                pane: PaneId(self.rng.next_u64() % 3),
                axis: AxisId(self.rng.next_u64() % 2),
            })
            .into_iter()
            .collect();
        Series {
            settings_version: None,
            kind: if self.below(4) == 0 {
                "someone.else".to_owned()
            } else {
                "chart.line".to_owned()
            },
            settings: Settings::new()
                .with("width", i64::try_from(self.below(5)).unwrap())
                .encode()
                .unwrap(),
            inputs: vec![input.output(0)],
            owner: self.owner(),
            placements,
        }
    }

    /// One of a few layer keys, some of them not UTF-8, so `key_hex` is written too.
    fn layer_key(&mut self) -> Vec<u8> {
        let k = u8::try_from(self.below(4)).unwrap();
        if self.below(3) == 0 {
            vec![0xff, k]
        } else {
            format!("k{k}").into_bytes()
        }
    }

    fn scope(&mut self) -> LayerScope {
        let charts = self.charts();
        let windows = self.windows();
        let nodes = self.nodes();
        let series = self.series();
        let picked = match self.below(5) {
            0 => self.pick(&charts).map(LayerScope::Chart),
            1 => self.pick(&windows).map(LayerScope::Window),
            2 => self.pick(&nodes).map(LayerScope::Node),
            3 => self.pick(&series).map(LayerScope::Series),
            _ => None,
        };
        picked.unwrap_or(LayerScope::Workspace)
    }

    /// Makes one edit drawn from the random numbers. An edit the graph refuses changes
    /// nothing, which is fine for this test.
    #[expect(clippy::too_many_lines, reason = "one short arm per kind of edit")]
    fn edit(&mut self) {
        let charts = self.charts();
        let windows = self.windows();
        let nodes = self.nodes();
        let series = self.series();
        let drawings: Vec<DrawingId> = self.graph.drawings().map(|(id, _)| id).collect();
        match self.below(22) {
            0 => {
                let id = WindowId(self.next_window);
                self.next_window += 1;
                self.graph.add_window(id);
            }
            1 => {
                if let Some(window) = self.pick(&windows) {
                    let symbol = format!("S{}", self.below(3));
                    let _refused = self.graph.add_chart(ChartState {
                        symbol,
                        timeframe: "1h".to_owned(),
                        window,
                    });
                }
            }
            2 => {
                if let Some(chart) = self.pick(&charts) {
                    let symbol = format!("S{}", self.below(3));
                    let _refused = self.graph.set_chart_symbol(chart, symbol);
                }
            }
            3 => {
                if let (Some(chart), Some(window)) = (self.pick(&charts), self.pick(&windows)) {
                    let _refused = self.graph.move_chart(chart, window);
                }
            }
            4 => {
                if let Some(chart) = self.pick(&charts) {
                    self.graph.remove_chart(chart);
                }
            }
            5 => {
                if let Some(window) = self.pick(&windows) {
                    self.graph.remove_window(window);
                }
            }
            6 => {
                let description = describe("noise", &Settings::new().with("n", 1_i64));
                match self.owner() {
                    Some(owner) => {
                        let _refused =
                            self.graph
                                .add_described_owned(description, owner, &mut factory);
                    }
                    None => {
                        let _refused = self.graph.add_described(description, &mut factory);
                    }
                }
            }
            7 => {
                if let Some(node) = self.pick(&nodes) {
                    let owner = self.owner();
                    let _refused = self.graph.set_owner(node, owner);
                }
            }
            8 => {
                let scope = self.scope();
                let key = self.layer_key();
                let values = if self.below(3) == 0 {
                    vec![0xc1]
                } else {
                    Settings::new()
                        .with("period", i64::try_from(self.below(30)).unwrap())
                        .encode()
                        .unwrap()
                };
                let version = u32::try_from(self.below(3)).unwrap() + 1;
                let _refused = self.graph.set_layer(
                    key,
                    SettingsLayer {
                        scope,
                        version,
                        values,
                    },
                );
            }
            9 => {
                let key = self.layer_key();
                self.graph.remove_layer(&key);
            }
            10 => {
                let line = self.line();
                let _refused = self.graph.add_series(line);
            }
            11 => {
                if let Some(id) = self.pick(&series) {
                    let line = self.line();
                    let _refused = self.graph.set_series(id, line);
                }
            }
            12 => {
                if let Some(id) = self.pick(&series) {
                    let to = self.below(series.len());
                    let _refused = self.graph.move_series(id, to);
                }
            }
            13 => {
                if let Some(id) = self.pick(&series) {
                    self.graph.remove_series(id);
                }
            }
            14 => {
                self.graph.begin_group();
                let apply = vec![u8::try_from(self.below(256)).unwrap()];
                let take_back = vec![0xff, u8::try_from(self.below(256)).unwrap()];
                self.graph.app_edit(AppEdit { apply, take_back });
                let line = self.line();
                let _refused = self.graph.add_series(line);
                self.graph.end_group();
            }
            15 => {
                if let Some(node) = self.pick(&nodes) {
                    self.graph.remove(node);
                }
            }
            16 => {
                if let Some(node) = self.pick(&nodes) {
                    let n = i64::try_from(self.below(9)).unwrap();
                    let mut description = describe("noise", &Settings::new().with("n", n));
                    description.settings_version = u32::try_from(self.below(2)).unwrap() + 1;
                    let _refused = self.graph.replace(node, description, &mut factory);
                }
            }
            17 => {
                if let Some(node) = self.pick(&nodes) {
                    let _refused = self.graph.restart(node, &mut factory);
                }
            }
            18 => {
                if let Some(chart) = self.pick(&charts) {
                    let axis = self.rng.next_u64() % 3;
                    let placement = DrawingPlacement {
                        chart,
                        pane: PaneId(self.rng.next_u64() % 3),
                        axis: (axis < 2).then_some(AxisId(axis)),
                    };
                    let state = vec![u8::try_from(self.below(256)).unwrap()];
                    let _refused = self.graph.add_drawing(Drawing {
                        tool: "line".to_owned(),
                        state,
                        placement,
                    });
                }
            }
            19 => {
                if let Some(id) = self.pick(&drawings) {
                    let state = vec![u8::try_from(self.below(256)).unwrap()];
                    self.graph.set_drawing_state(id, state);
                }
            }
            20 => {
                if let Some(id) = self.pick(&drawings) {
                    self.graph.remove_drawing(id);
                }
            }
            _ => {
                let walked = if self.below(2) == 0 {
                    self.graph.undo(&mut factory)
                } else {
                    self.graph.redo(&mut factory)
                };
                assert!(walked.is_ok(), "{walked:?}");
            }
        }
    }
}

/// A graph after `edits` edits drawn from `seed`: windows, charts, owned nodes, series, layers
/// and app edits, with undos and redos among them and up to three undos at the end.
fn session(seed: u64, edits: usize) -> Graph {
    let mut graph = Graph::with_seed(seed);
    graph
        .add_described(describe("noise", &Settings::new()), &mut factory)
        .unwrap();
    let mut session = Session {
        graph,
        rng: Rng::new(seed),
        next_window: 0,
    };
    for _ in 0..edits {
        session.edit();
    }
    // Later edits clear the steps to redo, so a few undos at the end leave some to save.
    for _ in 0..session.below(4) {
        let walked = session.graph.undo(&mut factory);
        assert!(walked.is_ok(), "{walked:?}");
    }
    session.graph
}

#[test]
fn a_session_survives_a_save_and_a_load() {
    let mut kinds = BTreeSet::new();
    for seed in 0..40 {
        let mut graph = session(seed, 60);
        let saved = graph.save();
        kinds.extend(
            saved
                .history
                .undo
                .iter()
                .chain(&saved.history.redo)
                .flat_map(|step| &step.edits)
                .map(edit_kind),
        );
        let workspace = laid_out(seed, &saved);
        let text = workspace.to_json();
        let read = read_clean(&text);
        assert_eq!(read, workspace, "seed {seed}: the text reads back the same");
        let mut loaded = Graph::load(&read.graph, &mut factory).unwrap();
        assert_eq!(loaded.history_dropped, None, "seed {seed}");
        assert_eq!(loaded.unplaced, [], "seed {seed}");
        assert_eq!(
            loaded.graph.save(),
            saved,
            "seed {seed}: the load saves the same"
        );
        walk_back_together(seed, &mut graph, &mut loaded.graph);
        replay_matches(seed, &mut loaded.graph);
    }
    // An edit the graph refuses changes nothing, so a refusal that crept in would only show as
    // a kind that never reaches a saved history.
    let made = [
        "remove",
        "restore",
        "replace",
        "restart",
        "add-window",
        "remove-window",
        "add-chart",
        "set-chart",
        "remove-chart",
        "set-owner",
        "set-layer",
        "remove-layer",
        "app",
        "add-series",
        "set-series",
        "remove-series",
        "move-series",
        "add-drawing",
        "set-drawing",
        "remove-drawing",
    ];
    for kind in made {
        assert!(
            kinds.contains(kind),
            "no saved history holds a {kind}: {kinds:?}"
        );
    }
}

/// `saved` with a layout for each of its windows, which the rules of `workspace.json` accept
/// and whose panes hold every placement.
fn laid_out(seed: u64, saved: &SavedGraph) -> Workspace {
    let mut workspace = Workspace {
        windows: layouts(saved),
        graph: saved.clone(),
        shells: BTreeMap::new(),
        stores: crate::StoresFolder::Plugins,
    };
    workspace.take_panels_from_owners();
    assert_eq!(check_workspace(&workspace), Ok(()), "seed {seed}");
    assert_eq!(
        workspace.clone().drop_missing_panes(),
        MissingPanes::default(),
        "seed {seed}: every placement's pane is in its chart's layout"
    );
    workspace
}

/// The kind of `edit`, as `workspace.json` names it.
fn edit_kind(edit: &SavedEdit) -> &'static str {
    match edit {
        SavedEdit::Remove { .. } => "remove",
        SavedEdit::Restore { .. } => "restore",
        SavedEdit::Replace { .. } => "replace",
        SavedEdit::Restart { .. } => "restart",
        SavedEdit::Connect(_) => "connect",
        SavedEdit::Disconnect { .. } => "disconnect",
        SavedEdit::AddDrawing { .. } => "add-drawing",
        SavedEdit::SetDrawing { .. } => "set-drawing",
        SavedEdit::RemoveDrawing { .. } => "remove-drawing",
        SavedEdit::AddWindow { .. } => "add-window",
        SavedEdit::RemoveWindow { .. } => "remove-window",
        SavedEdit::AddChart { .. } => "add-chart",
        SavedEdit::SetChart { .. } => "set-chart",
        SavedEdit::RemoveChart { .. } => "remove-chart",
        SavedEdit::SetOwner { .. } => "set-owner",
        SavedEdit::SetLayer { .. } => "set-layer",
        SavedEdit::RemoveLayer { .. } => "remove-layer",
        SavedEdit::App(_) => "app",
        SavedEdit::AddSeries { .. } => "add-series",
        SavedEdit::SetSeries { .. } => "set-series",
        SavedEdit::RemoveSeries { .. } => "remove-series",
        SavedEdit::MoveSeries { .. } => "move-series",
    }
}

/// A layout for each of `graph`'s windows, of its charts under the graph's ids, or none for a
/// window without a chart.
fn layouts(graph: &SavedGraph) -> Vec<SavedWindow> {
    graph
        .windows
        .iter()
        .map(|&window| {
            let charts: Vec<LayoutNode> = graph
                .charts
                .iter()
                .filter(|(_, chart)| chart.window == window)
                .map(|(&id, _)| LayoutNode::Chart {
                    id,
                    chart: Chart {
                        range: ChartRange::All,
                        panes: three_panes(),
                        link: None,
                    },
                })
                .collect();
            let layout = match charts.len() {
                0 => None,
                1 => charts
                    .into_iter()
                    .next()
                    .map(|root| ChartLayout::new(root).unwrap()),
                _ => Some(
                    ChartLayout::new(LayoutNode::Split(Split {
                        id: SplitId(0),
                        direction: Direction::LeftToRight,
                        children: charts
                            .into_iter()
                            .map(|node| SplitChild { share: 1.0, node })
                            .collect(),
                    }))
                    .unwrap(),
                ),
            };
            SavedWindow::new(window.0, layout, Vec::new())
        })
        .collect()
}

/// Panes 0 to 2, the panes a session places its series on.
fn three_panes() -> PaneLayout {
    // Axis ids are unique across a chart's panes.
    let pane = |id| Pane {
        id: PaneId(id),
        height: 1.0,
        axes: vec![YAxis {
            id: AxisId(id),
            side: AxisSide::Right,
            y: YRange::Auto,
            scale: AxisScale::Linear,
            margins: AxisMargins::default(),
        }],
    };
    PaneLayout::new(vec![pane(0), pane(1), pane(2)]).unwrap()
}

/// Undoes every step of `live` and `loaded`, then redoes them, checking after each that both
/// save the same, as [`comparable`] puts it, and the app gets the same app edits.
fn walk_back_together(seed: u64, live: &mut Graph, loaded: &mut Graph) {
    let mut redos = 0;
    while !live.save().history.undo.is_empty() {
        let walked = (live.undo(&mut factory), loaded.undo(&mut factory));
        assert_eq!(walked.0, walked.1, "seed {seed}: the same app edits");
        assert!(walked.0.is_ok(), "seed {seed}: {walked:?}");
        assert_eq!(
            comparable(loaded),
            comparable(live),
            "seed {seed}: after an undo"
        );
        redos += 1;
    }
    for _ in 0..redos {
        let walked = (live.redo(&mut factory), loaded.redo(&mut factory));
        assert_eq!(walked.0, walked.1, "seed {seed}: the same app edits");
        assert_eq!(
            comparable(loaded),
            comparable(live),
            "seed {seed}: after a redo"
        );
    }
}

/// `graph`'s save with its drawings in one order and no drawing ids in its history.
///
/// A drawing that a step undone after a reload puts back gets a number after the saved ones, so
/// it is drawn on top, while the live graph puts it back in its old place (ADR 0045). Removing a
/// chart removes its drawings (#421), so a session's undos do that often.
fn comparable(graph: &Graph) -> SavedGraph {
    let mut saved = graph.save();
    saved.drawings.sort_by_key(|drawing| {
        (
            drawing.placement,
            drawing.tool.clone(),
            drawing.state.clone(),
        )
    });
    let history = &mut saved.history;
    for edit in history
        .undo
        .iter_mut()
        .chain(&mut history.redo)
        .flat_map(|step| &mut step.edits)
    {
        if let SavedEdit::AddDrawing { id, .. }
        | SavedEdit::SetDrawing { id, .. }
        | SavedEdit::RemoveDrawing { id } = edit
        {
            *id = DrawingId(0);
        }
    }
    saved
}

/// Replays `loaded`'s journal, which starts with the load, into an empty graph, and checks it
/// ends with the same graph and history.
fn replay_matches(seed: u64, loaded: &mut Graph) {
    loaded.step(Timestamp(1)).unwrap();
    let journal = loaded.take_journal();
    let mut replayed = Graph::with_seed(journal.seed);
    for step in &journal.steps {
        replayed.replay(step, &mut factory).unwrap();
    }
    assert_eq!(replayed.save(), loaded.save(), "seed {seed}: the replay");
}

#[test]
fn a_loaded_session_keeps_its_ids_reserved() {
    let mut graph = Graph::with_seed(1);
    graph.add_window(WindowId(0));
    let chart = graph
        .add_chart(ChartState {
            symbol: "BTC".to_owned(),
            timeframe: "1h".to_owned(),
            window: WindowId(0),
        })
        .unwrap();
    let node = graph
        .add_described(describe("noise", &Settings::new()), &mut factory)
        .unwrap();
    let series = graph
        .add_series(bare_line(Some(Owner::Chart(chart))))
        .unwrap();
    for _ in 0..3 {
        let walked = graph.undo(&mut factory).unwrap();
        assert_ne!(
            walked,
            achart_core::Walked::Nothing,
            "the series, the node, the chart"
        );
    }
    let text = Workspace {
        graph: graph.save(),
        windows: Vec::new(),
        shells: BTreeMap::new(),
        stores: crate::StoresFolder::Plugins,
    }
    .to_json();
    let mut loaded = Graph::load(&read_clean(&text).graph, &mut factory)
        .unwrap()
        .graph;
    let next_chart = loaded.add_chart(ChartState {
        symbol: "ETH".to_owned(),
        timeframe: "1d".to_owned(),
        window: WindowId(0),
    });
    assert_eq!(
        next_chart,
        Ok(ChartId(chart.0 + 1)),
        "the history names the undone chart, so its id stays reserved"
    );
    let next_node = loaded
        .add_described(describe("noise", &Settings::new()), &mut factory)
        .unwrap();
    assert_eq!(
        next_node,
        NodeId::from_index(node.index() + 1),
        "and the node's"
    );
    let next_series = loaded.add_series(bare_line(None));
    assert_eq!(next_series, Ok(SeriesId(series.0 + 1)), "and the series'");
}

/// A line owned by `owner`, bound to nothing and placed nowhere.
fn bare_line(owner: Option<Owner>) -> Series {
    Series {
        settings_version: None,
        kind: "chart.line".to_owned(),
        settings: Vec::new(),
        inputs: Vec::new(),
        owner,
        placements: Vec::new(),
    }
}

/// The written workspace's graph has every part version 6 adds.
#[test]
fn the_written_workspace_has_every_part() {
    let SavedGraph {
        windows,
        charts,
        owners,
        layers,
        series,
        history,
        nodes,
        ..
    } = written_workspace().graph;
    assert!(!windows.is_empty() && !charts.is_empty() && !owners.is_empty());
    assert!(!layers.is_empty() && !series.is_empty());
    assert!(
        nodes
            .iter()
            .any(|node| node.description.settings_version > 1)
    );
    let kinds: BTreeSet<&str> = history
        .undo
        .iter()
        .chain(&history.redo)
        .flat_map(|step| &step.edits)
        .map(edit_kind)
        .collect();
    assert_eq!(kinds.len(), 22, "every kind of edit: {kinds:?}");
}
