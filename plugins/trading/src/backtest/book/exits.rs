//! Stops and targets: the orders that close again what another order opened (ADR 0105).
//!
//! A stop and its target share a claim, so what one sells comes off the other. An opening order has
//! that claim too, for the parts it still fills.

use achart_core::Timestamp;

use super::order::{ClaimId, Exits, Fill, Lifetime, OrderName, OrderRequest, Roots, WorkingOrder};
use super::{Book, News, Part};
use crate::UNTIL_CANCELLED;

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
    /// Whether the broker can give `request` the exits it asks for: an order of its kind may have
    /// them, and the market hasn't reached the target of a stop yet.
    pub(super) fn may_have_its_exits(&self, request: &OrderRequest) -> bool {
        let reached = request.target_beside().zip(self.price);
        let is_past =
            reached.is_some_and(|(target, price)| request.side.at_or_better(price, target));
        request.may_have_its_exits() && !is_past
    }

    /// Takes in the order that `request` asks for, which fits. If it is a stop with a target, that
    /// moves the target on its claim, or makes one that lives as long as the stop.
    pub(super) fn take_in(&mut self, request: OrderRequest, mut roots: Roots, time: Timestamp) {
        let came_with = roots.of.unwrap_or(request.name.time);
        if request.is_stop() {
            roots.of = Some(came_with);
        }
        self.insert(WorkingOrder::new(request, roots));
        let Some(price) = request.target_beside() else {
            return;
        };
        if let Some((seq, target)) = self.on_claim(roots.claim, time, WorkingOrder::is_target) {
            let limit = Some(price);
            self.put(seq, WorkingOrder { limit, ..target });
        } else {
            let with = OrderName {
                time: came_with,
                ..request.name
            };
            let target = Exit::Target(price);
            self.make(
                target,
                with,
                (roots.claim, request.lifetime),
                request.quantity,
            );
        }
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
            let claim = order.roots.claim;
            if let Some((seq, resting)) = self.on_claim(claim, time, same_kind) {
                let grown = WorkingOrder {
                    size: resting.size + opened,
                    quantity: resting.quantity + opened,
                    whole_size: resting.whole_size + opened.abs(),
                    ..resting
                };
                if grown.is_answered() {
                    news.tell(Fill::resting(time, &grown));
                }
                self.put(seq, grown);
                self.parts.push(Part {
                    first: grown.roots.first,
                    claim,
                    time,
                    quantity: -opened,
                    claimed: None,
                });
            } else {
                let until_cancelled = Lifetime::Until(UNTIL_CANCELLED);
                self.make(exit, order.name, (claim, until_cancelled), opened);
            }
        }
    }

    /// Makes the stop or the target `exit` for `quantity` of what the order called `with` opened,
    /// whose claim is `claim`, to live for `lifetime`.
    ///
    /// Its id is that order's lower 32 bits and an odd multiple of 2^32 for a stop, or an even one
    /// for a target: the first that no order has yet.
    fn make(
        &mut self,
        exit: Exit,
        with: OrderName,
        (claim, lifetime): (ClaimId, Lifetime),
        quantity: f64,
    ) {
        let (first_multiple, stop, limit) = match exit {
            Exit::Stop(price) => (1, Some(price), None),
            Exit::Target(price) => (2, None, Some(price)),
        };
        let base = with.id & i64::from(u32::MAX);
        // One of these is free, since they are more than all the names there are.
        let mut names = (first_multiple..i64::from(i32::MAX))
            .step_by(2)
            .take(self.names_seen.len() + 1)
            .map(|multiple| OrderName {
                id: base + (multiple << 32),
                ..with
            });
        let Some(name) = names.find(|name| !self.names_seen.contains(name)) else {
            return;
        };
        let Some(at_market) = OrderRequest::market(name, quantity) else {
            return;
        };
        let request = OrderRequest {
            limit,
            stop,
            lifetime,
            closes: true,
            ..at_market
        };
        let roots = Roots {
            claim,
            of: Some(with.time),
            is_target: matches!(exit, Exit::Target(_)),
            ..Roots::none(self.next_seq)
        };
        self.insert(WorkingOrder {
            is_made: true,
            ..WorkingOrder::new(request, roots)
        });
    }

    /// The first working order on `claim` that `is_wanted` and whose time isn't over at `time`, and
    /// where it is.
    pub(super) fn on_claim(
        &self,
        claim: ClaimId,
        time: Timestamp,
        is_wanted: impl Fn(&WorkingOrder) -> bool,
    ) -> Option<(usize, WorkingOrder)> {
        self.working
            .iter()
            .find(|(_, order)| {
                order.roots.claim == claim && !order.is_over(time) && is_wanted(order)
            })
            .map(|(&seq, &order)| (seq, order))
    }
}
