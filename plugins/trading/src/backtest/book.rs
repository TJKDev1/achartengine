//! The orders a broker holds and the position they made, with the rules for placing, replacing,
//! cancelling and filling them (ADR 0049, ADR 0105).
//!
//! The book knows orders, fills and prices, and nothing of bars or an exchange. A broker finds out
//! when an order fills, and tells the book with [`Book::fill`], for a part of the order or for all
//! of it. Every rule on what follows from that is here, so that no broker needs a second copy.
//!
//! Every change goes into an undo log, so a backtest can go back to any bar.

use achart_core::Timestamp;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use core::cmp::Reverse;

use order::is_dust;
pub(super) use order::{
    Fill, FillBody, Instruction, Lifetime, OrderName, Side, Source, WorkingOrder,
};

mod order;

/// One value for the strategy's orders and one for those placed by hand.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct BySource<T> {
    pub(super) strategy: T,
    pub(super) hand: T,
}

impl<T> BySource<T> {
    pub(super) fn get(&self, source: Source) -> &T {
        match source {
            Source::Strategy => &self.strategy,
            Source::Hand => &self.hand,
        }
    }

    pub(super) fn get_mut(&mut self, source: Source) -> &mut T {
        match source {
            Source::Strategy => &mut self.strategy,
            Source::Hand => &mut self.hand,
        }
    }
}

/// The rows a broker writes about its orders, each where the order's own input is answered.
pub(super) type News = BySource<Vec<Fill>>;

impl News {
    fn tell(&mut self, fill: Fill) {
        self.get_mut(fill.body.name.source).push(fill);
    }
}

/// One reversible change of a [`Book`].
#[derive(Clone, Copy, Debug)]
enum Undo {
    /// An order's name entered `names_seen` without entering `working` (refused).
    Refused(OrderName),
    /// An order entered `working` at `seq` and its name entered `names_seen`.
    Placed { seq: usize, name: OrderName },
    /// The working order at `seq` was removed or changed. Before, it was `order`.
    PutWorking { seq: usize, order: WorkingOrder },
}

/// What a [`Book`] can't work out from its undo log.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Mark {
    position: f64,
    cash: f64,
    is_flat: bool,
    undo_len: usize,
}

/// The orders a broker has taken in, the position and the cash.
#[derive(Clone, Debug, Default)]
pub(super) struct Book {
    /// Next placement sequence number, keeping `working` in placement order.
    next_seq: usize,
    /// The names of every order taken in, so a second order with one of them is skipped.
    names_seen: BTreeSet<OrderName>,
    /// The orders taken in that haven't ended, in placement order.
    working: BTreeMap<usize, WorkingOrder>,
    position: f64,
    /// Whether the last fill left no more of the position than rounding does.
    is_flat: bool,
    /// What the fills brought in, less what they paid.
    cash: f64,
    undo: Vec<Undo>,
}

impl Book {
    pub(super) fn position(&self) -> f64 {
        self.position
    }

    pub(super) fn cash(&self) -> f64 {
        self.cash
    }

    /// The orders that can still fill, sorted by name.
    pub(super) fn open_orders(&self) -> Vec<WorkingOrder> {
        let mut open: Vec<WorkingOrder> = self.working.values().copied().collect();
        open.sort_unstable_by_key(|order| order.name);
        open
    }

    /// Where the book is now, for [`rewind_to`](Self::rewind_to).
    pub(super) fn mark(&self) -> Mark {
        Mark {
            position: self.position,
            cash: self.cash,
            is_flat: self.is_flat,
            undo_len: self.undo.len(),
        }
    }

    /// Takes back every change since `mark`, or all of them for [`Mark::default`].
    pub(super) fn rewind_to(&mut self, mark: Mark) {
        while self.undo.len() > mark.undo_len {
            match self.undo.pop() {
                Some(Undo::Refused(name)) => {
                    self.names_seen.remove(&name);
                }
                Some(Undo::Placed { seq, name }) => {
                    self.working.remove(&seq);
                    self.names_seen.remove(&name);
                    self.next_seq = seq;
                }
                Some(Undo::PutWorking { seq, order }) => {
                    self.working.insert(seq, order);
                }
                None => return,
            }
        }
        self.position = mark.position;
        self.cash = mark.cash;
        self.is_flat = mark.is_flat;
    }

    /// Does at `time` what a row of the orders asks.
    pub(super) fn follow(&mut self, instruction: &Instruction, time: Timestamp, news: &mut News) {
        match *instruction {
            Instruction::Place(order) => self.place(order, time, news),
            Instruction::Replace { old, order } => self.replace(old, order, time, news),
            Instruction::Cancel(name) => self.cancel(name, time, news),
            Instruction::Refuse(name) => self.refuse(name, time, news),
        }
    }

