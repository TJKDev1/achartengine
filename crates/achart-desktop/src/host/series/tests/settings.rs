use std::path::Path;

use achart_abi::manifest::{Role, StaticManifest};
use achart_abi::settings_schema::{
    StaticField, StaticGroup, StaticRename, StaticSettingsSchema, StaticStep, ToSchema as _,
    encode_static_for, static_len,
};
use achart_abi::{Setting, Settings, SettingsCodec as _};
use achart_chart::ChartView;
use achart_chart::testing::{AXIS, PANE, rows};
use achart_core::{
    ChartId, ChartState, NodeId, OutputPort, Owner, Placement, Series, SeriesId, Timestamp, Walked,
    WindowId,
};
use achart_draw::theme::DashToken;
use achart_draw::{Color, Command, Dash, Paint};
use achart_host::settings_schema::SettingsSchema;
use achart_host::{LayerValues, Source, View, WarningKind, read_settings_schema, with_section};
use achart_series::Histogram;
use achart_view::{Chart, ChartLayout, ChartRange, PaneLayout};
use achart_workspace::SavedWindow;

use super::{NATIVE, PLUGIN, clipped, draw};
use crate::YourDefaults;
use crate::host::tests::{add, host as new_host, wasm};
use crate::keymap::Owner as PageOwner;
use crate::storage::FileStorage;
use crate::tests::empty_folder;
use crate::{
    DesktopError, Host, LayerTarget, Preferences, StackError, Subject, TargetScope, Variant,
};

const LINE: &str = "chart.line";
const CANDLES: &str = "chart.candles";

/// A host with `chart.line` loaded as a series plugin, windows 1 and 2, a `BTCUSDT` `1h` chart in
/// window 1, and a ten-row source whose columns are `close` and `half`.
fn line_host(name: &str) -> (Host, ChartId, OutputPort) {
    let mut host = new_host(&empty_folder(name));
    let kind = host
        .load_series_plugin(&wasm("achart-plugin-line"))
        .unwrap();
    assert_eq!(kind, LINE, "the line plugin's id is its kind");
    let graph = host.graph_mut();
    let source = rows(graph, (0..10).map(|row| row * 10).collect()).unwrap();
    graph.step(Timestamp(0)).unwrap();
    assert!(graph.add_window(WindowId(1)), "window 1 added");
    assert!(graph.add_window(WindowId(2)), "window 2 added");
    let chart = graph
        .add_chart(ChartState {
            symbol: "BTCUSDT".into(),
            timeframe: "1h".into(),
            window: WindowId(1),
        })
        .unwrap();
    (host, chart, source.output(0))
}

#[test]
fn the_first_series_copies_variants_and_a_refused_add_keeps_redo() {
    let (mut host, chart, port) = line_host("series-first-copy");
    let series = placed_series(LINE, port, chart, Some(Owner::Chart(chart)));
    let variant = Variant::Both {
        symbol: "BTCUSDT".into(),
        timeframe: "1h".into(),
    };
    let key = target(LINE, TargetScope::Defaults, variant.clone()).key();
    let defaults = YourDefaults {
        version: host.schema_of(LINE).unwrap().version,
        values: &Settings::new(),
        variants: &[(variant, Settings::new().with("color", "#112233"))],
    };
    let id = host
        .add_resolved_series_with_defaults(series.clone(), defaults)
        .unwrap();
    assert_eq!(series_settings(&host, id).str("color"), Ok("#112233"));
    assert_eq!(host.graph().layer(&key).unwrap().version, defaults.version);
    assert!(matches!(host.undo().unwrap(), Walked::Step { .. }));
    assert!(host.graph().series(id).is_none());
    assert!(host.graph().layer(&key).is_none());

    let invalid = Series {
        owner: Some(Owner::Window(WindowId(99))),
        ..series.clone()
    };
    assert!(matches!(
        host.add_resolved_series_with_defaults(invalid, defaults),
        Err(StackError::Series(_))
    ));
    assert!(host.graph().layer(&key).is_none());
    assert!(matches!(host.redo().unwrap(), Walked::Step { .. }));
    assert!(host.graph().layer(&key).is_some());
    assert_eq!(series_settings(&host, id).str("color"), Ok("#112233"));

    host.graph_mut().remove_series(id);
    let changed = YourDefaults {
        values: &Settings::new().with("color", "#445566"),
        variants: &[],
        ..defaults
    };
    let next = host
        .add_resolved_series_with_defaults(series, changed)
        .unwrap();
    assert_eq!(series_settings(&host, next).str("color"), Ok("#112233"));
    host.set_chart_timeframe(chart, "5m".into()).unwrap();
    assert_eq!(
        series_settings(&host, next).str("color"),
        Ok("{color.line}")
    );
}

