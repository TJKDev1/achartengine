use super::BacktestBroker;
use crate::test_support::{bars, orders, recompute, times, values};
use crate::{fills_schema, positions_schema};
use achart_core::{
    Column, ColumnMeta, ColumnValues, Dataset, Licence, LicenceRule, Precision, Unit,
};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// The fills and positions the broker makes of `bars` and `orders`.
fn run(bars: &Dataset, orders: &Dataset) -> (Dataset, Dataset) {
    let [fills, positions] = recompute(&mut BacktestBroker::new(), &[bars, orders])
        .try_into()
        .unwrap();
    (fills, positions)
}

/// The fills as `(time, quantity, price)`.
fn fill_rows(fills: &Dataset) -> Vec<(i64, f64, f64)> {
    let quantities = values(fills, "quantity");
    let prices = values(fills, "price");
    times(fills)
        .into_iter()
        .zip(quantities.into_iter().zip(prices))
        .map(|(time, (quantity, price))| (time, quantity.unwrap(), price.unwrap()))
        .collect()
}

/// Bars at times 10, 20, 30 and so on, opening at each of `opens` and closing 1 higher.
fn rising_bars(opens: &[f64]) -> Dataset {
    let rows: Vec<(i64, Option<f64>, Option<f64>)> = (1..)
        .zip(opens)
        .map(|(n, &open)| (10 * n, Some(open), Some(open + 1.0)))
        .collect();
    bars(&rows)
}

#[test]
fn an_order_fills_at_the_open_of_the_next_bar() {
    let bars = rising_bars(&[100.0, 102.0, 105.0, 103.0]);
    let orders = orders(&[(10, Some(2.0)), (25, Some(-2.0))]);
    let (fills, _) = run(&bars, &orders);
    assert_eq!(
        fill_rows(&fills),
        [(20, 2.0, 102.0), (30, -2.0, 105.0)],
        "an order at a bar's time waits for the bar after it, and one between bars for the next"
    );
}

#[test]
fn every_fill_is_marked_as_not_live() {
    let bars = rising_bars(&[100.0, 102.0, 105.0]);
    let (fills, _) = run(&bars, &orders(&[(10, Some(1.0)), (20, Some(-1.0))]));
    assert_eq!(fills.schema(), fills_schema());
    assert_eq!(
        fills.column("live").map(|column| &column.values),
        Some(&ColumnValues::Bool(vec![false, false]))
    );
}

#[test]
fn orders_without_a_later_bar_stay_unfilled() {
    let bars = rising_bars(&[100.0, 102.0]);
    let (fills, positions) = run(&bars, &orders(&[(20, Some(1.0))]));
    assert_eq!(fills.row_count(), 0, "no bar after 20 yet");
    assert_eq!(values(&positions, "position"), [Some(0.0), Some(0.0)]);
    let more_bars = rising_bars(&[100.0, 102.0, 104.0]);
    let (fills, _) = run(&more_bars, &orders(&[(20, Some(1.0))]));
    assert_eq!(fill_rows(&fills), [(30, 1.0, 104.0)], "once the bar comes");
}

#[test]
fn orders_before_one_bar_fill_together_in_order() {
    let bars = rising_bars(&[100.0, 102.0]);
    let orders = orders(&[(1, Some(1.0)), (2, Some(3.0)), (3, Some(-2.0))]);
    let (fills, positions) = run(&bars, &orders);
    assert_eq!(
        fill_rows(&fills),
        [(10, 1.0, 100.0), (10, 3.0, 100.0), (10, -2.0, 100.0)]
    );
    assert_eq!(values(&positions, "position"), [Some(2.0), Some(2.0)]);
}

#[test]
fn a_bar_with_a_missing_open_fills_nothing() {
    let bars = bars(&[
        (10, Some(100.0), Some(101.0)),
        (20, None, Some(103.0)),
        (30, Some(104.0), Some(106.0)),
    ]);
    let (fills, positions) = run(&bars, &orders(&[(10, Some(1.0))]));
    assert_eq!(
        fill_rows(&fills),
        [(30, 1.0, 104.0)],
        "the order waits for 30"
    );
    assert_eq!(
        values(&positions, "position"),
        [Some(0.0), Some(0.0), Some(1.0)]
    );
}

