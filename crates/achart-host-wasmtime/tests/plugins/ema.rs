use std::ops::Range;

use achart_abi::SettingsCodec;
use achart_abi::settings_schema::ToSchema;
use achart_host::{Migration, migrate};
use achart_host_wasmtime::testing::{compare, plugin_node, read_settings_schema};
use achart_indicators::Ema;
use achart_sdk::Settings;
use achart_sdk::core::{Change, Column, ColumnValues, Dataset, Timestamp};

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
    let wasm = achart_host_wasmtime::build_plugin!("achart-plugin-ema").unwrap();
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
fn the_host_reads_the_schema_and_refuses_settings_outside_it() {
    let wasm = achart_host_wasmtime::build_plugin!("achart-plugin-ema").unwrap();
    assert_eq!(
        read_settings_schema(&wasm),
        Ok(Some(Ema::SETTINGS.to_schema()))
    );
    let Err(refusal) = plugin_node(&wasm, &settings(3, ""), 10_000_000) else {
        panic!("an empty column was accepted");
    };
    assert_eq!(refusal.message, "the setting `column` must name a column");
}

#[test]
fn a_saved_period_past_the_cap_comes_down_to_it() {
    let saved = |period: i64| {
        Settings::new()
            .with("column", "close")
            .with("period", period)
    };
    let schema = Ema::SETTINGS.to_schema();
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
