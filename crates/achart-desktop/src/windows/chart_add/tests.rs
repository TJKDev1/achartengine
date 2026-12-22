use achart_abi::{Settings, SettingsCodec as _};
use achart_chart::ChartView;
use achart_chart::testing::{self, AXIS, PANE};
use achart_core::{
    ChartId, Connection, HostEdit, NodeId, Placement, Series, SeriesId, Timestamp, Walked,
};
use achart_series::Line;
use achart_view::{Chart, ChartLayout, PaneLayout};

use crate::host::tests::{host, wasm};
use crate::tests::empty_folder;
use crate::{
    AddToChart, AddToChartError, AddedToChart, Host, LayerTarget, NewChart, PaneChoice,
    TargetScope, Variant, WindowKey, Windows, YourDefaults,
};

/// The kind the tests draw the node's columns with.
const LINE: &str = "line";
/// The SMA plugin's id.
const SMA: &str = "achart.sma";

/// A host with the SMA plugin and the native line loaded, and a window with one chart whose
/// first series is a line of a source's `close` on the default pane.
struct App {
    host: Host,
    windows: Windows,
    key: WindowKey,
    chart: ChartId,
    source: NodeId,
}

impl App {
    fn new(test: &str) -> Self {
        let mut host = host(&empty_folder(test));
        host.load_plugin(&wasm("achart-plugin-sma"), &[]).unwrap();
        host.add_native_series(LINE, || Box::new(Line)).unwrap();
        let times = (0..10).map(|row| row * 10).collect();
        let source = testing::rows(host.graph_mut(), times).unwrap();
        host.graph_mut().step(Timestamp(0)).unwrap();
        let mut windows = Windows::new(host.bus());
        let new = NewChart {
            view: ChartView::new(),
            chart: Chart {
                viewport: None,
                panes: PaneLayout::default(),
                link: None,
            },
            symbol: String::new(),
            timeframe: String::new(),
        };
        let (key, chart) = windows.open(&mut host, new).unwrap();
        host.graph_mut()
            .add_series(testing::line(source, "close", chart))
            .unwrap();
        Self {
            host,
            windows,
            key,
            chart,
            source,
        }
    }

    /// Adds an SMA with `inputs` to the chart, its series in `pane`.
    fn add_sma(
        &mut self,
        inputs: &Settings,
        pane: PaneChoice,
    ) -> Result<AddedToChart, AddToChartError> {
        let add = AddToChart {
            plugin: SMA,
            inputs,
            chart: self.chart,
            pane,
            series: LINE,
            series_settings: &Settings::new(),
            your_defaults: YourDefaults::none(),
        };
        self.windows.add_to_chart(&mut self.host, &add)
    }

    /// The chart's panes as the window lays them out.
    fn panes(&self) -> PaneLayout {
        self.layout().chart(self.chart).unwrap().panes.clone()
    }

    fn layout(&self) -> ChartLayout {
        self.windows
            .window(self.key)
            .unwrap()
            .layout()
            .unwrap()
            .clone()
    }

    /// Undoes or redoes the latest step, and lays the windows out as the walk says.
    fn walk(&mut self, undo: bool) -> Walked {
        let walked = if undo {
            self.host.undo().unwrap()
        } else {
            self.host.redo().unwrap()
        };
        if let Walked::Step { app_edits, .. } = &walked {
            let others = self
                .windows
                .walked(self.host.graph(), app_edits, |_, _, _| ChartView::new());
            assert!(others.is_empty(), "every app edit is the windows'");
        }
        walked
    }

    /// The ids of the graph's nodes running the SMA.
    fn smas(&self) -> Vec<NodeId> {
        self.host
            .graph()
            .descriptions()
            .filter(|(_, description)| description.kind == SMA)
            .map(|(id, _)| id)
            .collect()
    }

    /// The graph's series, by id, after the source's line.
    fn added_series(&self) -> Vec<SeriesId> {
        self.host
            .graph()
            .series_in_order()
            .map(|(id, _)| id)
            .skip(1)
            .collect()
    }
}

fn period(period: i64) -> Settings {
    Settings::new().with("period", period)
}

