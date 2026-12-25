//! The gate on a live broker's orders input, which passes orders only while the user has armed the
//! broker (ADR 0031). Also the one on a paper broker's, which the user can switch off, and the one
//! on any broker's input for orders placed by hand (ADR 0105).

use achart_core::{Change, ColumnValues, Dataset, NodeError, Timestamp};
use alloc::vec::Vec;

use crate::NodeLink;
use crate::link::{ArmState, StrategyControl, StrategySwitch};

/// Passes each new order that reaches a broker's input once, and only while it may. Each input has
/// a gate of its own.
///
/// **What every gate does.** Only an append's rows can be new orders. An update or a revise passes
/// nothing, because it rewrites rows the gate has seen or carries history: the graph sends a node's
/// appends on as a revise after a change on an input that may carry history, and bar replay sends
/// the bars it reaches as one (ADR 0037, ADR 0044). The broker's copy of the input holds the orders
/// that passed since its last reset. A reset reaches it as an empty reset with the new columns: its
/// rows are history, and none of them pass.
///
/// Each order row passes once, when the gate first sees it, and only if the gate is open then. A
/// row the gate has seen never passes later: opening it doesn't send the orders that came while it
/// was closed, and a later version of a row doesn't reach the broker, since an order at a live
/// exchange can't be taken back by editing the dataset.
///
/// The orders are keyed by time, so the gate also tells an append's new rows by the last time it
/// saw: a row at that time is new, a second order on the same bar, and one before it isn't. Each
/// gate has a time of its own, so an order by hand at 12:30 doesn't hold back the row an hourly
/// strategy dates 12:00.
///
/// **A [live](Self::live) broker's gate for a strategy** is open while the user has armed the
/// broker. Its time only moves forward, even across a reset whose history ends earlier, so an order
/// dated before the latest one the gate saw never passes. In live trading every new decision comes
/// after the last, and dropping a backdated order is safer than sending one twice. Every reset but
/// the first disarms the broker, since it means the wire, the strategy or its data changed. The
/// first is the input's start, and the user may have armed the new node just before it arrived.
///
/// An [optional](achart_core::Node::input_is_optional) orders input starts with the empty dataset
/// it reads while no strategy feeds it, so every reset after that one disarms the broker.
/// Anything that makes the broker start over disarms it, on any of its inputs. So does the first
/// dataset of a strategy that had none, even if the user armed the broker after connecting it. The
/// app has to show it, so the user can arm the broker again.
///
/// **A [paper](Self::paper) broker's gate for a strategy** lets every change through as it is,
/// history included, until the user first switches the strategy off. From then on it is open while
/// the strategy is on, and a reset leaves the switch as it is. The rules above go on once the
/// strategy is on again, since the broker lacks the rows that came while it was off, and a revise
/// or a reset would bring them. A reset also sets the gate's time to that of its last row. After a
/// change from minutes to hours, the strategy's next order can be dated 13:00 although the gate has
/// seen one at 13:05, and it may be a stop.
///
/// So on paper a row passes once for each instance of the broker and each reset, and not once for
/// all. A row from the time the strategy was off can pass if a reset leaves it out and an append
/// brings it later: from a strategy that starts over by itself, from bars that start over with
/// fewer rows and append the rest, or from a strategy that is built again and waits for its store
/// or the network before it sends. A lost stop is worse than that. A broker skips an order whose
/// name it has seen.
///
/// **A gate for orders [by hand](Self::by_hand)** is always open, also on a broker that is
/// disarmed. A reset of its input disarms nothing.
#[derive(Debug)]
pub(crate) struct OrderGate {
    orders: GatedOrders,
    /// The time of the last row the gate saw, passed or not.
    last_seen: Option<Timestamp>,
    /// Whether the input's first reset has come, so the next one disarms.
    seen_reset: bool,
}

/// The orders that a gate is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GatedOrders {
    /// A strategy's, on a broker that trades for real.
    Live,
    /// A strategy's, on paper.
    Paper,
    /// Those the user places by hand.
    ByHand,
}

impl OrderGate {
    const fn new(orders: GatedOrders) -> Self {
        Self {
            orders,
            last_seen: None,
            seen_reset: false,
        }
    }

    /// The gate of a live broker's input for a strategy's orders.
    pub(crate) const fn live() -> Self {
        Self::new(GatedOrders::Live)
    }

    /// The gate of a paper broker's input for a strategy's orders, which the user can switch off.
    pub(crate) const fn paper() -> Self {
        Self::new(GatedOrders::Paper)
    }

