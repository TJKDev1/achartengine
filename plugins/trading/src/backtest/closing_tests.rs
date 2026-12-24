//! Closing orders: what they may close, and what becomes of them when the position changes
//! (ADR 0105).

use super::test_rows::{
    bar, closed, closing, filled, limit, quiet, resting, rests, run, stop, with_id, with_name,
};
use crate::test_support::{Bar, TestOrder};
use alloc::vec;

/// A market order at 10 for `quantity`, which fills in the bar at 20.
fn holding(quantity: f64) -> TestOrder {
    TestOrder {
        id: Some(9),
        ..TestOrder::market(10, quantity)
    }
}

#[test]
fn a_closing_order_is_cut_down_to_what_is_held() {
    let bars = [quiet(10), quiet(20), quiet(30)];
    for (held, asked, filled_part, case) in [
        (2.0, -5.0, -2.0, "a long position"),
        (-2.0, 5.0, 2.0, "a short position"),
        (2.0, -0.5, -0.5, "less than is held"),
    ] {
        let sale = closing(TestOrder::market(20, asked));
        let answers = run(&bars, &[holding(held), sale], &[]);
        assert_eq!(
            answers.fills[1..],
            [filled(30, 20, filled_part, 100.0)],
            "{case}"
        );
        assert_eq!(answers.position, Some(held + filled_part), "{case}");
    }
}

#[test]
fn a_closing_order_with_nothing_to_close_is_refused() {
    let bars = [quiet(10), quiet(20), quiet(30)];
    for (held, asked, case) in [
        (2.0, 1.0, "it would make a long position larger"),
        (-2.0, -1.0, "it would make a short position larger"),
        (0.0, 1.0, "nothing is held"),
        (0.0, -1.0, "nothing is held"),
    ] {
        for order in [TestOrder::market(20, asked), limit(20, asked, 100.0)] {
            let answers = run(&bars, &[holding(held), closing(order)], &[]);
            assert_eq!(answers.fills.last(), Some(&closed(30, 20)), "{case}");
            assert_eq!(answers.position, Some(held), "{case}");
        }
    }
}

#[test]
fn a_position_that_reaches_zero_ends_every_closing_order() {
    let bars = [quiet(10), quiet(20), quiet(30), quiet(40)];
    let plain = with_name(limit(20, 1.0, 80.0), 2);
    let sold = |quantity| TestOrder::market(30, quantity);
    // Who sells, what they sell, and the position after it.
    let ways = [
        ("a sale without `closes`", vec![sold(-2.0)], vec![], 0.0),
        ("a sale beyond it", vec![sold(-3.0)], vec![], -1.0),
        ("a closing order", vec![], vec![closing(sold(-2.0))], 0.0),
    ];
    for (case, by_strategy, by_hand, position) in ways {
        let orders = [vec![holding(2.0), plain], by_strategy].concat();
        let hand = [vec![closing(stop(20, -2.0, 90.0))], by_hand].concat();
        let answers = run(&bars, &orders, &hand);
        assert_eq!(answers.hand_fills[0], rests(30, 20, -2.0), "{case}");
        assert_eq!(
            answers.hand_fills.last(),
            Some(&closed(40, 20)),
            "{case}: whoever placed it"
        );
        assert_eq!(answers.position, Some(position), "{case}");
        assert_eq!(
            answers.open,
            [(20, 2, true, 1.0)],
            "{case}: the plain order stays"
        );
    }
}

#[test]
fn a_position_of_less_than_rounding_counts_as_none() {
    let bars = [quiet(10), quiet(20), quiet(30), quiet(40), quiet(50)];
    let orders = [
        holding(0.1),
        with_name(TestOrder::market(10, 0.2), 8),
        TestOrder::market(30, -0.3),
        closing(TestOrder::market(40, -1.0)),
    ];
    let answers = run(&bars, &orders, &[closing(stop(20, -1.0, 90.0))]);
    assert_eq!(answers.position, Some(0.0), "though 0.1 + 0.2 - 0.3 isn't");
    assert_eq!(answers.hand_fills.last(), Some(&closed(40, 20)));
    assert_eq!(
        answers.fills.last(),
        Some(&closed(50, 40)),
        "nothing is held"
    );
    assert_eq!(answers.open, []);
}

