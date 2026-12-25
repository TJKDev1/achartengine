use achart_core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Dataset, Schema, Timestamp, Validity,
};
use alloc::vec;
use alloc::vec::Vec;

use super::{AnswerPorts, MAX_UNANSWERED_ORDERS, UnansweredOrder, UnansweredOrders};
use achart_abi::orders::OrderName;

/// The outputs of a broker in this order: `fills`, then `open_orders`.
const PORTS: AnswerPorts = AnswerPorts {
    fills: 0,
    open_orders: 1,
};

/// A row of an orders input: time, id, quantity, `cancels` and `replaces`.
type Row = (i64, Option<i64>, Option<f64>, Option<i64>, Option<i64>);

fn column<T: Copy>(
    name: &str,
    values: impl Iterator<Item = Option<T>>,
    none: T,
    kind: fn(Vec<T>) -> ColumnValues,
) -> Column {
    let (valid, values): (Vec<bool>, Vec<T>) = values
        .map(|value| (value.is_some(), value.unwrap_or(none)))
        .unzip();
    Column::with_validity(name, kind(values), Validity::from_bools(valid))
}

fn rows(rows: &[Row]) -> Dataset {
    let times = |values: Vec<Option<i64>>, name| {
        let values = values.into_iter().map(|time| time.map(Timestamp));
        column(name, values, Timestamp(0), ColumnValues::Timestamp)
    };
    let prices = |name, price: f64| Column::new(name, ColumnValues::F64(vec![price; rows.len()]));
    let columns = vec![
        Column::new(
            "time",
            ColumnValues::Timestamp(rows.iter().map(|row| Timestamp(row.0)).collect()),
        ),
        column("id", rows.iter().map(|row| row.1), 0, ColumnValues::I64),
        column(
            "quantity",
            rows.iter().map(|row| row.2),
            0.0,
            ColumnValues::F64,
        ),
        times(rows.iter().map(|row| row.3).collect(), "cancels"),
        times(rows.iter().map(|row| row.4).collect(), "replaces"),
        prices("limit", 9.0),
        prices("stop", 11.0),
        Column::new("closes", ColumnValues::Bool(vec![true; rows.len()])),
    ];
    Dataset::new(columns, Some("time")).unwrap()
}

/// A new order for one, placed at `time` with `id`.
fn buy(time: i64, id: i64) -> Row {
    (time, Some(id), Some(1.0), None, None)
}

/// Rows of `fills` about the orders `named`, with `remaining` left of each.
fn fill_rows(named: &[(i64, i64)], remaining: Option<f64>) -> Dataset {
    let times = named.iter().map(|&(time, _)| Timestamp(time)).collect();
    let ids = named.iter().map(|&(_, id)| id).collect();
    let left = named.iter().map(|_| remaining);
    let columns = vec![
        Column::new("order", ColumnValues::Timestamp(times)),
        Column::new("id", ColumnValues::I64(ids)),
        column("remaining", left, 0.0, ColumnValues::F64),
    ];
    Dataset::new(columns, None).unwrap()
}

/// Rows of `open_orders` with the orders `named`, and whether they are the strategy's.
fn open_rows(named: &[(i64, i64)], strategy: Option<bool>) -> Dataset {
    let times = named.iter().map(|&(time, _)| Timestamp(time)).collect();
    let ids = named.iter().map(|&(_, id)| id).collect();
    let strategy = named.iter().map(|_| strategy);
    let columns = vec![
        Column::new("time", ColumnValues::Timestamp(times)),
        Column::new("id", ColumnValues::I64(ids)),
        column("strategy", strategy, true, ColumnValues::Bool),
    ];
    Dataset::new(columns, None).unwrap()
}

/// An update that says that nothing is left of the orders `named`.
fn filled(named: &[(i64, i64)]) -> [Vec<Change>; 2] {
    [
        vec![Change::Append(fill_rows(named, Some(0.0)))],
        Vec::new(),
    ]
}

/// An update that lists the strategy's orders `named`, and ends a start.
fn listed(named: &[(i64, i64)]) -> [Vec<Change>; 2] {
    [
        Vec::new(),
        vec![Change::Reset(open_rows(named, Some(true)))],
    ]
}

/// An update that says nothing.
const SILENT: [Vec<Change>; 2] = [Vec::new(), Vec::new()];

/// Whether each order that waits is unknown.
fn unknown(orders: &UnansweredOrders) -> Vec<bool> {
    orders.list().iter().map(|order| order.is_unknown).collect()
}

fn send(orders: &UnansweredOrders, sent: &[Row]) {
    orders.note_sent(&[Change::Append(rows(sent))]);
}

