//! Switching a chart's price series between kinds (#688).

use achart_abi::settings_schema::StaticSettingsSchema;
use achart_abi::{Setting, Settings, SettingsCodec as _};
use achart_chart::testing::rows;
use achart_core::{
    AxisId, ChartId, ChartState, Dataset, OutputPort, Owner, PaneId, Placement, Series, SeriesId,
    Timestamp, WindowId,
};
use achart_draw::Command as DrawCommand;
use achart_series::{Area, Bound, Drawn, Histogram, Line, Series as NativeSeries, SeriesError};
use achart_view::Frame;

use super::{CHART_TYPE_COMMAND, ChartTypeError};
use crate::host::tests::host as new_host;
use crate::tests::empty_folder;
use crate::{Host, LayerTarget, TargetScope, Variant};

const LINE: &str = "test.line";
const AREA: &str = "test.area";
const VOLUME: &str = "test.volume";
const OHLC: &str = "test.ohlc";

/// A series that reads a bar's four prices and draws nothing, to stand in for candles.
struct Ohlc;

impl NativeSeries for Ohlc {
    fn settings(&self) -> StaticSettingsSchema {
        StaticSettingsSchema::new(&[])
    }

    fn bind(&self, _settings: &Settings) -> Result<Bound, SeriesError> {
        Ok(Bound {
            inputs: vec![achart_series::rows::time_keyed(&[
                "open", "high", "low", "close",
            ])],
            fit: achart_series::rows::fit(0, &["high", "low"], &[]),
            legend: Vec::new(),
        })
    }

    fn draw(
        &self,
        _settings: &Settings,
        _inputs: &[&Dataset],
        _frame: &Frame,
    ) -> Result<Drawn, SeriesError> {
        Ok(Drawn {
            commands: Vec::<DrawCommand>::new(),
            shapes: Vec::new(),
        })
    }
}

/// A host with four native kinds, a chart in window 1 and a source of times and closes, with
/// a line of the closes that the chart owns and an own layer giving it a colour.
fn charted(name: &str) -> (Host, ChartId, SeriesId) {
    let mut host = new_host(&empty_folder(name));
    host.add_native_series(LINE, || Box::new(Line)).unwrap();
    host.add_native_series(AREA, || Box::new(Area)).unwrap();
    host.add_native_series(VOLUME, || Box::new(Histogram))
        .unwrap();
    host.add_native_series(OHLC, || Box::new(Ohlc)).unwrap();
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
    let id = host
        .add_resolved_series(placed(LINE, source.output(0), chart))
        .unwrap();
    assert_eq!(
        host.graph().series(id).unwrap().settings_version,
        Some(Line::SETTINGS.version)
    );
    host.set_layer_value(&own(LINE, id), "color", Some("#aa5500".into()))
        .unwrap();
    (host, chart, id)
}

fn placed(kind: &str, port: OutputPort, chart: ChartId) -> Series {
    Series {
        settings_version: None,
        kind: kind.into(),
        settings: Vec::new(),
        inputs: vec![port],
        owner: Some(Owner::Chart(chart)),
        placements: vec![Placement {
            chart,
            pane: PaneId(1),
            axis: AxisId(1),
        }],
    }
}

/// Series `id`'s own layer of `kind` for every symbol and timeframe.
fn own(kind: &str, id: SeriesId) -> LayerTarget {
    LayerTarget {
        plugin: kind.into(),
        scope: TargetScope::Series(id),
        variant: Variant::All,
    }
}

/// Everything the switch may touch: the series and every layer's key and values.
type Snapshot = (Vec<(SeriesId, Series)>, Vec<(Vec<u8>, Vec<u8>)>);

fn snapshot(host: &Host) -> Snapshot {
    let graph = host.graph();
    let series = graph
        .series_in_order()
        .map(|(id, series)| (id, series.clone()))
        .collect();
    let layers = graph
        .layers()
        .map(|(key, layer)| (key.to_vec(), layer.values.clone()))
        .collect();
    (series, layers)
}

