use achart_host_wasmtime::testing::{compare, plugin_node};

use crate::random_walk;

#[test]
fn the_wasm_build_draws_the_native_ones_numbers() {
    let (start, volatility) = (100.0_f64, 0.05_f64);
    let mut settings = start.to_le_bytes().to_vec();
    settings.extend_from_slice(&volatility.to_le_bytes());
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let plugin = plugin_node(&wasm, &settings, 10_000_000).unwrap();
    let native = random_walk(&settings).unwrap();
    // A source has no inputs, so each step has no changes to send.
    let steps = vec![Vec::new(); 5];
    let outputs = compare(Box::new(native), plugin, &steps).unwrap();
    let [Some(bars)] = &outputs[..] else {
        panic!("the walk reset its output: {outputs:?}");
    };
    assert_eq!(bars.row_count(), 5, "a bar per step");
}