#[test]
fn a_closing_order_for_one_bar_sets_aside_those_that_rest() {
    let at_30 = |quantity| closing(TestOrder::market(30, quantity));
    let bars = [quiet(10), quiet(20), quiet(30), quiet(40)];
    let protected = [holding(10.0), closing(stop(20, -10.0, 90.0))];
    let [bought, protecting] = protected;
    let part = run(&bars, &[bought, protecting, at_30(-4.0)], &[]);
    assert_eq!(
        part.fills[2..],
        [filled(40, 30, -4.0, 100.0), rests(40, 20, -6.0)],
        "the stop is there again for what is left"
    );
    assert_eq!(part.open, [(20, 0, true, -6.0)]);
    let all = run(&bars, &[bought, protecting, at_30(-10.0)], &[]);
    assert_eq!(
        all.fills[2..],
        [filled(40, 30, -10.0, 100.0), closed(40, 20)]
    );

    // In a bar that reaches the stop, the closing order still goes first.
    let falling = [quiet(10), quiet(20), quiet(30), bar(40, 85.0, 101.0)];
    let both = run(&falling, &[bought, protecting, at_30(-4.0)], &[]);
    assert_eq!(
        both.fills[2..],
        [
            filled(40, 30, -4.0, 100.0),
            rests(40, 20, -6.0),
            filled(40, 20, -6.0, 90.0),
        ]
    );
    assert_eq!(both.position, Some(0.0));
}

#[test]
fn a_closing_order_that_rests_gets_only_what_no_other_claims() {
    let bars = [quiet(10), quiet(20), quiet(30), quiet(40)];
    let target = |quantity| closing(limit(30, quantity, 110.0));
    let stop_of = |quantity| closing(stop(20, quantity, 90.0));
    let part = run(&bars, &[holding(10.0), stop_of(-7.0), target(-10.0)], &[]);
    assert_eq!(part.open, [(20, 0, true, -7.0), (30, 0, true, -3.0)]);
    let none = run(&bars, &[holding(10.0), stop_of(-10.0), target(-10.0)], &[]);
    assert_eq!(none.fills.last(), Some(&closed(40, 30)));
    assert_eq!(none.open, [(20, 0, true, -10.0)], "the stop stays");
    let by_hand = run(&bars, &[holding(10.0), stop_of(-7.0)], &[target(-10.0)]);
    assert_eq!(
        by_hand.open[1],
        (30, 0, false, -3.0),
        "whoever placed the other"
    );

    let in_its_place = TestOrder {
        replaces: Some(20),
        ..target(-10.0)
    };
    let replaced = run(&bars, &[holding(10.0), stop_of(-10.0), in_its_place], &[]);
    assert_eq!(replaced.open, [(30, 0, true, -10.0)], "the stop made room");
}

#[test]
fn a_strategys_sale_leaves_what_the_users_orders_claim() {
    let bars = [quiet(10), quiet(20), quiet(30), quiet(40)];
    let sale = closing(TestOrder::market(30, -10.0));
    let of_the_user = closing(stop(20, -6.0, 90.0));
    let own = with_name(closing(stop(20, -4.0, 80.0)), 3);
    let answers = run(&bars, &[holding(10.0), own, sale], &[of_the_user]);
    assert_eq!(answers.position, Some(6.0));
    assert_eq!(
        answers.hand_fills,
        [rests(30, 20, -6.0)],
        "nothing happened to it"
    );
    assert_eq!(
        answers.fills.last(),
        Some(&with_id(closed(40, 20), 3)),
        "its own is set aside"
    );

    let of_the_user = closing(stop(20, -10.0, 90.0));
    let none = run(&bars, &[holding(10.0), sale], &[of_the_user]);
    assert_eq!(none.fills.last(), Some(&closed(40, 30)));
    assert_eq!(none.position, Some(10.0));

    // The user's own sale may close all of it.
    let by_hand = run(&bars, &[holding(10.0), own], &[of_the_user, sale]);
    assert_eq!(by_hand.position, Some(0.0));
    assert_eq!(by_hand.open, []);
}

#[test]
fn a_sale_cuts_its_own_sides_newest_claims_first() {
    let bars = [quiet(10), quiet(20), quiet(30), quiet(40)];
    let claims = |ids: [i64; 2]| ids.map(|id| with_name(closing(stop(20, -4.0, 90.0)), id));
    let [first, second] = claims([1, 2]);
    let mine = closing(stop(20, -2.0, 90.0));
    let bought = holding(10.0);
    // An ordinary sale of 5 leaves 5, and 10 are claimed.
    let sale = TestOrder::market(30, -5.0);
    let by_strategy = run(&bars, &[bought, first, second, sale], &[mine]);
    assert_eq!(
        by_strategy.open,
        [(20, 0, false, -2.0), (20, 1, true, -3.0)],
        "the strategy's newest is gone, and its first is cut"
    );
    let by_hand = run(&bars, &[bought, first, second], &[mine, sale]);
    assert_eq!(
        by_hand.open,
        [(20, 1, true, -4.0), (20, 2, true, -1.0)],
        "the user's own is gone first"
    );
}