fn settings_of(host: &Host, id: SeriesId) -> Settings {
    Settings::decode(&host.graph().series(id).unwrap().settings).unwrap()
}

fn command(kind: &str) -> String {
    format!("{CHART_TYPE_COMMAND}{kind}")
}

#[test]
fn the_kinds_that_read_only_prices_are_chart_types() {
    let (host, chart, id) = charted("chart-types");
    assert_eq!(
        host.chart_types(),
        [AREA, LINE, OHLC],
        "volume reads volume"
    );
    assert_eq!(
        host.price_series(chart).map(|(found, _)| found),
        Some(id),
        "the line draws the chart's prices"
    );
    let commands = host.chart_type_commands();
    let ids: Vec<&str> = commands.iter().map(|command| command.id.as_str()).collect();
    assert_eq!(
        ids,
        [command(AREA), command(LINE), command(OHLC)],
        "one command per chart type"
    );
    assert!(
        commands
            .iter()
            .all(|command| command.flags.toggle && command.flags.undoable),
        "each command is an undoable toggle"
    );
}

#[test]
fn a_rebuild_and_a_switch_record_the_schema_that_resolved_the_settings() {
    let (mut host, chart, id) = charted("chart-type-versions");
    let line = host.graph().series(id).unwrap();
    let (_, version) = host.settings_as_kind(id, line, "test.no-schema").unwrap();
    assert_eq!(version, None, "a kind without a schema gets no version");
    for (kind, version) in [(LINE, 5), (AREA, 9)] {
        let crate::host::SeriesKind::Native { schema, .. } =
            host.series_kinds.get_mut(kind).unwrap()
        else {
            panic!("expected a native series");
        };
        schema.version = version;
    }
    host.set_layer_value(&own(LINE, id), "color", Some("#113355".into()))
        .unwrap();
    assert_eq!(host.graph().series(id).unwrap().settings_version, Some(5));
    assert!(host.set_chart_type(chart, AREA).unwrap());
    assert_eq!(host.graph().series(id).unwrap().settings_version, Some(9));
}

#[test]
fn a_switch_moves_the_settings_both_kinds_have_and_undo_restores_exactly() {
    let (mut host, chart, id) = charted("chart-type-switch");
    let before = snapshot(&host);
    let line = host.graph().series(id).unwrap().clone();

    assert!(host.set_chart_type(chart, AREA).unwrap(), "switched");
    let area = host.graph().series(id).unwrap();
    assert_eq!(area.kind, AREA, "the series is an area now");
    assert_eq!(
        (&area.inputs, area.owner, &area.placements),
        (&line.inputs, line.owner, &line.placements),
        "the series keeps its wiring, owner and placements"
    );
    let settings = settings_of(&host, id);
    assert_eq!(
        settings.get("color"),
        Some(&Setting::from("#aa5500")),
        "the own colour moves"
    );
    assert_eq!(
        settings.get("fill"),
        Some(&Setting::from("{color.area-fill}")),
        "a field the line lacks takes the area's default"
    );
    assert!(
        host.graph().layer(&own(LINE, id).key()).is_none(),
        "the line's own layer goes"
    );
    let after = snapshot(&host);

    let _undone = host.undo().unwrap();
    assert_eq!(
        snapshot(&host),
        before,
        "one undo puts back the line exactly"
    );
    let _redone = host.redo().unwrap();
    assert_eq!(snapshot(&host), after, "redo makes the area again");
    assert!(
        !host.set_chart_type(chart, AREA).unwrap(),
        "the same kind again changes nothing"
    );
}