#[test]
fn an_overlay_goes_on_the_price_pane_wired_to_the_source() {
    let mut app = App::new("chart-add-overlay");
    let added = app.add_sma(&period(3), PaneChoice::Price).unwrap();
    let placement = Placement {
        chart: app.chart,
        pane: PANE,
        axis: AXIS,
    };
    assert_eq!(
        added.placement, placement,
        "the source's line's pane and axis"
    );
    assert_eq!(app.smas(), [added.node], "one SMA node");
    assert_eq!(
        app.host.graph().connections(added.node),
        [Connection::forward(
            app.source.output(0),
            added.node.input(0)
        )],
        "its input reads the source the chart's first series reads"
    );
    assert_eq!(app.added_series(), added.series, "the series it returns");
    let [id] = added.series[..] else {
        panic!("one series for the one f64 column, got {:?}", added.series);
    };
    let series = app.host.graph().series(id).unwrap();
    assert_eq!(series.settings_version, Some(Line::SETTINGS.version));
    assert_eq!(series.kind, LINE, "the series kind asked for");
    assert_eq!(series.inputs, [added.node.output(0)], "it reads the node");
    assert_eq!(series.placements, [placement], "on the price pane");
    assert_eq!(
        series.owner,
        Some(achart_core::Owner::Chart(app.chart)),
        "the chart owns the series"
    );
    let settings = Settings::decode(&series.settings).unwrap();
    assert_eq!(settings.str("column"), Ok("sma"), "it draws the sma column");
    assert_eq!(
        app.host.graph().owner(added.node),
        Some(achart_core::Owner::Chart(app.chart)),
        "the chart owns the node"
    );
    let node_settings =
        Settings::decode(&app.host.graph().description(added.node).unwrap().settings).unwrap();
    assert_eq!(node_settings.int("period"), Ok(3), "the input value");
    assert_eq!(node_settings.str("column"), Ok("close"), "the default");
    assert_eq!(app.panes(), PaneLayout::default(), "no new pane");
}

#[test]
fn an_oscillator_goes_on_a_new_pane_a_quarter_of_the_chart() {
    let mut app = App::new("chart-add-new-pane");
    let added = app.add_sma(&period(14), PaneChoice::New).unwrap();
    let panes = app.panes();
    let [price, new] = panes.panes() else {
        panic!("two panes, got {panes:?}");
    };
    assert_eq!(price.id, PANE, "the price pane stays on top");
    assert_eq!(
        added.placement,
        Placement {
            chart: app.chart,
            pane: new.id,
            axis: new.axes[0].id,
        },
        "the series go on the new pane's axis"
    );
    assert!(
        (new.height / (price.height + new.height) - 0.25).abs() < 1e-9,
        "the new pane is a quarter of the height, got {}",
        new.height
    );
    let series = app.host.graph().series(added.series[0]).unwrap();
    assert_eq!(
        series.placements,
        [added.placement],
        "placed on the new pane"
    );
}

#[test]
fn a_bad_input_value_is_refused_with_no_edit() {
    let mut app = App::new("chart-add-invalid");
    let revision = app.host.graph().revision();
    let layout = app.layout();
    for (inputs, case) in [
        (period(0), "a period below its minimum"),
        (
            Settings::new().with("nothing", 1_i64),
            "a field the schema lacks",
        ),
    ] {
        let error = app.add_sma(&inputs, PaneChoice::New).unwrap_err();
        assert!(
            matches!(error, AddToChartError::Invalid(ref invalid) if invalid.len() == 1),
            "{case}: refused as invalid, got {error:?}"
        );
        assert_eq!(
            app.host.graph().revision(),
            revision,
            "{case}: no graph edit"
        );
        assert_eq!(app.layout(), layout, "{case}: no new pane");
        assert!(app.smas().is_empty(), "{case}: no node");
    }
}

