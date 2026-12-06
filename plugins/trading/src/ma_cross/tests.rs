use super::MaCross;
use crate::orders_schema;
use crate::test_support::{line, recompute, times, values};
use achart_core::{ColumnSpec, ColumnType, Dataset, Recompute, Schema};
use alloc::vec;
use alloc::vec::Vec;

/// The orders an MA cross trading 2 at a time makes of `fast` and `slow`, as `(time, quantity)`.
fn orders_for(fast: &[(i64, Option<f64>)], slow: &[(i64, Option<f64>)]) -> Vec<(i64, f64)> {
    let orders = run(&line("fast", fast), &line("slow", slow));
    let quantities = values(&orders, "quantity");
    times(&orders)
        .into_iter()
        .zip(quantities)
        .map(|(time, quantity)| (time, quantity.unwrap()))
        .collect()
}

fn run(fast: &Dataset, slow: &Dataset) -> Dataset {
    let mut strategy = MaCross::new("fast", "slow", 2.0).unwrap();
    let [orders] = recompute(&mut strategy, &[fast, slow]).try_into().unwrap();
    orders
}

/// A line with a value at each of the times 1, 2, 3 and so on.
fn at_each_time(values: &[f64]) -> Vec<(i64, Option<f64>)> {
    (1..).zip(values.iter().map(|&value| Some(value))).collect()
}

#[test]
fn the_quantity_must_be_positive_and_finite() {
    for (quantity, valid) in [
        (1.0, true),
        (0.5, true),
        (0.0, false),
        (-1.0, false),
        (f64::NAN, false),
        (f64::INFINITY, false),
    ] {
        assert_eq!(
            MaCross::new("fast", "slow", quantity).is_some(),
            valid,
            "quantity {quantity}"
        );
    }
}

#[test]
fn buys_on_a_crossing_above_and_sells_on_one_below() {
    let fast = at_each_time(&[1.0, 2.0, 4.0, 5.0, 3.0, 2.0, 6.0]);
    let slow = at_each_time(&[3.0, 3.0, 3.0, 3.0, 3.5, 3.5, 3.5]);
    assert_eq!(
        orders_for(&fast, &slow),
        [(3, 2.0), (5, -2.0), (7, 2.0)],
        "above at 3, below at 5, above again at 7"
    );
}

#[test]
fn waits_for_a_crossing_before_the_first_trade() {
    let fast = at_each_time(&[5.0, 6.0, 2.0, 4.0]);
    let slow = at_each_time(&[3.0, 3.0, 3.0, 3.0]);
    assert_eq!(
        orders_for(&fast, &slow),
        [(4, 2.0)],
        "above from the start, so the dip at 3 sells nothing and the rise at 4 buys"
    );
}

#[test]
fn averages_that_touch_and_part_again_have_not_crossed() {
    let fast = at_each_time(&[2.0, 4.0, 3.0, 4.0, 3.0, 2.0]);
    let slow = at_each_time(&[3.0, 3.0, 3.0, 3.0, 3.0, 3.0]);
    assert_eq!(
        orders_for(&fast, &slow),
        [(2, 2.0), (6, -2.0)],
        "buys at 2; the touches at 3 and 5 are skipped, so only the fall below at 6 sells"
    );
}

#[test]
fn compares_only_times_both_averages_have_values_at() {
    let fast = [
        (1, Some(9.0)),
        (2, Some(1.0)),
        (3, None),
        (4, Some(9.0)),
        (5, Some(9.0)),
    ];
    let slow = [(2, Some(5.0)), (3, Some(5.0)), (4, None), (5, Some(5.0))];
    assert_eq!(
        orders_for(&fast, &slow),
        [(5, 2.0)],
        "the slow average starts at 2, where the fast one is below. 3 has no fast value and 4 no          slow one, so the crossing shows at 5"
    );
}

#[test]
fn a_value_that_is_not_finite_is_skipped() {
    for (value, case) in [(f64::NAN, "NaN"), (f64::NEG_INFINITY, "infinite")] {
        let fast = [
            (1, Some(1.0)),
            (2, Some(9.0)),
            (3, Some(value)),
            (4, Some(9.0)),
        ];
        let slow = at_each_time(&[5.0, 5.0, 5.0, 5.0]);
        assert_eq!(
            orders_for(&fast, &slow),
            [(2, 2.0)],
            "a {case} fast average at 3 neither sells nor buys again at 4"
        );
    }
}

#[test]
fn a_time_the_fast_average_lacks_is_skipped() {
    let fast = [(1, Some(1.0)), (3, Some(9.0))];
    let slow = [(1, Some(5.0)), (2, Some(0.0)), (3, Some(5.0))];
    assert_eq!(
        orders_for(&fast, &slow),
        [(3, 2.0)],
        "time 2 has no fast value, so it isn't compared"
    );
}

#[test]
fn each_input_needs_its_column_and_a_time_key() {
    let strategy = MaCross::new("fast", "slow", 1.0).unwrap();
    let [fast_input, slow_input] = strategy.inputs().try_into().unwrap();
    let fast = line("fast", &[(1, Some(1.0))]);
    let slow = line("slow", &[(1, Some(1.0))]);
    assert!(fast.schema().satisfies(&fast_input).is_ok(), "fast on 0");
    assert!(slow.schema().satisfies(&slow_input).is_ok(), "slow on 1");
    assert!(slow.schema().satisfies(&fast_input).is_err(), "slow on 0");
    assert!(fast.schema().satisfies(&slow_input).is_err(), "fast on 1");
    let untimed = Schema {
        columns: vec![ColumnSpec::new("fast", ColumnType::F64)],
        key: None,
        tags: Vec::new(),
    };
    assert!(untimed.satisfies(&fast_input).is_err(), "no time key");
}

#[test]
fn no_crossings_give_an_empty_orders_dataset() {
    let orders = run(
        &line("fast", &at_each_time(&[1.0, 1.0])),
        &line("slow", &at_each_time(&[2.0, 2.0])),
    );
    assert_eq!(orders.row_count(), 0);
    assert_eq!(orders.schema(), untagged_orders(), "even with no rows");
}

#[test]
fn the_orders_are_of_the_orders_schema() {
    let fast = at_each_time(&[1.0, 4.0]);
    let slow = at_each_time(&[3.0, 3.0]);
    let orders = run(&line("fast", &fast), &line("slow", &slow));
    assert_eq!(orders.schema(), untagged_orders());
}

/// The orders schema without its tag, which belongs to the port and not to a dataset.
fn untagged_orders() -> Schema {
    Schema {
        tags: Vec::new(),
        ..orders_schema()
    }
}