#[test]
fn a_chart_rule_wins_over_the_series_defaults_from_preferences() {
    let (mut host, chart, port) = line_host("series-saved-defaults");
    let schema = host.schema_of(LINE).unwrap();
    let mut preferences = Preferences::empty(empty_folder("series-prefs").join("preferences.toml"));
    preferences
        .set_plugin(LINE, schema, schema.defaults().with("color", "#112233"))
        .unwrap();
    let _previous = host.set_preferences(preferences);
    let rule = target(
        LINE,
        TargetScope::Chart(chart),
        Variant::Symbol("BTCUSDT".into()),
    );
    host.set_layer_value(&rule, "color", Some("#445566".into()))
        .unwrap();
    let id = host
        .add_resolved_series(placed_series(LINE, port, chart, Some(Owner::Chart(chart))))
        .unwrap();
    assert_eq!(series_settings(&host, id).str("color"), Ok("#445566"));
    host.set_chart_symbol(chart, "ETHUSDT".into()).unwrap();
    assert_eq!(series_settings(&host, id).str("color"), Ok("#112233"));
}

#[test]
fn an_existing_series_keeps_an_empty_copy() {
    let (mut host, chart, port) = line_host("series-empty-copy");
    let series = placed_series(LINE, port, chart, Some(Owner::Chart(chart)));
    let first = host.add_resolved_series(series.clone()).unwrap();
    let saved = YourDefaults {
        values: &Settings::new().with("color", "#445566"),
        ..YourDefaults::none()
    };
    let second = host
        .add_resolved_series_with_defaults(series, saved)
        .unwrap();
    assert_eq!(
        series_settings(&host, first),
        series_settings(&host, second)
    );
    assert_eq!(host.graph().layers().count(), 0);
}

/// An unencoded series of `kind` bound to `port`, owned by `owner` and placed on `chart`.
fn placed_series(kind: &str, port: OutputPort, chart: ChartId, owner: Option<Owner>) -> Series {
    Series {
        settings_version: None,
        kind: kind.into(),
        settings: Vec::new(),
        inputs: vec![port],
        owner,
        placements: vec![Placement {
            chart,
            pane: PANE,
            axis: AXIS,
        }],
    }
}

/// A target for `plugin` at `scope` and `variant`.
fn target(plugin: &str, scope: TargetScope, variant: Variant) -> LayerTarget {
    LayerTarget {
        plugin: plugin.into(),
        scope,
        variant,
    }
}

/// A bare series of `kind` with `settings`, no inputs or placements, and owner `owner`.
fn bare_series(kind: &str, settings: Vec<u8>, owner: Option<Owner>) -> Series {
    Series {
        settings_version: None,
        kind: kind.into(),
        settings,
        inputs: Vec::new(),
        owner,
        placements: Vec::new(),
    }
}

/// Decodes a series' stored settings from the graph.
fn series_settings(host: &Host, id: SeriesId) -> Settings {
    let series = host.graph().series(id).unwrap();
    Settings::decode(&series.settings).unwrap()
}

/// The polyline's stroke colour and dash drawn by the chart's single line series.
fn line_stroke(host: &mut Host, view: &mut ChartView, chart: ChartId) -> (Paint, Dash) {
    let commands = draw(host, view, chart);
    assert!(
        host.series_mut().take_problems().is_empty(),
        "no series problems while drawing"
    );
    let [series_cmds] = clipped(&commands)[..] else {
        panic!("expected one clipped series draw list: {commands:?}");
    };
    let Some(Command::Polyline { stroke, .. }) = series_cmds.first() else {
        panic!("expected a polyline command: {series_cmds:?}");
    };
    (stroke.color, stroke.dash)
}

/// A valid WASM module with `Role::Series` and no `achart.settings` section.
fn schemaless_series_wasm() -> Vec<u8> {
    const MANIFEST: StaticManifest = StaticManifest {
        id: "test.schemaless",
        name: None,
        icon: None,
        version: "0.1.0",
        roles: &[Role::Series],
        permissions: &[],
    };
    let manifest_bytes = MANIFEST.encode::<{ MANIFEST.encoded_len() }>().unwrap();
    // `achart-test-plugin-marker` declares no `achart.settings` section.
    let raw = wasm("achart-test-plugin-marker");
    with_section(&raw, achart_abi::manifest::SECTION, &manifest_bytes).unwrap()
}

/// A plugin carrying both `Role::Compute` and `Role::Series` under `test.multi`, with SMA's
/// settings schema.
fn multi_role_wasm() -> Vec<u8> {
    const MANIFEST: StaticManifest = StaticManifest {
        id: "test.multi",
        name: None,
        icon: None,
        version: "0.1.0",
        roles: &[Role::Compute, Role::Series],
        permissions: &[],
    };
    let manifest_bytes = MANIFEST.encode::<{ MANIFEST.encoded_len() }>().unwrap();
    let raw = wasm("achart-plugin-sma");
    with_section(&raw, achart_abi::manifest::SECTION, &manifest_bytes).unwrap()
}

/// `achart-test-plugin-histogram` with a schema declaring `{plugin/test.histogram/...}` colour
/// and line-style defaults.
fn plugin_token_series_wasm() -> Vec<u8> {
    const SCHEMA: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::style(
        "Style",
        &[
            StaticField::colour("fill", "Fill", "{plugin/test.histogram/fill}").primary(),
            StaticField::line_style_token("outline", "Outline", "{plugin/test.histogram/outline}"),
        ],
    )]);
    let schema_bytes = encode_static_for::<{ static_len(&SCHEMA) }>(&SCHEMA, Some(PLUGIN)).unwrap();
    let raw = wasm("achart-test-plugin-histogram");
    with_section(&raw, achart_abi::settings_schema::SECTION, &schema_bytes).unwrap()
}

