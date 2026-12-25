//! Random rows and fills against a second, plain reading of ADR 0105's rules.
//!
//! The model counts in whole numbers and keeps its orders in one list, so it has neither the
//! rounding nor the undo log of the book. After each step both must have the same orders open.

use super::order::{
    Exits, Instruction, Lifetime, OrderName, OrderRequest, Source, Trade, WorkingOrder,
};
use super::{Book, News, Reason};
use crate::UNTIL_CANCELLED;
use achart_core::{Rng, Timestamp};
use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// An order as the model has it. Sizes and prices are whole.
#[derive(Clone, Copy, Debug)]
struct Plain {
    name: OrderName,
    /// What is open, with the order's sign.
    left: i64,
    limit: Option<i64>,
    stop: Option<i64>,
    /// The last time it can trade, or `None` if it trades or ends the first time it can.
    until: Option<i64>,
    closes: bool,
    stop_loss: Option<i64>,
    take_profit: Option<i64>,
    /// The number of the first order that claimed what this one does.
    group: usize,
    /// The number of the first order in its row of replacements.
    chain: usize,
    /// How old a closing order is: the number of the first closing order in its row.
    since: usize,
    is_target: bool,
    of: Option<i64>,
}

impl Plain {
    /// An order without a price for `left`, which trades or ends the first time it can.
    fn market(name: OrderName, left: i64) -> Self {
        Self {
            name,
            left,
            limit: None,
            stop: None,
            until: None,
            closes: false,
            stop_loss: None,
            take_profit: None,
            group: 0,
            chain: 0,
            since: 0,
            is_target: false,
            of: None,
        }
    }

    fn has_price(&self) -> bool {
        self.limit.is_some() || self.stop.is_some()
    }

    fn rests(&self) -> bool {
        self.has_price() && self.until.is_some()
    }

    fn is_stop(&self) -> bool {
        self.closes && self.stop.is_some()
    }

    fn is_target_now(&self) -> bool {
        self.is_target && self.stop.is_none() && self.limit.is_some()
    }

    fn is_alive(&self, time: i64) -> bool {
        self.until.is_none_or(|until| until >= time)
    }
}

/// What an order filled, or grew by with the other sign.
#[derive(Clone, Copy, Debug)]
struct Filled {
    /// Those of the order.
    chain: usize,
    group: usize,
    time: i64,
    quantity: i64,
    /// What the orders of its group would have closed before, if it was a closing order that
    /// filled.
    claimed: Option<i64>,
}

/// What the resting closing orders of one group claim.
#[derive(Clone, Copy, Debug)]
struct Claimed {
    group: usize,
    whose: Source,
    size: i64,
    has_stop: bool,
    /// The lowest of theirs.
    since: usize,
}

/// What the model knows: the rules of the ADR, one after the other.
#[derive(Clone, Debug, Default)]
struct Model {
    held: i64,
    price: Option<i64>,
    orders: Vec<Plain>,
    seen: BTreeSet<OrderName>,
    filled: Vec<Filled>,
    /// The closing orders of this position whose time was over, each with when it ended.
    expired: Vec<(Plain, i64)>,
    /// The last closing order whose time was over, also once its position is gone.
    last_expired: Option<Plain>,
    taken_in: usize,
}

impl Model {
    /// What the resting closing orders of each group claim.
    fn claims(&self, time: i64) -> Vec<Claimed> {
        let mut claims: Vec<Claimed> = Vec::new();
        for order in &self.orders {
            if !(order.closes && order.rests() && order.is_alive(time)) {
                continue;
            }
            match claims.iter_mut().find(|claim| claim.group == order.group) {
                Some(claim) => {
                    claim.size = claim.size.max(order.left.abs());
                    claim.has_stop |= order.is_stop();
                    claim.since = claim.since.min(order.since);
                }
                None => claims.push(Claimed {
                    group: order.group,
                    whose: order.name.source,
                    size: order.left.abs(),
                    has_stop: order.is_stop(),
                    since: order.since,
                }),
            }
        }
        claims
    }

