use achart_abi::Settings;
use achart_abi::SettingsCodec as _;
use achart_abi::catalog::{Entry, EntryKind, TimeUnit, Timeframe};
use achart_core::{
    AppEdit, ChartId, ChartState, Connection, NodeId, Owner, Series, SeriesId, Walked, WindowId,
};
use achart_host::settings_schema::Problem;
use achart_host::{InvalidEntry, InvalidValue, ValueProblem, read_manifest, read_settings_schema};

use super::{EntryError, OpenEntry, OpenedEntry, YourDefaults};
use crate::Host;
use crate::host::tests::test_broker::add_viewer;
use crate::host::tests::{cached_host, wasm};
use crate::host::{LayerTarget, StackError, Subject, TargetScope, Variant};
use crate::storage::FileStorage;
use crate::tests::empty_folder;

const CATALOG: &str = "test.catalog";
const WALK: &str = "test.random-walk";
const SMA: &str = "achart.sma";

/// A host with the catalog, random walk and SMA plugins loaded, and two charts of `BTCUSDT`
/// at `1h` in window 1.
fn charted(name: &str) -> (Host, ChartId, ChartId) {
    let folder = empty_folder(name);
    let mut host = cached_host(
        1,
        FileStorage::new(&folder, 10_000),
        FileStorage::new(folder.with_extension("catalogs"), 10_000),
    );
    for package in [
        "achart-test-plugin-catalog",
        "achart-test-plugin-random-walk",
        "achart-plugin-sma",
    ] {
        load(&mut host, package);
    }
    let graph = host.graph_mut();
    assert!(graph.add_window(WindowId(1)));
    let chart = || ChartState {
        symbol: "BTCUSDT".into(),
        timeframe: "1h".into(),
        window: WindowId(1),
    };
    let first = graph.add_chart(chart()).unwrap();
    let second = graph.add_chart(chart()).unwrap();
    (host, first, second)
}

fn load(host: &mut Host, package: &str) {
    let wasm = wasm(package);
    let manifest = read_manifest(&wasm).unwrap();
    host.load_plugin(&wasm, &manifest.permissions).unwrap();
}

/// The entry for `symbol`, in 1 or 5 minutes, as the catalog test plugin lists it.
fn entry(symbol: &str) -> Entry {
    let minutes = |count: u32| Timeframe {
        count,
        unit: TimeUnit::Minutes,
        settings: Settings::new().with("minutes", i64::from(count)),
    };
    Entry {
        id: symbol.into(),
        title: format!("{symbol}/USD"),
        detail: String::new(),
        kind: EntryKind::Symbol(symbol.into()),
        settings: Settings::new().with("symbol", symbol),
        timeframes: vec![minutes(1), minutes(5)],
    }
}

fn open(entry: &Entry, chart: ChartId, source: Option<NodeId>) -> OpenEntry<'_> {
    OpenEntry {
        plugin: CATALOG,
        entry,
        timeframe: Some(1),
        chart,
        source,
        linked: &[],
        your_defaults: YourDefaults {
            version: 1,
            values: &EMPTY,
            variants: &[],
        },
        pane: None,
    }
}

static EMPTY: std::sync::LazyLock<Settings> = std::sync::LazyLock::new(Settings::new);

fn settings_of(host: &Host, node: NodeId) -> Settings {
    Settings::decode(&host.graph().description(node).unwrap().settings).unwrap()
}

fn chart(host: &Host, chart: ChartId) -> (String, String) {
    let state = host.graph().chart(chart).unwrap();
    (state.symbol.clone(), state.timeframe.clone())
}

fn own(node: NodeId) -> LayerTarget {
    LayerTarget {
        plugin: CATALOG.into(),
        scope: TargetScope::Node(node),
        variant: Variant::All,
    }
}

fn undo(host: &mut Host) -> Vec<Vec<u8>> {
    let Walked::Step { app_edits, .. } = host.undo().unwrap() else {
        panic!("a step to undo");
    };
    app_edits
}