#[test]
fn an_add_is_refused_without_a_series_kind_a_chart_or_a_fitting_output() {
    let mut app = App::new("chart-add-refused");
    let inputs = period(3);
    let revision = app.host.graph().revision();
    let mut add = AddToChart {
        plugin: SMA,
        inputs: &inputs,
        chart: app.chart,
        pane: PaneChoice::New,
        series: "missing",
        series_settings: &Settings::new(),
        your_defaults: YourDefaults::none(),
    };
    let error = app.windows.add_to_chart(&mut app.host, &add).unwrap_err();
    assert!(
        matches!(error, AddToChartError::UnknownSeries(ref kind) if kind == "missing"),
        "an unloaded series kind, got {error:?}"
    );
    add.series = LINE;
    add.plugin = "test.missing";
    let error = app.windows.add_to_chart(&mut app.host, &add).unwrap_err();
    assert!(
        matches!(error, AddToChartError::UnknownPlugin(ref plugin) if plugin == "test.missing"),
        "an unloaded plugin, got {error:?}"
    );
    add.plugin = SMA;
    add.chart = ChartId(999);
    let error = app.windows.add_to_chart(&mut app.host, &add).unwrap_err();
    assert!(
        matches!(error, AddToChartError::NoSuchChart(ChartId(999))),
        "a chart no window shows, got {error:?}"
    );
    add.chart = app.chart;
    let source_line = app.host.graph().series_in_order().next().unwrap().0;
    app.host.graph_mut().remove_series(source_line).unwrap();
    let revision_without = app.host.graph().revision();
    let error = app.windows.add_to_chart(&mut app.host, &add).unwrap_err();
    assert!(
        matches!(error, AddToChartError::NoInputFits(0)),
        "no series on the chart feeds the input, got {error:?}"
    );
    assert!(
        revision_without > revision,
        "the series' removal was an edit"
    );
    assert_eq!(
        app.host.graph().revision(),
        revision_without,
        "the refusals made no edit"
    );
    assert_eq!(app.panes(), PaneLayout::default(), "no new pane");
}

#[test]
fn one_undo_takes_back_the_add_and_a_redo_puts_back_the_same_ids() {
    let mut app = App::new("chart-add-undo");
    let before = app.layout();
    let added = app.add_sma(&period(14), PaneChoice::New).unwrap();
    let after = app.layout();
    let Walked::Step { label, .. } = app.walk(true) else {
        panic!("the add is a step to undo");
    };
    assert_eq!(label.as_deref(), Some("Add achart.sma"), "the step's label");
    assert!(app.smas().is_empty(), "the node is gone");
    assert!(app.added_series().is_empty(), "its series are gone");
    assert_eq!(app.layout(), before, "the new pane is gone");
    let _redone = app.walk(false);
    assert_eq!(app.smas(), [added.node], "the node is back with its id");
    assert_eq!(
        app.added_series(),
        added.series,
        "the series are back with their ids"
    );
    assert_eq!(app.layout(), after, "the new pane is back with its id");
    assert_eq!(
        app.host.graph().connections(added.node),
        [Connection::forward(
            app.source.output(0),
            added.node.input(0)
        )],
        "the wire is back"
    );
    let _undone = app.walk(true);
    assert_eq!(
        app.layout(),
        before,
        "a second undo takes it all back again"
    );
    assert!(app.smas().is_empty(), "and the node");
}

#[test]
fn the_output_lines_share_defaults_and_keep_their_own_columns() {
    let mut app = App::new("chart-add-output-defaults");
    let plugin = app
        .host
        .load_plugin(&wasm("achart-test-plugin-bar-replay"), &[])
        .unwrap();
    let kind = "output.line";
    app.host.add_native_series(kind, || Box::new(Line)).unwrap();
    let add = AddToChart {
        plugin: &plugin,
        inputs: &Settings::new(),
        chart: app.chart,
        pane: PaneChoice::Price,
        series: kind,
        series_settings: &Settings::new(),
        your_defaults: YourDefaults::none(),
    };
    let defaults = YourDefaults {
        version: app.host.schema_of(kind).unwrap().version,
        values: &Settings::new()
            .with("color", "#112233")
            .with("column", "other"),
        variants: &[],
    };
    let added = app
        .windows
        .add_to_chart_with_series_defaults(&mut app.host, &add, defaults)
        .unwrap();
    assert_eq!(added.series.len(), 2);
    assert_eq!(app.host.graph().layers().count(), 1);
    for (id, column) in added.series.iter().zip(["close", "half"]) {
        let series = app.host.graph().series(*id).unwrap();
        let settings = Settings::decode(&series.settings).unwrap();
        assert_eq!(settings.str("column"), Ok(column));
        assert_eq!(settings.str("color"), Ok("#112233"));
    }
    assert!(matches!(app.walk(true), Walked::Step { .. }));
    assert_eq!(app.host.graph().layers().count(), 0);
    assert!(matches!(app.walk(false), Walked::Step { .. }));
    assert_eq!(app.host.graph().layers().count(), 1);
    assert!(
        added
            .series
            .iter()
            .all(|id| app.host.graph().series(*id).is_some())
    );
}

