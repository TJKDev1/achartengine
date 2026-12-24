use achart_abi::SettingsCodec;
use std::collections::BTreeMap;
use std::error::Error as _;
use std::fs;
use std::path::Path;

use achart_abi::settings_schema::{
    SECTION, StaticField, StaticGroup, StaticSettingsSchema, encode_static, static_len,
};
use achart_core::{
    AppEdit, AxisId, ChartState, ColumnType, Drawing, DrawingPlacement, DroppedDrawing,
    HistoryDropped, LayerScope, Missing, NodeDescription, NodeId, Owner, PaneId, Placement,
    SavedGraph, SavedHistory, SavedNode, Series, SeriesId, SettingsLayer, Timestamp, Unplaced,
    Walked, WindowId,
};
use achart_host::with_section;
use achart_view::ChartId;
use achart_view::{Chart, ChartLayout, ChartRange, LinkGroup, PaneLayout, Viewport};
use achart_workspace::{
    FORMAT_VERSION, FramePosition, FrameSize, MAX_WINDOW_KEY, ReadError, ReadWarning, SavedTheme,
    SavedWindow, ThemeScope, ViewportProblem, WindowFrame, WindowsError, Workspace,
};

use super::{PLUGINS_FOLDER, WORKSPACE_FILE, WorkspaceError, read_error};
use crate::Host;
use crate::YourDefaults;
use crate::host::tests::{add, cached_host, f64s, host, i64s, wasm};
use crate::storage::{FileStorage, partial_files};
use crate::tests::empty_folder;

/// The plugins of [`Session`], in the order a host loads them.
const PLUGINS: [&str; 3] = [
    "achart-test-plugin-random-walk",
    "achart-plugin-sma",
    "achart-test-plugin-counter",
];

/// A walk feeding a 3-bar average, a counter that keeps its count in its store and is a panel
/// of window 3, a 5-bar average that was removed, so an undo puts it back, and a drawing.
struct Session {
    host: Host,
    walk: NodeId,
    sma: NodeId,
    removed: NodeId,
    counter: NodeId,
}

impl Session {
    fn new(stores: &Path) -> Self {
        let mut host = host(stores);
        let walk = add(&mut host, PLUGINS[0]);
        let sma = add_sma(&mut host, 3);
        host.graph_mut()
            .connect(walk.output(0), sma.input(0))
            .unwrap();
        let removed = add_sma(&mut host, 5);
        host.graph_mut()
            .connect(walk.output(0), removed.input(0))
            .unwrap();
        let counter = add(&mut host, PLUGINS[2]);
        // The counter is a panel of window 3 of `windows`, and each window has its chart.
        add_window_charts(&mut host);
        host.graph_mut()
            .add_drawing(Drawing {
                tool: "trendline".into(),
                state: vec![0x92, 1, 2],
                placement: DrawingPlacement {
                    chart: ChartId(1),
                    pane: PaneId(0),
                    axis: None,
                },
            })
            .unwrap();
        host.graph_mut()
            .set_owner(counter, Some(Owner::Window(WindowId(3))))
            .unwrap();
        // Last, so it's the step an undo takes back.
        assert!(host.graph_mut().remove(removed), "the 5-bar average goes");
        Self {
            host,
            walk,
            sma,
            removed,
            counter,
        }
    }

    /// Steps five times from `from` on, waking the walk and the counter before each, as the
    /// demo does.
    fn run(&mut self, from: i64) {
        for now in from..from + 5 {
            self.host.graph_mut().wake(self.walk);
            self.host.graph_mut().wake(self.counter);
            self.host.step(Timestamp(now)).unwrap();
        }
    }

    /// The bits of the walk's closes and of the average, so a comparison is bit for bit.
    fn outputs(&self) -> (Vec<u64>, Vec<u64>) {
        let bits = |values: Vec<f64>| values.iter().map(|value| value.to_bits()).collect();
        (
            bits(f64s(&self.host, self.walk, "close")),
            bits(f64s(&self.host, self.sma, "sma")),
        )
    }
}

/// Loads the SMA plugin if it isn't, and adds an average over `period` bars.
fn add_sma(host: &mut Host, period: i64) -> NodeId {
    let wasm = wasm(PLUGINS[1]);
    if host.manifest("achart.sma").is_none() {
        host.load_plugin(&wasm, &[]).unwrap();
        pin_sma_at_version_1(host);
    }
    let schema = achart_host::read_settings_schema(&wasm).unwrap().unwrap();
    let settings = schema.defaults().with("period", period).encode().unwrap();
    host.add_node("achart.sma", settings, YourDefaults::none())
        .unwrap()
}

/// A host with a seed other than [`Session`]'s, keeping stores under `stores`, with `plugins`
/// loaded with every permission they ask for.
fn reopening_host(stores: &Path, plugins: &[&str]) -> Host {
    let mut host = cached_host(
        99,
        FileStorage::new(stores, 1000),
        FileStorage::new(stores.with_extension("catalogs"), 1000),
    );
    for package in plugins {
        let wasm = wasm(package);
        let manifest = achart_host::read_manifest(&wasm).unwrap();
        host.load_plugin(&wasm, &manifest.permissions).unwrap();
    }
    pin_sma_at_version_1(&mut host);
    host
}

/// Version 1 of the plugin's own schema, whose period went up to `u32::MAX`.
const SMA_1: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::inputs(
    "Inputs",
    &[
        StaticField::column("column", "Source", "close", &[ColumnType::F64]),
        StaticField::int("period", "Period", 20, 1..=u32::MAX as i64, 1),
    ],
)]);

