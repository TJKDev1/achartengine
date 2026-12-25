//! The orders a broker holds and the position they made, with the rules for placing, replacing,
//! cancelling and filling them (ADR 0049, ADR 0105).
//!
//! The book knows orders, trades, prices and times, and nothing of bars or an exchange. A broker
//! finds out when an order trades, and tells the book with [`Book::fill`], for a part of the order
//! or for all of it. Every rule on what follows from that is here, so that no broker needs a second
//! copy.
//!
//! Times never go back from one call to the next. But a row of the orders may be older than trades
//! that came before it, since a user can move an order while it fills. So a replacement counts what
//! changed of the old order since the row's own time.
//!
//! The undo log is for the backtest, which goes back to a bar when a row before it changes. Only
//! [`Book::rewind_to`] reads it, so a broker that never goes back can drop it after each step.

use achart_core::Timestamp;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use core::cmp::Reverse;

pub(super) use order::{
    Asked, ClaimId, Exits, Fill, FillBody, Instruction, Lifetime, OrderName, OrderRequest, Reason,
    Roots, Side, Source, Told, Trade, WorkingOrder, same_bits,
};
use order::{cut_down, is_dust};

mod exits;
mod order;
mod replacing;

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
        self.get_mut(fill.body.order.name.source).push(fill);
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
    /// How old the oldest of them is.
    since: usize,
}

/// What an order is cut down to, and why it ends if that is nothing.
#[derive(Clone, Copy, Debug)]
struct Cut {
    size: f64,
    end: Reason,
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

/// A trade that filled an order or a part of it, or a part that a stop or a target grew by. A row
/// that replaces an order counts those since its own time.
#[derive(Clone, Copy, Debug)]
struct Part {
    /// The first order in the row of replacements that the order is in.
    first: usize,
    claim: ClaimId,
    time: Timestamp,
    /// What it took off what is open, with the order's sign. What the order grew by has the other
    /// sign.
    quantity: f64,
    /// If a closing order filled, what those on its claim would have closed before that.
    claimed: Option<f64>,
}

/// A closing order that ended only because its time was over. A row may still replace it if the
/// order could fill at the row's time.
#[derive(Clone, Copy, Debug)]
struct Expired {
    time: Timestamp,
    seq: usize,
    order: WorkingOrder,
    /// Whether a row has replaced it since.
    is_replaced: bool,
}

/// What a [`Book`] can't work out from its undo log.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Mark {
    position: f64,
    average: Option<f64>,
    largest: f64,
    cash: f64,
    price: Option<f64>,
    parts_len: usize,
    expired_len: usize,
    first_expired: usize,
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
    /// What each unit held cost on average, or `None` while nothing is held.
    average: Option<f64>,
    /// The largest the position has been, without its sign, since there was none. Rounding leaves a
    /// part of this, and not of what was held last.
    largest: f64,
    /// What the trades brought in, less what they paid.
    cash: f64,
    /// The market's last price, or `None` before the first one.
    price: Option<f64>,
    /// Every fill, and what the stops and targets grew by, for a replacement dated before some of
    /// it. Nothing trims it, so a broker that runs for long has to drop those that are older than
    /// any row it can still get.
    parts: Vec<Part>,
    /// The closing orders whose time was over, in the order they ended.
    expired: Vec<Expired>,
    /// Where in `expired` those of this position start.
    first_expired: usize,
    undo: Vec<Undo>,
}

impl Book {
    pub(super) fn position(&self) -> f64 {
        self.position
    }

    pub(super) fn cash(&self) -> f64 {
        self.cash
    }

    /// What each unit held cost on average, or `None` while nothing is held.
    pub(super) fn average(&self) -> Option<f64> {
        self.average
    }

