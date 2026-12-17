use achart_host_wasmtime::WasmtimePlugin;
use achart_host_wasmtime::testing::{
    self, HOUR, NoHostCalls, PluginSeries, exact_text, plugin_node, plugin_series,
    read_settings_schema, sessions_on,
};
use achart_sdk::core::{Change, Column, ColumnValues, Dataset, Timestamp};
use achart_sdk::series::{Line, Series};
use achart_sdk::settings_schema::ToSchema;
use achart_sdk::view::{Frame, LinearScale, LogScale, Span, YScale};
use achart_sdk::{Settings, SettingsCodec};

/// Fuel for each call, far more than a draw of these bars takes.
const FUEL: u64 = 1_000_000_000;

/// How many bars [`bars`] has.
const ROWS: usize = 15 * 13;

type TestSeries = PluginSeries<WasmtimePlugin<NoHostCalls>>;

/// Bars every half hour of the sessions of days 0 to 14, rising and falling. Bar 40 has no
/// close, which breaks a line through the closes, and bar 60's low is 0, which breaks a line
/// through the lows on a log scale.
fn bars(rows: std::ops::Range<usize>) -> Dataset {
    let all: Vec<(i64, u32)> = sessions_on(0..15)
        .into_iter()
        .flat_map(|session| (0..13).map(move |n| session.open.0 + n * HOUR / 2))
        .zip(0..)
        .collect();
    let picked = all.get(rows).unwrap();
    let times = picked.iter().map(|&(time, _)| Timestamp(time)).collect();
    let wave = |row: u32, shift: u32| 94.0 + f64::from((row * 7 + shift) % 13);
    let (mut open, mut high, mut low, mut close) = (vec![], vec![], vec![], vec![]);
    for &(_, row) in picked {
        let (first, last) = (wave(row, 0), wave(row, 5));
        open.push(first);
        close.push(if row == 40 { f64::NAN } else { last });
        high.push(first.max(last) + 1.0 + f64::from(row % 3));
        low.push(if row == 60 {
            0.0
        } else {
            first.min(last) - 1.0 - f64::from(row % 2)
        });
    }
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("open", ColumnValues::F64(open)),
            Column::new("high", ColumnValues::F64(high)),
            Column::new("low", ColumnValues::F64(low)),
            Column::new("close", ColumnValues::F64(close)),
        ],
        Some("time"),
    )
    .unwrap()
}

/// `row`, one bar, with its close set to `close`.
fn with_close(row: &Dataset, close: f64) -> Dataset {
    let columns = row
        .columns()
        .iter()
        .cloned()
        .map(|mut column| {
            if column.name == "close" {
                column.values = ColumnValues::F64(vec![close]);
            }
            column
        })
        .collect();
    Dataset::new(columns, Some("time")).unwrap()
}

/// [`testing::frames`] with linear and log y, 800 pixels wide and 16 wide. At 16 pixels a pixel
/// column holds about eight bars, of which the line keeps four at most, grouped by time or by
/// session time.
fn frames() -> Vec<Frame> {
    let linear = LinearScale::new(Span::new(90.0, 110.0), Span::new(400.0, 0.0)).unwrap();
    let log = LogScale::new(Span::new(50.0, 200.0), Span::new(400.0, 10.0)).unwrap();
    testing::frames(&[800.0, 16.0], &[YScale::Linear(linear), YScale::Log(log)]).unwrap()
}

/// The line's settings: its defaults, through the closes, and a line through the lows.
fn settings() -> [Settings; 2] {
    let defaults = Line.settings().defaults();
    [defaults.clone(), defaults.with("column", "low")]
}

fn plugin() -> TestSeries {
    let wasm = achart_host_wasmtime::build_plugin!("achart-plugin-line").unwrap();
    plugin_series(&wasm, FUEL).unwrap()
}

/// Checks that the plugin draws `rows` as the native line does with `settings`, on every frame.
fn draws_as_the_native_line(plugin: &mut TestSeries, settings: &Settings, rows: &Dataset) {
    let bytes = settings.encode().unwrap();
    let mut segments = Vec::new();
    for (index, frame) in frames().iter().enumerate() {
        let native = Line.draw(settings, &[rows], frame).unwrap();
        assert!(!native.shapes.is_empty(), "frame {index} shows a line");
        segments.push(native.shapes.len());
        let drawn = plugin.draw(&bytes, frame).unwrap();
        assert_eq!(
            exact_text(&drawn),
            exact_text(&native),
            "{settings:?} on frame {index}"
        );
    }
    // Each narrow frame leaves rows out: it draws fewer segments than the wide one beside it.
    let (wide, narrow) = segments.split_at(4);
    for (wide, narrow) in wide.iter().zip(narrow) {
        assert!(
            narrow < wide,
            "{narrow} segments at 16 pixels, {wide} at 800"
        );
    }
}

