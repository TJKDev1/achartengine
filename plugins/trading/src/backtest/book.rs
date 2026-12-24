//! The orders a broker holds and the position they made, with the rules for placing, replacing,
//! cancelling and filling them (ADR 0049, ADR 0105).
//!
//! The book knows orders, trades and times, and nothing of bars or an exchange. A broker finds out
//! when an order trades, and tells the book with [`Book::fill`], for a part of the order or for all
//! of it. Every rule on what follows from that is here, so that no broker needs a second copy. The
//! broker gives the book a row of the orders before any trade dated after it.
//!
//! The undo log is for the backtest, which goes back to a bar when a row before it changes. Only
//! [`Book::rewind_to`] reads it, so a broker that never goes back can drop it after each step.

use achart_core::Timestamp;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use core::cmp::Reverse;

use order::is_dust;
pub(super) use order::{
    Fill, FillBody, Instruction, Lifetime, Misfit, OrderName, Side, Source, Trade, WorkingOrder,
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

/// A trade that filled a part of the order at `seq`, and left the rest open.
#[derive(Clone, Copy, Debug)]
struct Part {
    seq: usize,
    time: Timestamp,
    quantity: f64,
}

/// What a [`Book`] can't work out from its undo log.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Mark {
    position: f64,
    largest: f64,
    cash: f64,
    parts_len: usize,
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
    /// The largest the position has been, without its sign, since there was none. Rounding leaves a
    /// part of this, and not of what was held last.
    largest: f64,
    /// What the trades brought in, less what they paid.
    cash: f64,
    /// Every trade that filled a part of an order, for a replacement dated before some of them.
    parts: Vec<Part>,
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
            largest: self.largest,
            cash: self.cash,
            parts_len: self.parts.len(),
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
        self.largest = mark.largest;
        self.cash = mark.cash;
        self.parts.truncate(mark.parts_len);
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
        match self.cut_to_free(order, None, time) {
            Some(order) => self.insert(order),
            None => self.refuse(order.name, time, news),
        }
    }

    /// Puts `order` in the place of the one called `old`, for what that one didn't fill at or after
    /// `order`'s time.
    ///
    /// It refuses `order` and leaves the old one alone if that one has ended, if the two are
    /// [unlike](Misfit::Unlike), or if `order` only closes and nothing is there for it. If nothing
    /// is left to fill, it refuses `order` too. An old opening order then ends, since the user
    /// wants less than has filled, and an old closing one stays, so that no stop is lost.
    fn replace(&mut self, old: OrderName, order: WorkingOrder, time: Timestamp, news: &mut News) {
        let name = order.name;
        if self.names_seen.contains(&name) {
            return;
        }
        let found = self.find(old).and_then(|seq| Some((seq, self.order(seq)?)));
        let Some((seq, old)) = found else {
            self.refuse(name, time, news);
            return;
        };
        let fits = order.in_place_of(&old, self.filled_since(seq, name.time));
        let placed = fits
            .ok()
            .and_then(|order| self.cut_to_free(order, Some(seq), time));
        let has_filled_enough = fits.err() == Some(Misfit::NothingLeft) && !old.closes;
        if placed.is_some() || has_filled_enough {
            self.end(seq, time, news);
        }
        match placed {
            Some(order) => self.insert(order),
            None => self.refuse(name, time, news),
        }
    }

    /// How much of the order at `seq` filled at or after `time`, with its sign.
    fn filled_since(&self, seq: usize, time: Timestamp) -> f64 {
        let parts = self.parts.iter();
        parts
            .filter(|part| part.seq == seq && part.time >= time)
            .map(|part| part.quantity)
            .sum()
    }

    /// Cancels the order called `name` at `time` if it is working.
    fn cancel(&mut self, name: OrderName, time: Timestamp, news: &mut News) {
        if let Some(seq) = self.find(name) {
            self.end(seq, time, news);
        }
    }

    /// Refuses the order called `name` at `time`, unless an order of its name came before.
    fn refuse(&mut self, name: OrderName, time: Timestamp, news: &mut News) {
        if self.names_seen.insert(name) {
            self.undo.push(Undo::Refused(name));
            news.tell(Fill::ended(time, name));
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
            news.tell(Fill::ended(time, order.name));
        }
    }

    fn find(&self, name: OrderName) -> Option<usize> {
        self.working
            .iter()
            .find_map(|(&seq, order)| (order.name == name).then_some(seq))
    }

    /// Whether `size` is no more of the position than rounding leaves.
    fn is_nothing(&self, size: f64) -> bool {
        is_dust(size, self.largest)
    }

    /// How much is held, without its sign.
    fn held(&self) -> f64 {
        let size = self.position.abs();
        if self.is_nothing(size) { 0.0 } else { size }
    }

    /// What the resting closing orders of `sources` claim of the position at `time`, without the
    /// order at `except`.
    fn claimed(&self, sources: &[Source], except: Option<usize>, time: Timestamp) -> f64 {
        let working = self.working.iter();
        working
            .filter(|&(&seq, order)| {
                let is_counted = sources.contains(&order.name.source) && Some(seq) != except;
                is_counted && order.claims_position(time)
            })
            .map(|(_, order)| order.quantity.abs())
            .sum()
    }

    /// How much an order of `source`'s that ends at once may close at `time`. It sets aside the
    /// orders that rest, except that a strategy's leaves what the user's own orders claim.
    fn free_at_once(&self, source: Source, time: Timestamp) -> f64 {
        let spared: &[Source] = match source {
            Source::Strategy => &[Source::Hand],
            Source::Hand => &[],
        };
        self.held() - self.claimed(spared, None, time)
    }

    /// `order`, cut down to what it may close at `time` if it is a closing order, or `None` if that
    /// is nothing. The working order at `replaced` makes room for it.
    ///
    /// An order that rests may close only what no other claims.
    fn cut_to_free(
        &self,
        mut order: WorkingOrder,
        replaced: Option<usize>,
        time: Timestamp,
    ) -> Option<WorkingOrder> {
        if !order.closes {
            return Some(order);
        }
        if order.quantity.is_sign_positive() == self.position.is_sign_positive() {
            return None;
        }
        let free = if order.ends_at_once() {
            self.free_at_once(order.name.source, time)
        } else {
            self.held() - self.claimed(&[Source::Strategy, Source::Hand], replaced, time)
        };
        if self.is_nothing(free) {
            return None;
        }
        order.cut_to(free);
        Some(order)
    }

    /// Fills `queue` with the numbers of the working orders for which `has_news`, in the order they
    /// trade: first the closing orders that end at once, since they set the resting ones aside, and
    /// then the others as they came.
    pub(super) fn put_in_trading_order(
        &self,
        has_news: impl Fn(&WorkingOrder) -> bool,
        queue: &mut Vec<usize>,
    ) {
        let sets_aside = |order: &WorkingOrder| order.closes && order.ends_at_once();
        let mut one_goes_first = false;
        queue.clear();
        for (&seq, order) in &self.working {
            if has_news(order) {
                one_goes_first |= sets_aside(order);
                queue.push(seq);
            }
        }
        if one_goes_first {
            queue.sort_by_key(|seq| !self.working.get(seq).is_some_and(sets_aside));
        }
    }

    /// The working order at `seq`, or `None` once it has ended.
    pub(super) fn order(&self, seq: usize) -> Option<WorkingOrder> {
        self.working.get(&seq).copied()
    }

    /// The order at `seq` rests at `time`, and the price has reached its stop if `stop_reached`.
    /// The first time, it writes a row that says so.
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

    /// Fills the order at `seq`, or a part of it, with `trade`, and does what follows for the
    /// closing orders: they end with the position, and claim no more than is left of it.
    pub(super) fn fill(&mut self, seq: usize, trade: Trade, time: Timestamp, news: &mut News) {
        let Some(order) = self.order(seq) else {
            return;
        };
        let rest = order.after_fill(trade.quantity);
        if let Some(rest) = rest {
            self.put(seq, rest);
            self.parts.push(Part {
                seq,
                time,
                quantity: trade.quantity,
            });
        } else {
            self.working.remove(&seq);
            self.undo.push(Undo::PutWorking { seq, order });
        }
        let was_none = self.held() == 0.0;
        let before = self.position;
        self.position += trade.quantity;
        self.cash -= trade.quantity * trade.price;
        let largest = if was_none { 0.0 } else { self.largest };
        self.largest = largest.max(before.abs()).max(self.position.abs());
        let remaining = rest.map_or(0.0, |rest| rest.quantity);
        news.tell(Fill::filled(time, order.name, trade, remaining));
        let changed_side = before.is_sign_positive() != self.position.is_sign_positive();
        if self.is_nothing(self.position.abs()) || changed_side {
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

    /// Cuts the closing orders down to what is held at `time`, once an order of `trader`'s has
    /// filled.
    ///
    /// Those that rest are cut together, `trader`'s own first. Of each input's, those with a stop
    /// price go last, so that what is left keeps its protection, and the newest first. Those that
    /// end at once are cut one by one to what each may close now.
    fn cut_claims(&mut self, trader: Source, time: Timestamp, news: &mut News) {
        let mut closing: Vec<(usize, WorkingOrder)> = self
            .working
            .iter()
            .filter(|(_, order)| order.closes)
            .map(|(&seq, &order)| (seq, order))
            .collect();
        if closing.is_empty() {
            return;
        }
        closing.sort_by_key(|&(seq, order)| {
            let is_others = order.name.source != trader;
            (is_others, order.stop.is_some(), Reverse(seq))
        });
        let both = [Source::Strategy, Source::Hand];
        let mut excess = self.claimed(&both, None, time) - self.held();
        for (seq, order) in &closing {
            if order.claims_position(time) && !self.is_nothing(excess) {
                let size = order.quantity.abs();
                self.cut(*seq, size - excess, time, news);
                excess -= size;
            }
        }
        for (seq, order) in closing {
            if order.ends_at_once() {
                let free = self.free_at_once(order.name.source, time);
                self.cut(seq, free, time, news);
            }
        }
    }

    /// Cuts the order at `seq` down to `size`, and ends it if that is nothing.
    fn cut(&mut self, seq: usize, size: f64, time: Timestamp, news: &mut News) {
        let Some(mut order) = self.order(seq) else {
            return;
        };
        if self.is_nothing(size) {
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
