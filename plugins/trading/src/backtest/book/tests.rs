//! The book's rules with orders that fill in parts, which no bar of the backtest does.

use super::order::is_dust;
use super::order::{
    Exits, Fill, Instruction, Lifetime, OrderName, OrderRequest, Reason, Source, Trade,
    WorkingOrder,
};
use super::{Book, Mark, News};
use crate::UNTIL_CANCELLED;
use crate::backtest::open_orders::{self, OpenRow};
use crate::test_support::values;
use achart_core::{ColumnMeta, Timestamp};
use alloc::vec;
use alloc::vec::Vec;

/// An order at `time` with id 0 that rests until it is cancelled.
fn order(time: i64, quantity: f64) -> OrderRequest {
    let name = OrderName {
        time: Timestamp(time),
        id: 0,
        source: Source::Strategy,
    };
    OrderRequest {
        limit: Some(100.0),
        lifetime: Lifetime::Until(UNTIL_CANCELLED),
        ..OrderRequest::market(name, quantity).unwrap()
    }
}

fn closing(time: i64, quantity: f64) -> OrderRequest {
    OrderRequest {
        closes: true,
        ..order(time, quantity)
    }
}

/// `order`, with a stop loss at 95.
fn with_stop(order: OrderRequest) -> OrderRequest {
    OrderRequest {
        exits: Exits {
            stop_loss: Some(95.0),
            take_profit: None,
        },
        ..order
    }
}

/// A book and what it told of the strategy's orders.
#[derive(Default)]
struct Told {
    book: Book,
    news: News,
}

impl Told {
    fn place(&mut self, order: OrderRequest) -> usize {
        self.follow(&Instruction::Place(order), order.name.time.0);
        self.seq(order.name.time.0)
    }

    fn follow(&mut self, instruction: &Instruction, time: i64) {
        self.book
            .follow(instruction, Timestamp(time), &mut self.news);
    }

    /// Where the working order placed at `time` is.
    fn seq(&self, time: i64) -> usize {
        let mut seqs = Vec::new();
        self.book.put_in_trading_order(|_| true, &mut seqs);
        seqs.into_iter()
            .find(|&seq| self.book.order(seq).unwrap().name.time == Timestamp(time))
            .unwrap()
    }

    fn fill(&mut self, seq: usize, quantity: f64, time: i64) {
        let trade = Trade {
            quantity,
            price: 100.0,
        };
        self.book.fill(seq, trade, Timestamp(time), &mut self.news);
    }

    /// The rows since the last call.
    fn rows(&mut self) -> Vec<Row> {
        let rows = core::mem::take(&mut self.news.strategy);
        rows.into_iter()
            .map(|Fill { time, body }| {
                (
                    time.0,
                    body.order.name.time.0,
                    body.quantity,
                    body.remaining,
                )
            })
            .collect()
    }

    /// The orders that ended or were refused since the last call of `rows`, each with its reason.
    fn reasons(&self) -> Vec<(i64, Reason)> {
        let rows = self.news.strategy.iter();
        rows.filter_map(|row| Some((row.body.order.name.time.0, row.body.reason?)))
            .collect()
    }

    /// The working orders as `(time, what is open)`.
    fn open(&self) -> Vec<(i64, f64)> {
        let open = self.book.open_orders().into_iter();
        open.map(|order| (order.name.time.0, order.quantity))
            .collect()
    }
}

#[test]
fn an_order_fills_in_parts_until_nothing_is_open() {
    let mut told = Told::default();
    let seq = told.place(order(1, 10.0));
    told.fill(seq, 3.0, 5);
    told.fill(seq, 7.0, 6);
    assert_eq!(told.rows(), [(5, 1, 3.0, 7.0), (6, 1, 7.0, 0.0)]);
    assert_eq!(told.open(), []);
    assert_eq!(told.book.position().to_bits(), 10.0f64.to_bits());
    assert_eq!(told.book.cash().to_bits(), (-1000.0f64).to_bits());
}

