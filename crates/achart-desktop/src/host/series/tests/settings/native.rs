//! Settings stacks for native series kinds (#652): the schema `Series::settings` declares gives
//! a native series the layers, your defaults and forms of a plugin series.

use achart_abi::Setting;
use achart_abi::settings_schema::ToSchema as _;
use achart_chart::ChartView;
use achart_chart::testing::rows;
use achart_core::{ChartId, ChartState, OutputPort, Owner, SeriesId, Timestamp, WindowId};
use achart_draw::theme::{ColorToken, DashToken};
use achart_draw::{Color, Dash, Paint};
use achart_host::Source;
use achart_host::settings_schema::SettingsSchema;
use achart_series::Line;

use super::{line_stroke, placed_series, series_settings, target};
use crate::host::tests::host as new_host;
use crate::keymap::Owner as PageOwner;
use crate::tests::empty_folder;
use crate::{Host, Preferences, Subject, TargetScope, Variant};

/// The kind the native line runs as.
const NATIVE_LINE: &str = "native.line";

/// A host with the native line as `native.line`, a `BTCUSDT` `1h` chart in window 1 and a
/// ten-row source. The chart owns a line of the source's `close` column, added with the
/// settings its stack resolves to.
fn native_line(name: &str) -> (Host, ChartId, SeriesId, OutputPort) {
    let mut host = new_host(&empty_folder(name));
    host.add_native_series(NATIVE_LINE, || Box::new(Line))
        .unwrap();
    let graph = host.graph_mut();
    let source = rows(graph, (0..10).map(|row| row * 10).collect()).unwrap();
    graph.step(Timestamp(0)).unwrap();
    assert!(graph.add_window(WindowId(1)), "window 1 added");
    let chart = graph
        .add_chart(ChartState {
            symbol: "BTCUSDT".into(),
            timeframe: "1h".into(),
            window: WindowId(1),
        })
        .unwrap();
    let port = source.output(0);
    let id = host
        .add_resolved_series(placed_series(
            NATIVE_LINE,
            port,
            chart,
            Some(Owner::Chart(chart)),
        ))
        .unwrap();
    (host, chart, id, port)
}

/// The line's default stroke: its `color` and `line_style` defaults.
const DEFAULT_STROKE: (Paint, Dash) = (
    Paint::Token(ColorToken::Line),
    Dash::Token(DashToken::Series1),
);

#[test]
fn an_outdated_native_series_copy_is_listed_until_updated() {
    let (mut host, _, id, _) = native_line("native-series-outdated");
    let schema = host.schema_of(NATIVE_LINE).unwrap();
    let mut prefs = Preferences::empty(empty_folder("native-line-copy").join("preferences.toml"));
    prefs
        .set_plugin(
            NATIVE_LINE,
            schema,
            schema.defaults().with("color", "#112233"),
        )
        .unwrap();
    let saved = prefs.your_defaults(NATIVE_LINE, schema);
    let _previous = host.set_preferences(prefs);
    assert_eq!(host.outdated_defaults_copies(), [NATIVE_LINE]);
    assert_eq!(series_settings(&host, id).str("color"), Ok("{color.line}"));
    host.update_defaults_copy(NATIVE_LINE, saved.as_your_defaults())
        .unwrap();
    assert!(host.outdated_defaults_copies().is_empty());
    assert_eq!(series_settings(&host, id).str("color"), Ok("#112233"));
    assert!(matches!(
        host.undo().unwrap(),
        achart_core::Walked::Step { .. }
    ));
    assert_eq!(host.outdated_defaults_copies(), [NATIVE_LINE]);
}

#[test]
fn a_native_kind_lists_the_schema_its_series_declares() {
    let folder = empty_folder("native-series-schemas");
    let mut host = new_host(&folder);
    host.add_native_series(NATIVE_LINE, || Box::new(Line))
        .unwrap();

    let schemas: Vec<_> = host.settings_schemas().collect();
    assert_eq!(
        schemas,
        [(NATIVE_LINE, &Line::SETTINGS.to_schema())],
        "the native kind lists the schema `Series::settings` declares"
    );
    let prefs = Preferences::empty(folder.join("preferences.toml"));
    let app_schema = SettingsSchema::default();
    let pages = prefs.pages(&app_schema, host.settings_schemas());
    assert!(
        pages
            .iter()
            .any(|page| page.owner == PageOwner::Plugin(NATIVE_LINE.into())),
        "the native kind gets a settings page"
    );
}

#[test]
fn a_native_series_redraws_through_its_layers_undo_and_reset() {
    let (mut host, chart, id, _port) = native_line("native-series-layers");
    let mut view = ChartView::new();
    assert_eq!(
        line_stroke(&mut host, &mut view, chart),
        DEFAULT_STROKE,
        "the line draws with its schema's defaults"
    );

    let chart_layer = target(NATIVE_LINE, TargetScope::Chart(chart), Variant::All);
    host.set_layer_value(&chart_layer, "color", Some("#aa5500".into()))
        .unwrap();
    assert_eq!(
        line_stroke(&mut host, &mut view, chart).0,
        Paint::Color(Color::rgb(0xaa, 0x55, 0x00)),
        "the line redraws with the chart layer's colour"
    );
    let resolved = host.resolve_settings(Subject::Series(id)).unwrap();
    // A chart-owned series' stack has four layers (every symbol and timeframe, then the
    // variants) for each of defaults, workspace and window below the chart's.
    assert_eq!(
        resolved.source("color"),
        Source::Layer(12),
        "the chart layer supplies the colour"
    );

    let _undone = host.undo().unwrap();
    assert_eq!(
        line_stroke(&mut host, &mut view, chart),
        DEFAULT_STROKE,
        "undo takes the colour back"
    );
    let _redone = host.redo().unwrap();
    assert_eq!(
        line_stroke(&mut host, &mut view, chart).0,
        Paint::Color(Color::rgb(0xaa, 0x55, 0x00)),
        "redo makes it again"
    );

    let folder = empty_folder("native-series-layers-prefs");
    let _none = host.set_preferences(Preferences::empty(folder.join("preferences.toml")));
    let _reset = host.reset_chart(chart).unwrap();
    assert_eq!(
        line_stroke(&mut host, &mut view, chart),
        DEFAULT_STROKE,
        "resetting the chart takes its layer away"
    );
}

#[test]
fn your_defaults_for_a_native_kind_draw_its_series() {
    let (mut host, chart, id, port) = native_line("native-series-your-defaults");
    let folder = empty_folder("native-series-your-defaults-prefs");
    let _none = host.set_preferences(Preferences::empty(folder.join("preferences.toml")));
    host.set_your_defaults(
        NATIVE_LINE,
        &Variant::All,
        &[("color", Some(Setting::from("#112233")))],
    )
    .unwrap();

    let mut view = ChartView::new();
    assert_eq!(
        line_stroke(&mut host, &mut view, chart).0,
        Paint::Color(Color::rgb(0x11, 0x22, 0x33)),
        "the series redraws with your default colour"
    );
    assert_eq!(
        host.resolve_settings(Subject::Series(id))
            .unwrap()
            .source("color"),
        Source::Layer(0),
        "the series takes its colour from your defaults, the bottom layer"
    );

    let added = host
        .add_resolved_series(placed_series(NATIVE_LINE, port, chart, None))
        .unwrap();
    assert_eq!(
        series_settings(&host, added).get("color"),
        Some(&Setting::from("#112233")),
        "a series added later starts with your default"
    );
}
