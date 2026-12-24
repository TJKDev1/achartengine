//! Rows that replace a resting order: when one may, and what it takes over (ADR 0105).

use achart_core::Timestamp;

use super::order::{End, Exits, OrderName, OrderRequest, Roots, Side, WorkingOrder, is_dust};
use super::{Book, Expired, News};

/// Why an order can't take the place of another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Misfit {
    /// It trades the other way or came on the other input.
    Unlike,
    /// Its time is over, so it could never fill.
    Late,
    /// The old order has filled all that the new one asks for.
    NothingLeft,
    /// It can't have the exits it asks for, or would be a second stop on one claim.
    Invalid,
    /// Nothing is there for it to close that no other order claims.
    NothingFree,
}

impl Book {
    /// Puts the order that `new` asks for in the place of the one called `old`, for what hasn't
    /// filled at or after the time of `new`.
    ///
    /// If that one has ended or `new` [doesn't fit](Misfit), it refuses `new` and leaves the old
    /// one alone, so that no stop is lost. Only an opening order ends too if nothing is left to
    /// fill, since the user wants less than has filled.
    pub(super) fn replace(
        &mut self,
        old: OrderName,
        new: OrderRequest,
        time: Timestamp,
        news: &mut News,
    ) {
        if self.names_seen.contains(&new.name) {
            return;
        }
        let Some((seq, old)) = self.replaceable(old, new.name.time, time) else {
            self.refuse(new.name, time, news);
            return;
        };
        match self.fit_in_place_of(&old, seq, new, time) {
            Ok(new) => {
                if self.end(seq, End::Replaced, time, news).is_none() {
                    self.expired.push(Expired {
                        time,
                        seq,
                        order: old,
                        is_replaced: true,
                    });
                }
                self.update_later_parts(&old, Some(&new), time);
                self.take_in(new, self.roots_after(&old), time);
            }
            Err(misfit) => {
                if misfit == Misfit::NothingLeft && !old.closes {
                    self.end(seq, End::Cancelled, time, news);
                }
                self.refuse(new.name, time, news);
            }
        }
    }

    /// The order called `name` and its number, if a row dated `row_time` may replace it at `time`.
    ///
    /// One whose time isn't over may be replaced. A closing order whose time is over may be too if
    /// it could fill at `row_time`: whoever wrote the row couldn't do so sooner, and couldn't know
    /// that the order had ended.
    fn replaceable(
        &self,
        name: OrderName,
        row_time: Timestamp,
        time: Timestamp,
    ) -> Option<(usize, WorkingOrder)> {
        if let Some(seq) = self.find(name) {
            let order = self.order(seq)?;
            let still_counts = order.closes && !order.is_over(row_time);
            return (still_counts || !order.is_over(time)).then_some((seq, order));
        }
        let expired = self.expired.get(self.first_expired..)?.iter().rev();
        let mut since = expired.take_while(|expired| expired.time >= row_time);
        let last = since.find(|expired| expired.order.name == name)?;
        let may = !last.is_replaced && !last.order.is_over(row_time);
        may.then_some((last.seq, last.order))
    }

    /// `new` as it may take the place of `old`, the order at `seq`, or why it may not.
    ///
    /// What replaces a closing order is one too, whether or not its row says so. A row that moves a
    /// stop and forgets `closes` would otherwise leave an order that can open a position.
    fn fit_in_place_of(
        &self,
        old: &WorkingOrder,
        seq: usize,
        mut new: OrderRequest,
        time: Timestamp,
    ) -> Result<OrderRequest, Misfit> {
        if old.side != new.side || old.name.source != new.name.source {
            return Err(Misfit::Unlike);
        }
        new.closes |= old.closes;
        if (old.is_stop() || old.is_target()) && new.ends_at_once() && !new.is_market() {
            // A row that forgets how long a stop lives mustn't end it with the next bar.
            new.lifetime = old.lifetime;
        }
        if new.lifetime.is_over(time) {
            return Err(Misfit::Late);
        }
        let left = new.quantity - self.filled_since(old.roots.first, new.name.time);
        if Side::of(left) != Some(new.side) || is_dust(left.abs(), new.quantity.abs()) {
            return Err(Misfit::NothingLeft);
        }
        new.quantity = left;
        // An opening order's claim is that of the stop and the target it made.
        let own = old.closes.then_some(old.roots.claim);
        // Two stops or two targets on one claim would leave open which of them grows with later
        // fills. An old order whose time is over may have a successor by now.
        let mut others = self.working.iter().filter(|&(&other, _)| other != seq);
        let has_other = others.any(|(_, other)| {
            let is_second = (other.is_stop() && (new.is_stop() || old.is_stop()))
                || (other.is_target() && old.is_target());
            is_second && Some(other.roots.claim) == own && !other.is_over(time)
        });
        if has_other || !self.may_have_its_exits(&new) {
            return Err(Misfit::Invalid);
        }
        self.cut_to_free(new, own, time).ok_or(Misfit::NothingFree)
    }

    /// How much has filled, at or after `time`, of the orders in the row of replacements that began
    /// with the order at `first`, less what they grew by. It has their sign.
    fn filled_since(&self, first: usize, time: Timestamp) -> f64 {
        let parts = self.parts.iter();
        parts
            .filter(|part| part.first == first && part.time >= time)
            .map(|part| part.quantity)
            .sum()
    }

    /// What an order takes over from `old`, whose place it takes. A closing order takes the claim.
    /// An opening one has its own, since what `old` opened keeps the exits it has.
    fn roots_after(&self, old: &WorkingOrder) -> Roots {
        let first = old.roots.first;
        if old.closes {
            Roots {
                is_target: old.is_target(),
                ..old.roots
            }
        } else {
            Roots {
                first,
                ..Roots::none(self.next_seq)
            }
        }
    }

    /// Tells the opening order on `old`'s claim, if one still fills, that a row put `new` in the
    /// place of `old`, or cancelled it. The parts that fill later get the stop and the target that
    /// the last such row asked for, or none.
    pub(super) fn update_later_parts(
        &mut self,
        old: &WorkingOrder,
        new: Option<&OrderRequest>,
        time: Timestamp,
    ) {
        if !old.closes {
            return;
        }
        let opens = |order: &WorkingOrder| !order.closes;
        let Some((seq, mut entry)) = self.on_claim(old.roots.claim, time, opens) else {
            return;
        };
        let new_stop = new.filter(|new| new.is_stop());
        let new_target = new.filter(|new| old.is_target() && !new.is_stop());
        let Exits {
            stop_loss,
            take_profit,
        } = &mut entry.exits;
        if old.is_stop() || new_stop.is_some() {
            *stop_loss = new_stop.and_then(|new| new.stop);
        }
        let beside = new_stop.and_then(OrderRequest::target_beside);
        if old.is_target() || beside.is_some() {
            *take_profit = beside.or(new_target.and_then(|new| new.limit));
        }
        self.put(seq, entry);
    }
}
