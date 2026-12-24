//! The user trades by hand while a paper broker's strategy is switched off (ADR 0105). The other
//! tests of the switch are in `host/strategy_switch/tests.rs`.

use achart_core::Timestamp;

use super::{HandOrder, NewOrder};
use crate::SwitchedOff;
use crate::host::strategy_switch::tests::Desk;
use crate::host::tests::test_broker::SECOND;

#[test]
fn while_the_strategy_is_off_only_the_user_trades() {
    let mut desk = Desk::new("switch-off");
    assert_eq!(desk.is_on(), Ok(true), "a new broker");
    let before = desk.strategy_places(1.0, Some(90.0), None);
    assert_eq!(desk.off(), Ok(SwitchedOff::Now));
    assert_eq!(desk.is_on(), Ok(false));
    assert_eq!(desk.off(), Ok(SwitchedOff::Already));

    desk.strategy_places(1.0, Some(91.0), None);
    assert_eq!(desk.open(), [(true, before)], "what rests stays");
    let by_hand = Timestamp((desk.now + 1) * SECOND);
    let limit = NewOrder {
        limit: Some(90.0),
        ..NewOrder::market(1.0)
    };
    let placed = desk
        .host
        .order_by_hand(desk.broker, HandOrder::Place(limit));
    assert!(placed.is_ok(), "{placed:?}");
    desk.step();
    assert_eq!(desk.open(), [(true, before), (false, by_hand)]);

    assert_eq!(desk.on(), Ok(()));
    assert_eq!(desk.is_on(), Ok(true));
    let after = desk.strategy_places(1.0, Some(92.0), None);
    assert_eq!(
        desk.open(),
        [(true, before), (false, by_hand), (true, after)],
        "what came meanwhile never passes"
    );
}