    /// How much `order` may close.
    fn free_for(&self, order: &Plain, time: i64) -> i64 {
        let counts = |claim: &Claimed| {
            if order.rests() {
                claim.group != order.group
            } else {
                // One that trades now sets the others aside, but a strategy's not the user's.
                order.name.source == Source::Strategy && claim.whose == Source::Hand
            }
        };
        let claims = self.claims(time).into_iter().filter(counts);
        self.held.abs() - claims.map(|claim| claim.size).sum::<i64>()
    }

    /// `order` cut to what it may close, or `None` if it can't be taken in.
    fn fitted(&self, mut order: Plain, time: i64) -> Option<Plain> {
        if !order.closes {
            return Some(order);
        }
        if let Some(target) = order.take_profit {
            let is_past = self.price.is_some_and(|price| {
                if order.left < 0 {
                    price >= target
                } else {
                    price <= target
                }
            });
            if !order.is_stop() || !order.rests() || is_past {
                return None;
            }
        }
        let size = self.free_for(&order, time).min(order.left.abs());
        if order.stop_loss.is_some() || order.left * self.held >= 0 || size <= 0 {
            return None;
        }
        order.left = size * order.left.signum();
        Some(order)
    }

    /// Takes in `order`, with its target if it is a stop that asks for one.
    fn add(&mut self, mut order: Plain, time: i64) {
        self.seen.insert(order.name);
        self.taken_in += 1;
        if !order.closes {
            self.orders.push(order);
            return;
        }
        if order.is_stop() {
            order.of = order.of.or(Some(order.name.time.0));
        }
        let target = order.take_profit.take();
        self.orders.push(order);
        let Some(target) = target else {
            return;
        };
        let mut orders = self.orders.iter_mut();
        let its = orders.find(|other| {
            other.group == order.group && other.is_target_now() && other.is_alive(time)
        });
        if let Some(its) = its {
            its.limit = Some(target);
        } else {
            let made = Plain {
                stop: None,
                limit: Some(target),
                ..order
            };
            self.make(made);
        }
    }

    /// Takes in a stop or a target that comes with the order whose id `made` has.
    fn make(&mut self, mut made: Plain) {
        let first = if made.stop.is_some() { 1 } else { 2 };
        let base = made.name.id.rem_euclid(1 << 32);
        made.name.time = Timestamp(made.of.unwrap());
        made.name.id = (first..)
            .step_by(2)
            .map(|n| base + (n << 32))
            .find(|&id| !self.seen.contains(&OrderName { id, ..made.name }))
            .unwrap();
        made.is_target = made.stop.is_none();
        (made.chain, made.since) = (self.taken_in, self.taken_in);
        self.seen.insert(made.name);
        self.taken_in += 1;
        self.orders.push(made);
    }

    fn place(&mut self, mut order: Plain, time: i64) {
        if self.seen.contains(&order.name) {
            return;
        }
        (order.group, order.chain) = (self.taken_in, self.taken_in);
        order.since = self.taken_in;
        match self.fitted(order, time) {
            Some(order) => self.add(order, time),
            None => {
                self.seen.insert(order.name);
            }
        }
    }

    fn cancel(&mut self, name: OrderName, time: i64) {
        if let Some(at) = self.orders.iter().position(|order| order.name == name) {
            if self.orders[at].closes && !self.orders[at].is_alive(time) {
                return;
            }
            let old = self.orders.remove(at);
            self.set_later_exits(&old, None, time);
        }
    }

    fn replace(&mut self, name: OrderName, new: Plain, time: i64) {
        if self.seen.contains(&new.name) {
            return;
        }
        let Some(old) = self.replaceable(name, new.name.time.0, time) else {
            self.seen.insert(new.name);
            return;
        };
        match self.in_place_of(&old, new, time) {
            Ok(new) => {
                self.forget(name);
                self.set_later_exits(&old, Some(&new), time);
                self.add(new, time);
            }
            Err(ends_old) => {
                self.seen.insert(new.name);
                if ends_old {
                    self.forget(name);
                }
            }
        }
    }