/// A compute plugin without drawable columns and a line kind the chart hasn't used yet.
fn counter_and_line(host: &mut Host) -> (String, &'static str) {
    let wasm = wasm("achart-test-plugin-counter");
    let permissions = achart_host::read_manifest(&wasm).unwrap().permissions;
    let counter = host.load_plugin(&wasm, &permissions).unwrap();
    let kind = "counter.line";
    host.add_native_series(kind, || Box::new(Line)).unwrap();
    (counter, kind)
}

#[test]
fn an_add_whose_node_has_nothing_to_draw_is_taken_back() {
    let mut app = App::new("chart-add-nothing-to-draw");
    let (counter, kind) = counter_and_line(&mut app.host);
    let prior = app.add_sma(&period(7), PaneChoice::Price).unwrap();
    assert!(matches!(app.walk(true), Walked::Step { .. }));
    let revision = app.host.graph().revision();
    let layout = app.layout();
    let none = Settings::new();
    let mut add = AddToChart {
        plugin: &counter,
        inputs: &none,
        chart: app.chart,
        pane: PaneChoice::New,
        series: kind,
        series_settings: &Settings::new(),
        your_defaults: YourDefaults::none(),
    };
    let defaults = YourDefaults {
        values: &Settings::new().with("color", "#112233"),
        ..YourDefaults::none()
    };
    let error = app
        .windows
        .add_to_chart_with_series_defaults(&mut app.host, &add, defaults)
        .unwrap_err();
    assert_eq!(app.host.graph().layers().count(), 0, "no copy");
    assert!(
        matches!(error, AddToChartError::NothingToDraw),
        "its one column is an i64, got {error:?}"
    );
    assert_eq!(app.layout(), layout, "no new pane");
    assert!(
        app.host
            .graph()
            .descriptions()
            .all(|(_, description)| description.kind != counter),
        "the abandon took the node back"
    );
    assert!(app.added_series().is_empty(), "no series");
    assert!(matches!(app.walk(false), Walked::Step { .. }));
    assert_eq!(app.smas(), [prior.node], "the previous redo survived");
    assert!(matches!(app.walk(true), Walked::Step { .. }));
    let undone = app.walk(true);
    assert!(
        matches!(undone, Walked::Step { label: None, .. }),
        "the latest step is still the window's, got {undone:?}"
    );
    assert!(
        app.host.graph().revision() > revision,
        "the undo was an edit"
    );
    let inputs = period(3);
    add.inputs = &inputs;
    let error = app.windows.add_to_chart(&mut app.host, &add).unwrap_err();
    assert!(
        matches!(error, AddToChartError::Invalid(ref invalid) if invalid.len() == 1),
        "a plugin without a settings schema takes no input values, got {error:?}"
    );
}

#[test]
fn a_plugin_that_isnt_compute_is_refused() {
    let mut app = App::new("chart-add-panel");
    let panel = app
        .host
        .load_plugin(&wasm("achart-test-plugin-panel"), &[])
        .unwrap();
    let none = Settings::new();
    let add = AddToChart {
        plugin: &panel,
        inputs: &none,
        chart: app.chart,
        pane: PaneChoice::Price,
        series: LINE,
        series_settings: &Settings::new(),
        your_defaults: YourDefaults::none(),
    };
    let error = app.windows.add_to_chart(&mut app.host, &add).unwrap_err();
    assert!(
        matches!(error, AddToChartError::UnknownPlugin(ref plugin) if *plugin == panel),
        "a panel isn't added to a chart, got {error:?}"
    );
}

#[test]
fn an_overlay_follows_the_series_it_reads_after_a_reorder() {
    let mut app = App::new("chart-add-reordered");
    let oscillator = app.add_sma(&period(14), PaneChoice::New).unwrap();
    // The oscillator's line now draws first, so the chart's first series is on its pane.
    app.host
        .graph_mut()
        .move_series(oscillator.series[0], 0)
        .unwrap();
    let overlay = app.add_sma(&period(3), PaneChoice::Price).unwrap();
    assert_eq!(
        overlay.placement,
        Placement {
            chart: app.chart,
            pane: PANE,
            axis: AXIS,
        },
        "the pane of the source's line, which reads the overlay's input"
    );
}

