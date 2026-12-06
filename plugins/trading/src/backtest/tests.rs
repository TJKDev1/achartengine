use super::BacktestBroker;
use crate::test_support::{bars_from, orders_from, recompute, times, values};
use crate::{ORDERS_TAG, fills_schema, orders_schema, positions_schema};
use achart_core::{
    Column, ColumnMeta, ColumnValues, Dataset, Licence, LicenceRule, Precision, Recompute, Schema,
    SchemaMismatch, Unit,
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
    bars_from(&rows)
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

#[test]
fn an_order_fills_at_the_open_of_the_next_bar() {
    let bars = rising_bars(&[100.0, 102.0, 105.0, 103.0]);
    let orders = orders_from(&[(10, Some(2.0)), (25, Some(-2.0))]);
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
    let (fills, _) = run(&bars, &orders_from(&[(10, Some(1.0)), (20, Some(-1.0))]));
    assert_eq!(fills.schema(), fills_schema());
    assert_eq!(
        fills.column("live").map(|column| &column.values),
        Some(&ColumnValues::Bool(vec![false, false]))
    );
}

#[test]
fn orders_without_a_later_bar_stay_unfilled() {
    let orders = orders_from(&[(20, Some(1.0))]);
    let (fills, positions) = run(&rising_bars(&[100.0, 102.0]), &orders);
    assert_eq!(fills.row_count(), 0, "no bar after 20 yet");
    assert_eq!(values(&positions, "position"), [Some(0.0), Some(0.0)]);
    let (fills, _) = run(&rising_bars(&[100.0, 102.0, 104.0]), &orders);
    assert_eq!(fill_rows(&fills), [(30, 1.0, 104.0)], "once the bar comes");
}

#[test]
fn orders_before_one_bar_fill_together_in_order() {
    let bars = rising_bars(&[100.0, 102.0]);
    let orders = orders_from(&[(1, Some(1.0)), (2, Some(3.0)), (3, Some(-2.0))]);
    let (fills, positions) = run(&bars, &orders);
    assert_eq!(
        fill_rows(&fills),
        [(10, 1.0, 100.0), (10, 3.0, 100.0), (10, -2.0, 100.0)]
    );
    assert_eq!(values(&positions, "position"), [Some(2.0), Some(2.0)]);
}

#[test]
fn a_bar_without_an_open_fills_nothing() {
    for (open, case) in [
        (None, "missing"),
        (Some(f64::NAN), "NaN"),
        (Some(f64::INFINITY), "infinite"),
    ] {
        let bars = bars_from(&[
            (10, Some(100.0), Some(101.0)),
            (20, open, Some(103.0)),
            (30, Some(104.0), Some(106.0)),
        ]);
        let (fills, positions) = run(&bars, &orders_from(&[(10, Some(1.0))]));
        assert_eq!(
            fill_rows(&fills),
            [(30, 1.0, 104.0)],
            "{case} open: the order waits for 30"
        );
        assert_eq!(
            values(&positions, "position"),
            [Some(0.0), Some(0.0), Some(1.0)],
            "{case} open"
        );
    }
}

#[test]
fn an_order_without_a_quantity_is_no_order() {
    let bars = rising_bars(&[100.0, 102.0, 104.0]);
    for (quantity, case) in [
        (None, "missing"),
        (Some(f64::NAN), "NaN"),
        (Some(f64::NEG_INFINITY), "infinite"),
    ] {
        let orders = orders_from(&[(10, quantity), (10, Some(1.0))]);
        let (fills, positions) = run(&bars, &orders);
        assert_eq!(fill_rows(&fills), [(20, 1.0, 102.0)], "{case} quantity");
        assert_eq!(
            values(&positions, "pnl"),
            [Some(0.0), Some(1.0), Some(3.0)],
            "{case} quantity: the profit stays a number"
        );
    }
}

#[test]
fn the_pnl_counts_the_fills_and_what_is_held_at_the_close() {
    // Buys 2 at 102, sells 1 at 105, sells 1 at 103.
    let bars = rising_bars(&[100.0, 102.0, 105.0, 103.0, 110.0]);
    let orders = orders_from(&[(10, Some(2.0)), (20, Some(-1.0)), (30, Some(-1.0))]);
    let (_, positions) = run(&bars, &orders);
    assert_eq!(positions.schema(), positions_schema());
    assert_eq!(times(&positions), [10, 20, 30, 40, 50], "one row per bar");
    assert_eq!(
        values(&positions, "position"),
        [Some(0.0), Some(2.0), Some(1.0), Some(0.0), Some(0.0)]
    );
    let after_buy = -2.0 * 102.0;
    let after_first_sell = after_buy + 105.0;
    let after_second_sell = after_first_sell + 103.0;
    assert_eq!(
        values(&positions, "pnl"),
        [
            Some(0.0),
            Some(after_buy + 2.0 * 103.0),
            Some(after_first_sell + 106.0),
            Some(after_second_sell),
            Some(after_second_sell),
        ],
        "cash so far plus the position at each close"
    );
}

#[test]
fn the_pnl_is_missing_where_the_close_is() {
    for (close, case) in [(None, "missing"), (Some(f64::NAN), "NaN")] {
        let bars = bars_from(&[
            (10, Some(100.0), Some(101.0)),
            (20, Some(102.0), close),
            (30, Some(104.0), Some(106.0)),
        ]);
        let (_, positions) = run(&bars, &orders_from(&[(10, Some(1.0))]));
        assert_eq!(
            values(&positions, "pnl"),
            [Some(0.0), None, Some(106.0 - 102.0)],
            "{case} close"
        );
    }
}

#[test]
fn short_positions_count_the_same_way() {
    let bars = rising_bars(&[100.0, 102.0, 99.0]);
    let (_, positions) = run(&bars, &orders_from(&[(10, Some(-1.0))]));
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
        licence: Licence::default(),
    };
    let lots = ColumnMeta {
        precision: Precision::Decimals(0),
        unit: Unit::Label(String::from("lots")),
        licence: Licence::default(),
    };
    let bars = with_meta(&rising_bars(&[100.0, 102.0]), &["open", "close"], &price);
    let orders = with_meta(&orders_from(&[(10, Some(1.0))]), &["quantity"], &lots);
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

#[test]
fn the_pnl_allows_only_what_every_column_it_reads_allows() {
    let no_export = Licence {
        export: LicenceRule::Forbidden,
        ..Licence::default()
    };
    let no_redistribution = Licence {
        redistribute: LicenceRule::Forbidden,
        ..Licence::default()
    };
    let licensed = |licence| ColumnMeta {
        licence,
        ..ColumnMeta::default()
    };
    for (column, licence) in [
        ("open", no_export),
        ("close", no_redistribution),
        ("quantity", no_export),
    ] {
        let bars = rising_bars(&[100.0, 102.0]);
        let orders = orders_from(&[(10, Some(1.0))]);
        let (bars, orders) = if column == "quantity" {
            (bars, with_meta(&orders, &[column], &licensed(licence)))
        } else {
            (with_meta(&bars, &[column], &licensed(licence)), orders)
        };
        let (_, positions) = run(&bars, &orders);
        assert_eq!(
            positions.column("pnl").unwrap().meta.licence,
            licence,
            "a licence on the {column}"
        );
    }
}

#[test]
fn only_an_output_tagged_orders_feeds_the_orders_input() {
    assert_eq!(ORDERS_TAG, achart_abi::tags::ORDERS, "the host's tag");
    let [_, orders_input] = &BacktestBroker::new().inputs()[..] else {
        panic!("two inputs");
    };
    assert_eq!(
        orders_schema().satisfies(orders_input),
        Ok(()),
        "a strategy's orders"
    );
    let untagged = Schema {
        tags: Vec::new(),
        ..orders_schema()
    };
    assert_eq!(
        untagged.satisfies(orders_input),
        Err(SchemaMismatch::MissingTag {
            tag: ORDERS_TAG.into()
        }),
        "a `quantity` column without the tag"
    );
}