#[test]
fn a_sale_cuts_stops_last() {
    let bars = [quiet(10), quiet(20), quiet(30), quiet(40)];
    let target = with_name(closing(limit(20, -5.0, 110.0)), 1);
    let newer_stop = with_name(closing(stop(20, -5.0, 90.0)), 2);
    let sale = |quantity| TestOrder::market(30, quantity);
    let own = run(&bars, &[holding(10.0), target, newer_stop, sale(-5.0)], &[]);
    assert_eq!(own.open, [(20, 2, true, -5.0)], "what is left is protected");
    let more = run(&bars, &[holding(10.0), target, newer_stop, sale(-7.0)], &[]);
    assert_eq!(more.open, [(20, 2, true, -3.0)]);

    // The other input's orders come after the seller's stops, and in the same order.
    let of_the_user = [
        closing(limit(20, -4.0, 110.0)),
        with_name(closing(stop(20, -4.0, 90.0)), 5),
    ];
    let strategys = with_name(closing(stop(20, -2.0, 90.0)), 2);
    let both = run(&bars, &[holding(10.0), strategys, sale(-4.0)], &of_the_user);
    assert_eq!(both.open, [(20, 0, false, -2.0), (20, 5, false, -4.0)]);
}

#[test]
fn buying_more_cuts_no_claim() {
    let bars = [quiet(10), quiet(20), quiet(30), quiet(40)];
    let orders = [
        holding(5.0),
        closing(stop(20, -5.0, 90.0)),
        TestOrder::market(30, 5.0),
    ];
    let answers = run(&bars, &orders, &[]);
    assert_eq!(answers.open, [(20, 0, true, -5.0)]);
    assert_eq!(answers.position, Some(10.0));
}

#[test]
fn a_closing_order_that_waits_for_prices_still_fits_what_is_held() {
    let only_open = Bar {
        high: None,
        low: None,
        ..quiet(40)
    };
    let bars = [
        quiet(10),
        quiet(20),
        quiet(30),
        only_open,
        bar(50, 99.0, 120.0),
    ];
    // It lives one bar, and the bar at 40 can't tell whether its limit was reached.
    let target = closing(TestOrder {
        until: None,
        ..limit(30, -10.0, 110.0)
    });
    let sale = with_name(TestOrder::market(30, -4.0), 1);
    let answers = run(&bars, &[holding(10.0), target, sale], &[]);
    assert_eq!(answers.fills.last(), Some(&filled(50, 30, -6.0, 110.0)));
    assert_eq!(answers.position, Some(0.0));
}

#[test]
fn an_order_without_closes_isnt_a_closing_order() {
    // The broker allows a short position, so a plain sale opens one, as `LimitDip`'s stop could.
    let bars = [
        quiet(10),
        quiet(20),
        quiet(30),
        quiet(40),
        bar(50, 85.0, 101.0),
    ];
    let orders = [
        holding(1.0),
        resting(stop(20, -1.0, 90.0)),
        TestOrder::market(30, -1.0),
    ];
    let answers = run(&bars, &orders, &[]);
    assert_eq!(
        answers.position,
        Some(-1.0),
        "it fills though nothing is held"
    );
}

/// `order`, living to the bar at `until`.
fn living(order: TestOrder, until: i64) -> TestOrder {
    TestOrder {
        until: Some(until),
        ..order
    }
}

#[test]
fn an_order_whose_time_is_over_claims_nothing() {
    let bars = [quiet(10), quiet(20), quiet(30), quiet(40)];
    let old = living(closing(stop(20, -1.0, 90.0)), 30);

    let renewed = living(closing(stop(30, -1.0, 90.0)), 50);
    let answers = run(&bars, &[holding(1.0), old, renewed], &[]);
    assert_eq!(answers.open, [(30, 0, true, -1.0)], "the new stop is there");

    let live = with_name(closing(stop(20, -1.0, 90.0)), 1);
    let sale = closing(TestOrder::market(30, -1.0));
    for stops in [[old, live], [live, old]] {
        let orders = [holding(2.0), stops[0], stops[1]];
        let answers = run(&bars, &orders, &[sale]);
        assert_eq!(answers.position, Some(1.0));
        assert_eq!(answers.open, [(20, 1, true, -1.0)], "no room was needed");
    }

    let answers = run(&bars, &[holding(1.0), sale], &[old]);
    assert_eq!(answers.position, Some(0.0), "the strategy may sell it");
}