#[test]
fn load_series_plugin_keeps_schema_and_lists_it_in_settings_schemas() {
    let folder = empty_folder("series-schemas-list");
    let mut host = new_host(&folder);
    host.load_plugin(&wasm("achart-test-plugin-marker"), &[])
        .unwrap();
    let sma = wasm("achart-plugin-sma");
    host.load_plugin(&sma, &[]).unwrap();
    host.add_native_series(NATIVE, || Box::new(Histogram))
        .unwrap();
    let candles = wasm("achart-plugin-candles");
    host.load_series_plugin(&candles).unwrap();
    let histogram = wasm("achart-test-plugin-histogram");
    host.load_series_plugin(&histogram).unwrap();
    host.load_series_plugin(&schemaless_series_wasm()).unwrap();

    let schemas: Vec<_> = host
        .settings_schemas()
        .map(|(id, schema)| (id.to_owned(), schema.clone()))
        .collect();
    assert_eq!(
        schemas,
        [
            (
                "achart.sma".to_owned(),
                read_settings_schema(&sma).unwrap().unwrap()
            ),
            (
                CANDLES.to_owned(),
                read_settings_schema(&candles).unwrap().unwrap()
            ),
            (NATIVE.to_owned(), Histogram::SETTINGS.to_schema()),
            (
                PLUGIN.to_owned(),
                read_settings_schema(&histogram).unwrap().unwrap()
            ),
        ],
        "node, native and plugin series schemas appear in byte order without schemaless kinds"
    );

    let prefs = Preferences::empty(folder.join("preferences.toml"));
    let app_schema = SettingsSchema::default();
    let pages = prefs.pages(&app_schema, host.settings_schemas());
    let owners: Vec<_> = pages.iter().map(|page| &page.owner).collect();
    assert_eq!(
        owners,
        [
            &PageOwner::App,
            &PageOwner::Plugin("achart.sma".into()),
            &PageOwner::Plugin(CANDLES.into()),
            &PageOwner::Plugin(NATIVE.into()),
            &PageOwner::Plugin(PLUGIN.into()),
        ],
        "Preferences::pages builds forms for series plugins alongside node plugins"
    );
}

#[test]
fn load_series_plugin_refuses_malformed_schema_without_loading() {
    const FOREIGN: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::style(
        "Style",
        &[StaticField::colour(
            "fill",
            "Fill",
            "{plugin/other.series/fill}",
        )],
    )]);
    let folder = empty_folder("series-bad-schema");
    let mut host = Host::new(
        1,
        FileStorage::new(&folder, 1000),
        FileStorage::new(folder.with_extension("catalogs"), 1000),
    )
    .unwrap();
    let valid = wasm("achart-test-plugin-histogram");
    let malformed = with_section(&valid, achart_abi::settings_schema::SECTION, b"\xc1").unwrap();
    let error = host.load_series_plugin(&malformed).unwrap_err();
    assert!(
        matches!(error, DesktopError::Plugin(_)),
        "malformed settings bytes fail as DesktopError::Plugin: {error}"
    );
    assert_eq!(
        host.compile_count(),
        0,
        "invalid schema is refused before compiling the module"
    );

    let foreign_bytes =
        encode_static_for::<{ static_len(&FOREIGN) }>(&FOREIGN, Some("other.series")).unwrap();
    let foreign =
        with_section(&valid, achart_abi::settings_schema::SECTION, &foreign_bytes).unwrap();
    let error = host.load_series_plugin(&foreign).unwrap_err();
    assert!(
        matches!(error, DesktopError::Plugin(_)),
        "foreign plugin token in default fails cleanly: {error}"
    );
    assert_eq!(host.compile_count(), 0, "still not compiled");
    assert!(
        host.settings_schemas().next().is_none(),
        "no schema was stored"
    );
    assert_eq!(
        host.load_series_plugin(&valid).unwrap(),
        PLUGIN,
        "failed loads left the kind unloaded"
    );
}

#[test]
fn load_series_plugin_keeps_original_schema_on_already_loaded() {
    let mut host = new_host(&empty_folder("series-already-loaded"));
    let valid = wasm("achart-test-plugin-histogram");
    assert_eq!(
        host.load_series_plugin(&valid).unwrap(),
        PLUGIN,
        "first load succeeds"
    );
    let second = plugin_token_series_wasm();
    let already = host.load_series_plugin(&second).unwrap_err();
    assert!(
        matches!(&already, DesktopError::AlreadyLoaded(id) if id == PLUGIN),
        "duplicate id is refused: {already}"
    );
    let stored = host.settings_schemas().next().unwrap().1;
    assert_eq!(
        stored,
        &read_settings_schema(&valid).unwrap().unwrap(),
        "original schema stays intact after refused duplicate load"
    );
}