    /// The order called `name`, if a row of `row_time` may replace it: one that is open, or a
    /// closing one that is over but wasn't yet at the row's time.
    fn replaceable(&self, name: OrderName, row_time: i64, time: i64) -> Option<Plain> {
        let was_there = |order: &Plain| order.closes && order.is_alive(row_time);
        let mut open = self.orders.iter();
        if let Some(order) = open.find(|order| order.name == name) {
            return (order.is_alive(time) || was_there(order)).then_some(*order);
        }
        let mut expired = self.expired.iter();
        let (order, end) = expired.find(|(order, _)| order.name == name)?;
        (row_time <= *end && was_there(order)).then_some(*order)
    }

    /// Takes the order called `name` out for good.
    fn forget(&mut self, name: OrderName) {
        self.orders.retain(|order| order.name != name);
        self.expired.retain(|(order, _)| order.name != name);
    }

    /// Ends the orders that `is_over`.
    fn expire(&mut self, is_over: impl Fn(&Plain) -> bool, time: i64) {
        let over = self.orders.iter().filter(|order| is_over(order));
        for &order in over.filter(|order| order.closes) {
            self.expired.push((order, time));
            self.last_expired = Some(order);
        }
        self.orders.retain(|order| !is_over(order));
    }

    /// Cuts the order called `name` to what it may close now, if it trades as soon as it can, and
    /// returns where it is unless that ended it.
    fn before_trade(&mut self, name: OrderName, time: i64) -> Option<usize> {
        let at = |model: &Self| model.orders.iter().position(|order| order.name == name);
        let order = self.orders[at(self)?];
        if order.closes && !order.rests() {
            let free = self.free_for(&order, time);
            self.cut(|other| (other.name == name).then_some(free), time);
            self.orders.retain(|other| other.left != 0);
        }
        at(self)
    }

    /// `new` as it takes the place of `old`, or whether `old` ends although it can't.
    fn in_place_of(&self, old: &Plain, mut new: Plain, time: i64) -> Result<Plain, bool> {
        if old.left * new.left < 0 || old.name.source != new.name.source {
            return Err(false);
        }
        new.chain = old.chain;
        (new.group, new.since) = (self.taken_in, self.taken_in);
        if old.closes {
            new.closes = true;
            (new.group, new.since) = (old.group, old.since);
            new.of = old.of;
            new.is_target = old.is_target_now();
        }
        if (old.is_stop() || old.is_target_now()) && new.has_price() {
            new.until = new.until.or(old.until);
        }
        if !new.is_alive(time) {
            return Err(false);
        }
        let sign = new.left.signum();
        let mut left = new.left.abs();
        for fill in &self.filled {
            if fill.time < new.name.time.0 {
                continue;
            }
            if fill.chain == old.chain {
                left -= fill.quantity * sign;
            } else if old.closes && fill.group == old.group {
                // Its stop or its target sold a part of what both were there for.
                if let Some(claimed) = fill.claimed {
                    left = left.min(claimed.max(left) - fill.quantity.abs());
                }
            }
        }
        if left <= 0 {
            return Err(!old.closes);
        }
        new.left = left * sign;
        let has_other = |is_same: fn(&Plain) -> bool| {
            let mut others = self.orders.iter().filter(|other| other.name != old.name);
            others.any(|other| other.group == new.group && is_same(other) && other.is_alive(time))
        };
        if (new.is_stop() || old.is_stop()) && has_other(Plain::is_stop) {
            return Err(false);
        }
        if old.is_target_now() && has_other(Plain::is_target_now) {
            return Err(false);
        }
        self.fitted(new, time).ok_or(false)
    }

