//! Stops and targets: the orders that close again what another order opened (ADR 0105).
//!
//! A stop and its target share a claim, so what one sells comes off the other. An opening order has
//! that claim too, for the parts it still fills.

use achart_core::Timestamp;

use super::order::{Exits, Fill, Lifetime, OrderName, Side, WorkingOrder};
use super::{Book, News};

/// An order the book makes to close again what another order opened, at this price.
#[derive(Clone, Copy, Debug)]
enum Exit {
    Stop(f64),
    Target(f64),
}

impl Exits {
    fn wanted(self) -> impl Iterator<Item = Exit> {
        let stop = self.stop_loss.map(Exit::Stop);
        stop.into_iter().chain(self.take_profit.map(Exit::Target))
    }
}

impl Book {
    /// `order` as it may take the place of `old`, the working order at `seq`, or `None` if it may
    /// not.
    pub(super) fn fit_in_place_of(
        &self,
        seq: usize,
        old: &WorkingOrder,
        mut order: WorkingOrder,
        time: Timestamp,
    ) -> Option<WorkingOrder> {
        if (old.is_stop() || old.is_target()) && order.ends_at_once() {
            // A row that forgets how long a stop lives mustn't end it with the next bar.
            order.lifetime = old.lifetime;
        }
        if order.closes {
            order.claim = old.claim;
            if order.is_stop() || old.is_target() {
                order.of = old.of;
            }
        }
        // Two stops on one claim would leave open which of them grows with later fills.
        let mut others = self.working.iter().filter(|&(&other, _)| other != seq);
        let another = others.any(|(_, other)| {
            other.is_stop() && other.claim == order.claim && !other.is_over(time)
        });
        if (order.is_stop() && another) || self.is_past_target(&order) {
            return None;
        }
        self.cut_to_free(order, order.claim, time)
    }

    /// Whether the market has already reached the target that `order`, a stop, asks for.
    pub(super) fn is_past_target(&self, order: &WorkingOrder) -> bool {
        let target = order.exits.take_profit.filter(|_| order.closes);
        let reached = target.zip(self.price);
        reached.is_some_and(|(target, price)| order.side.at_or_better(price, target))
    }

    /// Takes in `order`, which fits. If it is a stop with a target, it moves the target that shares
    /// its claim, or makes one.
    pub(super) fn take_in(&mut self, mut order: WorkingOrder, time: Timestamp) {
        let target = order.exits.take_profit.filter(|_| order.closes);
        if order.closes {
            order.exits = Exits::default();
        }
        if order.is_stop() && order.of.is_none() {
            order.of = Some(order.name.time);
        }
        let claim = self.insert(order);
        let Some(price) = target else {
            return;
        };
        if let Some((seq, mut target)) = self.on_claim(claim, time, WorkingOrder::is_target) {
            target.limit = Some(price);
            self.put(seq, target);
        } else {
            let with = OrderName {
                time: order.of.unwrap_or(order.name.time),
                ..order.name
            };
            self.make(Exit::Target(price), with, claim, order.quantity);
        }
    }

    /// The user put `new` in the place of `old`, or cancelled it. If `old` was the stop or the
    /// target of an order that still fills, that order's later parts follow: they get what the user
    /// set last, or none.
    pub(super) fn user_moved(
        &mut self,
        old: &WorkingOrder,
        new: Option<&WorkingOrder>,
        time: Timestamp,
    ) {
        let opening = |order: &WorkingOrder| !order.closes;
        let claim = old.claim.filter(|_| old.closes);
        let Some((seq, mut order)) = claim.and_then(|claim| self.on_claim(claim, time, opening))
        else {
            return;
        };
        let new_stop = new.filter(|new| new.is_stop());
        if old.is_stop() || new_stop.is_some() {
            order.exits.stop_loss = new_stop.and_then(|new| new.stop);
        }
        let asked = new.and_then(|new| new.exits.take_profit);
        if old.is_target() {
            let moved = new.filter(|new| new.is_target()).and_then(|new| new.limit);
            order.exits.take_profit = moved.or(asked);
        } else if asked.is_some() {
            order.exits.take_profit = asked;
        }
        self.put(seq, order);
    }

    /// Gives what `order` opened with its fill of `quantity` the stop and the target it asks for,
    /// or makes those it has larger.
    pub(super) fn protect(
        &mut self,
        order: &WorkingOrder,
        quantity: f64,
        time: Timestamp,
        news: &mut News,
    ) {
        let Some(claim) = order.claim else {
            return;
        };
        // A fill that first closed the other side opened only what is held now.
        if quantity.is_sign_positive() != self.position.is_sign_positive() {
            return;
        }
        let opened = quantity.abs().min(self.held()).copysign(-quantity);
        for exit in order.exits.wanted() {
            let same_kind = |other: &WorkingOrder| match exit {
                Exit::Stop(_) => other.is_stop(),
                Exit::Target(_) => other.is_target(),
            };
            if let Some((seq, mut exit)) = self.on_claim(claim, time, same_kind) {
                exit.quantity += opened;
                exit.first_size += opened.abs();
                if exit.answered {
                    news.tell(Fill::resting(time, &exit));
                }
                self.put(seq, exit);
            } else {
                self.make(exit, order.name, claim, opened);
            }
        }
    }

    /// Makes the stop or the target `exit` for `quantity` of what the order called `with` opened,
    /// whose claim is `claim`.
    ///
    /// Its id is that order's lower 32 bits and an odd multiple of 2^32 for a stop, or an even one
    /// for a target: the first that no order has yet.
    fn make(&mut self, exit: Exit, with: OrderName, claim: usize, quantity: f64) {
        let Some(side) = Side::of(quantity) else {
            return;
        };
        let (first, stop, limit) = match exit {
            Exit::Stop(price) => (1, Some(price), None),
            Exit::Target(price) => (2, None, Some(price)),
        };
        let base = with.id & i64::from(u32::MAX);
        let names = (first..i64::from(i32::MAX))
            .step_by(2)
            .map(|multiple| OrderName {
                id: base + (multiple << 32),
                ..with
            });
        // One more name than have been seen, so one of them is free.
        let mut names = names.take(self.names_seen.len() + 1);
        let Some(name) = names.find(|name| !self.names_seen.contains(name)) else {
            return;
        };
        self.insert(WorkingOrder {
            name,
            quantity,
            first_size: quantity.abs(),
            side,
            limit,
            stop,
            lifetime: Lifetime::Until(Timestamp(i64::MAX)),
            closes: true,
            exits: Exits::default(),
            claim: Some(claim),
            of: Some(with.time),
            stop_reached: false,
            answered: false,
        });
    }

    /// The first working order on `claim` that `is_wanted` and whose time isn't over at `time`, and
    /// where it is.
    fn on_claim(
        &self,
        claim: usize,
        time: Timestamp,
        is_wanted: impl Fn(&WorkingOrder) -> bool,
    ) -> Option<(usize, WorkingOrder)> {
        self.working
            .iter()
            .find(|(_, order)| {
                order.claim == Some(claim) && !order.is_over(time) && is_wanted(order)
            })
            .map(|(&seq, &order)| (seq, order))
    }
}