#[test]
fn parts_that_add_up_but_for_rounding_fill_the_order() {
    let mut told = Told::default();
    let seq = told.place(order(1, 0.3));
    told.fill(seq, 0.1, 5);
    told.fill(seq, 0.2, 6);
    assert_eq!(told.open(), [], "0.3 less 0.1 and 0.2 isn't 0");
    assert_eq!(told.rows().last().unwrap().3.to_bits(), 0.0f64.to_bits());
}

#[test]
fn dust_is_a_part_of_the_whole_and_not_an_amount() {
    for whole in [1e-6, 1.0, 1e6] {
        assert!(is_dust(1e-13 * whole, whole), "{whole}");
        assert!(!is_dust(1e-11 * whole, whole), "{whole}");
    }
    assert!(is_dust(0.0, 0.0), "nothing of nothing");
    assert!(is_dust(-1.0, 1.0), "less than nothing");
}

/// A row told of an order as `(time, order, quantity, remaining)`.
type Row = (i64, i64, f64, f64);

/// What rests and what was told after 10 were ordered at 1, `fills` came as `(time, quantity)`, and
/// a row at 6 put `quantity` in the order's place.
fn replaced(fills: &[(i64, f64)], quantity: f64) -> (Vec<(i64, f64)>, Vec<Row>) {
    let mut told = Told::default();
    let seq = told.place(order(1, 10.0));
    for &(time, part) in fills {
        told.fill(seq, part, time);
    }
    told.rows();
    let old = order(1, 1.0).name;
    let instruction = Instruction::Replace {
        old,
        new: order(6, quantity),
    };
    told.follow(&instruction, 9);
    (told.open(), told.rows())
}

#[test]
fn a_replacement_takes_off_what_filled_since_its_time() {
    let cases = [
        ("before the row's time", vec![(5, 3.0)], 4.0),
        ("at the row's time", vec![(6, 3.0)], 1.0),
        ("after it, in two parts", vec![(7, 1.0), (7, 2.0)], 1.0),
        ("after it, at two times", vec![(7, 1.0), (8, 2.0)], 1.0),
        ("before and after it", vec![(5, 5.0), (7, 3.0)], 1.0),
    ];
    for (case, fills, left) in cases {
        let (open, rows) = replaced(&fills, 4.0);
        assert_eq!(open, [(6, left)], "{case}");
        assert_eq!(rows, [(9, 1, 0.0, 0.0)], "{case}: the old one ended");
    }
}

#[test]
fn a_replacement_that_leaves_nothing_ends_an_opening_order() {
    // 0.1 and 0.2 leave a little of 0.3, which is nothing too.
    for (fills, quantity) in [
        (vec![(6, 3.0)], 3.0),
        (vec![(6, 3.0)], 2.0),
        (vec![(6, 0.1), (6, 0.2)], 0.3),
    ] {
        let (open, rows) = replaced(&fills, quantity);
        assert_eq!(open, [], "the old one would go on for its larger size");
        assert_eq!(
            rows,
            [(9, 1, 0.0, 0.0), (9, 6, 0.0, 0.0)],
            "it ended, and the row is refused"
        );
    }
}

#[test]
fn a_replacement_that_leaves_nothing_keeps_a_closing_order() {
    let mut told = Told::default();
    let bought = told.place(order(1, 10.0));
    told.fill(bought, 10.0, 2);
    let stop = told.place(closing(3, -10.0));
    told.fill(stop, -4.0, 6);
    told.rows();
    let instruction = Instruction::Replace {
        old: closing(3, -1.0).name,
        new: closing(5, -4.0),
    };
    told.follow(&instruction, 7);
    assert_eq!(told.open(), [(3, -6.0)], "no protection is lost");
    assert_eq!(told.rows(), [(7, 5, 0.0, 0.0)], "the row is refused");
}