    /// Takes `order` in, unless an order of its name came before.
    fn place(&mut self, order: WorkingOrder, time: Timestamp, news: &mut News) {
        if self.names_seen.contains(&order.name) {
            return;
        }
        match self.cut_to_held(order, None) {
            Some(order) => self.insert(order),
            None => self.refuse(order.name, time, news),
        }
    }

    /// Puts `order` in the place of the one called `old`, for what that one didn't fill at or after
    /// `order`'s time.
    ///
    /// It refuses `order` and leaves the old one alone if that one has ended, if the two trade
    /// different ways, or if `order` only closes and nothing is there for it. If nothing is left to
    /// fill, it refuses `order` too. An old opening order then ends, since the user wants less than has
    /// filled, and an old closing one stays, so that no stop is lost.
    fn replace(&mut self, old: OrderName, order: WorkingOrder, time: Timestamp, news: &mut News) {
        if self.names_seen.contains(&order.name) {
            return;
        }
        let name = order.name;
        let found = self.find(old).and_then(|seq| Some((seq, self.order(seq)?)));
        let Some((seq, old)) = found.filter(|(_, old)| old.side == order.side) else {
            self.refuse(name, time, news);
            return;
        };
        let left = order.in_place_of(&old);
        let placed = left.and_then(|order| self.cut_to_held(order, Some(seq)));
        if placed.is_some() || (left.is_none() && !old.closes) {
            self.end(seq, time, news);
        }
        match placed {
            Some(order) => self.insert(order),
            None => self.refuse(name, time, news),
        }
    }

    /// Closes the order called `name` at `time` if it is working.
    fn cancel(&mut self, name: OrderName, time: Timestamp, news: &mut News) {
        if let Some(seq) = self.find(name) {
            self.end(seq, time, news);
        }
    }

    /// Refuses the order called `name` at `time`, unless an order of its name came before.
    fn refuse(&mut self, name: OrderName, time: Timestamp, news: &mut News) {
        if self.names_seen.insert(name) {
            self.undo.push(Undo::Refused(name));
            news.tell(Fill::closed(time, name));
        }
    }

    fn insert(&mut self, order: WorkingOrder) {
        self.names_seen.insert(order.name);
        let seq = self.next_seq;
        self.next_seq += 1;
        self.working.insert(seq, order);
        self.undo.push(Undo::Placed {
            seq,
            name: order.name,
        });
    }

    /// Ends the working order at `seq`, with what is still open of it unfilled.
    pub(super) fn end(&mut self, seq: usize, time: Timestamp, news: &mut News) {
        if let Some(order) = self.working.remove(&seq) {
            self.undo.push(Undo::PutWorking { seq, order });
            news.tell(Fill::closed(time, order.name));
        }
    }

    fn find(&self, name: OrderName) -> Option<usize> {
        self.working
            .iter()
            .find_map(|(&seq, order)| (order.name == name).then_some(seq))
    }

    /// How much is held, without its sign.
    fn held(&self) -> f64 {
        if self.is_flat {
            0.0
        } else {
            self.position.abs()
        }
    }

    /// `order`, cut down to what it may close if it is a closing order, or `None` if that is
    /// nothing. The working order at `replaced` makes room for it.
    ///
    /// An order for one bar sets aside those that rest, so it may close all that is held. A
    /// strategy's leaves what the user's own orders claim. An order that rests may close only what no
    /// other claims.
    fn cut_to_held(
        &self,
        mut order: WorkingOrder,
        replaced: Option<usize>,
    ) -> Option<WorkingOrder> {
        if !order.closes {
            return Some(order);
        }
        if order.quantity.is_sign_positive() == self.position.is_sign_positive() {
            return None;
        }
        let held = self.held();
        let claimed: f64 = self
            .working
            .iter()
            .filter(|&(&seq, claim)| {
                let in_the_way = if order.is_for_one_bar() {
                    order.name.source == Source::Strategy && claim.name.source == Source::Hand
                } else {
                    true
                };
                in_the_way && claim.rests_to_close() && Some(seq) != replaced
            })
            .map(|(_, claim)| claim.quantity.abs())
            .sum();
        let free = held - claimed;
        if is_dust(free, held) {
            return None;
        }
        order.cut_to(free);
        Some(order)
    }

    /// Puts the working orders for which `has_news` into `order`, by the numbers that name them here,
    /// in the order they trade. A closing order for one bar goes first, since it sets aside the
    /// orders that rest. The others go in the order they came.
    pub(super) fn put_in_trading_order(
        &self,
        has_news: impl Fn(&WorkingOrder) -> bool,
        order: &mut Vec<usize>,
    ) {
        let sets_aside = |working: &WorkingOrder| working.closes && working.is_for_one_bar();
        let mut one_goes_first = false;
        order.clear();
        for (&seq, working) in &self.working {
            if has_news(working) {
                one_goes_first |= sets_aside(working);
                order.push(seq);
            }
        }
        if one_goes_first {
            order.sort_by_key(|seq| !self.working.get(seq).is_some_and(sets_aside));
        }
    }