/// The SMA plugin's module with its [`SMA_1`] schema, for a test that loads the plugin again.
fn sma_version_1() -> Vec<u8> {
    let bytes = encode_static::<{ static_len(&SMA_1) }>(&SMA_1).unwrap();
    with_section(&wasm(PLUGINS[1]), SECTION, &bytes).unwrap()
}

/// Puts the SMA's settings schema, if the plugin is loaded, at version 1 without steps. The tests
/// upgrade it to a version 2 of their own, whatever version the plugin is at.
fn pin_sma_at_version_1(host: &mut Host) {
    if let Ok(mut schema) = host.schema_of("achart.sma").cloned() {
        schema.version = 1;
        schema.steps.clear();
        host.set_schema_for_test("achart.sma", schema);
    }
}

/// Adds the graph's windows 1 and 3 of [`windows`], with chart 0 in window 1 and chart 1 in
/// window 3, and theme layers for window 3 and chart 1.
fn add_window_charts(host: &mut Host) {
    let graph = host.graph_mut();
    for (window, chart) in [(1, 0), (3, 1)] {
        assert!(graph.add_window(WindowId(window)));
        let state = ChartState {
            symbol: "walk".into(),
            timeframe: "1m".into(),
            window: WindowId(window),
        };
        assert_eq!(graph.add_chart(state), Ok(ChartId(chart)));
    }
    let density = SavedTheme {
        values: BTreeMap::from([("knob.density".into(), "2".into())]),
        ..SavedTheme::new()
    };
    let up = SavedTheme {
        dark: BTreeMap::from([("color.up".into(), "#000000".into())]),
        ..SavedTheme::new()
    };
    for (scope, theme) in [
        (ThemeScope::Window(WindowId(3)), density),
        (ThemeScope::Chart(ChartId(1)), up),
    ] {
        graph
            .set_layer(scope.key(), theme.layer(scope).unwrap())
            .unwrap();
    }
}

/// Windows 1 and 3, with the graph's charts 0 and 1, which [`add_window_charts`] adds.
fn windows() -> Vec<SavedWindow> {
    let chart = |range| Chart {
        range,
        panes: PaneLayout::default(),
        link: Some(LinkGroup(4)),
    };
    let range = Viewport::new(Timestamp(2), Timestamp(5)).unwrap();
    vec![
        SavedWindow::new(
            1,
            Some(ChartLayout::single(
                ChartId(0),
                chart(ChartRange::Fixed(range)),
            )),
            Vec::new(),
        ),
        SavedWindow {
            frame: WindowFrame {
                size: Some(FrameSize {
                    width: 900,
                    height: 500,
                }),
                position: Some(FramePosition { x: -1600, y: 30 }),
                maximized: true,
                full_screen: false,
            },
            ..SavedWindow::new(
                3,
                Some(ChartLayout::single(ChartId(1), chart(ChartRange::All))),
                vec![NodeId::from_index(3)],
            )
        },
    ]
}

