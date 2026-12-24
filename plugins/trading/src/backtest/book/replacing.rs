//! Rows that replace a resting order: when one may, and what it takes over (ADR 0105).

use achart_core::Timestamp;

use super::order::{End, Exits, OrderName, OrderRequest, Roots, Side, WorkingOrder, is_dust};
use super::{Book, News};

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
    /// filled at or after its time.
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
        let found = self.find(old).and_then(|seq| Some((seq, self.order(seq)?)));
        let found = found.filter(|(_, old)| !old.is_over(time));
        let Some((seq, old)) = found else {
            self.refuse(new.name, time, news);
            return;
        };
        match self.fit_in_place_of(&old, seq, new, time) {
            Ok(new) => {
                self.end(seq, End::Replaced, time, news);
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

    /// `new` as it may take the place of `old`, the working order at `seq`, or why it may not.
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
        // Two stops on one claim would leave open which of them grows with later fills.
        let mut others = self.working.iter().filter(|&(&other, _)| other != seq);
        let has_other_stop = others.any(|(_, other)| {
            other.is_stop() && Some(other.roots.claim) == own && !other.is_over(time)
        });
        if (new.is_stop() && has_other_stop) || !self.may_have_its_exits(&new) {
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
