use std::ops::Range;

use achart_abi::SettingsCodec;
use achart_abi::settings_schema::ToSchema;
use achart_host::{Migration, migrate};
use achart_host_wasmtime::testing::{compare, plugin_node, read_settings_schema};
use achart_indicators::Sma;
use achart_sdk::Settings;
use achart_sdk::core::{
    Change, Column, ColumnValues, Context, Dataset, Input, Node, Rng, Timestamp, Validity,
};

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

/// Bars at `times` with closes that don't add up exactly in binary, so a difference in the
/// order of additions would show in the last bits.
fn uneven_bars(times: Range<i64>) -> Dataset {
    let closes: Vec<f64> = times
        .clone()
        .map(|t| 100.0 + f64::from(i32::try_from(t).unwrap()) / 7.0)
        .collect();
    bars(times.start, &closes)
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
    let wasm = achart_host_wasmtime::build_plugin!("achart-plugin-sma").unwrap();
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
fn the_host_reads_the_schema_and_refuses_settings_outside_it() {
    let wasm = achart_host_wasmtime::build_plugin!("achart-plugin-sma").unwrap();
    assert_eq!(
        read_settings_schema(&wasm),
        Ok(Some(Sma::SETTINGS.to_schema()))
    );
    let Err(refusal) = plugin_node(&wasm, &settings(0, "close"), 10_000_000) else {
        panic!("a period of 0 was accepted");
    };
    assert_eq!(
        refusal.message,
        "the setting `period` must be from 1 to 10000"
    );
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
    let wasm = achart_host_wasmtime::build_plugin!("achart-plugin-sma").unwrap();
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

#[test]
fn a_saved_period_past_the_cap_comes_down_to_it() {
    let saved = |period: i64| {
        Settings::new()
            .with("column", "close")
            .with("period", period)
    };
    let schema = Sma::SETTINGS.to_schema();
    for (period, loaded) in [(20_000, 10_000), (10_000, 10_000), (14, 14)] {
        assert_eq!(
            migrate(&schema, 1, saved(period)),
            Migration::Current {
                values: saved(loaded),
                dropped: Vec::new(),
            },
            "a period of {period} from version 1"
        );
    }
}