#[test]
fn a_chart_add_binds_the_column_without_copying_defaults_for_a_schemaless_series() {
    let (mut host, chart, port) = line_host("series-chart-add-schemaless");
    host.graph_mut()
        .add_series(placed_series(LINE, port, chart, Some(Owner::Chart(chart))))
        .unwrap();
    let plugin = host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();
    let kind = host.load_series_plugin(&schemaless_series_wasm()).unwrap();
    let add = crate::AddToChart {
        plugin: &plugin,
        inputs: &Settings::new(),
        chart,
        pane: crate::PaneChoice::Price,
        series: &kind,
        your_defaults: YourDefaults::none(),
    };
    let defaults = YourDefaults {
        values: &Settings::new().with("color", "#112233"),
        ..YourDefaults::none()
    };
    let started = host.start_chart_add(&add, defaults).unwrap();
    host.graph_mut().begin_group();
    let placement = Placement {
        chart,
        pane: PANE,
        axis: AXIS,
    };
    let added = host.make_chart_add(started, &add, placement).unwrap();
    host.graph_mut().end_group();

    let [id] = added.series.as_slice() else {
        panic!("expected one SMA output");
    };
    assert_eq!(
        series_settings(&host, *id),
        Settings::new().with("column", "sma")
    );
    let key = target(&kind, TargetScope::Defaults, Variant::All).key();
    assert!(host.graph().layer(&key).is_none());
}

#[test]
fn a_series_plugin_without_a_schema_loads_and_stack_calls_return_no_schema() {
    let mut host = new_host(&empty_folder("series-schemaless"));
    let id = host.load_series_plugin(&schemaless_series_wasm()).unwrap();
    assert_eq!(id, "test.schemaless", "schemaless series plugin loads");
    assert!(
        host.settings_schemas().next().is_none(),
        "schemaless series plugin is omitted from settings_schemas"
    );
    assert!(host.graph_mut().add_window(WindowId(1)), "window added");
    let chart = host
        .graph_mut()
        .add_chart(ChartState {
            symbol: "BTCUSDT".into(),
            timeframe: "1h".into(),
            window: WindowId(1),
        })
        .unwrap();
    let series = bare_series(
        &id,
        Settings::new().encode().unwrap(),
        Some(Owner::Chart(chart)),
    );
    let no_schema = |err: &StackError| matches!(err, StackError::NoSchema(kind) if kind == &id);
    assert!(
        host.add_resolved_series(series.clone())
            .is_err_and(|err| no_schema(&err)),
        "add_resolved_series returns NoSchema"
    );
    let subject = Subject::Series(host.graph_mut().add_series(series).unwrap());
    let layer = target(&id, TargetScope::Chart(chart), Variant::All);
    assert!(
        !host.settings_stack(subject).unwrap().is_empty(),
        "settings_stack still lists the owner's targets"
    );
    let calls = [
        (
            "resolve_settings",
            host.resolve_settings(subject).map(|_| ()),
        ),
        (
            "settings_form",
            host.settings_form(subject, &layer, View::Full, None)
                .map(|_| ()),
        ),
        ("settings_layer", host.settings_layer(&layer).map(|_| ())),
        (
            "set_settings_layer",
            host.set_settings_layer(&layer, &Settings::new().with("x", 1_i64)),
        ),
        (
            "set_layer_value",
            host.set_layer_value(&layer, "x", Some(Setting::Int(1))),
        ),
    ];
    for (name, result) in calls {
        assert!(
            result.is_err_and(|err| no_schema(&err)),
            "{name} returns NoSchema"
        );
    }
}

#[test]
fn a_multi_role_plugin_appears_once_and_resolves_both_node_and_series() {
    let mut host = new_host(&empty_folder("series-multi-role"));
    let multi = multi_role_wasm();
    assert_eq!(
        host.load_plugin(&multi, &[]).unwrap(),
        "test.multi",
        "loaded as node plugin"
    );
    assert_eq!(
        host.load_series_plugin(&multi).unwrap(),
        "test.multi",
        "loaded as series plugin"
    );
    let schemas: Vec<_> = host.settings_schemas().map(|(id, _)| id).collect();
    assert_eq!(
        schemas,
        ["test.multi"],
        "multi-role plugin is listed once in settings_schemas"
    );

    let node = host
        .add_resolved("test.multi", None, YourDefaults::none())
        .unwrap();
    let series = host
        .add_resolved_series(Series {
            kind: "test.multi".into(),
            settings_version: None,
            settings: Vec::new(),
            inputs: Vec::new(),
            owner: None,
            placements: Vec::new(),
        })
        .unwrap();
    let workspace = target("test.multi", TargetScope::Workspace, Variant::All);
    host.set_settings_layer(&workspace, &Settings::new().with("period", 9_i64))
        .unwrap();
    let node_period = Settings::decode(&host.graph().description(node).unwrap().settings)
        .unwrap()
        .get("period")
        .cloned();
    assert_eq!(node_period, Some(Setting::Int(9)), "node updated");
    assert_eq!(
        series_settings(&host, series).get("period"),
        Some(&Setting::Int(9)),
        "series updated in the same edit"
    );
}