/// An SMA in the price pane, with no input values and `yours` as your defaults.
fn sma_with_defaults<'a>(app: &App, yours: &'a Settings, none: &'a Settings) -> AddToChart<'a> {
    let version = app
        .host
        .settings_schemas()
        .find(|(id, _)| *id == SMA)
        .map(|(_, schema)| schema.version)
        .unwrap();
    AddToChart {
        plugin: SMA,
        inputs: none,
        chart: app.chart,
        pane: PaneChoice::Price,
        series: LINE,
        series_settings: none,
        your_defaults: YourDefaults {
            version,
            values: yours,
            variants: &[],
        },
    }
}

/// The period of `node`'s settings.
fn node_period(app: &App, node: NodeId) -> i64 {
    let description = app.host.graph().description(node).unwrap();
    Settings::decode(&description.settings)
        .unwrap()
        .int("period")
        .unwrap()
}

/// The key of the workspace's copy of your defaults for the SMA.
fn sma_copy() -> Vec<u8> {
    LayerTarget {
        plugin: SMA.into(),
        scope: TargetScope::Defaults,
        variant: Variant::All,
    }
    .key()
}

#[test]
fn the_first_node_of_a_plugin_takes_your_defaults_and_one_undo_takes_both_back() {
    let mut app = App::new("chart-add-your-defaults");
    let (yours, none) = (Settings::new().with("period", 7_i64), Settings::new());
    let add = sma_with_defaults(&app, &yours, &none);
    let added = app.windows.add_to_chart(&mut app.host, &add).unwrap();
    assert_eq!(
        node_period(&app, added.node),
        7,
        "the node reads your default"
    );
    assert!(
        app.host.graph().layer(&sma_copy()).is_some(),
        "the workspace took the copy"
    );
    let Walked::Step { .. } = app.walk(true) else {
        panic!("the add is a step to undo");
    };
    assert!(app.smas().is_empty(), "the node is gone");
    assert!(
        app.host.graph().layer(&sma_copy()).is_none(),
        "and the copy with it"
    );
}

#[test]
fn a_second_node_reads_the_workspaces_copy_of_your_defaults() {
    let mut app = App::new("chart-add-your-defaults-again");
    let (yours, none) = (Settings::new().with("period", 7_i64), Settings::new());
    let first = sma_with_defaults(&app, &yours, &none);
    app.windows.add_to_chart(&mut app.host, &first).unwrap();
    let changed = Settings::new().with("period", 30_i64);
    let second = sma_with_defaults(&app, &changed, &none);
    let added = app.windows.add_to_chart(&mut app.host, &second).unwrap();
    assert_eq!(
        node_period(&app, added.node),
        7,
        "the copy, not the preferences file again"
    );
}

/// Checks each error's message.
fn assert_messages(cases: Vec<(AddToChartError, String)>) {
    for (error, message) in cases {
        assert_eq!(error.to_string(), message, "{error:?}");
    }
}

#[test]
fn each_error_says_what_went_wrong() {
    assert_messages(vec![
        (
            AddToChartError::UnknownPlugin("acme.rsi".into()),
            "no compute plugin `acme.rsi` is loaded".into(),
        ),
        (
            AddToChartError::UnknownSeries("chart.dots".into()),
            "no series of kind `chart.dots` is loaded".into(),
        ),
        (
            AddToChartError::NoSuchChart(ChartId(4)),
            "no open window shows chart 4".into(),
        ),
        (
            AddToChartError::NoInputFits(1),
            "no series on the chart fits the node's input 1".into(),
        ),
        (
            AddToChartError::NothingToDraw,
            "the node's outputs have no f64 column to draw".into(),
        ),
        (
            AddToChartError::NotTakenBack {
                edit: Box::new(AddToChartError::NothingToDraw),
                undo: Box::new(achart_core::AbandonError::Untracked),
            },
            format!(
                "the node's outputs have no f64 column to draw, and the edits before it stay \
                 made: {}",
                achart_core::AbandonError::Untracked
            ),
        ),
    ]);
}