#[test]
fn an_entry_of_the_sources_plugin_sets_its_own_layer_and_the_charts() {
    let (mut host, chart_id, linked) = charted("entry-in-place");
    let node = host
        .add_resolved(CATALOG, Some(Owner::Chart(chart_id)), YourDefaults::none())
        .unwrap();
    let eth = entry("SYM042");
    let opened = host
        .open_entry(&OpenEntry {
            // The chart itself among them changes nothing.
            linked: &[chart_id, linked],
            ..open(&eth, chart_id, Some(node))
        })
        .unwrap();
    assert_eq!(
        opened,
        OpenedEntry {
            node,
            dropped: Vec::new(),
        },
        "the same node loads it"
    );
    let settings = settings_of(&host, node);
    assert_eq!(settings.get("symbol"), Some(&"SYM042".into()));
    assert_eq!(
        settings.get("minutes"),
        Some(&5_i64.into()),
        "the chosen timeframe"
    );
    assert_eq!(
        host.settings_layer(&own(node)).unwrap(),
        Some(achart_host::LayerValues::Applied(
            Settings::new()
                .with("minutes", 5_i64)
                .with("symbol", "SYM042")
        )),
        "the entry's values are the node's own layer"
    );
    assert_eq!(chart(&host, chart_id), ("SYM042".into(), "5m".into()));
    assert_eq!(
        chart(&host, linked),
        ("SYM042".into(), "1h".into()),
        "a linked chart takes the symbol, and keeps its timeframe"
    );
    undo(&mut host);
    assert_eq!(
        settings_of(&host, node).get("symbol"),
        Some(&"SYM000".into())
    );
    assert_eq!(chart(&host, chart_id), ("BTCUSDT".into(), "1h".into()));
    assert_eq!(chart(&host, linked), ("BTCUSDT".into(), "1h".into()));
    assert_eq!(host.settings_layer(&own(node)).unwrap(), None, "one undo");
}

#[test]
fn a_chart_with_no_source_gets_one_with_your_defaults_copied() {
    let (mut host, chart_id, _) = charted("entry-add");
    let eth = entry("SYM007");
    let yours = Settings::new().with("minutes", 60_i64);
    let hourly = Settings::new().with("minutes", 30_i64);
    let variants = [(Variant::Timeframe("1h".into()), hourly.clone())];
    let pane = AppEdit {
        apply: b"add pane".to_vec(),
        take_back: b"remove pane".to_vec(),
    };
    let opened = host
        .open_entry(&OpenEntry {
            timeframe: None,
            your_defaults: YourDefaults {
                version: 1,
                values: &yours,
                variants: &variants,
            },
            pane: Some(pane),
            ..open(&eth, chart_id, None)
        })
        .unwrap();
    let node = opened.node;
    assert_eq!(host.graph().owner(node), Some(Owner::Chart(chart_id)));
    let settings = settings_of(&host, node);
    assert_eq!(settings.get("symbol"), Some(&"SYM007".into()));
    assert_eq!(
        settings.get("minutes"),
        Some(&1_i64.into()),
        "the first timeframe, over your defaults"
    );
    assert_eq!(chart(&host, chart_id), ("SYM007".into(), "1m".into()));
    assert_eq!(
        copied(&host, Variant::All),
        Some(yours.clone()),
        "the workspace copied your defaults for its first node of the plugin"
    );
    let hour = Variant::Timeframe("1h".into());
    assert_eq!(copied(&host, hour), Some(hourly), "with their variants");
    assert!(
        host.resolve_settings(Subject::Node(node))
            .unwrap()
            .settings
            .encode()
            .unwrap()
            == host.graph().description(node).unwrap().settings,
        "the description holds what the stack resolves to"
    );
    assert_eq!(undo(&mut host), [b"remove pane".to_vec()], "the pane edit");
    assert!(host.graph().description(node).is_none(), "the node is gone");
    assert_eq!(copied(&host, Variant::All), None, "and the copy");
    assert_eq!(chart(&host, chart_id), ("BTCUSDT".into(), "1h".into()));
}