#[test]
fn a_series_schema_still_resolves_when_the_node_role_has_none() {
    const NODE_ONLY: StaticManifest = StaticManifest {
        id: PLUGIN,
        name: None,
        icon: None,
        version: "0.1.0",
        roles: &[Role::Compute],
        permissions: &[],
    };
    let mut host = new_host(&empty_folder("series-multi-role-mixed"));
    let manifest_bytes = NODE_ONLY.encode::<{ NODE_ONLY.encoded_len() }>().unwrap();
    let schemaless_node = with_section(
        &wasm("achart-test-plugin-marker"),
        achart_abi::manifest::SECTION,
        &manifest_bytes,
    )
    .unwrap();
    host.load_plugin(&schemaless_node, &[]).unwrap();
    host.load_series_plugin(&wasm("achart-test-plugin-histogram"))
        .unwrap();

    let ids: Vec<_> = host.settings_schemas().map(|(id, _)| id).collect();
    assert_eq!(
        ids,
        [PLUGIN],
        "series schema is exposed when the node side has none"
    );
    let series = host
        .add_resolved_series(Series {
            kind: PLUGIN.into(),
            settings_version: None,
            settings: Vec::new(),
            inputs: Vec::new(),
            owner: None,
            placements: Vec::new(),
        })
        .unwrap();
    assert!(
        host.resolve_settings(Subject::Series(series)).is_ok(),
        "schema_of falls back to the series plugin schema"
    );
}

#[test]
fn a_series_plugin_resolves_edits_and_redraws_through_the_layer_stack() {
    let (mut host, chart, port) = line_host("series-stack-redraw");
    let defaults = target(LINE, TargetScope::Defaults, Variant::All);
    host.set_settings_layer(&defaults, &Settings::new().with("color", "#112233"))
        .unwrap();
    let id = host
        .add_resolved_series(placed_series(LINE, port, chart, Some(Owner::Chart(chart))))
        .unwrap();
    let subject = Subject::Series(id);
    assert_eq!(
        host.settings_stack(subject).unwrap().len(),
        20,
        "chart-owned series has 5 scopes x 4 variants"
    );

    let mut view = ChartView::new();
    assert_eq!(
        line_stroke(&mut host, &mut view, chart),
        (
            Paint::Color(Color::rgb(0x11, 0x22, 0x33)),
            Dash::Token(DashToken::Series1),
        ),
        "plugin drew with the resolved defaults colour and default dash token"
    );

    let chart_layer = target(LINE, TargetScope::Chart(chart), Variant::All);
    host.set_layer_value(&chart_layer, "color", Some("#aa5500".into()))
        .unwrap();
    host.set_layer_value(&chart_layer, "line_style", Some("dashed".into()))
        .unwrap();
    let own = target(LINE, TargetScope::Series(id), Variant::All);
    host.set_layer_value(&own, "column", Some("half".into()))
        .unwrap();

    assert_eq!(
        line_stroke(&mut host, &mut view, chart),
        (Paint::Color(Color::rgb(0xaa, 0x55, 0x00)), Dash::DASHED),
        "plugin redrew with the chart layer's colour and dash"
    );
    assert_eq!(
        host.series().bound(id).unwrap().legend[0].column,
        "half",
        "plugin rebound to the series layer's column"
    );

    let resolved = host.resolve_settings(subject).unwrap();
    assert_eq!(resolved.source("color"), Source::Layer(12), "chart All won");
    assert_eq!(
        resolved.setters("color"),
        [12, 0],
        "chart sits above defaults"
    );
    assert_eq!(
        host.settings_layer(&chart_layer).unwrap(),
        Some(LayerValues::Applied(
            Settings::new()
                .with("color", "#aa5500")
                .with("line_style", "dashed")
        )),
        "settings_layer reads back the chart layer"
    );
}

#[test]
fn a_series_plugin_layer_edit_reverts_on_undo_redo_and_reset() {
    let (mut host, chart, port) = line_host("series-stack-undo-reset");
    let defaults = target(LINE, TargetScope::Defaults, Variant::All);
    host.set_settings_layer(&defaults, &Settings::new().with("color", "#112233"))
        .unwrap();
    let id = host
        .add_resolved_series(placed_series(LINE, port, chart, Some(Owner::Chart(chart))))
        .unwrap();
    let chart_layer = target(LINE, TargetScope::Chart(chart), Variant::All);
    let own = target(LINE, TargetScope::Series(id), Variant::All);
    host.set_layer_value(&chart_layer, "color", Some("#aa5500".into()))
        .unwrap();
    host.set_layer_value(&own, "column", Some("half".into()))
        .unwrap();

    let mut view = ChartView::new();
    let _ = line_stroke(&mut host, &mut view, chart);
    assert_eq!(
        host.series().bound(id).unwrap().legend[0].column,
        "half",
        "bound to `half` before undo"
    );
    assert!(
        matches!(host.undo(), Ok(Walked::Step { .. })),
        "undo walked the column edit"
    );
    let _ = line_stroke(&mut host, &mut view, chart);
    assert_eq!(
        host.series().bound(id).unwrap().legend[0].column,
        "close",
        "undo restored the previous column binding"
    );
    assert!(
        matches!(host.redo(), Ok(Walked::Step { .. })),
        "redo reapplied the column edit"
    );
    assert_eq!(
        series_settings(&host, id).get("column"),
        Some(&Setting::from("half")),
        "redo restored `half`"
    );

    host.set_layer_value(&chart_layer, "color", None).unwrap();
    let (paint, _) = line_stroke(&mut host, &mut view, chart);
    assert_eq!(
        paint,
        Paint::Color(Color::rgb(0x11, 0x22, 0x33)),
        "clearing the chart colour fell back to defaults on redraw"
    );
}