#[test]
fn a_reopened_workspace_steps_to_the_same_outputs_bit_for_bit() {
    let stores = empty_folder("workspace-stores");
    let folder = empty_folder("workspace-saved");
    let mut saved = Session::new(&stores);
    saved.run(1);
    let before = saved.outputs();
    assert_eq!(before.0.len(), 5, "five bars");
    assert_eq!(
        i64s(&saved.host, saved.counter, "count"),
        [5],
        "five counts"
    );
    saved.host.save_workspace(&folder, &windows()).unwrap();
    let graph = saved.host.graph().save();

    let mut reopened = Session {
        host: reopening_host(&empty_folder("workspace-other-stores"), &PLUGINS),
        ..saved
    };
    let opened = reopened.host.open_workspace(&folder).unwrap();
    assert_eq!(opened.windows, windows(), "the windows");
    assert!(opened.unbuilt.is_empty(), "every node was built");
    assert!(opened.unconnected.is_empty(), "every connection was made");
    assert!(opened.history_dropped.is_none(), "the history came back");
    assert!(opened.warnings.is_empty(), "no read warnings");
    assert_eq!(
        reopened.host.graph().save(),
        graph,
        "the seed, nodes, connections, drawings and history"
    );
    assert_eq!(
        reopened.host.graph().output(reopened.walk.output(0)),
        None,
        "the outputs start empty"
    );

    reopened.run(1);
    assert_eq!(reopened.outputs(), before, "the same bars and averages");
    assert_eq!(
        i64s(&reopened.host, reopened.counter, "count"),
        [10],
        "the counter went on from the count in the workspace's store"
    );

    assert!(
        reopened.host.undo().unwrap().is_step(),
        "the removal is undone"
    );
    reopened.host.step(Timestamp(6)).unwrap();
    assert_eq!(
        f64s(&reopened.host, reopened.removed, "sma").len(),
        1,
        "the 5-bar average is back, fed by the walk"
    );
    fs::remove_dir_all(&stores).unwrap();
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn saving_to_another_folder_moves_the_stores_there() {
    let stores = empty_folder("workspace-move-stores");
    let folder = empty_folder("workspace-move");
    let mut session = Session::new(&stores);
    session.run(1);
    let stale = folder.join(PLUGINS_FOLDER).join("test.gone");
    fs::create_dir_all(&stale).unwrap();
    fs::write(stale.join("store"), b"ACHS\x01").unwrap();
    session.host.save_workspace(&folder, &[]).unwrap();
    assert!(
        !stale.join("store").exists(),
        "a store no saved workspace names is deleted"
    );
    let counter_store = |folder: &Path| folder.join("test.counter").join("store");
    let count = fs::read(counter_store(&stores)).unwrap();
    assert_eq!(
        fs::read(counter_store(session.host.storage.borrow().folder())).unwrap(),
        count,
        "the counter's store was copied"
    );
    assert!(
        !folder.join("workspace.json.partial").exists(),
        "the partial file was renamed"
    );

    session.run(6);
    assert_eq!(
        fs::read(counter_store(&stores)).unwrap(),
        count,
        "the old store is left as it was"
    );
    session.host.save_workspace(&folder, &[]).unwrap();
    session.host.open_workspace(&folder).unwrap();
    session.run(11);
    assert_eq!(
        i64s(&session.host, session.counter, "count"),
        [15],
        "the stores in the workspace kept counting"
    );
    fs::remove_dir_all(&stores).unwrap();
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn nodes_of_a_plugin_that_isnt_loaded_are_saved_again() {
    let folder = empty_folder("workspace-unbuilt");
    let again = empty_folder("workspace-unbuilt-again");
    let mut session = Session::new(&empty_folder("workspace-unbuilt-stores"));
    session.host.save_workspace(&folder, &[]).unwrap();
    let graph = session.host.graph().save();

    let mut without_sma = reopening_host(&folder.join(PLUGINS_FOLDER), &[PLUGINS[0], PLUGINS[2]]);
    let opened = without_sma.open_workspace(&folder).unwrap();
    assert_eq!(opened.unbuilt.len(), 1, "the average wasn't built");
    assert_eq!(opened.unconnected.len(), 1, "nor connected");
    assert_eq!(
        opened.history_dropped,
        Some(HistoryDropped::Incomplete),
        "its history was dropped"
    );
    without_sma.save_workspace(&again, &[]).unwrap();

    let mut with_sma = reopening_host(&again.join(PLUGINS_FOLDER), &PLUGINS);
    let opened = with_sma.open_workspace(&again).unwrap();
    assert!(opened.unbuilt.is_empty(), "the average is back");
    assert!(opened.unconnected.is_empty(), "and connected");
    assert_eq!(
        with_sma.graph().save(),
        SavedGraph {
            history: SavedHistory::default(),
            ..graph
        },
        "the graph without its history"
    );
    fs::remove_dir_all(&folder).unwrap();
    fs::remove_dir_all(&again).unwrap();
}

#[test]
fn a_workspace_that_doesnt_open_leaves_the_host_as_it_was() {
    let stores = empty_folder("workspace-refused-stores");
    let folder = empty_folder("workspace-refused");
    let mut host = host(&stores);
    let walk = add(&mut host, PLUGINS[0]);

    let error = host.open_workspace(&folder).unwrap_err();
    assert!(
        matches!(&error, WorkspaceError::Io { path, .. } if path.ends_with(WORKSPACE_FILE)),
        "{error}"
    );
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join(WORKSPACE_FILE), "{").unwrap();
    let error = host.open_workspace(&folder).unwrap_err();
    assert!(matches!(error, WorkspaceError::Read(_)), "{error}");

    let walk_node = |id| SavedNode {
        id: NodeId::from_index(id),
        description: NodeDescription {
            kind: "test.random-walk".into(),
            settings: host.graph().save().nodes[0].description.settings.clone(),
            settings_version: 1,
        },
    };
    let out_of_order = Workspace {
        graph: SavedGraph {
            nodes: vec![walk_node(1), walk_node(0)],
            ..SavedGraph::default()
        },
        windows: Vec::new(),
        shells: BTreeMap::new(),
        stores: achart_workspace::StoresFolder::Plugins,
    };
    fs::write(folder.join(WORKSPACE_FILE), out_of_order.to_json()).unwrap();
    let error = host.open_workspace(&folder).unwrap_err();
    assert!(matches!(error, WorkspaceError::Load(_)), "{error}");
    assert_eq!(
        host.storage.borrow().folder(),
        stores,
        "the stores stay where they were"
    );
    assert_eq!(
        host.graph()
            .descriptions()
            .map(|(id, _)| id)
            .collect::<Vec<_>>(),
        [walk],
        "the host runs the graph it ran"
    );
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn stores_that_cant_be_listed_stop_the_save() {
    let stores = empty_folder("workspace-file-stores");
    // A file where the stores' folder should be.
    fs::write(&stores, b"not a folder").unwrap();
    let mut host = host(&stores);
    let folder = empty_folder("workspace-unlisted");
    let error = host.save_workspace(&folder, &[]).unwrap_err();
    assert!(
        matches!(&error, WorkspaceError::Io { path, .. } if *path == stores),
        "{error}"
    );
    assert!(!folder.join(WORKSPACE_FILE).exists(), "nothing was saved");
    fs::remove_file(&stores).unwrap();
}

#[test]
fn a_save_that_fails_leaves_the_workspace_it_would_replace() {
    let stores = empty_folder("workspace-failed-stores");
    let folder = empty_folder("workspace-failed");
    let mut session = Session::new(&stores);
    session.run(1);
    let plugins = folder.join(PLUGINS_FOLDER);
    let old = [
        (folder.join(WORKSPACE_FILE), "old workspace"),
        (plugins.join("test.counter").join("store"), "old count"),
        (
            plugins.join("test.gone").join("store"),
            "a store the session hasn't",
        ),
    ];
    for (path, text) in &old {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    // A folder where the save writes workspace.json first, after every store.
    fs::create_dir_all(folder.join("workspace.json.partial")).unwrap();

    let error = session.host.save_workspace(&folder, &[]).unwrap_err();
    assert!(
        matches!(&error, WorkspaceError::Io { path, .. } if path.ends_with("workspace.json.partial")),
        "{error}"
    );
    for (path, text) in &old {
        assert_eq!(
            fs::read_to_string(path).unwrap(),
            *text,
            "{} is as it was",
            path.display()
        );
    }
    assert!(
        partial_files(&plugins.join("test.counter"))
            .unwrap()
            .is_empty(),
        "the copied store's partial file was removed"
    );
    assert_eq!(
        session.host.storage.borrow().folder(),
        stores,
        "the stores stay where they were"
    );
    fs::remove_dir_all(&stores).unwrap();
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_save_copies_only_the_stores_of_plugin_ids() {
    let stores = empty_folder("workspace-ids-stores");
    let folder = empty_folder("workspace-ids");
    let mut session = Session::new(&stores);
    session.run(1);
    let not_a_plugin = |folder: &Path| folder.join("My Files").join("store");
    fs::create_dir_all(not_a_plugin(&stores).parent().unwrap()).unwrap();
    fs::write(not_a_plugin(&stores), b"mine").unwrap();
    let theirs = not_a_plugin(&folder.join(PLUGINS_FOLDER));
    fs::create_dir_all(theirs.parent().unwrap()).unwrap();
    fs::write(&theirs, b"theirs").unwrap();
    // A plugin's folder without a store yet, such as one left by a store that was deleted.
    fs::create_dir_all(stores.join("test.empty")).unwrap();

    session.host.save_workspace(&folder, &[]).unwrap();
    assert_eq!(
        fs::read(&theirs).unwrap(),
        b"theirs",
        "a folder that isn't a plugin's is neither replaced nor deleted"
    );
    let saved = session.host.storage.borrow().folder().to_path_buf();
    assert_eq!(saved, folder.join("stores-1"), "`plugins` is taken");
    assert!(
        saved.join("test.counter").join("store").is_file(),
        "a plugin's store is copied"
    );
    assert!(
        !saved.join("test.empty").exists(),
        "a plugin's folder without a store isn't"
    );
    fs::remove_dir_all(&stores).unwrap();
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn errors_explain_themselves() {
    let io = WorkspaceError::Io {
        path: Path::new("w").join(WORKSPACE_FILE),
        error: std::io::Error::new(std::io::ErrorKind::NotFound, "gone"),
    };
    let read = WorkspaceError::Read(Workspace::from_json("{").unwrap_err());
    let load = WorkspaceError::Load(achart_core::LoadError::IdTooHigh {
        node: NodeId::from_index(1 << 20),
    });
    for (error, message) in [
        (&io, "workspace.json: gone"),
        (&read, "workspace.json isn't JSON"),
        (&load, "can't load the graph: node 1048576 is above"),
    ] {
        assert!(
            error.to_string().contains(message),
            "{error} says {message}"
        );
        assert!(
            std::error::Error::source(error).is_some(),
            "{error} has a source"
        );
    }
    let newer = WorkspaceError::Newer {
        version: FORMAT_VERSION + 1,
    };
    assert_eq!(
        newer.to_string(),
        format!(
            "workspace.json has format version {}, and this engine reads format versions up to \
             {FORMAT_VERSION}",
            FORMAT_VERSION + 1
        ),
        "newer error names both the file's version and the engine's maximum"
    );
    assert!(newer.source().is_none(), "newer error has no inner error");
}

#[test]
fn a_newer_workspace_returns_newer_and_leaves_file_and_host_untouched() {
    let stores = empty_folder("workspace-newer-stores");
    let folder = empty_folder("workspace-newer");
    fs::create_dir_all(&folder).unwrap();
    let mut host = host(&stores);
    let walk = add(&mut host, PLUGINS[0]);
    let path = folder.join(WORKSPACE_FILE);

    for version in [FORMAT_VERSION + 1, 99, u64::MAX] {
        let text = format!(r#"{{"version": {version}, "future": true}}"#);
        fs::write(&path, &text).unwrap();
        let error = host.open_workspace(&folder).unwrap_err();
        assert!(
            matches!(error, WorkspaceError::Newer { version: got } if got == version),
            "version {version}: expected Newer, got {error:?}"
        );
        assert_eq!(
            error.to_string(),
            format!(
                "workspace.json has format version {version}, and this engine reads format \
                 versions up to {FORMAT_VERSION}"
            ),
            "version {version}: display text"
        );
        assert!(
            error.source().is_none(),
            "version {version}: newer has no source"
        );
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            text,
            "version {version}: workspace.json stays untouched"
        );
        assert_eq!(
            host.storage.borrow().folder(),
            stores,
            "version {version}: stores stay where they were"
        );
        assert_eq!(
            host.graph()
                .descriptions()
                .map(|(id, _)| id)
                .collect::<Vec<_>>(),
            [walk],
            "version {version}: host keeps running its graph"
        );
    }
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn version_zero_and_malformed_versions_are_read_errors() {
    let stores = empty_folder("workspace-bad-version-stores");
    let folder = empty_folder("workspace-bad-version");
    fs::create_dir_all(&folder).unwrap();
    let mut host = host(&stores);
    let walk = add(&mut host, PLUGINS[0]);
    let path = folder.join(WORKSPACE_FILE);

    let zero = r#"{"version": 0}"#;
    fs::write(&path, zero).unwrap();
    let error = host.open_workspace(&folder).unwrap_err();
    assert!(
        matches!(
            error,
            WorkspaceError::Read(ReadError::UnknownVersion { version: 0 })
        ),
        "version 0 stays Read(UnknownVersion), got {error:?}"
    );
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        zero,
        "version 0: workspace.json stays untouched"
    );

    let cases = [
        ("negative", r#"{"version": -1}"#),
        ("float", r#"{"version": 8.5}"#),
        ("string", r#"{"version": "8"}"#),
        ("above u64::MAX", r#"{"version": 18446744073709551616}"#),
        ("missing version", "{}"),
        ("non-JSON garbage", "not json"),
    ];
    for (case, text) in cases {
        fs::write(&path, text).unwrap();
        let error = host.open_workspace(&folder).unwrap_err();
        assert!(
            matches!(error, WorkspaceError::Read(_)),
            "{case}: expected Read, got {error:?}"
        );
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            text,
            "{case}: workspace.json stays untouched"
        );
    }
    assert_eq!(host.storage.borrow().folder(), stores, "stores unchanged");
    assert_eq!(
        host.graph()
            .descriptions()
            .map(|(id, _)| id)
            .collect::<Vec<_>>(),
        [walk],
        "host keeps running its graph"
    );
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn the_current_format_version_opens_and_is_not_classified_as_newer() {
    let folder = empty_folder("workspace-current-version");
    let mut host = reopening_host(&empty_folder("workspace-current-version-stores"), &[]);
    host.save_workspace(&folder, &[]).unwrap();
    let text = fs::read_to_string(folder.join(WORKSPACE_FILE)).unwrap();
    assert!(
        text.contains(&format!("\"version\": {FORMAT_VERSION}")),
        "saved workspace carries FORMAT_VERSION"
    );
    let mut reopened = reopening_host(&empty_folder("workspace-current-version-other"), &[]);
    reopened
        .open_workspace(&folder)
        .expect("FORMAT_VERSION opens");

    assert!(
        matches!(
            read_error(ReadError::UnknownVersion {
                version: FORMAT_VERSION,
            }),
            WorkspaceError::Read(ReadError::UnknownVersion { version })
                if version == FORMAT_VERSION
        ),
        "FORMAT_VERSION boundary stays Read"
    );
    assert!(
        matches!(
            read_error(ReadError::UnknownVersion {
                version: FORMAT_VERSION + 1,
            }),
            WorkspaceError::Newer { version } if version == FORMAT_VERSION + 1
        ),
        "FORMAT_VERSION + 1 maps to Newer"
    );
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn the_shells_states_save_again_as_they_were_read() {
    let folder = empty_folder("workspace-shells");
    fs::create_dir_all(&folder).unwrap();
    let shells = BTreeMap::from([("desk".to_owned(), vec![1, 2])]);
    let workspace = Workspace {
        graph: SavedGraph::default(),
        windows: Vec::new(),
        shells: shells.clone(),
        stores: achart_workspace::StoresFolder::Plugins,
    };
    fs::write(folder.join(WORKSPACE_FILE), workspace.to_json()).unwrap();
    let mut host = reopening_host(&empty_folder("workspace-shells-stores"), &[]);
    host.open_workspace(&folder).unwrap();
    host.save_workspace(&folder, &[]).unwrap();
    let text = fs::read_to_string(folder.join(WORKSPACE_FILE)).unwrap();
    assert_eq!(
        Workspace::from_json(&text).unwrap().workspace.shells,
        shells
    );
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_save_refuses_windows_the_reader_would_refuse() {
    let folder = empty_folder("workspace-bad-windows");
    let mut host = reopening_host(&empty_folder("workspace-bad-windows-stores"), &[]);
    let graph = host.graph_mut();
    for (window, chart) in [(1, 0), (MAX_WINDOW_KEY - 1, 1)] {
        assert!(graph.add_window(WindowId(window)));
        let state = ChartState {
            symbol: String::new(),
            timeframe: String::new(),
            window: WindowId(window),
        };
        assert_eq!(graph.add_chart(state), Ok(ChartId(chart)));
    }
    let mut windows = windows();
    // This host has no nodes, so no panels.
    windows[1].panels.clear();
    windows[1].key = MAX_WINDOW_KEY;
    let error = host.save_workspace(&folder, &windows).unwrap_err();
    assert!(
        matches!(
            error,
            WorkspaceError::Windows(WindowsError::KeyTooHigh(MAX_WINDOW_KEY))
        ),
        "{error:?}"
    );
    assert_eq!(
        error.to_string(),
        "can't save the windows: window key 9007199254740992 isn't below 2^53"
    );
    assert!(error.source().is_some());
    assert!(!folder.exists(), "nothing was written");
    windows[1].key = 7;
    let error = host.save_workspace(&folder, &windows).unwrap_err();
    assert!(
        matches!(
            error,
            WorkspaceError::Windows(WindowsError::NoGraphWindow(7))
        ),
        "a key the graph has no window for: {error:?}"
    );
    assert!(!folder.exists(), "nothing was written");
    windows[1].key = MAX_WINDOW_KEY - 1;
    host.save_workspace(&folder, &windows).unwrap();
    let text = fs::read_to_string(folder.join(WORKSPACE_FILE)).unwrap();
    assert_eq!(
        Workspace::from_json(&text).unwrap().workspace.windows,
        windows
    );
    fs::remove_dir_all(&folder).unwrap();
}

/// Pane `pane` of chart 0, on axis 1.
fn on_chart_0(pane: u64) -> Placement {
    Placement {
        chart: ChartId(0),
        pane: PaneId(pane),
        axis: AxisId(1),
    }
}

/// A host whose graph has window 1 with chart 0 in it, a series owned by the chart and placed
/// on its pane 0, added in one group with an app edit, and a layer of the chart. Returns the
/// series.
fn charted_host(stores: &Path) -> (Host, SeriesId) {
    let mut host = reopening_host(stores, &[]);
    let graph = host.graph_mut();
    assert!(graph.add_window(WindowId(1)));
    let chart = graph
        .add_chart(ChartState {
            symbol: "walk".into(),
            timeframe: "1m".into(),
            window: WindowId(1),
        })
        .unwrap();
    assert_eq!(
        chart,
        ChartId(0),
        "the id window 1's layout gives its chart"
    );
    graph.begin_group();
    graph.app_edit(AppEdit {
        apply: vec![1],
        take_back: vec![2],
    });
    let series = graph
        .add_series(Series {
            kind: "chart.line".into(),
            settings_version: None,
            settings: Vec::new(),
            inputs: Vec::new(),
            owner: Some(Owner::Chart(chart)),
            placements: vec![on_chart_0(0)],
        })
        .unwrap();
    graph.end_group();
    let layer = SettingsLayer {
        scope: LayerScope::Chart(chart),
        version: 2,
        values: Vec::new(),
    };
    graph.set_layer(b"sma".to_vec(), layer).unwrap();
    (host, series)
}

#[test]
fn the_graphs_windows_charts_series_layers_and_app_edits_open_again() {
    let folder = empty_folder("workspace-version-6");
    let (mut host, series) = charted_host(&empty_folder("workspace-version-6-stores"));
    host.save_workspace(&folder, &[first_window()]).unwrap();
    let saved = host.graph().save();

    let mut reopened = reopening_host(&empty_folder("workspace-version-6-other"), &[]);
    let opened = reopened.open_workspace(&folder).unwrap();
    assert_eq!(opened.unplaced, [], "every placement's chart was saved");
    assert_eq!(opened.history_dropped, None, "the history came back");
    assert_eq!(reopened.graph().save(), saved, "the same graph");
    assert!(reopened.undo().unwrap().is_step(), "the layer edit");
    let walked = reopened.undo().unwrap();
    assert_eq!(
        walked,
        Walked::Step {
            app_edits: vec![vec![2]],
            label: None,
        },
        "the series' group, whose app edit the app takes back"
    );
    assert_eq!(reopened.graph().series(series), None, "the series went");
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn an_open_reports_placements_on_charts_not_saved() {
    let folder = empty_folder("workspace-unplaced");
    let (mut host, series) = charted_host(&empty_folder("workspace-unplaced-stores"));
    host.save_workspace(&folder, &[first_window()]).unwrap();
    let path = folder.join(WORKSPACE_FILE);
    let mut edited = Workspace::from_json(&fs::read_to_string(&path).unwrap())
        .unwrap()
        .workspace;
    let gone = Placement {
        chart: ChartId(5),
        pane: PaneId(0),
        axis: AxisId(1),
    };
    edited.graph.series[0].series.placements.push(gone);
    // The history names the series as it was, so the history checks it against chart 5 too.
    edited.graph.history = SavedHistory::default();
    fs::write(&path, edited.to_json()).unwrap();

    let mut reopened = reopening_host(&empty_folder("workspace-unplaced-other"), &[]);
    let opened = reopened.open_workspace(&folder).unwrap();
    assert_eq!(
        opened.unplaced,
        [Unplaced {
            series,
            placement: gone,
            missing: Missing::Chart,
        }]
    );
    assert_eq!(
        reopened
            .graph()
            .series(series)
            .map(|kept| kept.placements.clone()),
        Some(vec![on_chart_0(0)]),
        "the series keeps the placement whose chart was saved"
    );
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn an_open_reports_drawings_whose_pane_or_chart_is_gone() {
    let folder = empty_folder("workspace-dropped-drawings");
    let (mut host, _) = charted_host(&empty_folder("workspace-dropped-drawings-stores"));
    host.save_workspace(&folder, &[first_window()]).unwrap();
    let path = folder.join(WORKSPACE_FILE);
    let mut edited = Workspace::from_json(&fs::read_to_string(&path).unwrap())
        .unwrap()
        .workspace;
    let drawing = |chart, pane| Drawing {
        tool: "trendline".into(),
        state: vec![0x92],
        placement: DrawingPlacement {
            chart: ChartId(chart),
            pane: PaneId(pane),
            axis: None,
        },
    };
    edited.graph.drawings = vec![drawing(5, 0), drawing(0, 0), drawing(0, 7)];
    edited.graph.history = SavedHistory::default();
    fs::write(&path, edited.to_json()).unwrap();

    let mut reopened = reopening_host(&empty_folder("workspace-dropped-drawings-other"), &[]);
    let opened = reopened.open_workspace(&folder).unwrap();
    assert_eq!(
        opened.dropped_drawings,
        [
            DroppedDrawing {
                drawing: drawing(0, 7),
                missing: Missing::Pane,
            },
            DroppedDrawing {
                drawing: drawing(5, 0),
                missing: Missing::Chart,
            },
        ],
        "the pane check's first, then the load's"
    );
    let kept: Vec<Drawing> = reopened
        .graph()
        .drawings()
        .map(|(_, kept)| kept.clone())
        .collect();
    assert_eq!(
        kept,
        [drawing(0, 0)],
        "the drawing on chart 0's pane 0 stays"
    );
    fs::remove_dir_all(&folder).unwrap();
}

/// Window 1 of [`windows`], whose chart 0 is the graph's chart 0.
fn first_window() -> SavedWindow {
    windows().swap_remove(0)
}

/// The panels of each window `folder`'s workspace saved, by key.
fn saved_panels(folder: &Path) -> Vec<(u64, Vec<NodeId>)> {
    let text = fs::read_to_string(folder.join(WORKSPACE_FILE)).unwrap();
    Workspace::from_json(&text)
        .unwrap()
        .workspace
        .windows
        .into_iter()
        .map(|window| (window.key, window.panels))
        .collect()
}

#[test]
fn a_save_takes_each_windows_panels_from_the_owners() {
    let stores = empty_folder("workspace-panels-stores");
    let folder = empty_folder("workspace-panels");
    let mut session = Session::new(&stores);
    let counter = session.counter;
    session.host.save_workspace(&folder, &windows()).unwrap();
    assert_eq!(
        saved_panels(&folder),
        [(1, vec![]), (3, vec![counter])],
        "the counter is window 3's panel"
    );

    assert!(session.host.graph_mut().remove(counter));
    session.host.save_workspace(&folder, &windows()).unwrap();
    assert_eq!(
        saved_panels(&folder),
        [(1, vec![]), (3, vec![])],
        "a removed panel goes, though the windows still list it"
    );

    let mut alone = windows();
    alone[1].layout = None;
    session.host.save_workspace(&folder, &alone).unwrap();
    assert_eq!(
        saved_panels(&folder),
        [(1, vec![])],
        "a window of panels alone whose panels all went shows nothing, so it goes"
    );

    let mut undone = Session::new(&empty_folder("workspace-panels-undo-stores"));
    assert!(
        undone.host.undo().unwrap().is_step(),
        "the 5-bar average's removal"
    );
    assert!(undone.host.undo().unwrap().is_step(), "the counter's owner");
    undone.host.save_workspace(&folder, &windows()).unwrap();
    assert_eq!(
        saved_panels(&folder),
        [(1, vec![]), (3, vec![])],
        "the undone owner put no panel in window 3"
    );
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn windows_opened_through_the_graph_reopen_and_undo_after_a_save() {
    use crate::{NewChart, Windows};
    use achart_chart::ChartView;
    use achart_view::{Beside, Direction, Place};

    let folder = empty_folder("workspace-windows-undo");
    let mut host = reopening_host(&empty_folder("workspace-windows-undo-stores"), &[]);
    let mut windows = Windows::new(host.bus());
    let new = || NewChart {
        view: ChartView::new(),
        chart: Chart {
            range: ChartRange::All,
            panes: PaneLayout::default(),
            link: Some(LinkGroup(1)),
        },
        symbol: "walk".into(),
        timeframe: "1m".into(),
    };
    let (a, in_a) = windows.open(&mut host, new()).unwrap();
    let (b, in_b) = windows.open(&mut host, new()).unwrap();
    let beside = Beside {
        next_to: in_a,
        direction: Direction::LeftToRight,
        place: Place::After,
    };
    assert_eq!(
        windows.move_chart(&mut host, in_b, a, beside),
        Ok(Some(b)),
        "b closes"
    );
    host.save_workspace(&folder, &windows.saved()).unwrap();

    let mut reopened = reopening_host(&empty_folder("workspace-windows-undo-other"), &[]);
    let opened = reopened.open_workspace(&folder).unwrap();
    assert_eq!(opened.history_dropped, None, "the history came back");
    let mut restored = Windows::new(reopened.bus());
    restored
        .restore(reopened.graph(), &opened.windows, |_, _, _| {
            ChartView::new()
        })
        .unwrap();
    assert_eq!(restored.saved(), windows.saved(), "the same windows");
    let Walked::Step { app_edits, .. } = reopened.undo().unwrap() else {
        panic!("the move to undo");
    };
    let others = restored.walked(reopened.graph(), &app_edits, |_, _, _| ChartView::new());
    assert!(others.is_empty(), "every app edit was the windows'");
    assert_eq!(restored.keys(), [a, b], "the undo opened b again");
    assert_eq!(restored.shown_charts(b), [in_b], "with its chart");
    assert_eq!(restored.shown_charts(a), [in_a]);
    assert_eq!(
        reopened.graph().chart(in_b).map(|chart| chart.window),
        Some(WindowId(b.0)),
        "the graph's chart is back in b"
    );
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn an_open_reports_the_charts_no_window_shows() {
    let folder = empty_folder("workspace-unshown");
    let (mut host, _) = charted_host(&empty_folder("workspace-unshown-stores"));
    host.save_workspace(&folder, &[]).unwrap();
    let mut reopened = reopening_host(&empty_folder("workspace-unshown-other"), &[]);
    let opened = reopened.open_workspace(&folder).unwrap();
    assert_eq!(opened.unshown, [ChartId(0)], "no layout has chart 0");
    host.save_workspace(&folder, &[first_window()]).unwrap();
    let opened = reopened.open_workspace(&folder).unwrap();
    assert_eq!(opened.unshown, [], "window 1's layout has it");
    fs::remove_dir_all(&folder).unwrap();
}

/// Adds a chart to window 1 with a candles series of its own in a repair, as an app does after
/// an open, and returns the chart and the series. The repair drops one saved step: the add of
/// window 1, which the chart is in.
fn repair_candles(graph: &mut achart_core::Graph) -> (ChartId, SeriesId) {
    graph.begin_repair().unwrap();
    let chart = graph
        .add_chart(ChartState {
            symbol: "walk".into(),
            timeframe: "1h".into(),
            window: WindowId(1),
        })
        .unwrap();
    let candles = graph
        .add_series(Series {
            kind: "chart.candles".into(),
            settings_version: None,
            settings: Vec::new(),
            inputs: Vec::new(),
            owner: Some(Owner::Chart(chart)),
            placements: vec![Placement {
                chart,
                pane: PaneId(0),
                axis: AxisId(0),
            }],
        })
        .unwrap();
    let repaired = graph.end_repair();
    assert_eq!(repaired.undo_dropped, 1, "the add of window 1");
    (chart, candles)
}

#[test]
fn a_repair_after_an_open_stays_out_of_the_undo_history() {
    let folder = empty_folder("workspace-repair");
    let (mut host, series) = charted_host(&empty_folder("workspace-repair-stores"));
    host.save_workspace(&folder, &[first_window()]).unwrap();

    let mut reopened = reopening_host(&empty_folder("workspace-repair-other"), &[]);
    let opened = reopened.open_workspace(&folder).unwrap();
    assert_eq!(opened.history_dropped, None, "the history came back");
    let (chart, candles) = repair_candles(reopened.graph_mut());

    assert!(reopened.undo().unwrap().is_step(), "the layer edit");
    assert_eq!(reopened.graph().layer(b"sma"), None, "the layer went");
    assert!(
        reopened.graph().series(candles).is_some(),
        "the repair stays"
    );
    assert!(reopened.redo().unwrap().is_step(), "the layer edit again");
    assert!(reopened.graph().layer(b"sma").is_some());
    reopened.save_workspace(&folder, &[first_window()]).unwrap();

    let mut again = reopening_host(&empty_folder("workspace-repair-again"), &[]);
    let opened = again.open_workspace(&folder).unwrap();
    assert_eq!(
        opened.history_dropped, None,
        "the history fits the repaired graph"
    );
    assert_eq!(
        opened.unshown,
        [chart],
        "the repair's chart, which no layout has"
    );
    assert!(again.undo().unwrap().is_step(), "the layer edit");
    assert!(again.undo().unwrap().is_step(), "the series' group");
    assert_eq!(again.graph().series(series), None, "the user's series went");
    assert!(
        again.graph().series(candles).is_some(),
        "the repair's stayed"
    );
    assert!(again.undo().unwrap().is_step(), "the add of chart 0");
    assert!(!again.graph().can_undo(), "the repair is the floor");
    assert!(again.graph().has_window(WindowId(1)));
    fs::remove_dir_all(&folder).unwrap();
}

fn set_chart_range(saved: &mut [SavedWindow], window: usize, chart: ChartId, range: ChartRange) {
    saved[window]
        .layout
        .as_mut()
        .unwrap()
        .chart_mut(chart)
        .unwrap()
        .range = range;
}

#[test]
fn an_open_reads_a_bad_viewport_as_none_and_reports_a_warning() {
    let stores = empty_folder("workspace-bad-viewport-stores");
    let folder = empty_folder("workspace-bad-viewport");
    let mut saved = Session::new(&stores);
    saved.run(1);
    let before = saved.outputs();
    let mut saved_windows = windows();
    let valid_range = Viewport::new(Timestamp(10), Timestamp(20)).unwrap();
    set_chart_range(
        &mut saved_windows,
        1,
        ChartId(1),
        ChartRange::Fixed(valid_range),
    );
    saved.host.save_workspace(&folder, &saved_windows).unwrap();
    let graph = saved.host.graph().save();

    let path = folder.join(WORKSPACE_FILE);
    let text = fs::read_to_string(&path).unwrap();
    let damaged = text.replacen(
        "\"start\": 2,\n          \"end\": 5",
        "\"start\": 5,\n          \"end\": 2",
        1,
    );
    assert_ne!(damaged, text, "chart 0's viewport was inverted");
    fs::write(&path, damaged).unwrap();

    let mut reopened = Session {
        host: reopening_host(&empty_folder("workspace-bad-viewport-other"), &PLUGINS),
        ..saved
    };
    let opened = reopened.host.open_workspace(&folder).unwrap();
    assert_eq!(
        opened.warnings,
        [ReadWarning::Viewport {
            window: WindowId(1),
            chart: ChartId(0),
            path: String::from("layouts[0].layout.viewport"),
            reason: ViewportProblem::EmptyRange,
        }],
        "the bad viewport is reported as a warning"
    );
    set_chart_range(&mut saved_windows, 0, ChartId(0), ChartRange::All);
    assert_eq!(
        opened.windows, saved_windows,
        "chart 0 reads as None while chart 1 keeps its valid viewport"
    );
    assert!(opened.unbuilt.is_empty(), "every node was built");
    assert!(opened.history_dropped.is_none(), "the history came back");
    assert_eq!(
        reopened.host.graph().save(),
        graph,
        "the graph, drawings, layers and history stay intact"
    );
    reopened.run(1);
    assert_eq!(reopened.outputs(), before, "stepping matches bit for bit");
    fs::remove_dir_all(&stores).unwrap();
    fs::remove_dir_all(&folder).unwrap();
}

mod claims;
mod late;
mod legacy;
mod migration;
mod processes;
mod summary;

mod atomic;
mod backups;
mod implicit_backups;
