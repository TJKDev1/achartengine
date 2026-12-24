use achart_core::{Change, Column, ColumnValues, Dataset, NodeError, Timestamp, Validity};
use alloc::vec;
use alloc::vec::Vec;

use super::OrderGate;
use crate::NodeLink;
use crate::link::{ArmState, StrategyControl, StrategySwitch};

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

/// The gate of a live broker or for orders by hand, whose broker never gets the changes as they
/// are.
struct StrictGate(OrderGate);

impl StrictGate {
    fn live() -> Self {
        Self(OrderGate::live())
    }

    fn by_hand() -> Self {
        Self(OrderGate::by_hand())
    }

    fn pass(&mut self, changes: &[Change], link: &NodeLink) -> Result<Vec<Change>, NodeError> {
        let passed = self.0.pass(changes, link)?;
        Ok(passed.expect("the gate may hold something back"))
    }
}

fn gated(armed: bool) -> NodeLink {
    let link = NodeLink::default();
    let disarmed = StrategyControl::Arming(ArmState::Disarmed);
    link.set_strategy_control(Some(disarmed));
    if armed {
        assert!(link.arm());
    }
    link
}

fn is_armed(link: &NodeLink) -> bool {
    link.arm_state() == Some(ArmState::Armed)
}

/// The gate after the input's first reset, which holds orders at `history`.
fn started(history: &[i64], arming: &NodeLink) -> StrictGate {
    let mut gate = StrictGate::live();
    gate.pass(&[Change::Reset(orders(history))], arming)
        .unwrap();
    gate
}

#[test]
fn a_reset_passes_on_empty_and_never_passes_its_rows() {
    let arming = gated(true);
    let mut gate = StrictGate::live();
    let passed = gate
        .pass(&[Change::Reset(orders(&[1, 2]))], &arming)
        .unwrap();
    assert_eq!(
        passed,
        [Change::Reset(orders(&[]))],
        "the history stays back"
    );
    assert!(is_armed(&arming), "the first reset leaves the broker armed");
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
    assert_eq!(
        arming.arm_state(),
        Some(ArmState::Disarmed),
        "and disarms it"
    );
}

#[test]
fn orders_pass_only_while_armed() {
    let arming = gated(false);
    let mut gate = started(&[], &arming);
    let passed = gate.pass(&[Change::Append(orders(&[3]))], &arming).unwrap();
    assert_eq!(passed, [], "disarmed, the order is dropped");
    assert!(arming.arm());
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
    assert!(arming.arm());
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
    assert!(is_armed(&arming), "and the broker stays armed");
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
    assert!(arming.arm());
    assert_eq!(
        gate.pass(&[Change::Append(cancel(7, 3))], &arming).unwrap(),
        [Change::Append(cancel(7, 3))],
        "a live cancel passes as an append"
    );
}

#[test]
fn orders_by_hand_pass_without_arming_and_once() {
    let arming = gated(false);
    let mut gate = StrictGate::by_hand();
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
    let mut gate = StrictGate::by_hand();
    for _ in 0..3 {
        gate.pass(&[Change::Reset(orders(&[1]))], &arming).unwrap();
    }
    assert!(is_armed(&arming));
}

#[test]
fn an_order_by_hand_doesnt_hold_back_the_strategys_earlier_row() {
    let arming = gated(true);
    let mut strategy = started(&[11], &arming);
    let mut hand = StrictGate::by_hand();
    let passed = hand.pass(&[Change::Append(orders(&[13]))], &arming);
    assert_eq!(passed.unwrap(), [Change::Append(orders(&[13]))]);
    let passed = strategy.pass(&[Change::Append(orders(&[12]))], &arming);
    assert_eq!(passed.unwrap(), [Change::Append(orders(&[12]))]);
}

/// A link with a switch in this position.
fn switched(to: StrategySwitch) -> NodeLink {
    let link = NodeLink::default();
    link.set_strategy_switch(to);
    link
}

fn revise(time: i64) -> Change {
    Change::Revise {
        rows: 0..1,
        with: orders(&[time]),
    }
}

#[test]
fn a_paper_brokers_gate_holds_back_only_once_the_strategy_was_off() {
    let gate = OrderGate::paper();
    let cases = [
        (StrategySwitch::NeverOff, false),
        (StrategySwitch::Off, true),
        (StrategySwitch::OnAgain, true),
    ];
    for (switch, holds_back) in cases {
        let link = switched(switch);
        assert_eq!(gate.holds_back(&link), holds_back, "{switch:?}");
        assert!(OrderGate::live().holds_back(&link), "a live broker's");
        assert!(OrderGate::by_hand().holds_back(&link), "by hand");
    }
}

