use achart_host_wasmtime::WasmtimePlugin;
use achart_host_wasmtime::testing::{
    self, HOUR, NoHostCalls, PluginSeries, SeriesCallError, exact_text, plugin_node, plugin_series,
    sessions_on,
};
use achart_sdk::core::{Change, Column, ColumnValues, Dataset, Timestamp};
use achart_sdk::series::{Histogram, Series};
use achart_sdk::view::{Frame, LinearScale, LogScale, Span, YScale};
use achart_sdk::{Settings, SettingsCodec};

/// Fuel for each call, far more than a draw of these bars takes.
const FUEL: u64 = 1_000_000_000;

type TestSeries = PluginSeries<WasmtimePlugin<NoHostCalls>>;

/// Bars every half hour of the sessions of days 0 to 14, with open, high, low, close and
/// volume. One bar has no volume, which a histogram skips.
fn bars(rows: std::ops::Range<usize>) -> Dataset {
    let all: Vec<(i64, u32)> = sessions_on(0..15)
        .into_iter()
        .flat_map(|session| (0..13).map(move |n| session.open.0 + n * HOUR / 2))
        .zip(0..)
        .collect();
    let picked = all.get(rows).unwrap();
    let times = picked.iter().map(|&(time, _)| Timestamp(time)).collect();
    let wave = |shift: f64| -> Vec<f64> {
        picked
            .iter()
            .map(|&(_, row)| 100.0 + ((f64::from(row) * 7.0 + shift) % 13.0) - 6.0)
            .collect()
    };
    let volume = picked
        .iter()
        .map(|&(_, row)| {
            if row == 40 {
                f64::NAN
            } else {
                1.0 + (f64::from(row) * 37.0) % 91.0
            }
        })
        .collect();
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("open", ColumnValues::F64(wave(0.0))),
            Column::new("high", ColumnValues::F64(wave(9.0))),
            Column::new("low", ColumnValues::F64(wave(-9.0))),
            Column::new("close", ColumnValues::F64(wave(3.0))),
            Column::new("volume", ColumnValues::F64(volume)),
        ],
        Some("time"),
    )
    .unwrap()
}

/// `row`, one bar, with its volume set to `volume`.
fn with_volume(row: &Dataset, volume: f64) -> Dataset {
    let columns = row
        .columns()
        .iter()
        .cloned()
        .map(|mut column| {
            if column.name == "volume" {
                column.values = ColumnValues::F64(vec![volume]);
            }
            column
        })
        .collect();
    Dataset::new(columns, Some("time")).unwrap()
}

/// How many bars [`bars`] has.
const ROWS: usize = 15 * 13;

/// [`testing::frames`] with linear and log y, 800 pixels wide and 40 wide. At 40 pixels a pixel
/// column holds several bars, so the series keeps the tallest of each, grouped by time or by
/// session time.
fn frames() -> Vec<Frame> {
    let linear = LinearScale::new(Span::new(0.0, 100.0), Span::new(400.0, 0.0)).unwrap();
    let log = LogScale::new(Span::new(0.5, 200.0), Span::new(400.0, 10.0)).unwrap();
    testing::frames(&[800.0, 40.0], &[YScale::Linear(linear), YScale::Log(log)]).unwrap()
}

/// The histogram's settings: its defaults, bars coloured by sign above a base, and by bar.
fn settings() -> [Settings; 3] {
    let defaults = Histogram.settings().defaults();
    [
        defaults.clone(),
        defaults
            .clone()
            .with("colors", "by-sign")
            .with("base", 40.0)
            .with("bar_fraction", 1.0),
        defaults.with("colors", "by-bar"),
    ]
}

fn plugin() -> TestSeries {
    let wasm = achart_host_wasmtime::build_plugin!("achart-test-plugin-histogram").unwrap();
    plugin_series(&wasm, FUEL).unwrap()
}

