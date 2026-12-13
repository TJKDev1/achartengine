use achart_host_wasmtime::testing::{compare, plugin_node};
use achart_sdk::Settings;
use achart_sdk::SettingsCodec;
use achart_sdk::settings_schema::ToSchema;

use achart_sdk::core::{Context, Node, NodeError, Rng, Timestamp};

use crate::{SETTINGS, Walk, random_walk};

#[test]
fn the_wasm_build_draws_the_native_ones_numbers() {
    let settings = Settings::new()
        .with("start", 100.0)
        .with("volatility", 0.05)
        .with("bars", 1_i64);
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let plugin = plugin_node(&wasm, &settings.encode().unwrap(), 10_000_000).unwrap();
    let native = random_walk(&settings).unwrap();
    // A source has no inputs, so each step has no changes to send.
    let steps = vec![Vec::new(); 5];
    let outputs = compare(Box::new(native), plugin, &steps).unwrap();
    let [Some(bars)] = &outputs[..] else {
        panic!("the walk reset its output: {outputs:?}");
    };
    assert_eq!(bars.row_count(), 5, "a bar per step");
}

#[test]
fn the_default_settings_build_a_walk_and_the_host_checks_the_range() {
    assert!(
        random_walk(&SETTINGS.to_schema().defaults()).is_ok(),
        "the defaults build a walk"
    );
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let too_volatile = Settings::new()
        .with("start", 100.0)
        .with("volatility", 1.0)
        .with("bars", 1_i64);
    let Err(refusal) = plugin_node(&wasm, &too_volatile.encode().unwrap(), 10_000_000) else {
        panic!("a volatility of 1 was accepted");
    };
    assert_eq!(
        refusal.message,
        "the setting `volatility` must be from 0 to 0.99"
    );
}

#[test]
fn each_update_appends_its_bars_as_one_change() {
    let settings = Settings::new()
        .with("start", 100.0)
        .with("volatility", 0.05)
        .with("bars", 3_i64);
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let plugin = plugin_node(&wasm, &settings.encode().unwrap(), 10_000_000).unwrap();
    let native = random_walk(&settings).unwrap();
    let outputs = compare(Box::new(native), plugin, &vec![Vec::new(); 2]).unwrap();
    let [Some(bars)] = &outputs[..] else {
        panic!("the walk sent nothing: {outputs:?}");
    };
    let achart_sdk::core::ColumnValues::Timestamp(times) = &bars.key().unwrap().values else {
        panic!("the key isn't a time");
    };
    let times: Vec<i64> = times.iter().map(|time| time.0).collect();
    // Steps at 0 and 1 make the bars at 0, 1 and 2, then at 3, 4 and 5.
    assert_eq!(times, [0, 1, 2, 3, 4, 5], "three bars a step, in order");
}

#[test]
fn a_walk_needs_a_bar_an_update() {
    let none = Settings::new()
        .with("start", 100.0)
        .with("volatility", 0.05)
        .with("bars", 0_i64);
    assert_eq!(
        random_walk(&none).unwrap_err(),
        "bars must be from 1 to u32::MAX",
        "0 bars"
    );
}

#[test]
fn the_walk_sends_bars() {
    let settings = SETTINGS.to_schema().defaults();
    let walk = random_walk(&settings).unwrap();
    assert_eq!(
        walk.outputs(),
        vec![achart_sources::bars_schema()],
        "one output of bars"
    );
}

#[test]
fn a_batch_draws_the_numbers_one_bar_updates_draw() {
    let walk = |bars: i64| {
        Settings::new()
            .with("start", 100.0)
            .with("volatility", 0.05)
            .with("bars", bars)
    };
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let batch = plugin_node(&wasm, &walk(3).encode().unwrap(), 10_000_000).unwrap();
    let batched = compare(
        Box::new(random_walk(&walk(3)).unwrap()),
        batch,
        &vec![Vec::new(); 2],
    )
    .unwrap();
    let one = plugin_node(&wasm, &walk(1).encode().unwrap(), 10_000_000).unwrap();
    let singles = compare(
        Box::new(random_walk(&walk(1)).unwrap()),
        one,
        &vec![Vec::new(); 6],
    )
    .unwrap();
    let ([Some(batched)], [Some(singles)]) = (&batched[..], &singles[..]) else {
        panic!("a walk sent nothing");
    };
    for column in ["open", "high", "low", "close", "volume"] {
        assert_eq!(
            batched.column(column).unwrap().values,
            singles.column(column).unwrap().values,
            "{column}: six bars in two batches of three, as in six updates"
        );
    }
}

#[test]
fn settings_without_bars_make_one_bar_an_update() {
    let saved = Settings::new()
        .with("start", 100.0)
        .with("volatility", 0.05);
    assert!(
        matches!(random_walk(&saved), Ok(Walk::Native(_))),
        "the native walk"
    );
}

#[test]
fn a_batch_needs_a_time_after_its_last_bar() {
    let settings = Settings::new()
        .with("start", 100.0)
        .with("volatility", 0.05)
        .with("bars", 3_i64);
    let mut walk = random_walk(&settings).unwrap();
    let mut rng = Rng::new(7);
    let mut step = |now: i64| walk.update(&mut Context::new(Timestamp(now), &mut rng, false), &[]);
    // A step at 1 makes the bars at 3, 4 and 5, so a step at 1 again starts at 3.
    assert!(step(1).is_ok(), "the first step");
    assert_eq!(
        step(1),
        Err(NodeError {
            message: "new bars need times after the last one (5), got 3".to_owned(),
        }),
        "a step at the same time"
    );
    assert!(step(2).is_ok(), "a later step");
}