#[test]
fn a_replacement_that_is_wrong_by_itself_changes_nothing() {
    // A sale can't take a purchase's place, and there is no short position to close.
    for wrong in [order(6, -4.0), closing(6, 4.0)] {
        let mut told = Told::default();
        let seq = told.place(order(1, 10.0));
        told.fill(seq, 3.0, 5);
        told.rows();
        let old = order(1, 1.0).name;
        told.follow(&Instruction::Replace { old, new: wrong }, 9);
        assert_eq!(told.rows(), [(9, 6, 0.0, 0.0)], "{wrong:?}");
        assert_eq!(told.open(), [(1, 7.0)], "{wrong:?}");
    }
}

#[test]
fn a_closing_order_that_fills_in_parts_keeps_its_claim_on_the_rest() {
    let mut told = Told::default();
    let bought = told.place(order(1, 10.0));
    told.fill(bought, 10.0, 2);
    let stop = told.place(closing(3, -6.0));
    told.place(closing(4, -4.0));
    told.rows();
    told.fill(stop, -2.0, 5);
    assert_eq!(told.rows(), [(5, 3, -2.0, -4.0)], "no other claim changed");
    assert_eq!(told.open(), [(3, -4.0), (4, -4.0)]);
    told.fill(stop, -4.0, 6);
    assert_eq!(told.open(), [(4, -4.0)]);
    let last = told.seq(4);
    told.fill(last, -4.0, 7);
    assert_eq!(told.open(), []);
}

#[test]
fn a_sale_in_parts_cuts_the_claims_a_part_at_a_time() {
    let mut told = Told::default();
    let bought = told.place(order(1, 10.0));
    told.fill(bought, 10.0, 2);
    let stop = told.place(closing(3, -10.0));
    let sale = told.place(order(4, -10.0));
    told.book.rest(stop, false, Timestamp(4), &mut told.news);
    told.rows();
    told.fill(sale, -3.0, 5);
    assert_eq!(told.rows(), [(5, 4, -3.0, -7.0), (5, 3, 0.0, -7.0)]);
    told.fill(sale, -7.0, 6);
    assert_eq!(told.rows(), [(6, 4, -7.0, 0.0), (6, 3, 0.0, 0.0)]);
}

#[test]
fn a_closing_order_that_ends_at_once_and_still_fits_is_left_alone() {
    let mut told = Told::default();
    let bought = told.place(order(1, 10.0));
    told.fill(bought, 10.0, 2);
    let waits = told.place(OrderRequest {
        lifetime: Lifetime::AtOnce,
        ..closing(3, -6.0)
    });
    told.book.rest(waits, false, Timestamp(4), &mut told.news);
    let sale = told.place(order(4, -5.0));
    told.rows();
    told.fill(sale, -4.0, 5);
    assert_eq!(told.rows(), [(5, 4, -4.0, -1.0)], "6 are left for it");
    told.fill(sale, -1.0, 6);
    assert_eq!(told.rows()[1], (6, 3, 0.0, -5.0), "and now 5");
}

#[test]
fn an_opening_order_that_fills_in_parts_ends_no_claim() {
    let mut told = Told::default();
    let bought = told.place(order(1, 10.0));
    told.fill(bought, 4.0, 2);
    told.place(closing(3, -10.0));
    assert_eq!(told.open(), [(1, 6.0), (3, -4.0)], "cut to what is held");
    told.fill(bought, 6.0, 4);
    assert_eq!(told.open(), [(3, -4.0)]);
}

#[test]
fn a_replacement_counts_only_the_old_orders_own_fills() {
    let mut told = Told::default();
    let first = told.place(order(1, 10.0));
    let other = told.place(order(2, 10.0));
    told.fill(other, 5.0, 7);
    told.fill(first, 1.0, 7);
    let instruction = Instruction::Replace {
        old: order(1, 1.0).name,
        new: order(6, 4.0),
    };
    told.follow(&instruction, 9);
    assert_eq!(told.open(), [(2, 5.0), (6, 3.0)]);
}

