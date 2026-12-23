use achart_abi::SettingsCodec as _;
use achart_chart::testing::{AXIS, PANE, rows};
use achart_chart::{ChartView, Problem};
use achart_core::{ChartId, ChartState, Placement, Series, SeriesId, Timestamp, WindowId};
use achart_draw::Command;
use achart_draw::text::Run;
use achart_draw::theme::{FontToken, WeightToken};
use achart_series::Histogram;
use achart_view::{Chart, ChartRange, PaneLayout};

use crate::DesktopError;
use crate::host::Host;
use crate::host::tests::{host, wasm};
use crate::tests::empty_folder;

/// The kind the native histogram runs as in these tests.
const NATIVE: &str = "native.histogram";
/// The test plugin's kind: the same histogram, built as a series plugin.
const PLUGIN: &str = "test.histogram";

/// A host with the histogram as a native series and as a plugin, and a chart in its graph
/// with a source of ten rows.
fn histograms(test: &str) -> (Host, ChartId, achart_core::OutputPort) {
    let mut host = host(&empty_folder(test));
    host.add_native_series(NATIVE, || Box::new(Histogram))
        .unwrap();
    let kind = host
        .load_series_plugin(&wasm("achart-test-plugin-histogram"))
        .unwrap();
    assert_eq!(kind, PLUGIN, "the plugin's id is its kind");
    let graph = host.graph_mut();
    let source = rows(graph, (0..10).map(|row| row * 10).collect()).unwrap();
    graph.step(Timestamp(0)).unwrap();
    assert!(graph.add_window(WindowId(1)));
    let chart = graph
        .add_chart(ChartState {
            symbol: String::new(),
            timeframe: String::new(),
            window: WindowId(1),
        })
        .unwrap();
    (host, chart, source.output(0))
}

/// A histogram of `kind` of the `close` column of `port`, placed on `chart`.
fn histogram(kind: &str, port: achart_core::OutputPort, chart: ChartId) -> Series {
    let settings = Histogram::SETTINGS
        .defaults()
        .with("column", "close")
        .encode()
        .unwrap();
    Series {
        settings_version: None,
        kind: kind.into(),
        settings,
        inputs: vec![port],
        owner: None,
        placements: vec![Placement {
            chart,
            pane: PANE,
            axis: AXIS,
        }],
    }
}

/// The draw list of `view` of the graph's chart `chart` in a window of 400 by 300 pixels, with
/// the host's series ready.
fn draw(host: &mut Host, view: &mut ChartView, chart: ChartId) -> Vec<Command> {
    host.before_frame(&[chart]);
    let shown = Chart {
        range: ChartRange::All,
        panes: PaneLayout::default(),
        link: None,
    };
    let (graph, series) = host.draw_parts();
    view.draw(
        graph,
        series,
        (chart, &shown),
        achart_chart::Size::new(400, 300),
    )
    .unwrap()
}

