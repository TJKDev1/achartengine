use achart_abi::settings_schema::ToSchema;
use std::ops::Range;

use achart_abi::{Response, SettingsCodec, encode_init, encode_update};
use achart_host_wasmtime::testing::{compare, plugin_node, read_settings_schema};
use achart_indicators::Ema;
use achart_sdk::core::{Change, Column, ColumnValues, Context, Dataset, Node, Rng, Timestamp};
use achart_sdk::{ComputePlugin, Settings};

use crate::{SETTINGS, ema};

fn settings(period: i64, column: &str) -> Vec<u8> {
    Settings::new()
        .with("period", period)
        .with("column", column)
        .encode()
        .unwrap()
}

fn bars(first_time: i64, closes: &[f64]) -> Dataset {
    let times = (first_time..).take(closes.len()).map(Timestamp).collect();
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("close", ColumnValues::F64(closes.to_vec())),
        ],
        Some("time"),
    )
    .unwrap()
}

/// The EMA's output: `time` and `ema`.
fn line(first_time: i64, values: &[f64]) -> Dataset {
    let times = (first_time..).take(values.len()).map(Timestamp).collect();
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("ema", ColumnValues::F64(values.to_vec())),
        ],
        Some("time"),
    )
    .unwrap()
}

fn answer(plugin: &mut ComputePlugin, request: &[u8]) -> Response {
    Response::decode(&plugin.answer(request)).unwrap()
}

fn update(plugin: &mut ComputePlugin, starting_over: bool, changes: &[Change]) -> Response {
    let mut rng = Rng::new(0);
    let mut context = Context::new(Timestamp(0), &mut rng, starting_over);
    let request = encode_update(&mut context, &[changes], &[]).unwrap();
    answer(plugin, &request)
}

/// The EMA's answer: one change on its output, and the generator it didn't draw from.
fn changes(change: Change) -> Response {
    Response::Changes {
        outputs: vec![vec![change]],
        rng: Rng::new(0),
    }
}

#[test]
fn init_answers_with_the_emas_ports() {
    let mut plugin = ComputePlugin::new(ema);
    let request = encode_init(&settings(3, "high"), None).unwrap();
    let Response::Ports { inputs, outputs } = answer(&mut plugin, &request) else {
        panic!("Init gets ports");
    };
    let (input, output) = (&inputs[0], &outputs[0]);
    assert_eq!(
        input.columns[0].name, "high",
        "reads the column it was set up with"
    );
    assert_eq!(output.columns[1].name, "ema", "writes `ema`");
}

#[test]
fn init_refuses_bad_settings() {
    let no_column = Settings::new().with("period", 3_i64).encode().unwrap();
    let cases = [
        ("no column", no_column, "the setting `column` is missing"),
        (
            "period 0",
            settings(0, "close"),
            "the period must be from 1 to u32::MAX",
        ),
        (
            "period past u32::MAX",
            settings(1 << 32, "close"),
            "the period must be from 1 to u32::MAX",
        ),
    ];
    for (case, settings, message) in cases {
        let mut plugin = ComputePlugin::new(ema);
        let request = encode_init(&settings, None).unwrap();
        assert_eq!(
            answer(&mut plugin, &request),
            Response::Error(message.into()),
            "{case}"
        );
    }
}

#[test]
fn a_new_bar_costs_one_value() {
    let mut plugin = ComputePlugin::new(ema);
    // Period 3 gives alpha = 0.5, which keeps the values exact.
    answer(
        &mut plugin,
        &encode_init(&settings(3, "close"), None).unwrap(),
    );
    let reset = [Change::Reset(bars(1, &[2.0, 4.0]))];
    assert_eq!(
        update(&mut plugin, true, &reset),
        changes(Change::Reset(line(1, &[2.0, 3.0]))),
        "the first update resets the output"
    );
    let append = [Change::Append(bars(3, &[7.0]))];
    assert_eq!(
        update(&mut plugin, false, &append),
        changes(Change::Append(line(3, &[5.0]))),
        "an appended bar appends one value, from the EMA's state in the plugin"
    );
}

/// Bars at `times` with closes that don't add up exactly in binary, so a difference in the
/// order of operations would show in the last bits.
fn uneven_bars(times: Range<i64>) -> Dataset {
    let closes: Vec<f64> = times
        .clone()
        .map(|t| 100.0 + f64::from(i32::try_from(t).unwrap()) / 7.0)
        .collect();
    bars(times.start, &closes)
}

#[test]
fn the_wasm_build_matches_the_native_one_to_the_bit() {
    const PERIOD: u32 = 5;
    // Every kind of change: a reset, appends, a forming bar, a late correction and a new reset.
    let steps = [
        Change::Reset(uneven_bars(0..30)),
        Change::Append(uneven_bars(30..41)),
        Change::UpdateLast(bars(40, &[123.456])),
        Change::Revise {
            rows: 10..12,
            with: uneven_bars(10..13),
        },
        Change::Reset(uneven_bars(5..12)),
        Change::Append(uneven_bars(12..20)),
    ]
    .map(|change| vec![vec![change]]);
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let plugin = plugin_node(&wasm, &settings(PERIOD.into(), "close"), 10_000_000).unwrap();
    let native = Ema::new("close", PERIOD).unwrap();
    let outputs = compare(Box::new(native), plugin, &steps).unwrap();
    let [Some(values)] = &outputs[..] else {
        panic!("the EMA reset its output: {outputs:?}");
    };
    assert_eq!(
        values.row_count(),
        15,
        "the last reset and append leave a value for each bar in 5..20"
    );
}

#[test]
fn the_default_settings_build_the_ema() {
    let defaults = SETTINGS.to_schema().defaults();
    let ema = ema(&defaults).unwrap();
    assert_eq!(
        ema.inputs()[0].columns[0].name,
        "close",
        "the default column"
    );
}

#[test]
fn the_host_reads_the_schema_and_refuses_settings_outside_it() {
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    assert_eq!(read_settings_schema(&wasm), Ok(Some(SETTINGS.to_schema())));
    let Err(refusal) = plugin_node(&wasm, &settings(3, ""), 10_000_000) else {
        panic!("an empty column was accepted");
    };
    assert_eq!(refusal.message, "the setting `column` must name a column");
}