#[test]
fn a_series_plugin_settings_form_shows_overrides_and_columns() {
    let (mut host, chart, port) = line_host("series-stack-form");
    let id = host
        .add_resolved_series(placed_series(LINE, port, chart, Some(Owner::Chart(chart))))
        .unwrap();
    let subject = Subject::Series(id);
    let input_schema = host.graph().output_schema(port).unwrap().clone();
    let workspace = target(LINE, TargetScope::Workspace, Variant::All);
    let own = target(LINE, TargetScope::Series(id), Variant::All);
    host.set_settings_layer(&workspace, &Settings::new().with("color", "#224466"))
        .unwrap();
    host.set_settings_layer(&own, &Settings::new().with("color", "#884422"))
        .unwrap();

    let primary = host
        .settings_form(subject, &workspace, View::Primary, Some(&input_schema))
        .unwrap();
    let color = primary
        .sections
        .iter()
        .flat_map(|section| &section.entries)
        .find(|entry| entry.field.name == "color")
        .unwrap();
    assert_eq!(color.value, Setting::from("#884422"), "resolved colour");
    assert!(color.own, "workspace holds its own colour");
    assert_eq!(
        color.overridden_by,
        Some(16),
        "series All layer (index 16) overrides workspace"
    );
    assert_eq!(
        primary.plugin(),
        Some(LINE),
        "form carries series plugin id"
    );

    let full = host
        .settings_form(subject, &own, View::Full, Some(&input_schema))
        .unwrap();
    let column = full
        .sections
        .iter()
        .flat_map(|section| &section.entries)
        .find(|entry| entry.field.name == "column")
        .unwrap();
    assert_eq!(
        column.columns,
        ["close", "half"],
        "column field lists the bound output's f64 columns"
    );
}

#[test]
fn a_series_plugin_follows_chart_variants_window_moves_and_owner_edits() {
    let (mut host, chart, port) = line_host("series-stack-variants");
    let id = host
        .add_resolved_series(placed_series(LINE, port, chart, Some(Owner::Chart(chart))))
        .unwrap();
    let both = Variant::Both {
        symbol: "ETHUSDT".into(),
        timeframe: "1d".into(),
    };
    for (scope, variant, hex) in [
        (TargetScope::Workspace, Variant::All, "#224466"),
        (
            TargetScope::Workspace,
            Variant::Timeframe("1d".into()),
            "#010203",
        ),
        (
            TargetScope::Workspace,
            Variant::Symbol("ETHUSDT".into()),
            "#040506",
        ),
        (TargetScope::Workspace, both, "#070809"),
        (TargetScope::Window(WindowId(2)), Variant::All, "#0a0b0c"),
    ] {
        let layer = target(LINE, scope, variant);
        host.set_settings_layer(&layer, &Settings::new().with("color", hex))
            .unwrap();
    }

    let color = |host: &Host| series_settings(host, id).get("color").cloned();
    host.set_chart_timeframe(chart, "1d".into()).unwrap();
    assert_eq!(color(&host), Some("#010203".into()), "timeframe applied");
    host.set_chart_symbol(chart, "ETHUSDT".into()).unwrap();
    assert_eq!(color(&host), Some("#070809".into()), "both variant wins");
    host.move_chart(chart, WindowId(2)).unwrap();
    assert_eq!(color(&host), Some("#0a0b0c".into()), "window 2 applied");
    host.set_owner(Subject::Series(id), None).unwrap();
    assert_eq!(color(&host), Some("#224466".into()), "workspace All left");
    assert!(
        matches!(host.undo(), Ok(Walked::Step { .. })),
        "undo walked"
    );
    assert_eq!(color(&host), Some("#0a0b0c".into()), "window 2 restored");
}

#[test]
fn a_series_plugin_added_without_an_own_layer_keeps_its_settings_on_edit() {
    let mut host = new_host(&empty_folder("series-seed-candles"));
    let candles = wasm("achart-plugin-candles");
    assert_eq!(
        host.load_series_plugin(&candles).unwrap(),
        CANDLES,
        "loaded"
    );
    let schema = read_settings_schema(&candles).unwrap().unwrap();
    let custom = schema
        .defaults()
        .with("body_fraction", 0.9)
        .encode()
        .unwrap();
    let id = host
        .graph_mut()
        .add_series(bare_series(CANDLES, custom, None))
        .unwrap();
    let own = target(CANDLES, TargetScope::Series(id), Variant::All);
    assert_eq!(
        host.settings_layer(&own).unwrap(),
        Some(LayerValues::Applied(
            Settings::new().with("body_fraction", 0.9)
        )),
        "own layer reads the difference from stored settings"
    );
    let workspace = target(CANDLES, TargetScope::Workspace, Variant::All);
    host.set_settings_layer(&workspace, &Settings::new().with("up_body", "#00ff00"))
        .unwrap();
    let updated = series_settings(&host, id);
    assert_eq!(
        updated.get("body_fraction"),
        Some(&Setting::F64(0.9)),
        "seeded"
    );
    assert_eq!(
        updated.get("up_body"),
        Some(&Setting::from("#00ff00")),
        "applied"
    );
    assert!(
        host.graph().layer(&own.key()).is_some(),
        "seed layer written"
    );
    assert!(
        matches!(host.undo(), Ok(Walked::Step { .. })),
        "undo walked"
    );
    assert_eq!(host.graph().layer(&own.key()), None, "seed undone in group");
    assert_eq!(
        series_settings(&host, id).get("up_body"),
        Some(&Setting::from("{color.candle-up-body}")),
        "up_body reverted to default token"
    );
}

