use achart_host_wasmtime::testing::{compare, plugin_node};
use achart_sdk::Settings;
use achart_sdk::SettingsCodec;
use achart_sdk::settings_schema::ToSchema;

use crate::{SETTINGS, random_walk};

#[test]
fn the_wasm_build_draws_the_native_ones_numbers() {
    let settings = Settings::new()
        .with("start", 100.0)
        .with("volatility", 0.05);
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
    let too_volatile = Settings::new().with("start", 100.0).with("volatility", 1.0);
    let Err(refusal) = plugin_node(&wasm, &too_volatile.encode().unwrap(), 10_000_000) else {
        panic!("a volatility of 1 was accepted");
    };
    assert_eq!(
        refusal.message,
        "the setting `volatility` must be from 0 to 0.99"
    );
}