fn names(orders: &UnansweredOrders) -> Vec<(i64, i64)> {
    let orders = orders.list().into_iter();
    orders
        .map(|order| (order.name.time.0, order.name.id))
        .collect()
}

fn sent(rows_sent: &[Row]) -> UnansweredOrders {
    let orders = UnansweredOrders::new();
    orders.note_sent(&[Change::Append(rows(rows_sent))]);
    orders
}

#[test]
fn an_order_is_kept_as_its_row_has_it_until_the_broker_names_it() {
    let orders = sent(&[buy(1, 0), buy(1, 1), buy(2, 0)]);
    let first = UnansweredOrder {
        name: OrderName {
            strategy: true,
            time: Timestamp(1),
            id: 0,
        },
        quantity: Some(1.0),
        limit: Some(9.0),
        stop: Some(11.0),
        closes: true,
        is_unknown: false,
    };
    assert_eq!(orders.list()[0], first);
    orders.note_answers(PORTS, &filled(&[(1, 1)]));
    assert_eq!(
        names(&orders),
        [(1, 0), (2, 0)],
        "the same time, another id"
    );
    for strategy in [Some(false), None] {
        let open = Change::Reset(open_rows(&[(1, 0)], strategy));
        orders.note_answers(PORTS, &[Vec::new(), vec![open]]);
        assert_eq!(names(&orders), [(1, 0), (2, 0)], "one by hand rests");
    }
    orders.note_answers(PORTS, &listed(&[(1, 0)]));
    assert_eq!(names(&orders), [(2, 0)]);
}

/// Between the row that says how much rests and the list, the order would be nowhere.
#[test]
fn a_fill_that_leaves_something_answers_only_once_the_order_is_listed() {
    for left in [Some(1.0), Some(-1.0), None] {
        let orders = sent(&[buy(1, 0)]);
        let rests = Change::Append(fill_rows(&[(1, 0)], left));
        orders.note_answers(PORTS, &[vec![rests], Vec::new()]);
        assert_eq!(names(&orders), [(1, 0)], "{left:?}");
        orders.note_answers(PORTS, &listed(&[(1, 0)]));
        assert_eq!(names(&orders), [], "{left:?}");
    }
}

#[test]
fn every_kind_of_change_can_answer() {
    let rows = || fill_rows(&[(1, 0)], Some(0.0));
    let changes = [
        Change::Reset(rows()),
        Change::Append(rows()),
        Change::UpdateLast(rows()),
        Change::Revise {
            rows: 0..1,
            with: rows(),
        },
    ];
    for change in changes {
        let orders = sent(&[buy(1, 0)]);
        orders.note_answers(PORTS, &[vec![change.clone()], vec![]]);
        assert_eq!(names(&orders), [], "{change:?}");
    }
}

#[test]
fn only_a_row_that_gets_an_answer_is_kept() {
    let orders = sent(&[
        (1, None, Some(1.0), None, None),
        (2, Some(0), None, None, None),
        (3, Some(0), Some(0.0), None, None),
        (4, Some(0), Some(f64::NAN), None, None),
        (5, Some(0), Some(1.0), Some(1), None),
        (6, None, Some(1.0), None, Some(1)),
        (7, Some(0), None, None, Some(1)),
        (8, Some(0), Some(-1.0), None, None),
    ]);
    assert_eq!(names(&orders), [(7, 0), (8, 0)]);
}

/// The broker skips a row with a name it has said something about, and gives no answer.
#[test]
fn an_order_that_was_answered_isnt_kept_when_it_is_sent_again() {
    let orders = sent(&[buy(1, 0), buy(2, 0), buy(3, 0)]);
    orders.note_answers(PORTS, &filled(&[(1, 0)]));
    orders.note_answers(PORTS, &listed(&[(2, 0)]));
    // A strategy that starts anew sends all of its orders again.
    send(&orders, &[buy(1, 0), buy(2, 0), buy(3, 0), buy(3, 1)]);
    assert_eq!(names(&orders), [(3, 0), (3, 1)]);
}

/// After a start the broker may not know the names it had answered.
#[test]
fn an_order_from_before_a_start_is_kept_when_it_is_sent_again() {
    let orders = sent(&[buy(1, 0), buy(2, 0)]);
    orders.note_answers(PORTS, &filled(&[(1, 0)]));
    orders.note_start(1);
    assert_eq!(unknown(&orders), [true]);
    send(&orders, &[buy(1, 0), buy(2, 0)]);
    assert_eq!(names(&orders), [(1, 0), (2, 0)]);
    assert_eq!(
        unknown(&orders),
        [false, false],
        "both are new to the broker"
    );
}