#[test]
fn a_replacement_fits_only_an_order_of_its_own_input() {
    let mut told = Told::default();
    told.place(order(1, 10.0));
    let mut by_hand = order(6, 4.0);
    by_hand.name.source = Source::Hand;
    let old = order(1, 1.0).name;
    told.follow(&Instruction::Replace { old, new: by_hand }, 9);
    assert_eq!(told.open(), [(1, 10.0)]);
    assert_eq!(told.news.hand.len(), 1, "refused");
}

#[test]
fn a_rewind_forgets_the_parts_that_filled_since() {
    let mut told = Told::default();
    let seq = told.place(order(1, 10.0));
    told.fill(seq, 1.0, 7);
    let mark = told.book.mark();
    told.fill(seq, 2.0, 8);
    told.book.rewind_to(mark);
    let instruction = Instruction::Replace {
        old: order(1, 1.0).name,
        new: order(6, 4.0),
    };
    told.follow(&instruction, 9);
    assert_eq!(told.open(), [(6, 3.0)]);
}

#[test]
fn a_rewind_takes_back_everything_since_the_mark() {
    let mut told = Told::default();
    let bought = told.place(order(1, 10.0));
    told.fill(bought, 6.0, 2);
    let stop = told.place(closing(3, -6.0));
    told.book.rest(stop, false, Timestamp(3), &mut told.news);
    let (mark, open) = (told.book.mark(), told.open());
    let steps = |told: &mut Told| {
        told.rows();
        told.fill(bought, 2.0, 4);
        told.book.rest(stop, true, Timestamp(4), &mut told.news);
        told.fill(stop, -1.0, 5);
        let instruction = Instruction::Replace {
            old: closing(3, -1.0).name,
            new: closing(5, -8.0),
        };
        told.follow(&instruction, 6);
        let refuse = Instruction::Refuse {
            order: order(6, 1.0).asked(),
            replaces: None,
        };
        told.follow(&refuse, 6);
        let sale = told.place(order(7, -9.0));
        told.fill(sale, -9.0, 8);
        told.follow(&Instruction::Cancel(order(1, 1.0).name), 9);
        (told.rows(), told.open(), told.book.position().to_bits())
    };
    let first = steps(&mut told);
    assert_eq!(first.1, [], "the sale changed the side");
    told.book.rewind_to(mark);
    assert_eq!(told.open(), open);
    assert!(!told.book.order(stop).unwrap().stop_reached);
    assert_eq!(steps(&mut told), first, "it goes the same way again");
    told.book.rewind_to(Mark::default());
    assert_eq!(told.open(), []);
    assert_eq!(told.book.position().to_bits(), 0.0f64.to_bits());
    assert_eq!(told.place(order(1, 10.0)), bought, "as if new");
}

#[test]
fn a_part_that_fills_after_its_stops_time_gets_a_new_stop() {
    let mut told = Told::default();
    let entry = told.place(with_stop(order(1, 2.0)));
    told.fill(entry, 1.0, 5);
    let made = told.book.open_orders().into_iter().find(|made| made.closes);
    let name = made.unwrap().name;
    let moved = OrderRequest {
        name: OrderName {
            time: Timestamp(6),
            ..name
        },
        stop: Some(97.0),
        lifetime: Lifetime::Until(Timestamp(10)),
        ..closing(6, -1.0)
    };
    let replace = Instruction::Replace {
        old: name,
        new: moved,
    };
    told.follow(&replace, 6);
    told.fill(entry, 1.0, 20);
    let resting = told.book.open_orders().into_iter();
    let resting: Vec<_> = resting
        .map(|order| (order.stop, order.quantity, order.is_over(Timestamp(20))))
        .collect();
    assert_eq!(
        resting,
        [(Some(97.0), -1.0, false), (Some(97.0), -1.0, true)],
        "one that can't fill any more mustn't grow"
    );
}