    /// What the opening order in `old`'s group gives the parts that it fills from now on.
    fn set_later_exits(&mut self, old: &Plain, new: Option<&Plain>, time: i64) {
        let mut orders = self.orders.iter_mut();
        let entry = orders
            .find(|other| old.closes && !other.closes && other.group == old.group)
            .filter(|entry| entry.is_alive(time));
        let Some(entry) = entry else {
            return;
        };
        let stop = new.filter(|new| new.is_stop());
        if old.is_stop() || stop.is_some() {
            entry.stop_loss = stop.and_then(|stop| stop.stop);
        }
        if let Some(target) = stop.and_then(|stop| stop.take_profit) {
            entry.take_profit = Some(target);
        } else if old.is_target_now() {
            entry.take_profit = new.filter(|new| !new.is_stop()).and_then(|new| new.limit);
        }
    }

    /// Fills `quantity` of the order at `at`.
    fn fill(&mut self, at: usize, quantity: i64, time: i64) {
        let order = self.orders[at];
        let claims = self.claims(time);
        let claimed = claims.iter().find(|claim| claim.group == order.group);
        let claimed = claimed.map_or(0, |claim| claim.size).max(order.left.abs());
        let before = self.held;
        self.held += quantity;
        self.orders[at].left -= quantity;
        self.filled.push(Filled {
            chain: order.chain,
            group: order.group,
            time,
            quantity,
            claimed: order.closes.then_some(claimed),
        });
        let rest = claimed - quantity.abs();
        self.cut(
            |other| (order.closes && other.group == order.group).then_some(rest),
            time,
        );
        if self.held * before <= 0 {
            self.orders.retain(|other| !other.closes);
            self.expired.clear();
        } else if self.held.abs() < before.abs() {
            self.cut_to_held(order.name.source, time);
        }
        self.orders.retain(|other| other.left != 0);
        self.give_exits(&order, quantity, time);
    }

    /// Gives what `order` opened with `quantity` its stop and its target.
    fn give_exits(&mut self, order: &Plain, quantity: i64, time: i64) {
        // Only what the fill opened gets exits, and a sale of a part opens nothing.
        if order.closes || quantity * self.held <= 0 {
            return;
        }
        let opened = -quantity.signum() * quantity.abs().min(self.held.abs());
        for (stop, limit) in [(order.stop_loss, None), (None, order.take_profit)] {
            if stop.or(limit).is_none() {
                continue;
            }
            let mut orders = self.orders.iter_mut();
            let its = orders.find(|other| {
                let is_same = if stop.is_some() {
                    other.is_stop()
                } else {
                    other.is_target_now()
                };
                is_same && other.group == order.group && other.is_alive(time)
            });
            if let Some(its) = its {
                its.left += opened;
                self.filled.push(Filled {
                    chain: its.chain,
                    group: its.group,
                    time,
                    quantity: -opened,
                    claimed: None,
                });
            } else {
                self.make(Plain {
                    left: opened,
                    limit,
                    stop,
                    until: Some(UNTIL_CANCELLED.0),
                    closes: true,
                    stop_loss: None,
                    take_profit: None,
                    of: Some(order.name.time.0),
                    ..*order
                });
            }
        }
    }

    /// Cuts each closing order to the size that `limit_of` gives, if it gives one. One whose time
    /// is over ends for that alone.
    fn cut(&mut self, limit_of: impl Fn(&Plain) -> Option<i64>, time: i64) {
        let orders = self.orders.iter_mut();
        for order in orders.filter(|order| order.closes && order.is_alive(time)) {
            if let Some(limit) = limit_of(order) {
                order.left = order.left.abs().min(limit.max(0)) * order.left.signum();
            }
        }
    }

    /// Cuts the closing orders to what is held, once an order of `trader`'s made that smaller.
    fn cut_to_held(&mut self, trader: Source, time: i64) {
        let mut claims = self.claims(time);
        // The last to go comes first, and each takes what is left.
        claims.sort_by_key(|claim| (claim.whose == trader, !claim.has_stop, claim.since));
        let mut left = self.held.abs();
        for claim in claims {
            let size = claim.size.min(left);
            left -= size;
            self.cut(
                |order| (order.group == claim.group && order.rests()).then_some(size),
                time,
            );
        }
        let model = self.clone();
        self.cut(
            |order| (!order.rests()).then(|| model.free_for(order, time)),
            time,
        );
    }
}

