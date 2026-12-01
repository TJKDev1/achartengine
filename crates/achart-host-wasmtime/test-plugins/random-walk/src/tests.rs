use achart_host_wasmtime::testing::{compare, plugin_node};
use achart_sdk::Settings;

use crate::random_walk;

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