#[test]
fn an_order_claims_until_the_last_bar_it_trades_in() {
    let bars = [quiet(10), quiet(20), quiet(30), quiet(40)];
    let old = living(closing(stop(20, -1.0, 90.0)), 40);
    let new = closing(stop(30, -1.0, 90.0));
    let answers = run(&bars, &[holding(1.0), old, new], &[]);
    assert_eq!(answers.open, [(20, 0, true, -1.0)]);
}

#[test]
fn a_strategys_sales_together_leave_what_the_users_orders_claim() {
    let bars = [quiet(10), quiet(20), quiet(30), quiet(40)];
    let sale = |id| with_name(closing(TestOrder::market(30, -1.0)), id);
    let of_the_user = closing(stop(20, -1.0, 90.0));
    let answers = run(&bars, &[holding(2.0), sale(0), sale(1)], &[of_the_user]);
    assert_eq!(
        answers.fills[1..],
        [filled(40, 30, -1.0, 100.0), with_id(closed(40, 30), 1)]
    );
    assert_eq!(
        answers.open,
        [(20, 0, false, -1.0)],
        "the user's stop stays"
    );
}

#[test]
fn what_rounding_leaves_of_a_large_position_is_none() {
    let bars = [quiet(10), quiet(20), quiet(30), quiet(40), quiet(50)];
    let orders = [
        holding(3000.3),
        closing(stop(20, -3000.3, 90.0)),
        with_name(TestOrder::market(20, -3000.2), 1),
        TestOrder::market(30, -0.1),
        TestOrder::market(40, 1.0),
    ];
    let answers = run(&bars, &orders, &[]);
    assert_eq!(answers.open, [], "the stop ended with the position");
}

#[test]
fn a_replacement_without_a_size_is_refused() {
    let bars = [quiet(10), quiet(20), quiet(30)];
    let order = limit(10, 1.0, 95.0);
    for quantity in [None, Some(0.0), Some(f64::NAN), Some(f64::INFINITY)] {
        let row = TestOrder {
            quantity,
            replaces: Some(10),
            ..limit(20, 1.0, 92.0)
        };
        for answers in [
            run(&bars, &[order, row], &[]).fills,
            run(&bars, &[], &[order, row]).hand_fills,
        ] {
            assert_eq!(
                answers,
                [rests(20, 10, 1.0), closed(30, 20)],
                "{quantity:?}"
            );
        }
    }
}

#[test]
fn a_closing_order_that_expires_leaves_the_others_claims_alone() {
    // In the bar at 40 one of the two is over, whichever was placed first, and a part is sold.
    let bars = [quiet(10), quiet(20), quiet(30), quiet(40)];
    let sale = TestOrder::market(30, -1.0);
    let over = |id| with_name(living(closing(limit(20, -2.0, 110.0)), 30), id);
    let live = |id| with_name(closing(stop(20, -2.0, 90.0)), id);
    for orders in [[over(1), live(2)], [live(1), over(2)]] {
        let answers = run(&bars, &[holding(4.0), orders[0], orders[1], sale], &[]);
        assert_eq!(answers.position, Some(3.0));
        let id = orders
            .iter()
            .position(|order| order.stop.is_some())
            .unwrap();
        let id = i64::try_from(id).unwrap() + 1;
        assert_eq!(answers.open, [(20, id, true, -2.0)], "3 are enough for it");
    }
}

/// A bar at `time` that knows only its open, so only market orders trade in it.
fn only_open(time: i64) -> Bar {
    Bar {
        high: None,
        low: None,
        ..quiet(time)
    }
}

#[test]
fn a_strategys_sales_that_wait_leave_what_a_later_order_by_hand_claims() {
    let no_prices = Bar {
        open: None,
        ..only_open(30)
    };
    let bars = [quiet(10), quiet(20), no_prices, quiet(40)];
    let sale = |id| with_name(closing(TestOrder::market(20, -1.0)), id);
    let of_the_user = closing(stop(30, -2.0, 90.0));
    let answers = run(&bars, &[holding(2.0), sale(0), sale(1)], &[of_the_user]);
    assert_eq!(answers.position, Some(2.0), "both were there before it");
    assert_eq!(answers.open, [(30, 0, false, -2.0)]);
}

#[test]
fn rounding_cuts_no_waiting_order() {
    let bars = [quiet(10), quiet(20), only_open(30), only_open(40)];
    let waits = closing(TestOrder {
        limit: Some(110.0),
        ..TestOrder::market(20, -0.4)
    });
    let sale = TestOrder::market(30, -0.3);
    let answers = run(&bars, &[holding(0.7), waits, sale], &[]);
    assert_eq!(
        answers.fills[1..],
        [rests(30, 20, -0.4), filled(40, 30, -0.3, 100.0)]
    );
}