#[test]
fn a_series_plugin_accepts_its_own_plugin_tokens_in_layers_and_forms() {
    let mut host = new_host(&empty_folder("series-plugin-tokens-accept"));
    assert_eq!(
        host.load_series_plugin(&plugin_token_series_wasm())
            .unwrap(),
        PLUGIN,
        "series plugin declaring its own plugin token defaults loads"
    );
    let id = host
        .add_resolved_series(Series {
            kind: PLUGIN.into(),
            settings_version: None,
            settings: Vec::new(),
            inputs: Vec::new(),
            owner: None,
            placements: Vec::new(),
        })
        .unwrap();
    let subject = Subject::Series(id);
    let initial = host.resolve_settings(subject).unwrap();
    assert!(initial.warnings.is_empty(), "own defaults resolve cleanly");
    assert_eq!(
        initial.settings.get("fill"),
        Some(&Setting::from("{plugin/test.histogram/fill}")),
        "own colour token default resolved"
    );
    assert_eq!(
        initial.settings.get("outline"),
        Some(&Setting::from("{plugin/test.histogram/outline}")),
        "own dash token default resolved"
    );

    let workspace = target(PLUGIN, TargetScope::Workspace, Variant::All);
    host.set_settings_layer(
        &workspace,
        &Settings::new()
            .with("fill", "{plugin/test.histogram/alt-fill}")
            .with("outline", "{plugin/test.histogram/alt-outline}"),
    )
    .unwrap();
    assert!(
        host.resolve_settings(subject).unwrap().warnings.is_empty(),
        "own plugin tokens in a layer resolve without warnings"
    );
    assert_eq!(
        series_settings(&host, id).get("fill"),
        Some(&Setting::from("{plugin/test.histogram/alt-fill}")),
        "own plugin colour token applied to series"
    );
    let form = host
        .settings_form(subject, &workspace, View::Full, None)
        .unwrap();
    assert_eq!(form.plugin(), Some(PLUGIN), "form exposes series plugin id");
    assert!(
        form.sections
            .iter()
            .flat_map(|section| &section.entries)
            .all(|entry| entry.problem.is_none()),
        "own plugin tokens have no form problems"
    );
}

#[test]
fn a_series_plugin_rejects_foreign_and_host_only_tokens_in_layers() {
    let mut host = new_host(&empty_folder("series-plugin-tokens-reject"));
    host.load_series_plugin(&plugin_token_series_wasm())
        .unwrap();
    let id = host
        .add_resolved_series(Series {
            kind: PLUGIN.into(),
            settings_version: None,
            settings: Vec::new(),
            inputs: Vec::new(),
            owner: None,
            placements: Vec::new(),
        })
        .unwrap();
    let subject = Subject::Series(id);
    let own = target(PLUGIN, TargetScope::Series(id), Variant::All);
    host.set_settings_layer(
        &own,
        &Settings::new()
            .with("fill", "{plugin/other.series/fill}")
            .with("outline", "{color.live}"),
    )
    .unwrap();
    let rejected = host.resolve_settings(subject).unwrap();
    assert_eq!(
        rejected.settings.get("fill"),
        Some(&Setting::from("{plugin/test.histogram/fill}")),
        "foreign plugin token fell back to own default"
    );
    assert_eq!(
        rejected.settings.get("outline"),
        Some(&Setting::from("{plugin/test.histogram/outline}")),
        "host-only token fell back to own default"
    );
    assert_eq!(
        rejected
            .warnings
            .iter()
            .filter(|warning| matches!(warning.kind, WarningKind::DoesNotFit { .. }))
            .count(),
        2,
        "both invalid tokens produced DoesNotFit warnings"
    );
    let bad_form = host.settings_form(subject, &own, View::Full, None).unwrap();
    assert!(
        bad_form
            .sections
            .iter()
            .flat_map(|section| &section.entries)
            .all(|entry| entry.problem.is_some()),
        "form reports a problem for both invalid tokens"
    );
}

#[test]
fn a_reopened_workspace_migrates_saved_series_layers_to_a_newer_schema() {
    const V2: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::style(
        "Style",
        &[StaticField::colour(
            "stroke_color",
            "Stroke colour",
            "{color.line}",
        )],
    )])
    .with_version(2)
    .with_steps(&[StaticStep::to(2).with_renames(&[StaticRename {
        old: "color",
        new: "stroke_color",
    }])]);
    let folder = empty_folder("series-upgrade-migration");
    let workspace_dir = folder.join("workspace");
    let v1_wasm = wasm("achart-plugin-line");
    let series_id = {
        let mut v1_host = new_host(&folder.join("v1"));
        v1_host.load_series_plugin(&v1_wasm).unwrap();
        let workspace = target(LINE, TargetScope::Workspace, Variant::All);
        v1_host
            .set_settings_layer(&workspace, &Settings::new().with("color", "#abcdef"))
            .unwrap();
        let id = v1_host
            .add_resolved_series(Series {
                kind: LINE.into(),
                settings_version: None,
                settings: Vec::new(),
                inputs: Vec::new(),
                owner: None,
                placements: Vec::new(),
            })
            .unwrap();
        v1_host.save_workspace(&workspace_dir, &[]).unwrap();
        id
    };

    let v2_schema_bytes = encode_static_for::<{ static_len(&V2) }>(&V2, Some(LINE)).unwrap();
    let v2_wasm = with_section(
        &v1_wasm,
        achart_abi::settings_schema::SECTION,
        &v2_schema_bytes,
    )
    .unwrap();

    let mut v2_host = new_host(&folder.join("v2"));
    v2_host.load_series_plugin(&v2_wasm).unwrap();
    let _opened = v2_host.open_workspace(&workspace_dir).unwrap();
    let resolved = v2_host
        .resolve_settings(Subject::Series(series_id))
        .unwrap();
    assert_eq!(
        resolved.settings.get("stroke_color"),
        Some(&Setting::from("#abcdef")),
        "v1 workspace layer migrated `color` to `stroke_color` under the upgraded series schema"
    );
}

