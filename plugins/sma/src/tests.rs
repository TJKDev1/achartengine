use achart_abi::settings_schema::ToSchema;
use std::ops::Range;

use achart_abi::{Response, SettingsCodec, encode_init, encode_update};
use achart_host_wasmtime::testing::{compare, plugin_node, read_settings_schema};
use achart_indicators::Sma;
use achart_sdk::core::{
    Change, Column, ColumnValues, Context, Dataset, Input, Node, Rng, Timestamp, Validity,
};
use achart_sdk::{ComputePlugin, Settings};

use crate::{SETTINGS, sma};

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

fn answer(plugin: &mut ComputePlugin, request: &[u8]) -> Response {
    Response::decode(&plugin.answer(request)).unwrap()
}

fn init(plugin: &mut ComputePlugin, settings: &[u8]) -> Response {
    answer(plugin, &encode_init(settings, None).unwrap())
}

fn update(plugin: &mut ComputePlugin, starting_over: bool, changes: &[Change]) -> Response {
    let mut rng = Rng::new(0);
    let mut context = Context::new(Timestamp(0), &mut rng, starting_over);
    let request = encode_update(&mut context, &[changes], &[]).unwrap();
    answer(plugin, &request)
}

/// The SMA's answer: one change on its output, and the generator it didn't draw from.
fn changes(change: Change) -> Response {
    Response::Changes {
        outputs: vec![vec![change]],
        rng: Rng::new(0),
    }
}

fn error(message: &str) -> Response {
    Response::Error(message.into())
}

#[test]
fn init_answers_with_the_smas_ports() {
    let mut plugin = ComputePlugin::new(sma);
    let Response::Ports { inputs, outputs } = init(&mut plugin, &settings(3, "close")) else {
        panic!("Init gets ports");
    };
    let (input, output) = (&inputs[0], &outputs[0]);
    assert_eq!(
        input.columns[0].name, "close",
        "reads the column it was set up with"
    );
    assert_eq!(output.columns[1].name, "sma", "writes `sma`");
}

#[test]
fn init_refuses_bad_settings() {
    let no_column = Settings::new().with("period", 3_i64).encode().unwrap();
    let no_period = Settings::new().with("column", "close").encode().unwrap();
    let cases = [
        (
            "no column",
            encode_init(&no_column, None).unwrap(),
            "the setting `column` is missing",
        ),
        (
            "no period",
            encode_init(&no_period, None).unwrap(),
            "the setting `period` is missing",
        ),
        (
            "period 0",
            encode_init(&settings(0, "close"), None).unwrap(),
            "the period must be from 1 to u32::MAX",
        ),
        (
            "period below 0",
            encode_init(&settings(-1, "close"), None).unwrap(),
            "the period must be from 1 to u32::MAX",
        ),
        (
            "period past u32::MAX",
            encode_init(&settings(1 << 32, "close"), None).unwrap(),
            "the period must be from 1 to u32::MAX",
        ),
    ];
    for (case, request, message) in cases {
        let mut plugin = ComputePlugin::new(sma);
        assert_eq!(answer(&mut plugin, &request), error(message), "{case}");
    }
}

#[test]
fn updates_apply_the_changes_and_send_only_new_averages() {
    let mut plugin = ComputePlugin::new(sma);
    init(&mut plugin, &settings(2, "close"));
    let reset = [Change::Reset(bars(1, &[1.0, 3.0]))];
    assert_eq!(
        update(&mut plugin, true, &reset),
        changes(Change::Reset(line(&[(2, 2.0)]))),
        "the first update resets the output"
    );
    let append = [Change::Append(bars(3, &[7.0]))];
    assert_eq!(
        update(&mut plugin, false, &append),
        changes(Change::Append(line(&[(3, 5.0)]))),
        "an appended bar appends one average, from the plugin's copy of the input"
    );
}

/// The SMA's output: `time` and `sma`.
fn line(pairs: &[(i64, f64)]) -> Dataset {
    Dataset::new(
        vec![
            Column::new(
                "time",
                ColumnValues::Timestamp(pairs.iter().map(|&(t, _)| Timestamp(t)).collect()),
            ),
            Column::new(
                "sma",
                ColumnValues::F64(pairs.iter().map(|&(_, sma)| sma).collect()),
            ),
        ],
        Some("time"),
    )
    .unwrap()
}