/// The commands inside each clip, one list a series.
fn clipped(commands: &[Command]) -> Vec<&Vec<Command>> {
    commands
        .iter()
        .filter_map(|command| {
            if let Command::Clip { commands, .. } = command {
                Some(commands)
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn a_plugin_series_draws_as_its_native_build_does() {
    let (mut host, chart, port) = histograms("plugin-series-draws");
    let graph = host.graph_mut();
    let native = graph.add_series(histogram(NATIVE, port, chart)).unwrap();
    let plugin = graph.add_series(histogram(PLUGIN, port, chart)).unwrap();
    let mut view = ChartView::new();
    let commands = draw(&mut host, &mut view, chart);
    assert!(host.series_mut().take_problems().is_empty());
    let [native_list, plugin_list] = clipped(&commands)[..] else {
        panic!("two series: {commands:?}");
    };
    assert!(!native_list.is_empty(), "the native histogram drew");
    assert_eq!(
        plugin_list, native_list,
        "the plugin draws the same, to the bit"
    );
    assert!(host.series().bound(plugin).is_some(), "bound");
    assert_eq!(
        host.series().bound(plugin),
        host.series().bound(native),
        "and binds the same"
    );
    let left = host.graph_mut().take_series_changes(plugin).unwrap();
    assert!(
        left.iter().all(Vec::is_empty),
        "the plugin was fed: {left:?}"
    );
}

#[test]
fn a_settings_drag_ends_in_one_edit() {
    let (mut host, chart, port) = histograms("series-drag");
    let id = host
        .graph_mut()
        .add_series(histogram(PLUGIN, port, chart))
        .unwrap();
    let mut view = ChartView::new();
    draw(&mut host, &mut view, chart);
    let wider = Histogram::SETTINGS
        .defaults()
        .with("column", "close")
        .with("bar_fraction", 1.0)
        .encode()
        .unwrap();
    host.series_mut().drag(id, wider.clone());
    let dragged = draw(&mut host, &mut view, chart);
    assert_ne!(
        host.graph().series(id).unwrap().settings,
        wider,
        "the graph waits for the release"
    );
    assert!(host.release_series_drag(id).unwrap(), "released");
    assert_eq!(host.graph().series(id).unwrap().settings, wider);
    assert_eq!(
        draw(&mut host, &mut view, chart),
        dragged,
        "drawn as dragged"
    );
    assert!(
        !host.release_series_drag(id).unwrap(),
        "nothing left to release"
    );
    assert!(
        !host.release_series_drag(SeriesId(99)).unwrap(),
        "no such series"
    );
}

#[test]
fn series_kinds_are_loaded_once_and_need_the_series_role() {
    let (mut host, _, _) = histograms("series-kinds");
    let error = host
        .load_series_plugin(&wasm("achart-test-plugin-histogram"))
        .unwrap_err();
    assert!(
        matches!(&error, DesktopError::AlreadyLoaded(id) if id == PLUGIN),
        "{error}"
    );
    let error = host
        .add_native_series(PLUGIN, || Box::new(Histogram))
        .unwrap_err();
    assert!(
        matches!(&error, DesktopError::AlreadyLoaded(id) if id == PLUGIN),
        "{error}"
    );
    let error = host
        .load_series_plugin(&wasm("achart-test-plugin-counter"))
        .unwrap_err();
    assert!(matches!(error, DesktopError::NotASeries(_)), "{error}");
}

#[test]
fn a_series_of_a_kind_the_host_doesnt_have_is_reported() {
    let (mut host, chart, port) = histograms("series-unknown");
    host.graph_mut()
        .add_series(histogram("chart.candles", port, chart))
        .unwrap();
    let mut view = ChartView::new();
    let commands = draw(&mut host, &mut view, chart);
    assert!(clipped(&commands).is_empty(), "nothing drawn");
    let problems = host.series_mut().take_problems();
    assert_eq!(
        problems
            .iter()
            .map(|problem| &problem.kind)
            .collect::<Vec<_>>(),
        [&Problem::UnknownKind("chart.candles".into())]
    );
}

#[test]
fn a_plugin_series_draws_once_its_outputs_fit() {
    let (mut host, chart, port) = histograms("plugin-series-fits-later");
    // Bound first to an output the source doesn't have, so the plugin's Bind sees no schema.
    let mut nowhere = histogram(PLUGIN, port, chart);
    nowhere.inputs = vec![port.node.output(1)];
    let id = host.graph_mut().add_series(nowhere.clone()).unwrap();
    let mut view = ChartView::new();
    assert!(
        clipped(&draw(&mut host, &mut view, chart)).is_empty(),
        "no rows to draw"
    );
    // The same settings on the source's output: no new Bind, only a check.
    nowhere.inputs = vec![port];
    host.graph_mut().set_series(id, nowhere).unwrap();
    let commands = draw(&mut host, &mut view, chart);
    assert_eq!(host.series_mut().take_problems(), [], "it fits");
    assert_eq!(
        clipped(&commands).len(),
        1,
        "and the plugin draws: {commands:?}"
    );
}

#[test]
fn measured_draw_parts_uses_measurer_and_falls_back_to_estimate() {
    let mut host = host(&empty_folder("measured-draw-parts-fallback"));
    let run = Run {
        content: "10",
        size: 10.0,
        font: FontToken::Ui.into(),
        weight: WeightToken::Text.into(),
    };
    let loaded = {
        let (_, _, measure) = host.measured_draw_parts();
        measure.measure(&run).advance
    };
    assert!(loaded > 0.0, "loaded measurer reports positive advance");

    host.measurer = None;
    let estimated = {
        let (_, _, measure) = host.measured_draw_parts();
        measure.measure(&run).advance
    };
    // Estimate is 0.6 * run.size per char: 2 chars * 6.0 = 12.0.
    assert!(
        (estimated - 12.0).abs() < 1e-3,
        "missing measurer falls back to Estimate: {estimated}"
    );
}

mod reload;
mod settings;
