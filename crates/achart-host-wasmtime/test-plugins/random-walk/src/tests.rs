use achart_sdk::Settings;
use achart_sdk::core::{
    Change, ColumnValues, Context, Dataset, Graph, Node, NodeDescription, NodeError, Rng, Timestamp,
};
use achart_sdk::settings_schema::ToSchema;

use crate::{SETTINGS, Walk, random_walk};

fn walk_settings(bars: i64) -> Settings {
    Settings::new()
        .with("start", 100.0)
        .with("volatility", 0.05)
        .with("bars", bars)
}

fn run_walk(walk: Walk, steps: i64) -> Dataset {
    let mut graph = Graph::with_seed(7);
    let id = graph.add_node(
        Box::new(walk),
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
fn the_default_settings_build_a_walk() {
    assert!(
        random_walk(&SETTINGS.to_schema().defaults()).is_ok(),
        "the defaults build a walk"
    );
}

#[test]
fn each_update_appends_its_bars_as_one_change() {
    let bars = run_walk(random_walk(&walk_settings(3)).unwrap(), 2);
    let ColumnValues::Timestamp(times) = &bars.key().unwrap().values else {
        panic!("the key isn't a time");
    };
    let times: Vec<i64> = times.iter().map(|time| time.0).collect();
    // Steps at 0 and 1 make the bars at 0, 1 and 2, then at 3, 4 and 5.
    assert_eq!(times, [0, 1, 2, 3, 4, 5], "three bars a step, in order");
}

#[test]
fn a_walk_needs_a_bar_an_update() {
    assert_eq!(
        random_walk(&walk_settings(0)).unwrap_err(),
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
    let batched = run_walk(random_walk(&walk_settings(3)).unwrap(), 2);
    let singles = run_walk(random_walk(&walk_settings(1)).unwrap(), 6);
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
    let mut walk = random_walk(&walk_settings(3)).unwrap();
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

#[test]
fn a_batch_resets_with_its_full_history_when_starting_over() {
    let mut walk = random_walk(&walk_settings(3)).unwrap();
    let mut rng = Rng::new(7);
    let first = walk
        .update(&mut Context::new(Timestamp(0), &mut rng, false), &[])
        .unwrap();
    assert!(
        matches!(&first[0][..], [Change::Append(bars)] if bars.row_count() == 3),
        "normal step appends three bars: {first:?}"
    );
    let second = walk
        .update(&mut Context::new(Timestamp(1), &mut rng, true), &[])
        .unwrap();
    assert!(
        matches!(&second[0][..], [Change::Reset(bars)] if bars.row_count() == 6),
        "starting over resets with all six bars: {second:?}"
    );
}