/// Bars at `times` with closes that don't add up exactly in binary, so a difference in the
/// order of additions would show in the last bits.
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
    let native = Sma::new("close", PERIOD).unwrap();
    let outputs = compare(Box::new(native), plugin, &steps).unwrap();
    let [Some(averages)] = &outputs[..] else {
        panic!("the SMA reset its output: {outputs:?}");
    };
    assert_eq!(
        averages.row_count(),
        11,
        "the last reset and append leave 5..20, minus 4 warm-up bars"
    );
}

#[test]
fn the_default_settings_build_the_sma() {
    let defaults = SETTINGS.to_schema().defaults();
    let mut plugin = ComputePlugin::new(sma);
    let Response::Ports { inputs, .. } = init(&mut plugin, &defaults.encode().unwrap()) else {
        panic!("the defaults build an SMA");
    };
    assert_eq!(inputs[0].columns[0].name, "close", "the default column");
}

#[test]
fn the_host_reads_the_schema_and_refuses_settings_outside_it() {
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    assert_eq!(read_settings_schema(&wasm), Ok(Some(SETTINGS.to_schema())));
    let Err(refusal) = plugin_node(&wasm, &settings(0, "close"), 10_000_000) else {
        panic!("a period of 0 was accepted");
    };
    assert_eq!(
        refusal.message,
        "the setting `period` must be from 1 to 4294967295"
    );
}

/// Bars at `times` with `closes`, missing where a close is `None`.
fn bars_with_gaps(times: &[i64], closes: &[Option<f64>]) -> Dataset {
    let validity = Validity::from_bools(closes.iter().map(Option::is_some));
    Dataset::new(
        vec![
            Column::new(
                "time",
                ColumnValues::Timestamp(times.iter().copied().map(Timestamp).collect()),
            ),
            Column::with_validity(
                "close",
                ColumnValues::F64(closes.iter().map(|close| close.unwrap_or(0.0)).collect()),
                validity,
            ),
        ],
        Some("time"),
    )
    .unwrap()
}

#[test]
fn the_wasm_build_sends_the_same_changes_as_the_native_one() {
    let steps = [
        vec![Change::Reset(uneven_bars(0..10))],
        // Another bar at the last time.
        vec![Change::Append(bars(9, &[101.0]))],
        // A finished bar and the next.
        vec![
            Change::UpdateLast(bars(9, &[102.0])),
            Change::Append(bars(10, &[103.0, 104.0])),
        ],
        // A removed last bar and a new one.
        vec![
            Change::Revise {
                rows: 12..13,
                with: bars(11, &[]),
            },
            Change::Append(bars(12, &[105.0])),
        ],
        // A bar put in before the last.
        vec![Change::Revise {
            rows: 12..12,
            with: bars(11, &[106.0]),
        }],
        // A last bar moved later.
        vec![Change::UpdateLast(bars(14, &[107.0]))],
        // A missing close and a NaN.
        vec![Change::Append(bars_with_gaps(
            &[15, 16],
            &[None, Some(f64::NAN)],
        ))],
        vec![Change::Append(uneven_bars(17..25))],
    ];
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let mut plugin = plugin_node(&wasm, &settings(3, "close"), 10_000_000).unwrap();
    let mut native: Box<dyn Node> = Box::new(Sma::new("close", 3).unwrap());
    let mut input = bars(0, &[]);
    for (step, changes) in steps.iter().enumerate() {
        for change in changes {
            change.apply(&mut input).unwrap();
        }
        let sent = [&mut native, &mut plugin].map(|node| {
            let mut rng = Rng::new(0);
            let mut context = Context::new(Timestamp(0), &mut rng, step == 0);
            let inputs = [Input {
                dataset: &input,
                changes,
            }];
            node.update(&mut context, &inputs).unwrap()
        });
        let [native_sent, plugin_sent] = &sent;
        // `Change` compares floats with `==`, so compare the debug text to let NaN match.
        assert_eq!(
            format!("{plugin_sent:?}"),
            format!("{native_sent:?}"),
            "step {step}"
        );
        if step == 2 {
            assert!(
                matches!(native_sent[0].last(), Some(Change::Append(_))),
                "the next bar is appended: {native_sent:?}"
            );
        }
    }
}