#[test]
fn an_error_that_wraps_another_says_what_it_says() {
    use achart_core::{ConnectError, NodeError};
    use achart_host::{InvalidValue, ValueProblem};
    use achart_view::LayoutError;

    let values = ["nothing", "color"].map(|name| InvalidValue {
        name: name.into(),
        problem: ValueProblem::NotAnInput,
    });
    let node = NodeError {
        message: "no memory".into(),
    };
    let (_graph, rows) = testing::graph(1, false).unwrap();
    let connect = ConnectError::InputTaken {
        input: rows.input(0),
    };
    assert_messages(vec![
        (
            AddToChartError::Invalid(values.to_vec()),
            format!("{}; {}", values[0], values[1]),
        ),
        (
            AddToChartError::NotStarted(node.clone()),
            format!("the node didn't start: {node}"),
        ),
        (
            AddToChartError::Pane(LayoutError::NoPanes),
            LayoutError::NoPanes.to_string(),
        ),
        (
            AddToChartError::Connect(connect.clone()),
            connect.to_string(),
        ),
        (
            AddToChartError::Stack(crate::StackError::Unencodable),
            crate::StackError::Unencodable.to_string(),
        ),
    ]);
}

#[test]
fn an_overlay_goes_where_this_chart_shows_the_data_it_reads() {
    let mut app = App::new("chart-add-reads-on-lower-pane");
    let oscillator = app.add_sma(&period(14), PaneChoice::New).unwrap();
    let source_line = app.host.graph().series_in_order().next().unwrap().0;
    app.host.graph_mut().remove_series(source_line).unwrap();
    // Another chart shows the same source first in the graph's order, on its own top pane.
    let other = NewChart {
        view: ChartView::new(),
        chart: Chart {
            viewport: None,
            panes: PaneLayout::default(),
            link: None,
        },
        symbol: String::new(),
        timeframe: String::new(),
    };
    let (_, other) = app.windows.open(&mut app.host, other).unwrap();
    let graph = app.host.graph_mut();
    // This chart names the source on a pane its layout no longer has: the right chart, no axis.
    let stale = Series {
        placements: vec![Placement {
            chart: app.chart,
            pane: achart_core::PaneId(90),
            axis: achart_core::AxisId(91),
        }],
        ..testing::line(app.source, "close", app.chart)
    };
    graph.add_series(stale).unwrap();
    // The other chart's axis 1 is also an axis of this chart: an axis, the wrong chart.
    graph
        .add_series(testing::line(app.source, "close", other))
        .unwrap();
    // This chart shows the source on the oscillator's pane, below the top one.
    let lower = Series {
        placements: vec![oscillator.placement],
        ..testing::line(app.source, "close", app.chart)
    };
    graph.add_series(lower).unwrap();
    let overlay = app.add_sma(&period(3), PaneChoice::Price).unwrap();
    assert_eq!(
        app.host.graph().connections(overlay.node),
        [Connection::forward(
            app.source.output(0),
            overlay.node.input(0)
        )],
        "the overlay reads the source"
    );
    assert_eq!(
        overlay.placement, oscillator.placement,
        "the pane where this chart shows the source, not the top pane, a pane it lost, or the \
         other chart's"
    );
}

impl App {
    /// Adds an SMA over the price of `chart`, its line with `series_settings`.
    fn add_line_to(
        &mut self,
        chart: ChartId,
        sma_period: i64,
        series_settings: &Settings,
    ) -> SeriesId {
        let inputs = period(sma_period);
        let add = AddToChart {
            plugin: SMA,
            inputs: &inputs,
            chart,
            pane: PaneChoice::Price,
            series: LINE,
            series_settings,
            your_defaults: YourDefaults::none(),
        };
        let added = self.windows.add_to_chart(&mut self.host, &add).unwrap();
        added.series[0]
    }

    fn add_line(&mut self, sma_period: i64, series_settings: &Settings) -> SeriesId {
        self.add_line_to(self.chart, sma_period, series_settings)
    }

    /// The colour and the line style of `series`.
    fn look(&self, series: SeriesId) -> (String, String) {
        let settings = &self.host.graph().series(series).unwrap().settings;
        let settings = Settings::decode(settings).unwrap();
        let text = |name| settings.str(name).unwrap().to_owned();
        (text("color"), text("line_style"))
    }

    /// Sets `name` for every line in `scope`.
    fn set_for_lines(&mut self, scope: TargetScope, name: &str, value: &str) {
        let target = LayerTarget {
            plugin: LINE.into(),
            scope,
            variant: Variant::All,
        };
        self.host
            .set_layer_value(&target, name, Some(value.into()))
            .unwrap();
    }
}

fn look(colour: &str, dash: &str) -> (String, String) {
    (colour.to_owned(), dash.to_owned())
}