#[test]
fn the_chart_type_commands_mark_the_command_charts_type() {
    let (mut host, chart, _id) = charted("chart-type-state");
    let state = |host: &Host, kind| host.command_state(None, &command(kind));
    assert_eq!(state(&host, LINE), None, "no command chart, no mark");

    host.set_command_chart(Some(chart));
    assert_eq!(
        (state(&host, LINE), state(&host, AREA)),
        (Some(true), Some(false))
    );

    let ran = host.run_chart_type_command(chart, &command(AREA));
    assert!(matches!(ran, Some(Ok(true))), "{ran:?}");
    assert_eq!(
        (state(&host, LINE), state(&host, AREA)),
        (Some(false), Some(true)),
        "the marks follow the switch"
    );
    let _undone = host.undo().unwrap();
    assert_eq!(
        (state(&host, LINE), state(&host, AREA)),
        (Some(true), Some(false)),
        "and its undo"
    );
    assert_eq!(state(&host, VOLUME), None, "volume has no command");
    assert!(
        host.run_chart_type_command(chart, "chart.other").is_none(),
        "another command is the app's"
    );
    host.set_app_command_state(&command(AREA), Some(true));
    assert_eq!(state(&host, AREA), Some(false), "the host keeps the state");
}

#[test]
fn an_unknown_or_unsuitable_kind_is_refused_with_no_edit() {
    let (mut host, chart, _id) = charted("chart-type-refused");
    let before = snapshot(&host);
    let revision = host.graph().revision();
    assert!(
        matches!(
            host.set_chart_type(chart, "test.missing"),
            Err(ChartTypeError::UnknownKind(_))
        ),
        "a kind that isn't loaded"
    );
    assert!(
        matches!(
            host.set_chart_type(chart, VOLUME),
            Err(ChartTypeError::NotAChartType(_))
        ),
        "volume isn't a chart type"
    );
    assert!(
        matches!(
            host.set_chart_type(chart, OHLC),
            Err(ChartTypeError::Unfit { .. })
        ),
        "four prices don't fit a source of closes"
    );
    assert!(
        matches!(
            host.set_chart_type(ChartId(99), AREA),
            Err(ChartTypeError::NoSuchChart(ChartId(99)))
        ),
        "a chart that doesn't exist"
    );
    assert_eq!(snapshot(&host), before, "nothing changed");
    assert_eq!(host.graph().revision(), revision, "nothing was recorded");
}

#[test]
fn a_chart_with_no_price_series_has_no_type() {
    let (mut host, chart, id) = charted("chart-type-none");
    let _removed = host.graph_mut().remove_series(id);
    host.set_command_chart(Some(chart));
    assert!(matches!(
        host.set_chart_type(chart, AREA),
        Err(ChartTypeError::NoPriceSeries(_))
    ));
    assert_eq!(host.command_state(None, &command(LINE)), None, "no mark");
}

#[test]
fn the_price_series_skips_a_series_that_isnt_a_chart_type_and_other_charts() {
    let (mut host, chart, id) = charted("chart-type-price-series");
    let input = host.graph().series(id).unwrap().inputs.clone();
    let mut volume = placed(VOLUME, input[0], chart);
    volume.settings = Settings::new().with("column", "close").encode().unwrap();
    let volume = host.graph_mut().add_series(volume).unwrap();
    host.graph_mut().move_series(volume, 0).unwrap();
    assert_eq!(
        host.price_series(chart).map(|(found, _)| found),
        Some(id),
        "volume under the line isn't the chart's price series"
    );
    assert!(
        host.price_series(ChartId(99)).is_none(),
        "a chart the line isn't on has none"
    );
}

#[test]
fn errors_say_what_was_refused() {
    let messages = [
        (
            ChartTypeError::NoSuchChart(ChartId(9)),
            "there is no chart 9",
        ),
        (
            ChartTypeError::NoPriceSeries(ChartId(9)),
            "no series draws the prices of chart 9",
        ),
        (
            ChartTypeError::UnknownKind("k".into()),
            "no series of kind `k` is loaded",
        ),
        (
            ChartTypeError::NotAChartType("k".into()),
            "`k` doesn't draw a chart's prices",
        ),
        (
            ChartTypeError::Unfit {
                kind: "k".into(),
                series: SeriesId(3),
            },
            "`k` can't read what series 3 is bound to",
        ),
    ];
    for (error, message) in messages {
        assert_eq!(error.to_string(), message, "{error:?}");
    }
}