fn below(rng: &mut Rng, n: u64) -> i64 {
    i64::try_from(rng.next_u64() % n).unwrap()
}

fn float(whole: i64) -> f64 {
    f64::from(i32::try_from(whole).unwrap())
}

/// A random order at `time`, more often than not one that closes what is held.
fn random_order(rng: &mut Rng, time: i64, held: i64) -> Plain {
    let closes = below(rng, 5) < 3;
    let sign = if below(rng, 2) == 0 { 1 } else { -1 };
    let sign = if closes && held != 0 && below(rng, 8) > 0 {
        -held.signum()
    } else {
        sign
    };
    let mut price = |n: u64| (below(rng, n) == 0).then(|| 90 + below(rng, 20));
    let (limit, stop) = (price(2), price(2));
    // Few closing orders may have a stop loss, and those that can't are refused.
    let (stop_loss, take_profit) = (price(if closes { 12 } else { 2 }), price(2));
    let name = OrderName {
        time: Timestamp(time),
        id: below(rng, 3),
        source: if below(rng, 2) == 0 {
            Source::Strategy
        } else {
            Source::Hand
        },
    };
    Plain {
        limit,
        stop,
        until: match below(rng, 4) {
            0 => None,
            1 => Some(time + below(rng, 12)),
            _ => Some(UNTIL_CANCELLED.0),
        },
        closes,
        stop_loss,
        take_profit,
        ..Plain::market(name, sign * (1 + below(rng, 8)))
    }
}

fn request(order: &Plain) -> OrderRequest {
    OrderRequest {
        limit: order.limit.map(float),
        stop: order.stop.map(float),
        lifetime: order
            .until
            .map_or(Lifetime::AtOnce, |until| Lifetime::Until(Timestamp(until))),
        closes: order.closes,
        exits: Exits {
            stop_loss: order.stop_loss.map(float),
            take_profit: order.take_profit.map(float),
        },
        ..OrderRequest::market(order.name, float(order.left)).unwrap()
    }
}

/// One thing that happens to the book.
#[derive(Clone, Copy, Debug)]
enum Event {
    Place(Plain),
    Replace(OrderName, Plain),
    Cancel(OrderName),
    /// A part of the order with this name fills.
    Fill(OrderName, i64),
    Price(i64),
    /// The orders whose time is over end.
    Expire,
    /// The order with this name could trade, and ends since it didn't.
    Miss(OrderName),
}

/// What happens in one step: now and then a few things that rarely come together by chance, and
/// otherwise one. No order placed here before has the id `new_id`, or one above it.
fn random_events(rng: &mut Rng, model: &Model, time: i64, new_id: i64) -> Vec<Event> {
    let held = model.held;
    if held == 0 || below(rng, 12) > 0 {
        return vec![random_event(rng, model, time)];
    }
    let at_market = |id: i64, source, left| {
        let time = Timestamp(time);
        let id = new_id + id;
        Plain::market(OrderName { time, id, source }, left)
    };
    let (some, grows) = (1 + below(rng, 4), held.signum() * (1 + below(rng, 4)));
    if !model.expired.is_empty() {
        // The position closes, and a new one opens before anyone has moved an order that is over.
        let sale = at_market(0, Source::Hand, -held);
        let purchase = at_market(1, Source::Hand, grows);
        let filled = |order: Plain| [Event::Place(order), Event::Fill(order.name, order.left)];
        return [filled(sale), filled(purchase)].concat();
    }
    // A sale of the strategy's waits for a price when the user claims a part, and more is bought.
    let waits = Plain {
        closes: true,
        ..at_market(0, Source::Strategy, -held)
    };
    let claims = Plain {
        closes: true,
        limit: Some(100),
        until: Some(UNTIL_CANCELLED.0),
        ..at_market(1, Source::Hand, -held.signum() * some)
    };
    let purchase = at_market(2, Source::Strategy, grows);
    vec![
        Event::Place(waits),
        Event::Place(claims),
        Event::Place(purchase),
        Event::Fill(purchase.name, grows),
    ]
}