#[test]
fn rounding_in_a_stop_that_grew_is_judged_by_all_it_had() {
    let mut told = Told::default();
    let other = told.place(order(1, 10.0));
    told.fill(other, 10.0, 3);
    let entry = told.place(with_stop(order(2, 3001.0)));
    told.fill(entry, 0.0001, 5);
    told.fill(entry, 3000.0, 6);
    let mut seqs = Vec::new();
    told.book
        .put_in_trading_order(WorkingOrder::is_stop, &mut seqs);
    told.fill(seqs[0], -0.7, 7);
    told.rows();
    told.fill(seqs[0], -2999.3001, 8);
    assert_eq!(told.rows(), [(8, 2, -2999.3001, 0.0)], "all of it filled");
}

#[test]
fn an_order_that_was_cut_is_judged_by_what_it_was_cut_to() {
    // A size like this means all of it.
    let mut told = Told::default();
    let bought = told.place(order(1, 10.0));
    told.fill(bought, 10.0, 2);
    let sale = told.place(closing(3, -1e15));
    told.fill(sale, -4.0, 4);
    assert_eq!(told.open(), [(3, -6.0)], "6 are still held");
}

#[test]
fn a_replacement_counts_what_filled_of_every_order_it_goes_back_to() {
    let mut told = Told::default();
    let first = told.place(order(1, 10.0));
    told.fill(first, 3.0, 7);
    told.fill(first, 1.0, 8);
    let old = |time| order(time, 1.0).name;
    let second = Instruction::Replace {
        old: old(1),
        new: order(6, 10.0),
    };
    told.follow(&second, 9);
    assert_eq!(told.open(), [(6, 6.0)]);
    let third = Instruction::Replace {
        old: old(6),
        new: order(7, 8.0),
    };
    told.follow(&third, 9);
    assert_eq!(told.open(), [(7, 4.0)]);
}

/// Puts a stop dated 5 in the place of the order placed at 2.
fn move_at_5(told: &mut Told, time: i64) {
    let new = OrderRequest {
        stop: Some(97.0),
        ..closing(5, -1.0)
    };
    let old = order(2, 1.0).name;
    told.follow(&Instruction::Replace { old, new }, time);
}

#[test]
fn an_order_that_was_over_can_be_replaced_once() {
    let mut told = Told::default();
    let held = told.place(order(1, 5.0));
    told.fill(held, 5.0, 1);
    let sale = told.place(closing(2, -5.0));
    told.book
        .end(sale, Reason::Expired, Timestamp(5), &mut told.news);
    let first = Instruction::Replace {
        old: order(2, 1.0).name,
        new: closing(4, -4.0),
    };
    told.follow(&first, 6);
    told.rows();
    move_at_5(&mut told, 6);
    assert_eq!(
        told.reasons(),
        [(5, Reason::Gone)],
        "though 1 is still free"
    );
    assert_eq!(told.open(), [(4, -4.0)]);
}

#[test]
fn an_order_that_was_over_cant_protect_the_next_position() {
    let mut told = Told::default();
    let held = told.place(order(1, 5.0));
    told.fill(held, 5.0, 1);
    let sale = told.place(closing(2, -1.0));
    told.book
        .end(sale, Reason::Expired, Timestamp(5), &mut told.news);
    let all = told.place(closing(3, -5.0));
    told.fill(all, -5.0, 5);
    let next = told.place(order(4, 5.0));
    told.fill(next, 5.0, 5);
    told.rows();
    // The row's time is the last at which it could move the order.
    move_at_5(&mut told, 6);
    assert_eq!(told.reasons(), [(5, Reason::Gone)]);
    assert_eq!(told.open(), []);
}