    /// The gate of an input for orders placed by hand.
    pub(crate) const fn by_hand() -> Self {
        Self::new(GatedOrders::ByHand)
    }

    /// What the user has a say in at this gate, for a new node whose strategy the user `left` like
    /// this. `None` for orders by hand.
    pub(crate) fn control(&self, left: Option<StrategySwitch>) -> Option<StrategyControl> {
        match self.orders {
            GatedOrders::Live => Some(StrategyControl::Arming(ArmState::Disarmed)),
            GatedOrders::Paper => Some(StrategyControl::Switch(left.unwrap_or_default())),
            GatedOrders::ByHand => None,
        }
    }

    /// Whether the gate may hold something back, so that the broker's copy of the input isn't the
    /// input's dataset.
    pub(crate) fn holds_back(&self, link: &NodeLink) -> bool {
        self.orders != GatedOrders::Paper
            || link.strategy_switch() != Some(StrategySwitch::NeverOff)
    }

    /// Whether the gate is for a strategy's orders on paper.
    pub(crate) fn is_for_paper(&self) -> bool {
        self.orders == GatedOrders::Paper
    }

    /// What the gate's orders are called in an error.
    pub(crate) const fn takes(&self) -> &'static str {
        match self.orders {
            GatedOrders::Live => "live orders",
            GatedOrders::Paper => "a strategy's orders that the user can switch off",
            GatedOrders::ByHand => "orders placed by hand",
        }
    }

    /// Whether a new order passes now.
    fn is_open(&self, link: &NodeLink) -> bool {
        match self.orders {
            GatedOrders::Live => link.arm_state() == Some(ArmState::Armed),
            GatedOrders::Paper => match link.strategy_switch() {
                Some(StrategySwitch::NeverOff | StrategySwitch::OnAgain) => true,
                Some(StrategySwitch::Off) | None => false,
            },
            GatedOrders::ByHand => true,
        }
    }

    /// The changes to give the broker for `changes` on its orders input, or `None` if it gets them
    /// as they are. `link` says whether the broker is armed or its strategy switched on.
    ///
    /// # Errors
    ///
    /// If a change's dataset has no time key, which the input's schema rules out.
    pub(crate) fn pass(
        &mut self,
        changes: &[Change],
        link: &NodeLink,
    ) -> Result<Option<Vec<Change>>, NodeError> {
        let mut passed = Vec::new();
        for change in changes {
            match change {
                Change::Reset(rows) => {
                    match self.orders {
                        GatedOrders::Live if self.seen_reset => link.disarm(),
                        GatedOrders::Paper => self.last_seen = None,
                        GatedOrders::Live | GatedOrders::ByHand => {}
                    }
                    self.seen_reset = true;
                    // The history is seen and never passed, even by an open gate.
                    self.mark_seen(rows)?;
                    passed.push(Change::Reset(rows_from(rows, rows.row_count())?));
                }
                Change::Append(rows) => {
                    let first_new = self.mark_seen(rows)?;
                    let new_rows = rows_from(rows, first_new)?;
                    if self.is_open(link) && new_rows.row_count() > 0 {
                        passed.push(Change::Append(new_rows));
                    }
                }
                Change::UpdateLast(rows) | Change::Revise { with: rows, .. } => {
                    self.mark_seen(rows)?;
                }
            }
        }
        Ok(self.holds_back(link).then_some(passed))
    }

    /// Marks `rows` as seen, and returns the index of their first row at or after the last
    /// time seen before, or the row count if there's none.
    fn mark_seen(&mut self, rows: &Dataset) -> Result<usize, NodeError> {
        let Some(ColumnValues::Timestamp(times)) = rows.key().map(|key| &key.values) else {
            return Err(NodeError {
                message: "the orders have no time key".into(),
            });
        };
        // The key is sorted, so the rows from that time on are the ones after a cut.
        let first_new = self
            .last_seen
            .map_or(0, |seen| times.partition_point(|&time| time < seen));
        if let Some(&last) = times.last() {
            self.last_seen = Some(self.last_seen.map_or(last, |seen| seen.max(last)));
        }
        Ok(first_new)
    }
}

/// The rows of `rows` from `first` on, or none if `first` is the row count.
///
/// # Errors
///
/// If `first` is past the row count, which the callers rule out.
fn rows_from(rows: &Dataset, first: usize) -> Result<Dataset, NodeError> {
    rows.copy_rows(first..rows.row_count())
        .ok_or_else(|| NodeError {
            message: "the order gate asked for rows past the end".into(),
        })
}

#[cfg(test)]
mod tests;