    /// The part of the position that none of the open orders is there to close, with its sign.
    ///
    /// A closing order that ends at once and waits for a price counts here too, though it claims
    /// nothing from the others.
    pub(super) fn free(&self) -> f64 {
        let claims = self.claims_of(|order| order.closes).into_values();
        let free = self.held() - claims.map(|claim| claim.size).sum::<f64>();
        if self.is_nothing(free) {
            0.0
        } else {
            free.copysign(self.position)
        }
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
            average: self.average,
            largest: self.largest,
            cash: self.cash,
            price: self.price,
            parts_len: self.parts.len(),
            expired_len: self.expired.len(),
            first_expired: self.first_expired,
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
        self.average = mark.average;
        self.largest = mark.largest;
        self.cash = mark.cash;
        self.price = mark.price;
        self.parts.truncate(mark.parts_len);
        self.expired.truncate(mark.expired_len);
        self.first_expired = mark.first_expired;
    }

    /// The market trades at `price` now. The book uses it only to refuse a target that the market
    /// has already reached.
    pub(super) fn see_price(&mut self, price: f64) {
        self.price = Some(price);
    }

    /// Does at `time` what a row of the orders asks.
    pub(super) fn follow(&mut self, instruction: &Instruction, time: Timestamp, news: &mut News) {
        match *instruction {
            Instruction::Place(request) => self.place(request, time, news),
            Instruction::Replace { old, new } => self.replace(old, new, time, news),
            Instruction::Cancel(name) => self.cancel(name, time, news),
            Instruction::Refuse { order, replaces } => {
                let order = self.as_refused(order, replaces, time);
                self.refuse(order, Reason::Invalid, time, news);
            }
        }
    }

    /// Takes in the order that `request` asks for, unless one of its name came before.
    fn place(&mut self, request: OrderRequest, time: Timestamp, news: &mut News) {
        if self.names_seen.contains(&request.name) {
            return;
        }
        let placed = if self.may_have_its_exits(&request) {
            self.cut_to_free(request, None, time)
        } else {
            Err(Reason::Invalid)
        };
        let reason = match placed {
            Ok(request) => {
                self.take_in(request, Roots::none(self.next_seq), time);
                return;
            }
            Err(Reason::NothingFree) if request.lifetime.is_over(time) => Reason::Expired,
            Err(reason) => reason,
        };
        let refused = self.as_refused(request.asked(), None, time);
        self.refuse(refused, reason, time, news);
    }

    /// Cancels the order called `name` at `time` if it is working.
    ///
    /// It leaves a closing order whose time is over alone, as if that had ended already. So a later
    /// row can still move it, whether or not the broker has ended it yet.
    fn cancel(&mut self, name: OrderName, time: Timestamp, news: &mut News) {
        let Some(seq) = self.find(name) else {
            return;
        };
        let has_ended = |order: &WorkingOrder| order.closes && order.is_over(time);
        if self.order(seq).is_some_and(|order| has_ended(&order)) {
            return;
        }
        if let Some(old) = self.end(seq, Reason::Cancelled, time, news) {
            self.update_later_parts(&old, None, time);
        }
    }

    /// Refuses `order` at `time` for this `reason`, unless an order of its name came before.
    fn refuse(&mut self, order: Asked, reason: Reason, time: Timestamp, news: &mut News) {
        if self.names_seen.insert(order.name) {
            self.undo.push(Undo::Refused(order.name));
            news.tell(Fill::ended(time, order, reason));
        }
    }

    /// Adds `order` to the working orders, with the next number.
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

    /// Ends the working order at `seq` for this `reason`, with what is still open of it unfilled,
    /// and returns it.
    pub(super) fn end(
        &mut self,
        seq: usize,
        reason: Reason,
        time: Timestamp,
        news: &mut News,
    ) -> Option<WorkingOrder> {
        let order = self.working.remove(&seq)?;
        self.undo.push(Undo::PutWorking { seq, order });
        news.tell(Fill::ended(time, order.asked(), reason));
        if reason == Reason::Expired && order.closes {
            self.expired.push(Expired {
                time,
                seq,
                order,
                is_replaced: false,
            });
        }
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
        self.position.abs()
    }