#[test]
fn a_rewind_forgets_which_orders_were_over() {
    let mut told = Told::default();
    let held = told.place(order(1, 5.0));
    told.fill(held, 5.0, 1);
    let sale = told.place(closing(2, -1.0));
    let mark = told.book.mark();
    told.book
        .end(sale, Reason::Expired, Timestamp(5), &mut told.news);
    told.book.rewind_to(mark);
    let cancel = Instruction::Cancel(order(2, 1.0).name);
    told.follow(&cancel, 5);
    move_at_5(&mut told, 6);
    assert_eq!(told.open(), [], "a cancel ends it for good");
}

#[test]
fn a_rewind_to_before_a_position_closed_lets_its_orders_be_replaced() {
    let mut told = Told::default();
    let held = told.place(order(1, 5.0));
    told.fill(held, 5.0, 1);
    let sale = told.place(closing(2, -1.0));
    told.book
        .end(sale, Reason::Expired, Timestamp(5), &mut told.news);
    let mark = told.book.mark();
    let all = told.place(closing(3, -5.0));
    told.fill(all, -5.0, 5);
    let next = told.place(order(4, 5.0));
    told.fill(next, 5.0, 5);
    let mut later = Told {
        book: told.book.clone(),
        news: News::default(),
    };
    move_at_5(&mut later, 6);
    assert_eq!(later.open(), [], "its position is gone");
    told.book.rewind_to(mark);
    move_at_5(&mut told, 6);
    assert_eq!(told.open(), [(5, -1.0)]);
}

/// What the book tells after 4 of the order at 1 filled since 2, and a row from 2 wants 3 in its
/// place.
fn told_of_a_late_change(old: OrderRequest) -> Told {
    let mut told = Told::default();
    let sign = old.quantity.signum();
    if old.closes {
        let held = told.place(order(0, -old.quantity));
        told.fill(held, -old.quantity, 1);
    }
    let seq = told.place(old);
    told.fill(seq, 4.0 * sign, 3);
    told.rows();
    let new = OrderRequest {
        name: order(2, 1.0).name,
        ..order(2, 3.0 * sign)
    };
    let old = old.name;
    told.follow(&Instruction::Replace { old, new }, 4);
    told
}

#[test]
fn a_replacement_for_no_more_than_filled_since_is_told_so() {
    let told = told_of_a_late_change(order(1, 10.0));
    let refused = (2, Reason::AlreadyFilled);
    assert_eq!(told.reasons(), [(1, Reason::Replaced), refused]);
    assert_eq!(told.open(), [], "what is bought is all that was asked for");
    let told = told_of_a_late_change(closing(1, -10.0));
    assert_eq!(told.reasons(), [refused]);
    assert_eq!(told.open(), [(1, -6.0)], "a closing order stays");
}

#[test]
fn the_open_orders_say_how_much_of_each_filled() {
    let mut told = Told::default();
    let seq = told.place(order(1, 10.0));
    told.place(order(2, 5.0));
    told.fill(seq, 3.0, 5);
    told.fill(seq, 0.5, 6);
    let open = told.book.open_orders();
    let rows: Vec<OpenRow> = open.iter().map(OpenRow::of).collect();
    let dataset = open_orders::dataset(&rows, ColumnMeta::default(), &ColumnMeta::default());
    let dataset = dataset.unwrap();
    assert_eq!(values(&dataset, "filled"), [Some(3.5), Some(0.0)]);
    assert_eq!(values(&dataset, "remaining"), [Some(6.5), Some(5.0)]);
}

/// The stop that the book made for the order placed at `time`.
fn stop_of(told: &Told, time: i64) -> WorkingOrder {
    let mut open = told.book.open_orders().into_iter();
    open.find(|order| order.is_stop() && order.name.time.0 == time)
        .unwrap()
}

#[test]
fn a_moved_stop_counts_what_the_old_one_grew_by_since_the_row() {
    let mut told = Told::default();
    let entry = told.place(with_stop(order(1, 10.0)));
    told.fill(entry, 3.0, 5);
    told.fill(entry, 2.0, 6);
    let old = stop_of(&told, 1).name;
    // The user saw 3 when they moved the stop at 6, and 5 are held by now.
    let new = OrderRequest {
        name: OrderName {
            time: Timestamp(6),
            ..old
        },
        stop: Some(97.0),
        ..closing(6, -3.0)
    };
    told.follow(&Instruction::Replace { old, new }, 7);
    assert_eq!(
        told.open(),
        [(1, 5.0), (6, -5.0)],
        "none is left without it"
    );
}

