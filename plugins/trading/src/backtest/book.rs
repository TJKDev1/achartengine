//! The orders a broker holds and the position they made, with the rules for placing, replacing,
//! cancelling and filling them (ADR 0049, ADR 0105).
//!
//! The book knows orders, trades, prices and times, and nothing of bars or an exchange. A broker
//! finds out when an order trades, and tells the book with [`Book::fill`], for a part of the order
//! or for all of it. Every rule on what follows from that is here, so that no broker needs a second
//! copy. The broker gives the book a row of the orders before any trade dated after it.
//!
//! The undo log is for the backtest, which goes back to a bar when a row before it changes. Only
//! [`Book::rewind_to`] reads it, so a broker that never goes back can drop it after each step.

use achart_core::Timestamp;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use core::cmp::Reverse;

use order::is_dust;
pub(super) use order::{
    End, Exits, Fill, FillBody, Instruction, Lifetime, Misfit, OrderName, Side, Source, Trade,
    WorkingOrder,
};

mod exits;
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

/// What the closing orders on one claim would close.
#[derive(Clone, Copy, Debug)]
pub(super) struct Claim {
    /// Whose orders they are.
    source: Source,
    pub(super) size: f64,
    /// Whether one of them is a stop.
    has_stop: bool,
}

/// What an order is cut down to, and why it ends if that is nothing.
#[derive(Clone, Copy, Debug)]
struct Cut {
    size: f64,
    end: End,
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
    price: Option<f64>,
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
    /// The market's last price, or `None` before the first one.
    price: Option<f64>,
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
            price: self.price,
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
        self.price = mark.price;
        self.parts.truncate(mark.parts_len);
    }

    /// The market trades at `price` now. The book uses it only to refuse a target that the market
    /// has already reached.
    pub(super) fn see_price(&mut self, price: f64) {
        self.price = Some(price);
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
            Some(cut) if !self.is_past_target(&order) => self.take_in(cut, time),
            Some(_) | None => self.refuse(order.name, time, news),
        }
    }

    /// Puts `order` in the place of the one called `old`, for what that one didn't fill at or after
    /// `order`'s time.
    ///
    /// It refuses `order` and leaves the old one alone if that one has ended, if the two are
    /// [unlike](Misfit::Unlike), or if `order` can't be placed as it is. If nothing is
    /// left to fill, it refuses `order` too. An old opening order then ends, since the user wants
    /// less than has filled, and an old closing one stays, so that no stop is lost.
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
            .and_then(|order| self.fit_in_place_of(seq, &old, order, time));
        if let Some(order) = placed {
            self.end(seq, End::Replaced, time, news);
            self.user_moved(&old, Some(&order), time);
            self.take_in(order, time);
            return;
        }
        if fits.err() == Some(Misfit::NothingLeft) && !old.closes {
            self.end(seq, End::Cancelled, time, news);
        }
        self.refuse(name, time, news);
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
        if let Some(seq) = self.find(name)
            && let Some(old) = self.end(seq, End::Cancelled, time, news)
        {
            self.user_moved(&old, None, time);
        }
    }

    /// Refuses the order called `name` at `time`, unless an order of its name came before.
    fn refuse(&mut self, name: OrderName, time: Timestamp, news: &mut News) {
        if self.names_seen.insert(name) {
            self.undo.push(Undo::Refused(name));
            news.tell(Fill::ended(time, name, End::Refused));
        }
    }

    /// Adds `order` to the working orders and returns its claim.
    fn insert(&mut self, mut order: WorkingOrder) -> usize {
        self.names_seen.insert(order.name);
        let seq = self.next_seq;
        let claim = *order.claim.get_or_insert(seq);
        self.next_seq += 1;
        self.working.insert(seq, order);
        self.undo.push(Undo::Placed {
            seq,
            name: order.name,
        });
        claim
    }

    /// Ends the working order at `seq`, with what is still open of it unfilled, and returns it.
    pub(super) fn end(
        &mut self,
        seq: usize,
        end: End,
        time: Timestamp,
        news: &mut News,
    ) -> Option<WorkingOrder> {
        let order = self.working.remove(&seq)?;
        self.undo.push(Undo::PutWorking { seq, order });
        news.tell(Fill::ended(time, order.name, end));
        Some(order)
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

    /// What the resting closing orders claim of the position at `time`, by claim. The orders on one
    /// claim would close the same, so it is as large as the largest of them.
    pub(super) fn claims(&self, time: Timestamp) -> BTreeMap<usize, Claim> {
        let mut claims = BTreeMap::new();
        let working = self.working.values();
        for order in working.filter(|order| order.claims_position(time)) {
            if let Some(claim) = order.claim {
                let claim: &mut Claim = claims.entry(claim).or_insert(Claim {
                    source: order.name.source,
                    size: 0.0,
                    has_stop: false,
                });
                claim.size = order.quantity.abs().max(claim.size);
                claim.has_stop |= order.is_stop();
            }
        }
        claims
    }

    /// What the resting closing orders of `sources` claim of the position at `time`, without the
    /// claim `except`.
    fn claimed(&self, sources: &[Source], except: Option<usize>, time: Timestamp) -> f64 {
        let claims = self.claims(time).into_iter();
        claims
            .filter(|&(id, claim)| sources.contains(&claim.source) && Some(id) != except)
            .map(|(_, claim)| claim.size)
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
    /// is nothing. It takes the place of an order on the claim `own`, if it has one.
    ///
    /// An order that rests may close only what no other claims.
    fn cut_to_free(
        &self,
        mut order: WorkingOrder,
        own: Option<usize>,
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
            self.held() - self.claimed(&[Source::Strategy, Source::Hand], own, time)
        };
        if self.is_nothing(free) {
            return None;
        }
        order.cut_to(free);
        Some(order)
    }

    /// Fills `queue` with the numbers of the working orders for which `has_news`, in the order they
    /// trade: first the closing orders that end at once, since they set the resting ones aside,
    /// then the others as they came, and the targets last, so that a stop fills if the price
    /// reaches both.
    pub(super) fn put_in_trading_order(
        &self,
        has_news: impl Fn(&WorkingOrder) -> bool,
        queue: &mut Vec<usize>,
    ) {
        let turn = |order: &WorkingOrder| {
            if order.closes && order.ends_at_once() {
                0
            } else if order.is_target() {
                2
            } else {
                1
            }
        };
        let mut as_they_came = true;
        queue.clear();
        for (&seq, order) in &self.working {
            if has_news(order) {
                as_they_came &= turn(order) == 1;
                queue.push(seq);
            }
        }
        if !as_they_came {
            queue.sort_by_key(|seq| self.working.get(seq).map_or(1, turn));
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

    /// Fills the order at `seq`, or a part of it, with `trade`, and does what follows:
    ///
    /// - What a stop sells comes off its target, and the other way round.
    /// - The closing orders end with the position, and claim no more than is left of it.
    /// - What an opening order opened gets its stop and its target, which count as placed now.
    pub(super) fn fill(&mut self, seq: usize, trade: Trade, time: Timestamp, news: &mut News) {
        let Some(order) = self.order(seq) else {
            return;
        };
        let own = order.claim.filter(|_| order.closes);
        let claimed = own.and_then(|claim| Some((claim, self.claims(time).get(&claim)?.size)));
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
        if let Some((claim, size)) = claimed {
            let size = size - trade.quantity.abs();
            let end = End::PartnerFilled;
            self.cut_claim(claim, Cut { size, end }, time, news);
        }
        let changed_side = before.is_sign_positive() != self.position.is_sign_positive();
        if self.is_nothing(self.position.abs()) || changed_side {
            self.end_closing_orders(time, news);
        } else {
            self.cut_claims(order.name.source, time, news);
        }
        if !order.closes {
            self.protect(&order, trade.quantity, time, news);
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
            self.end(seq, End::NothingLeft, time, news);
        }
    }

    /// Cuts the closing orders down to what is held at `time`, once an order of `trader`'s has
    /// filled.
    ///
    /// Those that rest are cut together, claim by claim, `trader`'s own first. Of each input's,
    /// those with a stop go last, so that what is left keeps its protection, and the newest first.
    /// Those that end at once are cut one by one to what each may close now.
    fn cut_claims(&mut self, trader: Source, time: Timestamp, news: &mut News) {
        let end = End::NothingLeft;
        let mut claims: Vec<_> = self.claims(time).into_iter().collect();
        claims.sort_by_key(|&(id, claim)| (claim.source != trader, claim.has_stop, Reverse(id)));
        let mut excess = claims.iter().map(|(_, claim)| claim.size).sum::<f64>() - self.held();
        for (claim, Claim { size, .. }) in claims {
            if self.is_nothing(excess) {
                break;
            }
            let left = Cut {
                size: size - excess,
                end,
            };
            self.cut_claim(claim, left, time, news);
            excess -= size;
        }
        let working = self.working.iter();
        let at_once: Vec<(usize, Source)> = working
            .filter(|(_, order)| order.closes && order.ends_at_once())
            .map(|(&seq, order)| (seq, order.name.source))
            .collect();
        for (seq, source) in at_once {
            let size = self.free_at_once(source, time);
            self.cut(seq, Cut { size, end }, time, news);
        }
    }

    /// Cuts each closing order on `claim`.
    fn cut_claim(&mut self, claim: usize, cut: Cut, time: Timestamp, news: &mut News) {
        let working = self.working.iter();
        let orders: Vec<usize> = working
            .filter(|(_, order)| order.closes && order.claim == Some(claim))
            .map(|(&seq, _)| seq)
            .collect();
        for seq in orders {
            self.cut(seq, cut, time, news);
        }
    }

    /// Cuts the order at `seq`, and ends it if nothing is left of it.
    fn cut(&mut self, seq: usize, Cut { size, end }: Cut, time: Timestamp, news: &mut News) {
        let Some(mut order) = self.order(seq) else {
            return;
        };
        if self.is_nothing(size) {
            self.end(seq, end, time, news);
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