/// The values of the workspace's copy of your defaults for the catalog plugin, for `variant`.
fn copied(host: &Host, variant: Variant) -> Option<Settings> {
    let target = LayerTarget {
        plugin: CATALOG.into(),
        scope: TargetScope::Defaults,
        variant,
    };
    match host.settings_layer(&target).unwrap()? {
        achart_host::LayerValues::Applied(values) => Some(values),
        other @ (achart_host::LayerValues::Newer(_) | achart_host::LayerValues::Unreadable) => {
            panic!("a copy that applies, got {other:?}")
        }
    }
}

/// The nodes and series of [`wired`].
struct Wired {
    walk: NodeId,
    close: NodeId,
    open_sma: NodeId,
    series: SeriesId,
}

/// A random walk owned by `chart_id`, feeding an SMA of its closes and one of its opens, and a
/// series bound to it.
fn wired(host: &mut Host, chart_id: ChartId) -> Wired {
    let owner = Some(Owner::Chart(chart_id));
    let walk = host
        .add_resolved(WALK, owner, YourDefaults::none())
        .unwrap();
    let close = host.add_resolved(SMA, owner, YourDefaults::none()).unwrap();
    let schema = read_settings_schema(&wasm("achart-plugin-sma"))
        .unwrap()
        .unwrap();
    let opens = schema.defaults().with("column", "open").encode().unwrap();
    let open_sma = host.add_node(SMA, opens, YourDefaults::none()).unwrap();
    let graph = host.graph_mut();
    graph.connect(walk.output(0), close.input(0)).unwrap();
    graph.connect(walk.output(0), open_sma.input(0)).unwrap();
    let series = graph
        .add_series(Series {
            kind: "chart.line".into(),
            settings_version: Some(12),
            settings: Vec::new(),
            inputs: vec![walk.output(0)],
            owner,
            placements: Vec::new(),
        })
        .unwrap();
    Wired {
        walk,
        close,
        open_sma,
        series,
    }
}

#[test]
fn an_entry_of_another_plugin_takes_the_sources_place_and_wires() {
    let (mut host, chart_id, _) = charted("entry-replace");
    let Wired {
        walk,
        close,
        open_sma,
        series,
    } = wired(&mut host, chart_id);
    let owner = Some(Owner::Chart(chart_id));
    let eth = entry("SYM100");
    let opened = host.open_entry(&open(&eth, chart_id, Some(walk))).unwrap();
    let node = opened.node;
    assert_eq!(
        opened.dropped,
        [Connection::forward(walk.output(0), open_sma.input(0))],
        "the new source has no open column"
    );
    assert!(host.graph().description(walk).is_none(), "the walk is gone");
    assert_eq!(
        host.graph().owner(node),
        owner,
        "the new node takes its owner"
    );
    assert_eq!(
        host.graph().connections(node),
        [Connection::forward(node.output(0), close.input(0))],
        "the wire moved to the output of the same kind"
    );
    assert_eq!(
        host.graph().series(series).unwrap().settings_version,
        Some(12)
    );
    assert_eq!(
        host.graph().series(series).unwrap().inputs,
        [node.output(0)],
        "the series is bound to it"
    );
    assert_eq!(chart(&host, chart_id), ("SYM100".into(), "5m".into()));
    undo(&mut host);
    assert!(host.graph().description(node).is_none());
    assert_eq!(host.graph().description(walk).unwrap().kind, WALK);
    assert_eq!(
        host.graph().connections(walk),
        [
            Connection::forward(walk.output(0), close.input(0)),
            Connection::forward(walk.output(0), open_sma.input(0)),
        ],
        "one undo puts the walk back with its wires"
    );
    assert_eq!(
        host.graph().series(series).unwrap().inputs,
        [walk.output(0)]
    );
    assert_eq!(chart(&host, chart_id), ("BTCUSDT".into(), "1h".into()));
}