/// The look of series colour `number` and its dash.
fn series_look(number: usize) -> (String, String) {
    if number == 1 {
        return look("{color.line}", "{dash.series-1}");
    }
    look(
        &format!("{{color.series-{number}}}"),
        &format!("{{dash.series-{number}}}"),
    )
}

#[test]
fn each_added_line_takes_the_least_used_series_colour_and_its_dash() {
    let mut app = App::new("chart-add-colours");
    let none = Settings::new();
    let mut added = Vec::new();
    for number in 1..=8 {
        let line = app.add_line(10, &none);
        assert_eq!(app.look(line), series_look(number), "line {number}");
        added.push(line);
    }
    let ninth = app.add_line(10, &none);
    assert_eq!(app.look(ninth), series_look(1), "each is used once");
    let tenth = app.add_line(10, &none);
    assert_eq!(app.look(tenth), series_look(2), "the first is used twice");
    app.host.graph_mut().remove_series(added[4]).unwrap();
    let freed = app.add_line(10, &none);
    assert_eq!(app.look(freed), series_look(5), "no line uses it now");
}

#[test]
fn a_line_that_names_no_colour_counts_as_its_default() {
    let mut app = App::new("chart-add-unnamed-colour");
    let (id, line) = app.host.graph().series_in_order().next().unwrap();
    let named = Series {
        settings: Settings::new().with("column", "close").encode().unwrap(),
        ..line.clone()
    };
    app.host.graph_mut().set_series(id, named).unwrap();
    let added = app.add_line(10, &Settings::new());
    assert_eq!(app.look(added), series_look(2));
}

#[test]
fn only_the_charts_own_series_count() {
    let mut app = App::new("chart-add-other-chart");
    let none = Settings::new();
    for _ in 0..3 {
        app.add_line(10, &none);
    }
    let new = NewChart {
        view: ChartView::new(),
        chart: Chart {
            viewport: None,
            panes: PaneLayout::default(),
            link: None,
        },
        symbol: String::new(),
        timeframe: String::new(),
    };
    let (_, other) = app.windows.open(&mut app.host, new).unwrap();
    let price = testing::line(app.source, "close", other);
    app.host.graph_mut().add_series(price).unwrap();
    let first = app.add_line_to(other, 10, &none);
    assert_eq!(app.look(first), series_look(1), "the other chart has none");
    let fourth = app.add_line(10, &none);
    assert_eq!(app.look(fourth), series_look(4), "nor does it count here");
}

#[test]
fn a_colour_from_a_layer_is_kept() {
    let mut app = App::new("chart-add-layer-colour");
    let none = Settings::new();
    app.add_line(10, &none);
    // The user's line style stays while the colour, which nobody chose, is picked.
    app.set_for_lines(TargetScope::Workspace, "line_style", "dotted");
    let line = app.add_line(10, &none);
    assert_eq!(
        app.look(line),
        look("{color.series-2}", "dotted"),
        "the user's line style with a picked colour"
    );
    let chart = TargetScope::Chart(app.chart);
    app.set_for_lines(chart, "color", "{color.series-1}");
    let line = app.add_line(10, &none);
    assert_eq!(
        app.look(line),
        look("{color.series-1}", "dotted"),
        "the user's colour for every line on the chart, though others use it less"
    );
}

#[test]
fn a_colour_the_caller_chose_stays_through_later_defaults() {
    let mut app = App::new("chart-add-chosen-colour");
    let none = Settings::new();
    app.add_line(10, &none);
    let chosen = Settings::new().with("color", "{color.line}");
    let line = app.add_line(10, &chosen);
    assert_eq!(
        app.look(line),
        series_look(1),
        "though it is the default and in use"
    );
    app.set_for_lines(TargetScope::Workspace, "color", "#112233");
    assert_eq!(app.look(line), series_look(1), "a later default");
    let settings = &app.host.graph().series(line).unwrap().settings;
    let settings = Settings::decode(settings).unwrap();
    assert_eq!(settings.str("column"), Ok("sma"), "it still draws the SMA");
}

#[test]
fn a_picked_colour_is_the_series_own_from_then_on() {
    let mut app = App::new("chart-add-picked-colour");
    let none = Settings::new();
    app.add_line(10, &none);
    let picked = app.add_line(10, &none);
    let with_style = app.add_line(10, &Settings::new().with("line_style", "dotted"));
    app.set_for_lines(TargetScope::Workspace, "color", "#112233");
    assert_eq!(app.look(picked), series_look(2), "a later default");
    assert_eq!(
        app.look(with_style),
        look("{color.series-3}", "dotted"),
        "beside settings the caller chose"
    );
}