#[test]
fn an_order_that_waits_is_kept_as_it_was_sent_first() {
    let orders = sent(&[buy(1, 0)]);
    send(&orders, &[(1, Some(0), Some(2.0), None, None)]);
    let sizes = || -> Vec<_> { orders.list().iter().map(|order| order.quantity).collect() };
    assert_eq!(sizes(), [Some(1.0)], "the broker skips the second");
    orders.note_start(1);
    send(&orders, &[(1, Some(0), Some(2.0), None, None)]);
    assert_eq!(sizes(), [Some(2.0)], "it may never have got the first");
}

/// More orders than are kept, of which the broker answers none.
fn too_many() -> UnansweredOrders {
    let most = i64::try_from(MAX_UNANSWERED_ORDERS).unwrap();
    let burst: Vec<Row> = (0..=most).map(|time| buy(time, 0)).collect();
    sent(&burst)
}

#[test]
fn past_the_limit_the_latest_are_dropped_and_the_list_says_so() {
    let orders = too_many();
    orders.note_answers(PORTS, &filled(&[(0, 0)]));
    assert!(!orders.are_incomplete(), "answered in the same update");
    let most = i64::try_from(MAX_UNANSWERED_ORDERS).unwrap();
    send(&orders, &[buy(most + 1, 0)]);
    orders.note_answers(PORTS, &SILENT);
    assert!(orders.are_incomplete());
    assert_eq!(names(&orders).last(), Some(&(most, 0)));
}

#[test]
fn the_list_is_complete_again_once_a_start_has_ended() {
    let orders = too_many();
    orders.note_answers(PORTS, &SILENT);
    orders.note_answers(PORTS, &listed(&[]));
    assert!(orders.are_incomplete(), "a list alone ends no start");
    orders.note_start(1);
    orders.note_answers(PORTS, &filled(&[(0, 0)]));
    assert!(orders.are_incomplete(), "the start hasn't ended");
    orders.note_answers(PORTS, &listed(&[]));
    assert!(!orders.are_incomplete());
}

/// The broker may end its start without waiting for them.
#[test]
fn orders_dropped_during_a_start_are_still_missing_after_it() {
    let orders = too_many();
    orders.note_start(1);
    orders.note_answers(PORTS, &SILENT);
    orders.note_answers(PORTS, &listed(&[]));
    assert!(orders.are_incomplete());
    orders.note_start(1);
    orders.note_answers(PORTS, &listed(&[]));
    assert!(!orders.are_incomplete(), "the next one says it");
}

#[test]
fn what_had_no_answer_is_unknown_once_the_broker_starts_over() {
    let orders = sent(&[buy(1, 0)]);
    orders.note_start(1);
    send(&orders, &[buy(2, 0)]);
    assert_eq!(unknown(&orders), [true, false]);
    orders.note_answers(PORTS, &filled(&[(1, 0)]));
    assert_eq!(names(&orders), [(2, 0)], "it has turned up after all");
}

#[test]
fn a_broker_says_what_rests_and_what_filled() {
    let schema = |names: &[&str]| Schema {
        columns: names
            .iter()
            .map(|&name| ColumnSpec::new(name, ColumnType::F64))
            .collect(),
        key: None,
        tags: Vec::new(),
    };
    let fills = schema(&["time", "order", "id", "remaining"]);
    let open = schema(&["time", "strategy", "id", "remaining", "stop"]);
    let positions = schema(&["time", "position"]);
    let all = [
        positions.clone(),
        fills.clone(),
        fills.clone(),
        open.clone(),
    ];
    let ports = AnswerPorts {
        fills: 1,
        open_orders: 3,
    };
    assert_eq!(
        AnswerPorts::of(&all),
        Some(ports),
        "the strategy's come first"
    );
    assert_eq!(AnswerPorts::of(&[fills, positions]), None);
    assert_eq!(AnswerPorts::of(&[open]), None);
}

/// A strategy that trades for months must cost no more in its last step than in its first, so what is
/// kept has a limit.
#[test]
fn a_long_run_of_answered_orders_leaves_a_bounded_number_of_names() {
    let orders = UnansweredOrders::new();
    let most = i64::try_from(MAX_UNANSWERED_ORDERS).unwrap();
    for time in 0..most + 100 {
        send(&orders, &[buy(time, 0)]);
        orders.note_answers(PORTS, &filled(&[(time, 0)]));
    }
    assert_eq!(names(&orders), []);
    assert_eq!(orders.0.borrow().answered.len(), MAX_UNANSWERED_ORDERS);
    // The oldest names went. One of those that is sent again counts as an order too many.
    send(&orders, &[buy(99, 0), buy(100, 0)]);
    assert_eq!(names(&orders), [(99, 0)]);
}