#[test]
fn a_stop_that_grows_says_so_in_what_it_asked_for() {
    let mut told = Told::default();
    let entry = told.place(with_stop(order(1, 10.0)));
    told.fill(entry, 4.0, 5);
    let mut seqs = Vec::new();
    told.book
        .put_in_trading_order(WorkingOrder::is_stop, &mut seqs);
    told.book.rest(seqs[0], false, Timestamp(5), &mut told.news);
    told.fill(entry, 2.0, 6);
    told.fill(seqs[0], -1.0, 7);
    let rows = told.news.strategy.iter().map(|row| row.body);
    let of_stop = rows.filter(|row| row.order.closes);
    let of_stop: Vec<_> = of_stop
        .map(|row| (row.order.size, row.quantity, row.remaining))
        .collect();
    let (four, six) = (Some(-4.0), Some(-6.0));
    let grown = [(four, 0.0, -4.0), (six, 0.0, -6.0), (six, -1.0, -5.0)];
    assert_eq!(of_stop, grown);
}

#[test]
fn a_stop_whose_time_is_over_is_gone_once_its_target_sold_everything() {
    let mut told = Told::default();
    let other = told.place(order(0, 5.0));
    told.fill(other, 5.0, 0);
    let stop = OrderRequest {
        stop: Some(95.0),
        limit: None,
        exits: Exits {
            stop_loss: None,
            take_profit: Some(105.0),
        },
        ..closing(2, -2.0)
    };
    told.place(stop);
    let seq_of = |told: &Told, is_wanted: fn(&WorkingOrder) -> bool| {
        let mut seqs = Vec::new();
        told.book.put_in_trading_order(is_wanted, &mut seqs);
        seqs[0]
    };
    let its_stop = seq_of(&told, WorkingOrder::is_stop);
    told.book
        .end(its_stop, Reason::Expired, Timestamp(5), &mut told.news);
    let its_target = seq_of(&told, WorkingOrder::is_target);
    told.fill(its_target, -2.0, 5);
    move_at_5(&mut told, 6);
    assert_eq!(told.open(), []);
    let reasons = [(2, Reason::Expired), (5, Reason::Gone)];
    assert_eq!(told.reasons(), reasons, "nothing rests any more");
}

#[test]
fn a_stop_cancelled_after_its_time_can_be_moved_once_it_has_ended() {
    let mut told = Told::default();
    let held = told.place(order(1, 5.0));
    told.fill(held, 5.0, 1);
    let sale = told.place(OrderRequest {
        lifetime: Lifetime::Until(Timestamp(5)),
        ..closing(2, -1.0)
    });
    told.follow(&Instruction::Cancel(order(2, 1.0).name), 6);
    assert_eq!(
        told.reasons(),
        [],
        "its time is over, so nothing is cancelled"
    );
    told.book
        .end(sale, Reason::Expired, Timestamp(6), &mut told.news);
    move_at_5(&mut told, 7);
    assert_eq!(told.reasons(), [(2, Reason::Expired)]);
    assert_eq!(told.open(), [(5, -1.0)]);
}

