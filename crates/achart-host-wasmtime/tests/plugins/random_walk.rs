use achart_host_wasmtime::testing::{compare, plugin_node};
use achart_sdk::core::{ColumnValues, Dataset, Graph, Node, NodeDescription, Timestamp};
use achart_sdk::{Settings, SettingsCodec};
use achart_sources::RandomWalk;

fn run_source(node: Box<dyn Node>, steps: i64) -> Dataset {
    let mut graph = Graph::with_seed(7);
    let id = graph.add_node(
        node,
        NodeDescription {
            kind: "test.random-walk".into(),
            settings: Vec::new(),
            settings_version: 1,
        },
    );
    for step in 0..steps {
        graph.wake(id);
        graph.step(Timestamp(step)).unwrap();
    }
    graph.output(id.output(0)).unwrap().clone()
}

#[test]
fn the_wasm_build_draws_the_native_ones_numbers() {
    let settings = Settings::new()
        .with("start", 100.0)
        .with("volatility", 0.05)
        .with("bars", 1_i64);
    let wasm = achart_host_wasmtime::build_plugin!("achart-test-plugin-random-walk").unwrap();
    let plugin = plugin_node(&wasm, &settings.encode().unwrap(), 10_000_000).unwrap();
    let native = RandomWalk::new(100.0, 0.05).unwrap();
    // A source has no inputs, so each step has no changes to send.
    let steps = vec![Vec::new(); 5];
    let outputs = compare(Box::new(native), plugin, &steps).unwrap();
    let [Some(bars)] = &outputs[..] else {
        panic!("the walk reset its output: {outputs:?}");
    };
    assert_eq!(bars.row_count(), 5, "a bar per step");
}

#[test]
fn the_host_checks_the_range() {
    let wasm = achart_host_wasmtime::build_plugin!("achart-test-plugin-random-walk").unwrap();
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
    let wasm = achart_host_wasmtime::build_plugin!("achart-test-plugin-random-walk").unwrap();
    let plugin = plugin_node(&wasm, &settings.encode().unwrap(), 10_000_000).unwrap();
    let bars = run_source(plugin, 2);
    let ColumnValues::Timestamp(times) = &bars.key().unwrap().values else {
        panic!("the key isn't a time");
    };
    let times: Vec<i64> = times.iter().map(|time| time.0).collect();
    // Steps at 0 and 1 make the bars at 0, 1 and 2, then at 3, 4 and 5.
    assert_eq!(times, [0, 1, 2, 3, 4, 5], "three bars a step, in order");
}

#[test]
fn a_batch_draws_the_numbers_one_bar_updates_draw() {
    let walk = |bars: i64| {
        Settings::new()
            .with("start", 100.0)
            .with("volatility", 0.05)
            .with("bars", bars)
    };
    let wasm = achart_host_wasmtime::build_plugin!("achart-test-plugin-random-walk").unwrap();
    let batch = plugin_node(&wasm, &walk(3).encode().unwrap(), 10_000_000).unwrap();
    let batched = run_source(batch, 2);
    let one = plugin_node(&wasm, &walk(1).encode().unwrap(), 10_000_000).unwrap();
    let singles = compare(
        Box::new(RandomWalk::new(100.0, 0.05).unwrap()),
        one,
        &vec![Vec::new(); 6],
    )
    .unwrap();
    let [Some(singles)] = &singles[..] else {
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