#[test]
fn an_order_with_a_missing_quantity_is_no_order() {
    let bars = rising_bars(&[100.0, 102.0, 104.0]);
    let orders = orders(&[(10, None), (10, Some(1.0))]);
    let (fills, _) = run(&bars, &orders);
    assert_eq!(fill_rows(&fills), [(20, 1.0, 102.0)]);
}

#[test]
fn the_pnl_counts_the_fills_and_what_is_held_at_the_close() {
    // Buys 2 at 102, sells 1 at 105, sells 1 at 103.
    let bars = rising_bars(&[100.0, 102.0, 105.0, 103.0, 110.0]);
    let orders = orders(&[(10, Some(2.0)), (20, Some(-1.0)), (30, Some(-1.0))]);
    let (_, positions) = run(&bars, &orders);
    assert_eq!(positions.schema(), positions_schema());
    assert_eq!(times(&positions), [10, 20, 30, 40, 50], "one row per bar");
    assert_eq!(
        values(&positions, "position"),
        [Some(0.0), Some(2.0), Some(1.0), Some(0.0), Some(0.0)]
    );
    assert_eq!(
        values(&positions, "pnl"),
        [
            Some(0.0),
            // -204 paid, 2 held at the close of 103.
            Some(2.0),
            // +105 in, 1 held at 106.
            Some(-204.0 + 105.0 + 106.0),
            // +103 in, flat.
            Some(-204.0 + 105.0 + 103.0),
            Some(4.0),
        ]
    );
}

#[test]
fn the_pnl_is_missing_where_the_close_is() {
    let bars = bars(&[
        (10, Some(100.0), Some(101.0)),
        (20, Some(102.0), None),
        (30, Some(104.0), Some(106.0)),
    ]);
    let (_, positions) = run(&bars, &orders(&[(10, Some(1.0))]));
    assert_eq!(
        values(&positions, "pnl"),
        [Some(0.0), None, Some(106.0 - 102.0)]
    );
}

#[test]
fn short_positions_count_the_same_way() {
    let bars = rising_bars(&[100.0, 102.0, 99.0]);
    let (_, positions) = run(&bars, &orders(&[(10, Some(-1.0))]));
    assert_eq!(
        values(&positions, "position"),
        [Some(0.0), Some(-1.0), Some(-1.0)]
    );
    assert_eq!(
        values(&positions, "pnl"),
        [Some(0.0), Some(102.0 - 103.0), Some(102.0 - 100.0)]
    );
}

#[test]
fn the_outputs_keep_the_inputs_metadata() {
    let price = ColumnMeta {
        precision: Precision::Step(0.25),
        unit: Unit::Label(String::from("USD")),
        licence: Licence {
            redistribute: LicenceRule::Forbidden,
            ..Licence::default()
        },
    };
    let lots = ColumnMeta {
        precision: Precision::Decimals(0),
        unit: Unit::Label(String::from("lots")),
        licence: Licence::default(),
    };
    let bars = with_meta(&rising_bars(&[100.0, 102.0]), &["open", "close"], &price);
    let orders = with_meta(&orders(&[(10, Some(1.0))]), &["quantity"], &lots);
    let (fills, positions) = run(&bars, &orders);
    let meta = |dataset: &Dataset, name| dataset.column(name).unwrap().meta.clone();
    assert_eq!(meta(&fills, "price"), price, "a fill price is an open");
    assert_eq!(meta(&fills, "quantity"), lots);
    assert_eq!(meta(&positions, "position"), lots);
    assert_eq!(
        meta(&positions, "pnl"),
        price.derived(),
        "a profit is in the price's unit, off its tick size"
    );
}

/// `dataset` with the columns `names` given `meta`.
fn with_meta(dataset: &Dataset, names: &[&str], meta: &ColumnMeta) -> Dataset {
    let columns: Vec<Column> = dataset
        .columns()
        .iter()
        .map(|column| {
            if names.contains(&column.name.as_str()) {
                column.clone().with_meta(meta.clone())
            } else {
                column.clone()
            }
        })
        .collect();
    Dataset::new(columns, Some("time")).unwrap()
}