#[test]
fn your_default_colour_for_the_line_is_kept() {
    let mut app = App::new("chart-add-default-colour");
    let kind = "unused.line";
    app.host.add_native_series(kind, || Box::new(Line)).unwrap();
    let (inputs, none) = (period(5), Settings::new());
    app.add_line(10, &none);
    let add = AddToChart {
        plugin: SMA,
        inputs: &inputs,
        chart: app.chart,
        pane: PaneChoice::Price,
        series: kind,
        series_settings: &none,
        your_defaults: YourDefaults::none(),
    };
    let yours = Settings::new().with("color", "#112233");
    let defaults = YourDefaults {
        values: &yours,
        ..YourDefaults::none()
    };
    let added = app
        .windows
        .add_to_chart_with_series_defaults(&mut app.host, &add, defaults)
        .unwrap();
    let shown = app.look(added.series[0]);
    assert_eq!(shown.0, "#112233", "your colour for a kind first used here");
}

#[test]
fn series_settings_are_one_step_with_the_add() {
    let mut app = App::new("chart-add-series-settings");
    let settings = Settings::new()
        .with("line_style", "dotted")
        .with("column", "elsewhere");
    let line = app.add_line(6, &settings);
    let made = &app.host.graph().series(line).unwrap().settings;
    let resolved = Settings::decode(made).unwrap();
    assert_eq!(resolved.str("line_style"), Ok("dotted"));
    assert_eq!(resolved.str("column"), Ok("sma"), "the add sets the column");
    let layers = app.host.graph().layers().count();
    assert!(
        layers > 0,
        "the caller's settings are the series' own layer"
    );
    assert!(matches!(app.walk(true), Walked::Step { .. }));
    assert!(app.smas().is_empty(), "one undo removes the node");
    assert!(app.added_series().is_empty(), "and its line");
    assert_eq!(app.host.graph().layers().count(), 0, "and their layers");
}

#[test]
fn undo_redo_and_the_journal_keep_the_picked_colour() {
    let mut app = App::new("chart-add-colour-redo");
    let none = Settings::new();
    app.add_line(10, &none);
    let line = app.add_line(10, &none);
    let made = app.host.graph().series(line).unwrap().clone();
    assert!(matches!(app.walk(true), Walked::Step { .. }));
    assert!(matches!(app.walk(false), Walked::Step { .. }));
    assert_eq!(app.host.graph().series(line), Some(&made), "after a redo");
    assert_eq!(app.look(line), series_look(2));

    app.host.graph_mut().step(Timestamp(1)).unwrap();
    let journal = app.host.take_journal();
    let journaled = journal
        .steps
        .iter()
        .flat_map(|step| &step.edits)
        .any(|edit| matches!(edit, HostEdit::AddSeries { series, .. } if **series == made));
    assert!(journaled, "a replay adds the line with the colour it got");
}

#[test]
fn series_settings_that_do_not_fit_are_refused_before_an_edit() {
    let mut app = App::new("chart-add-series-invalid");
    let before = app.host.graph().save();
    let inputs = period(6);
    for (name, settings) in [
        ("color", Settings::new().with("color", 7)),
        ("colour", Settings::new().with("colour", "#112233")),
    ] {
        let add = AddToChart {
            plugin: SMA,
            inputs: &inputs,
            chart: app.chart,
            pane: PaneChoice::Price,
            series: LINE,
            series_settings: &settings,
            your_defaults: YourDefaults::none(),
        };
        let error = app.windows.add_to_chart(&mut app.host, &add).unwrap_err();
        let AddToChartError::InvalidSeries(invalid) = &error else {
            panic!("{name} is refused: {error:?}");
        };
        let names: Vec<&str> = invalid.iter().map(|value| value.name.as_str()).collect();
        assert_eq!(names, [name], "the setting that doesn't fit");
        let shown = error.to_string();
        assert!(
            shown.starts_with("the series: ") && shown.contains(name),
            "{shown}"
        );
    }
    assert_eq!(
        app.host.graph().save(),
        before,
        "a refused add leaves the graph as it was"
    );
}