#[test]
fn a_panel_that_shows_the_replaced_source_shows_nothing() {
    let (mut host, chart_id, _) = charted("entry-viewed");
    let walk = wired(&mut host, chart_id).walk;
    let graph = host.graph_mut();
    let panel = add_viewer(graph, &[walk.output(0)]);
    graph.connect_view(walk.output(0), panel.input(0)).unwrap();
    let eth = entry("SYM100");
    let opened = host.open_entry(&open(&eth, chart_id, Some(walk))).unwrap();
    let into_panel = |wire: &Connection| wire.to.node == panel;
    assert!(!opened.dropped.iter().any(into_panel), "no wire of theirs");
    assert_eq!(host.graph().connections(panel), []);
    undo(&mut host);
    assert_eq!(host.graph().connections(panel), []);
}

#[test]
fn an_entry_that_doesnt_fit_the_schema_opens_nothing() {
    let (mut host, chart_id, _) = charted("entry-invalid");
    let revision = host.graph().revision();
    let mut odd = entry("SYM001");
    odd.settings = odd.settings.with("region", "eu");
    let refused = host.open_entry(&open(&odd, chart_id, None)).unwrap_err();
    assert!(
        matches!(&refused, EntryError::Invalid(InvalidEntry { invalid })
        if invalid == &[InvalidValue {
            name: "region".into(),
            problem: ValueProblem::Invalid(Problem::Unknown),
        }]),
        "{refused:?}"
    );
    let good = entry("SYM001");
    let refused = host
        .open_entry(&OpenEntry {
            timeframe: Some(2),
            ..open(&good, chart_id, None)
        })
        .unwrap_err();
    assert!(
        matches!(refused, EntryError::NoSuchTimeframe(2)),
        "{refused:?}"
    );
    assert_eq!(host.graph().revision(), revision, "no edit");
}

#[test]
fn an_entry_that_the_sources_own_variant_overrides_is_refused() {
    let (mut host, chart_id, _) = charted("entry-overridden");
    let node = host
        .add_resolved(CATALOG, Some(Owner::Chart(chart_id)), YourDefaults::none())
        .unwrap();
    let variant = LayerTarget {
        variant: Variant::Symbol("SYM042".into()),
        ..own(node)
    };
    host.set_settings_layer(&variant, &Settings::new().with("minutes", 60_i64))
        .unwrap();
    let revision = host.graph().revision();
    let eth = entry("SYM042");
    let refused = host
        .open_entry(&open(&eth, chart_id, Some(node)))
        .unwrap_err();
    assert!(
        matches!(&refused, EntryError::Stack(StackError::Overridden { field, target })
            if field == "minutes" && *target == variant),
        "{refused:?}"
    );
    assert_eq!(host.graph().revision(), revision, "no edit");
}

#[test]
fn a_source_that_isnt_in_the_graph_is_refused() {
    let (mut host, chart_id, _) = charted("entry-missing");
    let node = host.add_resolved(WALK, None, YourDefaults::none()).unwrap();
    assert!(host.graph_mut().remove(node));
    let eth = entry("SYM001");
    let refused = host
        .open_entry(&open(&eth, chart_id, Some(node)))
        .unwrap_err();
    assert!(
        matches!(
            refused,
            EntryError::Stack(StackError::NoSuchSubject(Subject::Node(missing))) if missing == node
        ),
        "{refused:?}"
    );
}

#[test]
fn an_output_of_the_same_kind_has_the_same_key_and_tags() {
    use achart_core::{ColumnSpec, ColumnType, Schema};
    let schema = |key, tags: &[&str], column: &str| Schema {
        columns: vec![ColumnSpec::new(column, ColumnType::F64)],
        key,
        tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
    };
    let timed = Some(ColumnType::Timestamp);
    let bars = schema(timed, &[], "close");
    let outputs = [
        schema(None, &[], "close"),
        schema(timed, &["orders"], "close"),
        schema(timed, &[], "volume"),
        schema(timed, &[], "close"),
    ];
    assert_eq!(
        super::same_kind(0, &bars, &outputs),
        [2, 3],
        "whatever the columns, in port order"
    );
    assert_eq!(
        super::same_kind(3, &bars, &outputs),
        [3, 2],
        "its own number first"
    );
    assert_eq!(
        super::same_kind(0, &schema(None, &["orders"], "x"), &outputs),
        Vec::<usize>::new(),
        "both the key and the tags must match"
    );
}