    /// The working order at `seq`, or `None` once it has ended.
    pub(super) fn order(&self, seq: usize) -> Option<WorkingOrder> {
        self.working.get(&seq).copied()
    }

    /// The order at `seq` rests at `time`, and the price has reached its stop if `stop_reached`. The
    /// first time, it writes a row that says so.
    pub(super) fn rest(
        &mut self,
        seq: usize,
        stop_reached: bool,
        time: Timestamp,
        news: &mut News,
    ) {
        let Some(before) = self.order(seq) else {
            return;
        };
        if !before.answered {
            news.tell(Fill::resting(time, &before));
        }
        if !before.answered || before.stop_reached != stop_reached {
            self.put(
                seq,
                WorkingOrder {
                    answered: true,
                    stop_reached,
                    ..before
                },
            );
        }
    }

    /// Fills `quantity` of the order at `seq` at `price`, with the order's sign, and does what
    /// follows for the closing orders: they end with the position, and claim no more than is left
    /// of it.
    pub(super) fn fill(
        &mut self,
        seq: usize,
        (quantity, price): (f64, f64),
        time: Timestamp,
        news: &mut News,
    ) {
        let Some(order) = self.order(seq) else {
            return;
        };
        let rest = order.after_fill(quantity, time);
        if let Some(rest) = rest {
            self.put(seq, rest);
        } else {
            self.working.remove(&seq);
            self.undo.push(Undo::PutWorking { seq, order });
        }
        let before = self.position;
        self.position += quantity;
        self.cash -= quantity * price;
        self.is_flat = is_dust(self.position.abs(), before.abs().max(quantity.abs()));
        let remaining = rest.map_or(0.0, |rest| rest.quantity);
        news.tell(Fill::filled(time, order.name, (quantity, price), remaining));
        let changed_side = before.is_sign_positive() != self.position.is_sign_positive();
        if self.is_flat || changed_side {
            self.end_closing_orders(time, news);
        } else {
            self.cut_claims(order.name.source, time, news);
        }
    }

    /// Ends every order that only closes, since what it would close is gone.
    fn end_closing_orders(&mut self, time: Timestamp, news: &mut News) {
        let closing: Vec<usize> = self
            .working
            .iter()
            .filter_map(|(&seq, order)| order.closes.then_some(seq))
            .collect();
        for seq in closing {
            self.end(seq, time, news);
        }
    }

    /// Cuts the closing orders down to what is held, if an order of `seller`'s closed a part of it:
    /// `seller`'s own first. Of each input's, those with a stop price go last, so that what is left
    /// keeps its protection, and the newest first.
    fn cut_claims(&mut self, seller: Source, time: Timestamp, news: &mut News) {
        let held = self.held();
        let mut claims: Vec<(usize, WorkingOrder)> = self
            .working
            .iter()
            .filter(|(_, order)| order.closes)
            .map(|(&seq, &order)| (seq, order))
            .collect();
        claims.sort_by_key(|&(seq, order)| {
            let is_others = order.name.source != seller;
            (is_others, order.stop.is_some(), Reverse(seq))
        });
        let resting = claims.iter().filter(|(_, order)| order.rests_to_close());
        let claimed: f64 = resting.map(|(_, order)| order.quantity.abs()).sum();
        let mut excess = claimed - held;
        for (seq, order) in claims {
            let size = order.quantity.abs();
            if !order.rests_to_close() {
                // It sets the others aside, so it only has to fit what is held.
                self.cut(seq, held, time, news);
            } else if !is_dust(excess, held) {
                self.cut(seq, (size - excess).max(0.0), time, news);
                excess -= size;
            }
        }
    }

    /// Cuts the order at `seq` down to `size`, and ends it if that is nothing.
    fn cut(&mut self, seq: usize, size: f64, time: Timestamp, news: &mut News) {
        let Some(mut order) = self.order(seq) else {
            return;
        };
        if is_dust(size, self.held()) {
            self.end(seq, time, news);
        } else if size < order.quantity.abs() {
            order.cut_to(size);
            if order.answered {
                news.tell(Fill::resting(time, &order));
            }
            self.put(seq, order);
        }
    }

    /// Changes the working order at `seq` to `order`.
    fn put(&mut self, seq: usize, order: WorkingOrder) {
        if let Some(before) = self.working.insert(seq, order) {
            self.undo.push(Undo::PutWorking { seq, order: before });
        }
    }
}

#[cfg(test)]
mod tests;
