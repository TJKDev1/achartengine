use super::LimitDip;
use crate::orders_schema;
use crate::test_support::{line, recompute, times, values};
use achart_core::{
    Column, ColumnMeta, ColumnValues, Dataset, Licence, Precision, Schema, Timestamp, Unit,
    Validity,
};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// A strategy that buys 2 at 10% below the close and sells at 20% above what it paid.
fn strategy() -> LimitDip {
    LimitDip::new(0.1, 0.2, 2.0).unwrap()
}

/// Bars at times 10, 20, 30 and so on, closing at each of `closes`.
fn bars(closes: &[f64]) -> Dataset {
    let rows: Vec<(i64, Option<f64>)> = (1..)
        .zip(closes)
        .map(|(n, &close)| (10 * n, Some(close)))
        .collect();
    line("close", &rows)
}

/// Fills, one per `(time, order, quantity, price)`.
fn fills(rows: &[(i64, i64, f64, Option<f64>)]) -> Dataset {
    let column = |values: Vec<Timestamp>| ColumnValues::Timestamp(values);
    let prices: Vec<f64> = rows.iter().map(|row| row.3.unwrap_or(0.0)).collect();
    let validity = Validity::from_bools(rows.iter().map(|row| row.3.is_some()));
    Dataset::new(
        vec![
            Column::new(
                "time",
                column(rows.iter().map(|row| Timestamp(row.0)).collect()),
            ),
            Column::new(
                "order",
                column(rows.iter().map(|row| Timestamp(row.1)).collect()),
            ),
            Column::new(
                "quantity",
                ColumnValues::F64(rows.iter().map(|row| row.2).collect()),
            ),
            Column::with_validity("price", ColumnValues::F64(prices), validity),
        ],
        Some("time"),
    )
    .unwrap()
}

/// The orders the strategy places for `bars` and `fills`, as `(time, quantity, limit)`.
fn orders(bars: &Dataset, fills: &Dataset) -> Vec<(i64, f64, f64)> {
    let [orders] = recompute(&mut strategy(), &[bars, fills])
        .try_into()
        .unwrap();
    let untagged = Schema {
        tags: Vec::new(),
        ..orders_schema()
    };
    assert_eq!(
        orders.schema(),
        untagged,
        "a dataset's own schema has no tags"
    );
    let quantities = values(&orders, "quantity");
    let limits = values(&orders, "limit");
    times(&orders)
        .into_iter()
        .zip(quantities.into_iter().zip(limits))
        .map(|(time, (quantity, limit))| (time, quantity.unwrap(), limit.unwrap()))
        .collect()
}

#[test]
fn the_settings_must_be_positive_and_the_dip_below_one() {
    for (dip, target, quantity, valid, case) in [
        (0.1, 0.2, 1.0, true, "all fine"),
        (0.0, 0.2, 1.0, false, "no dip"),
        (1.0, 0.2, 1.0, false, "a dip of all of it"),
        (f64::NAN, 0.2, 1.0, false, "a NaN dip"),
        (0.1, 0.0, 1.0, false, "no target"),
        (0.1, f64::INFINITY, 1.0, false, "an infinite target"),
        (0.1, 0.2, 0.0, false, "no quantity"),
        (0.1, 0.2, f64::NAN, false, "a NaN quantity"),
    ] {
        assert_eq!(
            LimitDip::new(dip, target, quantity).is_some(),
            valid,
            "{case}"
        );
    }
}

#[test]
fn it_buys_below_the_close_and_waits_for_an_answer() {
    let bars = bars(&[100.0, 90.0, 80.0]);
    assert_eq!(orders(&bars, &fills(&[])), [(10, 2.0, 90.0)]);
}

#[test]
fn a_refused_order_is_placed_again_from_the_next_close() {
    let bars = bars(&[100.0, 90.0, 80.0, 70.0]);
    let refused = fills(&[(20, 10, 0.0, None)]);
    assert_eq!(
        orders(&bars, &refused),
        [(10, 2.0, 90.0), (30, 2.0, 72.0)],
        "the refusal at 20 is known at 30"
    );
}

#[test]
fn a_filled_buy_is_sold_above_what_it_paid() {
    let bars = bars(&[100.0, 90.0, 80.0, 70.0, 60.0]);
    let bought = fills(&[(20, 10, 2.0, Some(95.0))]);
    assert_eq!(orders(&bars, &bought), [(10, 2.0, 90.0), (30, -2.0, 114.0)]);
    let sold = fills(&[(20, 10, 2.0, Some(95.0)), (40, 30, -2.0, Some(115.0))]);
    assert_eq!(
        orders(&bars, &sold),
        [(10, 2.0, 90.0), (30, -2.0, 114.0), (50, 2.0, 54.0)],
        "holding nothing again, it buys"
    );
}

#[test]
fn a_buy_reported_without_a_price_is_sold_at_the_target_from_the_close() {
    let bars = bars(&[100.0, 90.0, 80.0]);
    let bought = fills(&[(20, 10, 2.0, None)]);
    assert_eq!(orders(&bars, &bought), [(10, 2.0, 90.0), (30, -2.0, 96.0)]);
}

#[test]
fn a_refused_sell_is_placed_again_at_the_same_target() {
    let bars = bars(&[100.0, 90.0, 80.0, 70.0, 60.0]);
    // The refusal carries a price, which a broker shouldn't send; it isn't a price paid.
    let refused = fills(&[(20, 10, 2.0, Some(95.0)), (40, 30, 0.0, Some(200.0))]);
    assert_eq!(
        orders(&bars, &refused),
        [(10, 2.0, 90.0), (30, -2.0, 114.0), (50, -2.0, 114.0)]
    );
}

#[test]
fn a_partial_fill_sells_what_filled() {
    let bars = bars(&[100.0, 90.0, 80.0]);
    let partly = fills(&[(20, 10, 0.5, Some(95.0))]);
    assert_eq!(orders(&bars, &partly), [(10, 2.0, 90.0), (30, -0.5, 114.0)]);
}

#[test]
fn a_fill_counts_only_from_the_bar_after_it() {
    // A fill dated 20 came with or after the bar at 20, so the decision at 20 can't know it.
    let bars = bars(&[100.0, 90.0]);
    let bought = fills(&[(20, 10, 2.0, Some(95.0))]);
    assert_eq!(orders(&bars, &bought), [(10, 2.0, 90.0)]);
}

#[test]
fn an_answer_to_another_order_is_ignored() {
    let bars = bars(&[100.0, 90.0, 80.0]);
    let other = fills(&[(20, 5, 2.0, Some(95.0))]);
    assert_eq!(orders(&bars, &other), [(10, 2.0, 90.0)]);
}

#[test]
fn a_bar_without_a_close_places_nothing() {
    let bars = line("close", &[(10, None), (20, Some(50.0))]);
    assert_eq!(orders(&bars, &fills(&[])), [(20, 2.0, 45.0)]);
}

#[test]
fn the_limit_has_the_closes_unit() {
    let price = ColumnMeta {
        precision: Precision::Step(0.25),
        unit: Unit::Label(String::from("USD")),
        licence: Licence::default(),
    };
    let bars = bars(&[100.0]);
    let columns = bars
        .columns()
        .iter()
        .map(|column| match column.name.as_str() {
            "close" => column.clone().with_meta(price.clone()),
            _ => column.clone(),
        })
        .collect();
    let bars = Dataset::new(columns, Some("time")).unwrap();
    let [orders] = recompute(&mut strategy(), &[&bars, &fills(&[])])
        .try_into()
        .unwrap();
    assert_eq!(orders.column("limit").unwrap().meta, price.derived());
}