    /// What the resting closing orders claim of the position at `time`, by claim.
    pub(super) fn claims(&self, time: Timestamp) -> BTreeMap<ClaimId, Claim> {
        self.claims_of(|order| order.claims_position(time))
    }

    /// What the working orders that `is_counted` claim, by claim. The orders on one claim would
    /// close the same, so it is as large as the largest of them.
    fn claims_of(&self, is_counted: impl Fn(&WorkingOrder) -> bool) -> BTreeMap<ClaimId, Claim> {
        let mut claims = BTreeMap::new();
        for order in self.working.values().filter(|order| is_counted(order)) {
            let claim: &mut Claim = claims.entry(order.roots.claim).or_insert(Claim {
                source: order.name.source,
                size: 0.0,
                has_stop: false,
                since: order.roots.since,
            });
            claim.size = order.quantity.abs().max(claim.size);
            claim.has_stop |= order.is_stop();
            claim.since = order.roots.since.min(claim.since);
        }
        claims
    }

    /// How much an order of `source`'s that ends at once may close at `time`. It sets aside the
    /// orders that rest, except that a strategy's leaves what those placed by hand claim.
    fn free_at_once(&self, source: Source, time: Timestamp) -> f64 {
        let spared: f64 = match source {
            Source::Strategy => {
                let claims = self.claims(time).into_values();
                let of_hand = claims.filter(|claim| claim.source == Source::Hand);
                of_hand.map(|claim| claim.size).sum()
            }
            Source::Hand => 0.0,
        };
        self.held() - spared
    }

    /// How much an order that rests may close at `time`: what no other claims. It takes the place
    /// of an order on the claim `own`, if it has one.
    fn free_at_rest(&self, own: Option<ClaimId>, time: Timestamp) -> f64 {
        let claims = self.claims(time).into_iter();
        let others = claims.filter(|&(id, _)| Some(id) != own);
        self.held() - others.map(|(_, claim)| claim.size).sum::<f64>()
    }

    /// `request`, cut down to what it may close at `time` if it is a closing order, or the reason
    /// to refuse it if that is nothing. It takes the place of an order on the claim `own`, if it
    /// has one.
    fn cut_to_free(
        &self,
        mut request: OrderRequest,
        own: Option<ClaimId>,
        time: Timestamp,
    ) -> Result<OrderRequest, Reason> {
        if !request.closes {
            return Ok(request);
        }
        if request.quantity.is_sign_positive() == self.position.is_sign_positive() {
            return Err(Reason::NothingFree);
        }
        let free = if request.ends_at_once() {
            self.free_at_once(request.name.source, time)
        } else {
            self.free_at_rest(own, time)
        };
        if self.is_nothing(free) {
            return Err(Reason::NothingFree);
        }
        // What rounding took off is no cut.
        request.is_cut = !self.is_nothing(request.quantity.abs() - free);
        request.quantity = cut_down(request.quantity, free);
        Ok(request)
    }

    /// Fills `queue` with the numbers of the working orders for which `has_news`, in the order they
    /// trade: first the closing orders that end at once, since they set the resting ones aside, and
    /// of those the ones placed by hand. Then the others as they came, and the targets last. A
    /// broker that fills them in this order keeps the rule that the stop fills if one bar reaches
    /// both: its fill ends the target or cuts it.
    pub(super) fn put_in_trading_order(
        &self,
        has_news: impl Fn(&WorkingOrder) -> bool,
        queue: &mut Vec<usize>,
    ) {
        const AS_IT_CAME: u8 = 2;
        let turn = |order: &WorkingOrder| {
            if order.closes && order.ends_at_once() {
                match order.name.source {
                    Source::Hand => 0,
                    Source::Strategy => 1,
                }
            } else if order.is_target() {
                3
            } else {
                AS_IT_CAME
            }
        };
        let mut as_they_came = true;
        queue.clear();
        for (&seq, order) in &self.working {
            if has_news(order) {
                as_they_came &= turn(order) == AS_IT_CAME;
                queue.push(seq);
            }
        }
        if !as_they_came {
            queue.sort_by_key(|seq| self.working.get(seq).map_or(AS_IT_CAME, turn));
        }
    }

