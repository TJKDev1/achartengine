use achart_core::{Change, Column, ColumnValues, Dataset, Timestamp, Validity};
use alloc::vec;
use alloc::vec::Vec;

use super::OrderGate;
use crate::link::{ArmState, Arming};

/// Orders of one unit at each of `times`.
fn orders(times: &[i64]) -> Dataset {
    Dataset::new(
        vec![
            Column::new(
                "time",
                ColumnValues::Timestamp(times.iter().copied().map(Timestamp).collect()),
            ),
            Column::new("quantity", ColumnValues::F64(vec![1.0; times.len()])),
        ],
        Some("time"),
    )
    .unwrap()
}

fn gated(armed: bool) -> Arming {
    let arming = Arming::default();
    arming.install(true);
    if armed {
        arming.arm();
    }
    arming
}

/// The gate after the input's first reset, which holds orders at `history`.
fn started(history: &[i64], arming: &Arming) -> OrderGate {
    let mut gate = OrderGate::default();
    gate.pass(&[Change::Reset(orders(history))], arming)
        .unwrap();
    gate
}

#[test]
fn a_reset_passes_on_empty_and_never_passes_its_rows() {
    let arming = gated(true);
    let mut gate = OrderGate::default();
    let passed = gate
        .pass(&[Change::Reset(orders(&[1, 2]))], &arming)
        .unwrap();
    assert_eq!(
        passed,
        [Change::Reset(orders(&[]))],
        "the history stays back"
    );
    assert!(arming.armed(), "the first reset leaves the broker armed");
    let passed = gate
        .pass(&[Change::UpdateLast(orders(&[2]))], &arming)
        .unwrap();
    assert_eq!(passed, [], "a row from the reset never passes later");
}

#[test]
fn a_later_reset_disarms() {
    let arming = gated(true);
    let mut gate = started(&[1], &arming);
    let passed = gate
        .pass(&[Change::Reset(orders(&[1, 5]))], &arming)
        .unwrap();
    assert_eq!(
        passed,
        [Change::Reset(orders(&[]))],
        "the reset reaches the broker empty"
    );
    assert_eq!(arming.state(), Some(ArmState::Disarmed), "and disarms it");
}

#[test]
fn orders_pass_only_while_armed() {
    let arming = gated(false);
    let mut gate = started(&[], &arming);
    let passed = gate.pass(&[Change::Append(orders(&[3]))], &arming).unwrap();
    assert_eq!(passed, [], "disarmed, the order is dropped");
    arming.arm();
    let passed = gate.pass(&[Change::Append(orders(&[4]))], &arming).unwrap();
    assert_eq!(passed, [Change::Append(orders(&[4]))], "armed, it passes");
    arming.disarm();
    let passed = gate.pass(&[Change::Append(orders(&[5]))], &arming).unwrap();
    assert_eq!(passed, [], "disarmed again, it's dropped");
}

#[test]
fn arming_doesnt_send_the_orders_that_came_while_disarmed() {
    let arming = gated(false);
    let mut gate = started(&[], &arming);
    gate.pass(&[Change::Append(orders(&[3]))], &arming).unwrap();
    arming.arm();
    let changes = [
        Change::UpdateLast(orders(&[3])),
        Change::Revise {
            rows: 0..1,
            with: orders(&[3]),
        },
    ];
    for change in changes {
        let passed = gate.pass(core::slice::from_ref(&change), &arming).unwrap();
        assert_eq!(passed, [], "{change:?} of a row seen while disarmed");
    }
}

#[test]
fn each_order_passes_once() {
    let arming = gated(true);
    let mut gate = started(&[], &arming);
    gate.pass(&[Change::Append(orders(&[3]))], &arming).unwrap();
    let cases = [
        ("an update of the order", Change::UpdateLast(orders(&[3]))),
        (
            "a revise of it",
            Change::Revise {
                rows: 0..1,
                with: orders(&[3]),
            },
        ),
    ];
    for (case, change) in cases {
        assert_eq!(gate.pass(&[change], &arming).unwrap(), [], "{case}");
    }
    let passed = gate
        .pass(
            &[Change::Revise {
                rows: 0..1,
                with: orders(&[3, 4, 6]),
            }],
            &arming,
        )
        .unwrap();
    assert_eq!(
        passed,
        [],
        "a revise passes none of its rows, even those after the last time the gate saw"
    );
}

#[test]
fn history_from_a_strategy_with_no_orders_never_passes() {
    let arming = gated(true);
    let mut gate = started(&[], &arming);
    // Orders on older rows from a source reach the gate as a revise, even from a strategy that
    // had made none (ADR 0037).
    let older = Change::Revise {
        rows: 0..0,
        with: orders(&[1, 2]),
    };
    assert_eq!(
        gate.pass(&[older], &arming).unwrap(),
        [],
        "the historical orders stay back"
    );
    assert!(arming.armed(), "and the broker stays armed");
    let passed = gate.pass(&[Change::Append(orders(&[5]))], &arming).unwrap();
    assert_eq!(
        passed,
        [Change::Append(orders(&[5]))],
        "a live order after them passes"
    );
}

#[test]
fn each_change_of_an_update_is_gated_in_turn() {
    let arming = gated(true);
    let mut gate = started(&[1], &arming);
    let changes = [
        Change::Append(orders(&[2])),
        Change::Reset(orders(&[1, 2, 3])),
        Change::Append(orders(&[4])),
    ];
    let passed: Vec<Change> = gate.pass(&changes, &arming).unwrap();
    assert_eq!(
        passed,
        [Change::Append(orders(&[2])), Change::Reset(orders(&[]))],
        "the order before the reset passes, and the reset disarms before the one after it"
    );
}