#[test]
fn the_plugin_is_a_series_named_by_its_id() {
    assert_eq!(plugin().kind(), "chart.line");
}

#[test]
fn the_plugin_isnt_a_node() {
    let wasm = achart_host_wasmtime::build_plugin!("achart-plugin-line").unwrap();
    let settings = Line.settings().defaults().encode().unwrap();
    let error = plugin_node(&wasm, &settings, FUEL).unwrap_err();
    assert_eq!(
        error.message,
        "`chart.line` is a series plugin; run it with `plugin_series`"
    );
}

#[test]
fn the_plugin_declares_the_native_line_settings() {
    let wasm = achart_host_wasmtime::build_plugin!("achart-plugin-line").unwrap();
    assert_eq!(
        read_settings_schema(&wasm),
        Ok(Some(Line::SETTINGS.to_schema()))
    );
}

#[test]
fn bind_and_draw_give_what_the_native_line_gives() {
    let mut plugin = plugin();
    let rows = bars(0..ROWS);
    for settings in settings() {
        let binding = plugin
            .bind(&settings.encode().unwrap(), &[rows.schema()])
            .unwrap();
        assert_eq!(binding.outputs_fit, Ok(()), "{settings:?}");
        assert_eq!(
            plugin.bound(),
            Line.bind(&settings).ok().as_ref(),
            "{settings:?}"
        );
        if binding.new_inputs {
            plugin.feed(&[vec![Change::Reset(rows.clone())]]).unwrap();
        }
        draws_as_the_native_line(&mut plugin, &settings, &rows);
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
    draws_as_the_native_line(&mut plugin, &settings, &bars(0..100));

    // New bars, the last one still forming, then a late correction of bar 50's close.
    let changes = vec![
        Change::Append(bars(100..ROWS)),
        Change::UpdateLast(with_close(&bars(ROWS - 1..ROWS), 99.5)),
        Change::Revise {
            rows: 50..51,
            with: with_close(&bars(50..51), 108.0),
        },
    ];
    plugin.feed(std::slice::from_ref(&changes)).unwrap();
    let mut rows = bars(0..100);
    for change in &changes {
        change.apply(&mut rows).unwrap();
    }
    draws_as_the_native_line(&mut plugin, &settings, &rows);
}

#[test]
fn a_reset_over_one_mib_chunks_and_draws_as_the_native_line() {
    // 140,000 rows × (8 bytes time + 8 bytes close) ≈ 2.24 MiB -> crosses in 3 chunked Feeds.
    let count: usize = 140_000;
    let times: Vec<Timestamp> = (0..count)
        .map(|row| Timestamp(i64::try_from(row).unwrap() * 60_000_000_000))
        .collect();
    let closes: Vec<f64> = (0..count)
        .map(|row| 100.0 + f64::from(u32::try_from((row * 7) % 19).unwrap()))
        .collect();
    let rows = Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("close", ColumnValues::F64(closes)),
        ],
        Some("time"),
    )
    .unwrap();
    let [settings, ..] = settings();
    let encoded_settings = settings.encode().unwrap();

    let mut plugin = plugin();
    let binding = plugin.bind(&encoded_settings, &[rows.schema()]).unwrap();
    assert_eq!(binding.outputs_fit, Ok(()));
    plugin.feed(&[vec![Change::Reset(rows.clone())]]).unwrap();

    let end_time = Timestamp(i64::try_from(count - 1).unwrap() * 60_000_000_000);
    let frame = Frame {
        x: achart_sdk::view::XScale::Time(
            achart_sdk::view::TimeScale::new(Timestamp(0), end_time, Span::new(0.0, 800.0))
                .unwrap(),
        ),
        y: YScale::Linear(LinearScale::new(Span::new(90.0, 125.0), Span::new(400.0, 0.0)).unwrap()),
    };
    let native = Line.draw(&settings, &[&rows], &frame).unwrap();
    let drawn = plugin.draw(&encoded_settings, &frame).unwrap();
    assert!(!native.shapes.is_empty(), "line drew");
    assert_eq!(
        exact_text(&drawn),
        exact_text(&native),
        "chunked reset draws identically to native line"
    );
}