/// A paper broker's gate with the switch at `to`, after `seen` came while the strategy was never
/// off.
fn paper(seen: &[Change], to: StrategySwitch) -> (OrderGate, NodeLink) {
    let link = switched(StrategySwitch::NeverOff);
    let mut gate = OrderGate::paper();
    let passed = gate.pass(seen, &link).unwrap();
    assert_eq!(passed, None, "the broker gets it as it is");
    link.set_strategy_switch(to);
    (gate, link)
}

fn append(times: &[i64]) -> Change {
    Change::Append(orders(times))
}

fn reset(times: &[i64]) -> Change {
    Change::Reset(orders(times))
}

#[test]
fn nothing_but_an_empty_reset_passes_while_the_strategy_is_off() {
    let (mut gate, link) = paper(&[reset(&[1])], StrategySwitch::Off);
    let last = Change::UpdateLast(orders(&[2]));
    for change in [append(&[2]), last, revise(1)] {
        assert_eq!(gate.pass(&[change], &link).unwrap(), Some(Vec::new()));
    }
    let passed = gate.pass(&[reset(&[1, 2, 3])], &link).unwrap();
    assert_eq!(passed, Some(vec![reset(&[])]));
}

#[test]
fn only_new_rows_pass_once_the_strategy_is_on_again() {
    let (mut gate, link) = paper(&[reset(&[1])], StrategySwitch::Off);
    gate.pass(&[append(&[5])], &link).unwrap();
    assert!(link.switch_strategy_on());
    let mut pass = |change| gate.pass(&[change], &link).unwrap().unwrap();
    for change in [Change::UpdateLast(orders(&[5])), revise(1)] {
        assert_eq!(pass(change), [], "it came while the strategy was off");
    }
    assert_eq!(pass(append(&[6])), [append(&[6])]);
    assert_eq!(pass(reset(&[1, 5, 6])), [reset(&[])]);
    assert_eq!(pass(append(&[9])), [append(&[9])]);
}

/// After a change from minutes to hours, the next order can be dated before one the gate has seen.
#[test]
fn after_a_reset_a_new_order_passes_on_paper_also_if_the_gate_saw_a_later_one() {
    for (history, next) in [(&[11, 12][..], 13), (&[], 1)] {
        let (mut gate, link) = paper(&[reset(&[1])], StrategySwitch::Off);
        gate.pass(&[append(&[14])], &link).unwrap();
        assert!(link.switch_strategy_on());
        gate.pass(&[append(&[15]), reset(history)], &link).unwrap();
        let passed = gate.pass(&[append(&[next])], &link).unwrap();
        assert_eq!(passed, Some(vec![append(&[next])]), "after {history:?}");
    }

    // The same reset while the strategy was never off.
    let (mut gate, link) = paper(&[reset(&[15]), reset(&[12])], StrategySwitch::OnAgain);
    let passed = gate.pass(&[append(&[13])], &link).unwrap();
    assert_eq!(passed, Some(vec![append(&[13])]));

    let live = gated(true);
    let mut gate = started(&[15], &live);
    gate.pass(&[reset(&[12])], &live).unwrap();
    assert!(live.arm());
    let passed = gate.pass(&[append(&[13])], &live).unwrap();
    assert_eq!(passed, [], "a live broker drops a backdated order");
}

#[test]
fn a_reset_on_paper_still_marks_its_rows_as_seen() {
    for to in [StrategySwitch::Off, StrategySwitch::OnAgain] {
        let (mut gate, link) = paper(&[], to);
        gate.pass(&[reset(&[1, 8])], &link).unwrap();
        let _on = link.switch_strategy_on();
        let passed = gate.pass(&[append(&[4, 9])], &link).unwrap();
        assert_eq!(passed, Some(vec![append(&[9])]), "{to:?}");
    }
}

#[test]
fn what_passed_before_the_strategy_was_off_never_passes_again() {
    let seen = [
        reset(&[1, 5]),
        append(&[5]),
        Change::UpdateLast(orders(&[5])),
        revise(5),
    ];
    for change in seen {
        let (mut gate, link) = paper(core::slice::from_ref(&change), StrategySwitch::OnAgain);
        let passed = gate.pass(&[append(&[3, 4])], &link).unwrap();
        assert_eq!(passed, Some(Vec::new()), "{change:?}");
    }
}