fn random_event(rng: &mut Rng, model: &Model, time: i64) -> Event {
    // A row is often older than the last fill.
    let age = below(rng, 6);
    let mut new = random_order(rng, time - age, model.held);
    // Many rows are for an order that has just ended.
    if let Some(old) = model.last_expired
        && below(rng, 3) == 0
    {
        new.left = old.left.signum() * new.left.abs();
        new.name.source = old.name.source;
        new.name.id = old.name.id;
        return Event::Replace(old.name, new);
    }
    let count = u64::try_from(model.orders.len()).unwrap();
    if count == 0 {
        return Event::Place(new);
    }
    let one = model.orders[usize::try_from(below(rng, count)).unwrap()];
    match below(rng, 20) {
        0..6 => Event::Place(new),
        6..10 => {
            if below(rng, 8) > 0 {
                new.left = one.left.signum() * new.left.abs();
                new.name.source = one.name.source;
            }
            new.name.id = one.name.id;
            Event::Replace(one.name, new)
        }
        10 => Event::Cancel(one.name),
        11 => Event::Price(90 + below(rng, 20)),
        12 => Event::Expire,
        _ if !one.is_alive(time) => Event::Expire,
        13..18 if one.until.is_none() => Event::Miss(one.name),
        _ => {
            let size = one.left.abs();
            let part = if below(rng, 2) == 0 {
                size
            } else {
                1 + below(rng, u64::try_from(size).unwrap())
            };
            Event::Fill(one.name, part * one.left.signum())
        }
    }
}

fn seq_of(book: &Book, wanted: impl Fn(&WorkingOrder) -> bool) -> Option<usize> {
    let mut seqs = Vec::new();
    book.put_in_trading_order(wanted, &mut seqs);
    seqs.first().copied()
}

fn tell_book(book: &mut Book, event: Event, time: i64) {
    let mut news = News::default();
    let at = Timestamp(time);
    match event {
        Event::Place(new) => book.follow(&Instruction::Place(request(&new)), at, &mut news),
        Event::Replace(old, new) => {
            let new = request(&new);
            book.follow(&Instruction::Replace { old, new }, at, &mut news);
        }
        Event::Cancel(name) => book.follow(&Instruction::Cancel(name), at, &mut news),
        Event::Fill(name, quantity) => {
            let seq = seq_of(book, |order| order.name == name).unwrap();
            if let Some(order) = book.may_trade(seq, at, &mut news) {
                let size = float(quantity).abs().min(order.quantity.abs());
                let trade = Trade {
                    quantity: size.copysign(order.quantity),
                    price: 100.0,
                };
                book.fill(seq, trade, at, &mut news);
            }
        }
        Event::Price(price) => book.see_price(float(price)),
        Event::Expire => {
            while let Some(seq) = seq_of(book, |order| order.is_over(at)) {
                book.end(seq, Reason::Expired, at, &mut news);
            }
        }
        Event::Miss(name) => {
            let seq = seq_of(book, |order| order.name == name).unwrap();
            book.end(seq, Reason::Expired, at, &mut news);
        }
    }
}

fn tell_model(model: &mut Model, event: Event, time: i64) {
    match event {
        Event::Place(new) => model.place(new, time),
        Event::Replace(old, new) => model.replace(old, new, time),
        Event::Cancel(name) => model.cancel(name, time),
        Event::Fill(name, quantity) => {
            if let Some(at) = model.before_trade(name, time) {
                let left = model.orders[at].left;
                let size = quantity.abs().min(left.abs());
                model.fill(at, size * left.signum(), time);
            }
        }
        Event::Price(price) => model.price = Some(price),
        Event::Expire => model.expire(|order| !order.is_alive(time), time),
        Event::Miss(name) => model.expire(|order| order.name == name, time),
    }
}