    /// The working order at `seq`, or `None` once it has ended.
    pub(super) fn order(&self, seq: usize) -> Option<WorkingOrder> {
        self.working.get(&seq).copied()
    }

    /// The order at `seq` as it may trade at `time`, or `None` if it has ended. A broker asks this
    /// before each trade.
    ///
    /// A closing order that ends at once claims nothing while it waits for a price. So one of the
    /// strategy's is cut here to what the orders by hand leave it, also those that came after it.
    pub(super) fn may_trade(
        &mut self,
        seq: usize,
        time: Timestamp,
        news: &mut News,
    ) -> Option<WorkingOrder> {
        let order = self.order(seq)?;
        if order.closes && order.ends_at_once() {
            let size = self.free_at_once(order.name.source, time);
            let end = Reason::NothingFree;
            self.cut(seq, Cut { size, end }, time, news);
        }
        self.order(seq)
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
        if !before.is_answered() {
            news.tell(Fill::resting(time, &before));
        }
        if !before.is_answered() || before.stop_reached != stop_reached {
            self.put(
                seq,
                WorkingOrder {
                    told: Told::All,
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
        let claim = order.roots.claim;
        let claimed = order.closes.then(|| {
            let resting = self
                .claims(time)
                .get(&claim)
                .map_or(0.0, |claim| claim.size);
            // An order that ends at once claims nothing, but what is left of it stays too.
            resting.max(order.quantity.abs())
        });
        let rest = order.after_fill(trade.quantity);
        if let Some(rest) = rest {
            self.put(seq, rest);
        } else {
            self.working.remove(&seq);
            self.undo.push(Undo::PutWorking { seq, order });
        }
        self.parts.push(Part {
            first: order.roots.first,
            claim,
            time,
            quantity: trade.quantity,
            claimed,
        });
        let was_none = self.held() == 0.0;
        let before = self.position;
        self.position += trade.quantity;
        self.cash -= trade.quantity * trade.price;
        let largest = if was_none { 0.0 } else { self.largest };
        self.largest = largest.max(before.abs()).max(self.position.abs());
        if self.is_nothing(self.held()) {
            // Exactly 0, or the outputs would show a position that nobody can close.
            self.position = 0.0;
        }
        let remaining = rest.map_or(0.0, |rest| rest.quantity);
        news.tell(Fill::filled(time, &order, trade, remaining));
        if let Some(claimed) = claimed {
            let size = claimed - trade.quantity.abs();
            let end = Reason::PartnerFilled;
            let shares = |other: &WorkingOrder| other.roots.claim == claim;
            self.cut_each(shares, Cut { size, end }, time, news);
        }
        let changed_side = before.is_sign_positive() != self.position.is_sign_positive();
        let is_smaller = trade.quantity.is_sign_positive() != before.is_sign_positive();
        let is_none = self.held() == 0.0;
        self.average = self.average_after(before, trade);
        if is_none || changed_side {
            self.end_closing_orders(time, news);
        } else if is_smaller {
            // A position that grew has room for all that was claimed of it.
            self.cut_claims(order.name.source, time, news);
        }
        if !order.closes {
            self.protect(&order, trade.quantity, time, news);
        }
    }

    /// What each unit held cost on average, once `trade` has made the position what it is now from
    /// what it was `before`: average cost, as [`positions_schema`](crate::positions_schema) says.
    fn average_after(&self, before: f64, trade: Trade) -> Option<f64> {
        if self.held() == 0.0 {
            return None;
        }
        let is_long = self.position.is_sign_positive();
        let kept = self.average;
        let Some(average) = kept.filter(|_| before.is_sign_positive() == is_long) else {
            // What a trade opens cost its own price.
            return Some(trade.price);
        };
        Some(if trade.quantity.is_sign_positive() == is_long {
            average + (trade.price - average) * (trade.quantity / self.position)
        } else {
            average
        })
    }

    /// Ends every order that only closes, since what it would close is gone. No row can replace one
    /// that ended before either, or it would close the next position.
    fn end_closing_orders(&mut self, time: Timestamp, news: &mut News) {
        let reason = |order: &WorkingOrder| {
            if order.is_over(time) {
                Reason::Expired
            } else if order.is_answered() || order.is_made {
                Reason::Flat
            } else {
                // It never rested, so its first row says that there is nothing for it to close.
                Reason::NothingFree
            }
        };
        let working = self.working.iter().filter(|(_, order)| order.closes);
        let closing: Vec<_> = working.map(|(&seq, order)| (seq, reason(order))).collect();
        for (seq, reason) in closing {
            self.end(seq, reason, time, news);
        }
        self.first_expired = self.expired.len();
    }

    /// Cuts the closing orders down to what is held at `time`, once an order of `trader`'s has
    /// filled.
    ///
    /// Those that rest are cut together, claim by claim, `trader`'s own first. Of each input's,
    /// those with a stop go last, so that what is left keeps its protection, and the newest first,
    /// by [`Roots::since`] and not by the claim, which a stop has from the order it came with.
    /// Those that end at once are cut one by one to what each may close now.
    fn cut_claims(&mut self, trader: Source, time: Timestamp, news: &mut News) {
        let end = Reason::NothingFree;
        let mut claims: Vec<_> = self.claims(time).into_iter().collect();
        claims.sort_by_key(|&(_, claim)| {
            (claim.source != trader, claim.has_stop, Reverse(claim.since))
        });
        let mut excess = -self.free_at_rest(None, time);
        for (claim, Claim { size, .. }) in claims {
            if self.is_nothing(excess) {
                break;
            }
            let left = Cut {
                size: size - excess,
                end,
            };
            let rests =
                |order: &WorkingOrder| order.roots.claim == claim && order.claims_position(time);
            self.cut_each(rests, left, time, news);
            excess -= size;
        }
        let working = self.working.iter();
        let at_once: Vec<(usize, WorkingOrder)> = working
            .filter(|(_, order)| order.closes && order.ends_at_once())
            .map(|(&seq, &order)| (seq, order))
            .collect();
        for (seq, order) in at_once {
            let size = self.free_at_once(order.name.source, time);
            self.cut(seq, Cut { size, end }, time, news);
        }
    }

    /// Cuts each closing order that `is_meant`.
    fn cut_each(
        &mut self,
        is_meant: impl Fn(&WorkingOrder) -> bool,
        cut: Cut,
        time: Timestamp,
        news: &mut News,
    ) {
        let working = self.working.iter();
        let orders: Vec<usize> = working
            .filter(|(_, order)| order.closes && is_meant(order))
            .map(|(&seq, _)| seq)
            .collect();
        for seq in orders {
            self.cut(seq, cut, time, news);
        }
    }

    /// Cuts the order at `seq`, and ends it if nothing is left of it. It leaves one alone that is
    /// too large by no more than rounding, or whose time is over, since that ends it anyway.
    fn cut(&mut self, seq: usize, Cut { size, end }: Cut, time: Timestamp, news: &mut News) {
        let Some(mut order) = self.order(seq).filter(|order| !order.is_over(time)) else {
            return;
        };
        if self.is_nothing(size) {
            self.end(seq, end, time, news);
        } else if !self.is_nothing(order.quantity.abs() - size) {
            let was_answered = order.is_answered();
            order.cut_to(size);
            if was_answered {
                news.tell(Fill::resting(time, &order));
                order.told = Told::All;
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
mod random_tests;
#[cfg(test)]
mod tests;
