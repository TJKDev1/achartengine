//! The harness's own tests, with the SMA test plugin. The test plugins' tests show it passing
//! when the builds agree; these show that it fails when they don't.

use std::ops::Range;

use achart_core::{Change, Column, ColumnValues, Dataset, Node, Recomputed, Timestamp};
use achart_indicators::Sma;

use crate::testing::{compare, plugin_node, workspace_dir};

/// Fuel for each request, far more than an SMA over a few bars needs.
const FUEL: u64 = 10_000_000;

fn sma_wasm() -> Vec<u8> {
    crate::build_plugin!("achart-test-plugin-sma").unwrap()
}

/// The SMA test plugin's settings: the period as a little-endian `u32`, then the column.
fn settings(period: u32, column: &str) -> Vec<u8> {
    let mut settings = period.to_le_bytes().to_vec();
    settings.extend_from_slice(column.as_bytes());
    settings
}

fn native_sma(period: u32, column: &str) -> Box<dyn Node> {
    Box::new(Recomputed::new(Sma::new(column, period).unwrap()))
}

fn wasm_sma(period: u32, column: &str) -> Box<dyn Node> {
    plugin_node(&sma_wasm(), &settings(period, column), FUEL).unwrap()
}

/// Bars with `time` and `close`, and an `open` column for the ports test to point an SMA at.
fn bars(times: Range<i64>) -> Dataset {
    let closes = times
        .clone()
        .map(|t| 100.0 + f64::from(i32::try_from(t).unwrap()))
        .collect();
    let opens = times.clone().map(|_| 1.0).collect();
    let columns = vec![
        Column::new(
            "time",
            ColumnValues::Timestamp(times.map(Timestamp).collect()),
        ),
        Column::new("open", ColumnValues::F64(opens)),
        Column::new("close", ColumnValues::F64(closes)),
    ];
    Dataset::new(columns, Some("time")).unwrap()
}

fn steps() -> Vec<Vec<Vec<Change>>> {
    vec![
        vec![vec![Change::Reset(bars(0..9))]],
        vec![vec![Change::Append(bars(9..10))]],
    ]
}

#[test]
fn matching_builds_return_the_native_outputs() {
    let outputs = compare(native_sma(3, "close"), wasm_sma(3, "close"), &steps()).unwrap();
    let [Some(averages)] = &outputs[..] else {
        panic!("the SMA has one output, which it reset: {outputs:?}");
    };
    assert_eq!(
        averages.row_count(),
        8,
        "an average per bar, after the first two"
    );
}

#[test]
fn different_outputs_fail_at_the_first_step_that_differs() {
    let steps = vec![
        // Two bars are too few for either period, so both outputs are empty here.
        vec![vec![Change::Reset(bars(0..2))]],
        vec![vec![Change::Append(bars(2..10))]],
    ];
    let error = compare(native_sma(3, "close"), wasm_sma(4, "close"), &steps).unwrap_err();
    assert!(
        error.starts_with("step 1: the outputs differ"),
        "the periods differ: {error}"
    );
}

#[test]
fn different_ports_fail_before_running() {
    let error = compare(native_sma(3, "close"), wasm_sma(3, "open"), &steps()).unwrap_err();
    assert!(
        error.starts_with("the plugin's ports differ"),
        "the SMAs read different columns: {error}"
    );
}

#[test]
fn a_step_without_changes_for_every_input_fails() {
    let mut steps = steps();
    steps.push(Vec::new());
    let error = compare(native_sma(3, "close"), wasm_sma(3, "close"), &steps).unwrap_err();
    assert_eq!(error, "step 2 has changes for 0 inputs, but the node has 1");
}

#[test]
fn a_failed_step_reports_the_native_node_first() {
    // A revision past the end of the input fails in the source, before either SMA runs, so
    // both graphs fail; the native one is reported first.
    let steps = vec![vec![vec![Change::Revise {
        rows: 5..6,
        with: bars(5..6),
    }]]];
    let error = compare(native_sma(3, "close"), wasm_sma(3, "close"), &steps).unwrap_err();
    assert!(
        error.starts_with("step 0: the native node failed"),
        "the native node fails first: {error}"
    );
}

#[test]
fn a_plugin_out_of_fuel_fails_with_the_runtimes_error() {
    let error = plugin_node(&sma_wasm(), &settings(3, "close"), 100).unwrap_err();
    assert_eq!(
        error.message, "plugin ran out of fuel",
        "100 fuel doesn't decode the Init request"
    );
}

#[test]
fn building_an_unknown_package_fails() {
    let error = crate::build_plugin!("achart-no-such-plugin").unwrap_err();
    assert_eq!(
        error,
        "building `achart-no-such-plugin` for wasm32-unknown-unknown failed; see cargo's output above"
    );
}

#[test]
fn host_calls_fail() {
    // A plugin whose `call` export passes the request on to `host_call`.
    let wat = r#"
        (module
          (import "achart" "host_call" (func $host_call (param i32 i32) (result i64)))
          (memory (export "memory") 1)
          (func (export "alloc") (param i32) (result i32) (i32.const 8))
          (func (export "free") (param i32 i32))
          (func (export "call") (param i32 i32) (result i64)
            (call $host_call (local.get 0) (local.get 1))))
    "#;
    let error = plugin_node(wat.as_bytes(), b"", FUEL).unwrap_err();
    assert!(
        error
            .message
            .contains("the test harness doesn't answer host calls"),
        "the trap reaches the node's error: {}",
        error.message
    );
}

#[test]
fn the_workspace_is_the_one_with_the_lock_file() {
    let workspace = workspace_dir(env!("CARGO"), env!("CARGO_MANIFEST_DIR")).unwrap();
    assert!(
        workspace.join("Cargo.lock").is_file(),
        "{} has the lock file",
        workspace.display()
    );
}