/// The candles' settings as a workspace from before the `hollow` setting holds them, with green
/// up bodies.
fn settings_before_hollow(candles: &[u8]) -> Settings {
    read_settings_schema(candles)
        .unwrap()
        .unwrap()
        .defaults()
        .with("up_body", "#00ff00")
        .iter()
        .filter(|(name, _)| *name != "hollow")
        .fold(Settings::new(), |kept, (name, value)| {
            kept.with(name, value.clone())
        })
}

/// Saves a workspace in `folder` whose one chart shows candles with `settings` of a random walk,
/// and returns the walk, the chart and the series.
fn save_candles(
    folder: &Path,
    candles: &[u8],
    settings: &Settings,
) -> (NodeId, ChartId, (SeriesId, Series)) {
    let mut host = new_host(&folder.join("stores"));
    host.load_series_plugin(candles).unwrap();
    let walk = add(&mut host, "achart-test-plugin-random-walk");
    let graph = host.graph_mut();
    assert!(graph.add_window(WindowId(1)), "window 1 added");
    let chart = graph
        .add_chart(ChartState {
            symbol: "BTCUSDT".into(),
            timeframe: "1h".into(),
            window: WindowId(1),
        })
        .unwrap();
    let series = Series {
        settings_version: Some(1),
        settings: settings.encode().unwrap(),
        ..placed_series(CANDLES, walk.output(0), chart, Some(Owner::Chart(chart)))
    };
    let id = graph.add_series(series.clone()).unwrap();
    let every_row = Chart {
        range: ChartRange::All,
        panes: PaneLayout::default(),
        link: None,
    };
    let layout = ChartLayout::single(chart, every_row);
    let windows = [SavedWindow::new(1, Some(layout), Vec::new())];
    host.save_workspace(folder, &windows).unwrap();
    (walk, chart, (id, series))
}

#[test]
fn candles_saved_before_hollow_existed_look_the_same_when_opened() {
    let folder = empty_folder("series-before-hollow");
    let candles = wasm("achart-plugin-candles");
    let old_settings = settings_before_hollow(&candles);
    let (walk, chart, (id, saved)) = save_candles(&folder, &candles, &old_settings);

    let mut host = new_host(&folder.join("stores"));
    host.load_series_plugin(&candles).unwrap();
    host.load_plugin(&wasm("achart-test-plugin-random-walk"), &[])
        .unwrap();
    let opened = host.open_workspace(&folder).unwrap();
    assert_eq!(opened.rewritten_series, [id], "`hollow` was added");
    assert_eq!(
        series_settings(&host, id),
        old_settings.with("hollow", false)
    );
    for now in 1..20 {
        host.graph_mut().wake(walk);
        host.step(Timestamp(now)).unwrap();
    }
    let mut view = ChartView::new();
    let shown = draw(&mut host, &mut view, chart);
    let up_body = Paint::Color(Color::rgb(0, 255, 0));
    let is_up_body = |command: &Command| matches!(command, Command::FillRects { color, .. } if *color == up_body);
    assert!(
        clipped(&shown).into_iter().flatten().any(is_up_body),
        "the up candles keep their colour: {shown:?}"
    );

    // The same rows drawn with the settings exactly as the old workspace held them.
    host.graph_mut().set_series(id, saved).unwrap();
    assert_eq!(draw(&mut host, &mut view, chart), shown);
}

#[test]
fn a_loaded_series_plugin_has_a_manifest_and_no_grants() {
    let folder = empty_folder("series-manifest");
    let mut host = new_host(&folder);
    host.add_native_series(NATIVE, || Box::new(Histogram))
        .unwrap();
    let candles = wasm("achart-plugin-candles");
    let id = host.load_series_plugin(&candles).unwrap();

    let manifest = host.manifest(&id).unwrap();
    assert_eq!(
        manifest,
        &achart_host::read_manifest(&candles).unwrap(),
        "the manifest is the one read from the module"
    );
    let grants = host.grants(&id).unwrap();
    assert!(
        grants.permissions().is_empty(),
        "a series plugin runs with no permissions"
    );
    assert!(
        host.manifest(NATIVE).is_none(),
        "a native series has no manifest"
    );
    assert!(
        host.grants(NATIVE).is_none(),
        "a native series has no grants"
    );
    assert!(
        host.manifest("achart.nothing").is_none(),
        "an unknown id has none"
    );
}

mod native;