/// The open orders and the position, as text that a failure can show.
fn state_of(book: &Book) -> Vec<String> {
    let orders = book.open_orders().into_iter().map(|order| {
        let prices = [
            order.limit,
            order.stop,
            order.exits.stop_loss,
            order.exits.take_profit,
        ];
        let (until, of) = (order.until(), order.roots.of);
        let (name, left, closes) = (order.name, order.quantity, order.closes);
        format!("{name:?} {left} {prices:?} {until:?} {closes} {of:?}")
    });
    orders
        .chain([format!("{} held", book.position())])
        .collect()
}

fn expected_state(model: &Model) -> Vec<String> {
    let mut orders = model.orders.clone();
    orders.sort_unstable_by_key(|order| order.name);
    let orders = orders.into_iter().map(|order| {
        let prices = [order.limit, order.stop, order.stop_loss, order.take_profit];
        let prices = prices.map(|price| price.map(float));
        let (until, of) = (order.until.map(Timestamp), order.of.map(Timestamp));
        let (name, left, closes) = (order.name, float(order.left), order.closes);
        format!("{name:?} {left} {prices:?} {until:?} {closes} {of:?}")
    });
    orders
        .chain([format!("{} held", float(model.held))])
        .collect()
}

/// Checks what must hold whatever the model says: `fill` made no other claim smaller if it made
/// the position larger, and no more is claimed than is held.
fn check_claims(before: &Book, after: &Book, event: Event, time: i64, label: &str) {
    let (was, is) = (before.position(), after.position());
    if was * is > 0.0 && is.abs() > was.abs() {
        for old in before.open_orders().iter().filter(|order| order.closes) {
            let mut now = after.open_orders().into_iter();
            let now = now.find(|order| order.name == old.name);
            let left = now.map_or(0.0, |order| order.quantity.abs());
            assert!(left >= old.quantity.abs(), "{label}: {event:?} cut {old:?}");
        }
    }
    let claims = after.claims(Timestamp(time)).into_values();
    let claimed: f64 = claims.map(|claim| claim.size).sum();
    assert!(claimed <= is.abs(), "{label}: {claimed} of {is}");
}

#[test]
fn random_rows_and_fills_do_what_a_plain_reading_of_the_rules_says() {
    let (mut stops_moved, mut came_back) = (0, 0);
    for seed in 0..400 {
        let mut rng = Rng::new(seed + 11_000);
        let (mut book, mut model) = (Book::default(), Model::default());
        let mut time = 10;
        let mut events = Vec::new();
        for step in 0..120 {
            if events.is_empty() {
                time += below(&mut rng, 3);
                events = random_events(&mut rng, &model, time, 10 * (step + 1));
            }
            let event = events.remove(0);
            let label = format!("seed {seed}, step {step}");
            let before = book.clone();
            let mark = book.mark();
            tell_book(&mut book, event, time);
            book.rewind_to(mark);
            assert_eq!(state_of(&book), state_of(&before), "{label}: back");
            tell_book(&mut book, event, time);
            tell_model(&mut model, event, time);
            assert_eq!(
                state_of(&book),
                expected_state(&model),
                "{label}: {event:?} at {time}, after {:?}",
                state_of(&before)
            );
            check_claims(&before, &book, event, time, &label);
            if let Event::Replace(old, new) = event {
                let open = before.open_orders();
                let old = open.iter().find(|order| order.name == old);
                let is_there = book
                    .open_orders()
                    .iter()
                    .any(|order| order.name == new.name);
                stops_moved += usize::from(is_there && old.is_some_and(WorkingOrder::is_stop));
                came_back += usize::from(is_there && old.is_none());
            }
        }
    }
    assert!(stops_moved > 300, "stops were moved: {stops_moved}");
    assert!(came_back > 40, "orders that were over: {came_back}");
}