#[test]
fn a_feedback_wire_moves_as_a_feedback_wire() {
    let (mut host, chart_id, _) = charted("entry-feedback");
    let owner = Some(Owner::Chart(chart_id));
    let walk = host
        .add_resolved(WALK, owner, YourDefaults::none())
        .unwrap();
    let sma = host.add_resolved(SMA, owner, YourDefaults::none()).unwrap();
    host.graph_mut()
        .connect_feedback(walk.output(0), sma.input(0))
        .unwrap();
    let eth = entry("SYM003");
    let opened = host.open_entry(&open(&eth, chart_id, Some(walk))).unwrap();
    assert_eq!(opened.dropped, []);
    assert_eq!(
        host.graph().connections(opened.node),
        [Connection::feedback(opened.node.output(0), sma.input(0))]
    );
}

#[test]
fn a_series_with_no_output_of_its_kind_stays_on_the_removed_port() {
    let (mut host, chart_id, _) = charted("entry-unmoved");
    let Wired { walk, series, .. } = wired(&mut host, chart_id);
    let moves = super::Moves {
        old: walk,
        declared: Vec::new(),
        ports: vec![Vec::new()],
        wires: Vec::new(),
        series: vec![series],
    };
    let other = host.add_resolved(WALK, None, YourDefaults::none()).unwrap();
    moves.rebind(host.graph_mut(), other).unwrap();
    assert_eq!(
        host.graph().series(series).unwrap().inputs,
        [walk.output(0)],
        "no output of the new node has the old one's kind"
    );
}

#[test]
fn an_entry_needs_a_plugin_with_a_catalog() {
    let (mut host, chart_id, _) = charted("entry-no-catalog");
    let eth = entry("SYM001");
    let refused = host
        .open_entry(&OpenEntry {
            plugin: WALK,
            ..open(&eth, chart_id, None)
        })
        .unwrap_err();
    assert!(
        matches!(&refused, EntryError::NoCatalog(plugin) if plugin == WALK),
        "{refused:?}"
    );
}

#[test]
fn an_entry_replaces_only_a_source_the_chart_owns() {
    let (mut host, chart_id, other) = charted("entry-not-source");
    let owner = Some(Owner::Chart(chart_id));
    let sma = host.add_resolved(SMA, owner, YourDefaults::none()).unwrap();
    let elsewhere = host
        .add_resolved(WALK, Some(Owner::Chart(other)), YourDefaults::none())
        .unwrap();
    let unowned = host.add_resolved(WALK, None, YourDefaults::none()).unwrap();
    let revision = host.graph().revision();
    let eth = entry("SYM001");
    let refused = host
        .open_entry(&open(&eth, chart_id, Some(sma)))
        .unwrap_err();
    assert!(
        matches!(refused, EntryError::NotASource(node) if node == sma),
        "{refused:?}"
    );
    for node in [elsewhere, unowned] {
        let refused = host
            .open_entry(&open(&eth, chart_id, Some(node)))
            .unwrap_err();
        assert!(
            matches!(refused, EntryError::NotOnChart { node: refused, chart }
                if refused == node && chart == chart_id),
            "{refused:?}"
        );
    }
    assert_eq!(host.graph().revision(), revision, "no edit");
}

#[test]
fn a_group_that_fails_partway_is_taken_back() {
    let (mut host, chart_id, _) = charted("entry-take-back");
    host.set_chart_symbol(chart_id, "ETHUSDT".into()).unwrap();
    let failed: Result<(), EntryError> = host.grouped(|host| {
        host.graph
            .set_chart_symbol(chart_id, "SYM001".into())
            .map_err(StackError::Chart)?;
        Err(StackError::Unencodable)
    });
    assert!(matches!(
        failed,
        Err(EntryError::Stack(StackError::Unencodable))
    ));
    assert_eq!(
        chart(&host, chart_id).0,
        "ETHUSDT",
        "the group's edit is gone"
    );
    assert!(!host.graph().can_redo(), "and can't be made again");
    let failed: Result<(), EntryError> = host.grouped(|_| Err(StackError::Unencodable));
    assert!(failed.is_err());
    assert_eq!(
        chart(&host, chart_id).0,
        "ETHUSDT",
        "a group with no edit takes back nothing before it"
    );
}