#[test]
fn a_rewind_takes_back_what_stops_and_targets_did() {
    let mut told = Told::default();
    let both = Exits {
        stop_loss: Some(95.0),
        take_profit: Some(105.0),
    };
    let entry = told.place(OrderRequest {
        exits: both,
        ..order(1, 10.0)
    });
    told.fill(entry, 4.0, 5);
    let (mark, open) = (told.book.mark(), told.open());
    assert_eq!(open, [(1, 6.0), (1, -4.0), (1, -4.0)]);
    let steps = |told: &mut Told| {
        told.rows();
        told.fill(entry, 2.0, 6);
        let old = stop_of(told, 1).name;
        let new = OrderRequest {
            name: OrderName {
                time: Timestamp(6),
                ..old
            },
            stop: Some(97.0),
            ..closing(6, -4.0)
        };
        told.follow(&Instruction::Replace { old, new }, 7);
        let mut seqs = Vec::new();
        let is_moved = |order: &WorkingOrder| order.is_stop();
        told.book.put_in_trading_order(is_moved, &mut seqs);
        told.fill(seqs[0], -1.0, 8);
        told.fill(entry, 4.0, 9);
        (told.rows(), told.open(), told.book.position().to_bits())
    };
    let first = steps(&mut told);
    assert_eq!(first.1, [(1, -9.0), (6, -9.0)]);
    told.book.rewind_to(mark);
    assert_eq!(told.open(), open);
    assert_eq!(stop_of(&told, 1).stop, Some(95.0));
    assert_eq!(steps(&mut told), first, "it goes the same way again");
}

#[test]
fn a_rewind_and_a_replay_keep_how_old_each_stop_is() {
    let mut told = Told::default();
    let first = told.place(with_stop(order(1, 2.0)));
    let second = told.place(with_stop(order(2, 1.0)));
    let both_rest = told.book.mark();
    // What a sale of 1 leaves of the two stops.
    let sell = |told: &mut Told| {
        let sale = OrderRequest {
            limit: None,
            lifetime: Lifetime::AtOnce,
            ..closing(7, -1.0)
        };
        let seq = told.place(sale);
        told.fill(seq, -1.0, 7);
        told.open()
    };
    let cuts_the_first = [(1, -1.0), (2, -1.0)];
    let cuts_the_second = [(1, -2.0)];

    told.fill(second, 1.0, 5);
    told.fill(first, 2.0, 6);
    let both_filled = told.book.mark();
    assert_eq!(sell(&mut told), cuts_the_first, "it filled last");
    told.book.rewind_to(both_filled);
    assert_eq!(sell(&mut told), cuts_the_first, "once more");

    told.book.rewind_to(both_filled);
    let old = stop_of(&told, 2).name;
    let new = OrderRequest {
        name: OrderName {
            time: Timestamp(6),
            ..old
        },
        limit: None,
        stop: Some(96.0),
        ..closing(6, -1.0)
    };
    told.follow(&Instruction::Replace { old, new }, 6);
    let second_moved = [(1, -1.0), (6, -1.0)];
    let moved = told.book.mark();
    told.follow(&Instruction::Cancel(new.name), 6);
    told.book.rewind_to(moved);
    assert_eq!(sell(&mut told), second_moved, "a moved stop stays old");
    told.book.rewind_to(both_filled);
    assert_eq!(sell(&mut told), cuts_the_first, "the move is taken back");

    told.book.rewind_to(both_rest);
    told.fill(first, 2.0, 5);
    told.fill(second, 1.0, 6);
    assert_eq!(
        sell(&mut told),
        cuts_the_second,
        "now the other filled last"
    );
}

#[test]
fn an_order_that_closes_in_the_place_of_one_that_didnt_is_new() {
    let mut told = Told::default();
    let entry = told.place(order(1, 4.0));
    told.fill(entry, 4.0, 1);
    told.place(order(2, -2.0));
    told.place(closing(3, -2.0));
    let (old, new) = (order(2, -2.0).name, closing(4, -2.0));
    told.follow(&Instruction::Replace { old, new }, 4);
    assert_eq!(told.open(), [(3, -2.0), (4, -2.0)]);
    let sale = told.place(OrderRequest {
        limit: None,
        lifetime: Lifetime::AtOnce,
        ..closing(5, -1.0)
    });
    told.fill(sale, -1.0, 5);
    assert_eq!(told.open(), [(3, -2.0), (4, -1.0)]);
}