/// Checks that the plugin draws `rows` as the native histogram does with `settings`, on every
/// frame.
fn draws_as_the_native_histogram(plugin: &mut TestSeries, settings: &Settings, rows: &Dataset) {
    let bytes = settings.encode().unwrap();
    for (index, frame) in frames().iter().enumerate() {
        let native = Histogram.draw(settings, &[rows], frame).unwrap();
        // On a log scale a base of 0 has no pixel, so only a base above 0 draws bars there.
        if matches!(frame.y, YScale::Linear(_)) {
            assert!(!native.shapes.is_empty(), "frame {index} shows bars");
        }
        // The narrow frames merge bars: fewer shapes than the rows they show.
        if index >= 4 && matches!(frame.y, YScale::Linear(_)) {
            assert!(native.shapes.len() < 100, "frame {index} merges bars");
        }
        let drawn = plugin.draw(&bytes, frame).unwrap();
        assert_eq!(
            exact_text(&drawn),
            exact_text(&native),
            "{settings:?} on frame {index}"
        );
    }
}

#[test]
fn the_plugin_is_a_series_named_by_its_id() {
    assert_eq!(plugin().kind(), "test.histogram");
}

#[test]
fn the_plugin_isnt_a_node() {
    let wasm = achart_host_wasmtime::build_plugin!("achart-test-plugin-histogram").unwrap();
    let settings = Histogram.settings().defaults().encode().unwrap();
    let error = plugin_node(&wasm, &settings, FUEL).unwrap_err();
    assert_eq!(
        error.message,
        "`test.histogram` is a series plugin; run it with `plugin_series`"
    );
}

#[test]
fn bind_and_draw_give_what_the_native_histogram_gives() {
    let mut plugin = plugin();
    let rows = bars(0..ROWS);
    for settings in settings() {
        let binding = plugin
            .bind(&settings.encode().unwrap(), &[rows.schema()])
            .unwrap();
        assert_eq!(binding.outputs_fit, Ok(()), "{settings:?}");
        assert_eq!(
            plugin.bound(),
            Histogram.bind(&settings).ok().as_ref(),
            "{settings:?}"
        );
        if binding.new_inputs {
            plugin.feed(&[vec![Change::Reset(rows.clone())]]).unwrap();
        }
        draws_as_the_native_histogram(&mut plugin, &settings, &rows);
    }
}

#[test]
fn the_plugin_draws_the_rows_each_feed_leaves() {
    let mut plugin = plugin();
    let [settings, ..] = settings();
    let start = bars(0..100);
    let binding = plugin
        .bind(&settings.encode().unwrap(), &[start.schema()])
        .unwrap();
    assert!(binding.new_inputs, "the first bind");
    plugin.feed(&[vec![Change::Reset(start)]]).unwrap();
    draws_as_the_native_histogram(&mut plugin, &settings, &bars(0..100));

    // New bars, the last one still forming, then a late correction of bar 50's volume.
    let changes = vec![
        Change::Append(bars(100..ROWS)),
        Change::UpdateLast(with_volume(&bars(ROWS - 1..ROWS), 500.0)),
        Change::Revise {
            rows: 50..51,
            with: with_volume(&bars(50..51), 7.0),
        },
    ];
    plugin.feed(std::slice::from_ref(&changes)).unwrap();
    let mut rows = bars(0..100);
    for change in &changes {
        change.apply(&mut rows).unwrap();
    }
    draws_as_the_native_histogram(&mut plugin, &settings, &rows);
}

#[test]
fn the_host_refuses_every_host_call_a_series_makes() {
    let mut plugin = plugin();
    let settings = Histogram.settings().defaults().with("call_host", true);
    assert_eq!(
        plugin.bind(&settings.encode().unwrap(), &[bars(0..1).schema()]),
        Err(SeriesCallError::Plugin(
            "the dataset has no f64 column `the host refused: a series makes no host calls`".into()
        ))
    );
}