/// A node with no ports, of a kind no plugin loaded has, so the host can't build it again.
#[derive(Debug)]
struct Unbuildable;

impl achart_core::Node for Unbuildable {
    fn inputs(&self) -> Vec<achart_core::Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<achart_core::Schema> {
        Vec::new()
    }

    fn update(
        &mut self,
        _context: &mut achart_core::Context<'_>,
        _inputs: &[achart_core::Input<'_>],
    ) -> Result<Vec<Vec<achart_core::Change>>, achart_core::NodeError> {
        Ok(Vec::new())
    }
}

#[test]
fn a_group_that_cant_be_taken_back_says_so() {
    let (mut host, _, _) = charted("entry-not-taken-back");
    let description = achart_core::NodeDescription {
        kind: "test.unloaded".into(),
        settings: Vec::new(),
        settings_version: 1,
    };
    let node = host
        .graph_mut()
        .add_node(Box::new(Unbuildable), description);
    let failed: Result<(), EntryError> = host.grouped(|host| {
        assert!(host.graph.remove(node));
        Err(StackError::Unencodable)
    });
    assert!(
        matches!(
            &failed,
            Err(EntryError::NotTakenBack { edit, undo })
                if matches!(**edit, StackError::Unencodable)
                    && matches!(
                        **undo,
                        achart_core::AbandonError::Undo(achart_core::UndoError::Build { .. })
                    )
        ),
        "{failed:?}"
    );
    assert!(host.graph().description(node).is_none(), "the remove stays");
}

#[test]
fn the_copy_of_your_defaults_keeps_the_version_they_were_written_for() {
    for version in [0, 2] {
        let (mut host, chart_id, _) = charted(&format!("entry-copy-version-{version}"));
        let yours = Settings::new().with("minutes", 60_i64);
        let eth = entry("SYM005");
        host.open_entry(&OpenEntry {
            your_defaults: YourDefaults {
                version,
                values: &yours,
                variants: &[],
            },
            ..open(&eth, chart_id, None)
        })
        .unwrap();
        let key = LayerTarget {
            plugin: CATALOG.into(),
            scope: TargetScope::Defaults,
            variant: Variant::All,
        }
        .key();
        let stored = host.graph().layer(&key).unwrap();
        assert_eq!(stored.version, version, "not the schema's version 1");
    }
}

#[test]
fn entry_errors_read_as_sentences() {
    let (mut host, chart_id, _) = charted("entry-errors");
    let node = host.add_resolved(WALK, None, YourDefaults::none()).unwrap();
    let invalid = InvalidEntry {
        invalid: vec![InvalidValue {
            name: "region".into(),
            problem: ValueProblem::Invalid(Problem::Unknown),
        }],
    };
    let failed = achart_core::NodeError {
        message: "out of memory".into(),
    };
    let cases = [
        (
            EntryError::Invalid(invalid.clone()),
            format!("the entry can't be opened: {invalid}"),
        ),
        (
            EntryError::NoSuchTimeframe(3),
            "the entry has no timeframe 3".to_owned(),
        ),
        (
            EntryError::NotStarted(failed.clone()),
            format!("the source didn't start: {failed}"),
        ),
        (
            EntryError::NoCatalog(WALK.into()),
            "`test.random-walk` doesn't provide source.catalog".to_owned(),
        ),
        (
            EntryError::NotASource(node),
            format!("{node} has inputs, so it isn't a source"),
        ),
        (
            EntryError::NotOnChart {
                node,
                chart: chart_id,
            },
            format!("{chart_id} doesn't own or draw {node}"),
        ),
        (
            EntryError::NotTakenBack {
                edit: Box::new(StackError::Unencodable),
                undo: Box::new(achart_core::AbandonError::Untracked),
            },
            format!(
                "{}, and the edits before it stay made: {}",
                StackError::Unencodable,
                achart_core::AbandonError::Untracked
            ),
        ),
        (
            EntryError::Stack(StackError::Unencodable),
            StackError::Unencodable.to_string(),
        ),
    ];
    for (error, message) in cases {
        assert_eq!(error.to_string(), message);
    }
}

#[test]
fn an_entry_of_another_plugin_resolves_the_charts_other_nodes_again() {
    let (mut host, chart_id, _) = charted("entry-replace-resolves");
    let owner = Some(Owner::Chart(chart_id));
    let walk = host
        .add_resolved(WALK, owner, YourDefaults::none())
        .unwrap();
    let sma = host.add_resolved(SMA, owner, YourDefaults::none()).unwrap();
    let for_symbol = LayerTarget {
        plugin: SMA.into(),
        scope: TargetScope::Chart(chart_id),
        variant: Variant::Symbol("SYM100".into()),
    };
    host.set_settings_layer(&for_symbol, &Settings::new().with("period", 7_i64))
        .unwrap();
    let eth = entry("SYM100");
    host.open_entry(&open(&eth, chart_id, Some(walk))).unwrap();
    assert_eq!(
        Settings::decode(&host.graph().description(sma).unwrap().settings)
            .unwrap()
            .get("period"),
        Some(&7_i64.into()),
        "the SMA takes the chart's value for the new symbol"
    );
}

fn add_catalog_token_fields(host: &mut Host) {
    use achart_host::settings_schema::{Field, FieldKind, Importance};

    let schema = host
        .plugins
        .get_mut(CATALOG)
        .expect("catalog plugin loaded")
        .schema
        .as_mut()
        .expect("catalog plugin has schema");
    let make = |name: &str, label: &str, kind| Field {
        name: name.into(),
        label: label.into(),
        kind,
        importance: Importance::Primary,
        help: String::new(),
        when: None,
        local: false,
        aliases: Vec::new(),
        keywords: Vec::new(),
    };
    schema.groups[0].fields.push(make(
        "tint",
        "Tint",
        FieldKind::Colour {
            default: format!("{{plugin/{CATALOG}/tint}}"),
        },
    ));
    schema.groups[0].fields.push(make(
        "dash",
        "Dash",
        FieldKind::LineStyle {
            default: format!("{{plugin/{CATALOG}/dash}}"),
        },
    ));
}

#[test]
fn open_entry_accepts_own_plugin_tokens_and_refuses_foreign_tokens() {
    let (mut host, chart_id, _) = charted("entry-plugin-tokens");
    add_catalog_token_fields(&mut host);

    let own_tint = format!("{{plugin/{CATALOG}/alt}}");
    let own_dash = format!("{{plugin/{CATALOG}/dash2}}");
    let mut own = entry("SYM011");
    own.settings = own
        .settings
        .with("tint", own_tint.as_str())
        .with("dash", own_dash.as_str());
    let opened = host.open_entry(&open(&own, chart_id, None)).unwrap();
    let stored = settings_of(&host, opened.node);
    assert_eq!(stored.get("tint"), Some(&own_tint.into()), "own tint");
    assert_eq!(stored.get("dash"), Some(&own_dash.into()), "own dash");

    let revision = host.graph().revision();
    let mut foreign = entry("SYM012");
    foreign.settings = foreign.settings.with("tint", "{plugin/other.plug/alt}");
    let refused = host
        .open_entry(&open(&foreign, chart_id, Some(opened.node)))
        .unwrap_err();
    assert!(
        matches!(
            refused,
            EntryError::Invalid(InvalidEntry { ref invalid })
                if invalid == &[InvalidValue {
                    name: "tint".into(),
                    problem: ValueProblem::Invalid(Problem::NotAColour),
                }]
        ),
        "foreign plugin token refused: {refused:?}"
    );
    assert_eq!(host.graph().revision(), revision, "no graph edit");
}

/// Opening an entry on, or closing, a chart whose source another chart draws too (#958).
mod shared;
mod timeframe;