#[test]
fn an_append_at_the_last_time_is_a_second_order_on_that_bar() {
    let arming = gated(true);
    let mut gate = started(&[], &arming);
    gate.pass(&[Change::Append(orders(&[3]))], &arming).unwrap();
    let passed = gate.pass(&[Change::Append(orders(&[3]))], &arming).unwrap();
    assert_eq!(passed, [Change::Append(orders(&[3]))], "an append");
    let passed = gate
        .pass(&[Change::UpdateLast(orders(&[3]))], &arming)
        .unwrap();
    assert_eq!(passed, [], "an update of it");
}

#[test]
fn an_order_dated_before_the_latest_seen_never_passes() {
    let arming = gated(true);
    let mut gate = started(&[1, 10], &arming);
    gate.pass(&[Change::Reset(orders(&[1, 5]))], &arming)
        .unwrap();
    assert!(arming.arm());
    let passed = gate.pass(&[Change::Append(orders(&[6]))], &arming).unwrap();
    assert_eq!(
        passed,
        [],
        "a history that ends earlier doesn't move the time back"
    );
    let passed = gate
        .pass(&[Change::Append(orders(&[11]))], &arming)
        .unwrap();
    assert_eq!(
        passed,
        [Change::Append(orders(&[11]))],
        "a later order passes"
    );
}

#[test]
fn older_orders_added_before_the_first_never_pass() {
    let arming = gated(true);
    let mut gate = started(&[5, 6], &arming);
    let older = Change::Revise {
        rows: 0..0,
        with: orders(&[1, 2]),
    };
    let passed = gate.pass(&[older], &arming).unwrap();
    assert_eq!(passed, [], "history loaded for the chart isn't new");
    let passed = gate.pass(&[Change::Append(orders(&[7]))], &arming).unwrap();
    assert_eq!(
        passed,
        [Change::Append(orders(&[7]))],
        "a new order still passes"
    );
}

/// A row at `time` that cancels the order placed at `order`, as `achart-trading` writes one: no
/// quantity, and the order's time in `cancels` (ADR 0049).
fn cancel(time: i64, order: i64) -> Dataset {
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(vec![Timestamp(time)])),
            Column::with_validity(
                "quantity",
                ColumnValues::F64(vec![0.0]),
                Validity::from_bools([false]),
            ),
            Column::new("cancels", ColumnValues::Timestamp(vec![Timestamp(order)])),
        ],
        Some("time"),
    )
    .unwrap()
}

#[test]
fn a_cancel_is_gated_by_the_same_rules_as_an_order() {
    let arming = gated(true);
    let mut gate = started(&[], &arming);
    let placed = gate.pass(&[Change::Append(orders(&[3]))], &arming).unwrap();
    assert_eq!(placed, [Change::Append(orders(&[3]))], "the order passes");
    let history = Change::Revise {
        rows: 1..1,
        with: cancel(5, 3),
    };
    assert_eq!(
        gate.pass(&[history], &arming).unwrap(),
        [],
        "a cancel that comes as history stays back, and the order rests"
    );
    assert_eq!(
        gate.pass(&[Change::Append(cancel(4, 3))], &arming).unwrap(),
        [],
        "nor does a cancel dated before the history the gate saw"
    );
    arming.disarm();
    assert_eq!(
        gate.pass(&[Change::Append(cancel(6, 3))], &arming).unwrap(),
        [],
        "disarmed, a cancel is dropped like an order"
    );
    arming.arm();
    assert_eq!(
        gate.pass(&[Change::Append(cancel(7, 3))], &arming).unwrap(),
        [Change::Append(cancel(7, 3))],
        "a live cancel passes as an append"
    );
}

#[test]
fn orders_by_hand_pass_without_arming_and_once() {
    let arming = gated(false);
    let mut gate = OrderGate::by_hand();
    let mut pass = |change| gate.pass(&[change], &arming).unwrap();
    assert_eq!(
        pass(Change::Reset(orders(&[1, 2]))),
        [Change::Reset(orders(&[]))],
        "a reset's rows never pass"
    );
    assert_eq!(
        pass(Change::Append(orders(&[3]))),
        [Change::Append(orders(&[3]))]
    );
    let again = Change::Revise {
        rows: 0..1,
        with: orders(&[3, 4]),
    };
    for change in [Change::UpdateLast(orders(&[3])), again] {
        assert_eq!(pass(change), []);
    }
    assert_eq!(
        pass(Change::Append(orders(&[2, 5]))),
        [Change::Append(orders(&[5]))],
        "a row dated before the last one stays back"
    );
}

#[test]
fn a_reset_of_the_orders_by_hand_doesnt_disarm_the_broker() {
    let arming = gated(true);
    let mut gate = OrderGate::by_hand();
    for _ in 0..3 {
        gate.pass(&[Change::Reset(orders(&[1]))], &arming).unwrap();
    }
    assert!(arming.armed());
}

#[test]
fn an_order_by_hand_doesnt_hold_back_the_strategys_earlier_row() {
    let arming = gated(true);
    let mut strategy = started(&[11], &arming);
    let mut hand = OrderGate::by_hand();
    let passed = hand.pass(&[Change::Append(orders(&[13]))], &arming);
    assert_eq!(passed.unwrap(), [Change::Append(orders(&[13]))]);
    let passed = strategy.pass(&[Change::Append(orders(&[12]))], &arming);
    assert_eq!(passed.unwrap(), [Change::Append(orders(&[12]))]);
}
