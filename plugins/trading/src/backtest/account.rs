//! The backtest's account: the book, bar by bar.

use achart_core::Timestamp;
use alloc::vec::Vec;

use super::Inputs;
use super::book::{Book, BySource, Mark, News, Reason, Source, Trade, WorkingOrder, same_bits};
use super::in_bar::{BarPrices, Outcome};
use super::order_input::Orders;

/// The position and profit or loss at one bar.
#[derive(Clone, Copy, Debug)]
pub(super) struct PositionRow {
    pub(super) position: f64,
    pub(super) pnl: Option<f64>,
    /// What each unit held cost on average.
    pub(super) average: Option<f64>,
    /// The part of the position that none of the open orders is there to close, with its sign.
    pub(super) free: f64,
}

impl PositionRow {
    /// Whether both rows have the same IEEE-754 float bits (including `-0.0`).
    pub(super) fn same_bits(self, other: Self) -> bool {
        let Self {
            position,
            pnl,
            average,
            free,
        } = self;

        position.to_bits() == other.position.to_bits()
            && same_bits(pnl, other.pnl)
            && same_bits(average, other.average)
            && free.to_bits() == other.free.to_bits()
    }
}

/// The broker's state after one bar, enough to rewind to it.
#[derive(Clone, Copy, Debug)]
struct BarState {
    /// The first row of each orders input not yet taken in after this bar.
    next_row: BySource<usize>,
    /// Where the book was after this bar.
    book: Mark,
    /// Total fills emitted on each output through this bar.
    fills_end: BySource<usize>,
}

/// The fills and positions produced while replaying a tail of bars.
pub(super) struct Replay {
    pub(super) fills: News,
    pub(super) positions: Vec<PositionRow>,
}

/// What the broker has done so far, bar by bar.
#[derive(Clone, Debug, Default)]
pub(super) struct Account {
    /// The first row of each orders input not yet taken in.
    next_row: BySource<usize>,
    pub(super) book: Book,
    /// State recorded after each bar processed so far.
    bars: Vec<BarState>,
    /// The orders of the bar being traded, kept so each bar doesn't need new room for them.
    trading: Vec<usize>,
}

impl Account {
    /// The state after `bar_count` bars, or `None` before bar 0.
    fn state_after(&self, bar_count: usize) -> Option<BarState> {
        self.bars.get(bar_count.checked_sub(1)?).copied()
    }

    /// Total fills emitted on each output by bars before `first_bar`.
    pub(super) fn fills_before(&self, first_bar: usize) -> BySource<usize> {
        self.state_after(first_bar)
            .map(|state| state.fills_end)
            .unwrap_or_default()
    }

    /// Restores the account to its state after `bar_count` bars (before bar `bar_count`).
    fn rewind_to(&mut self, bar_count: usize) {
        let state = self.state_after(bar_count);
        self.book
            .rewind_to(state.map(|state| state.book).unwrap_or_default());
        self.next_row = state.map(|state| state.next_row).unwrap_or_default();
        self.bars.truncate(bar_count);
    }

    /// Rewinds to before `first_bar` and runs bars `first_bar..`, returning the fills and
    /// positions emitted there.
    pub(super) fn replay_from(&mut self, first_bar: usize, inputs: &Inputs<'_>) -> Replay {
        self.rewind_to(first_bar);
        let before = self.fills_before(first_bar);
        let bars = &inputs.bars;
        let remaining = bars.times.len().saturating_sub(first_bar);
        let mut fills = News::default();
        let mut positions = Vec::with_capacity(remaining);
        for (row, &time) in bars.times.iter().enumerate().skip(first_bar) {
            self.take_in_orders_before(time, &inputs.orders, &mut fills);
            self.trade_bar(time, bars.prices(row), &mut fills);
            let position = self.book.position();
            let pnl = bars
                .close
                .get(row)
                .map(|close| self.book.cash() + position * close);
            positions.push(PositionRow {
                position,
                pnl,
                average: self.book.average(),
                free: self.book.free(),
            });
            if let Some(close) = bars.close.get(row) {
                self.book.see_price(close);
            }
            self.bars.push(BarState {
                next_row: self.next_row,
                book: self.book.mark(),
                fills_end: BySource {
                    strategy: before.strategy + fills.strategy.len(),
                    hand: before.hand + fills.hand.len(),
                },
            });
        }
        Replay { fills, positions }
    }

    /// Trades the working orders in the bar at `time`, which traded at `bar`, and writes a row for
    /// each that fills, ends, or rests with no row about it yet.
    ///
    /// A closing order for one bar that didn't fill there ends once everything else has traded,
    /// since another order's fill can end it before the bar is over.
    pub(super) fn trade_bar(&mut self, time: Timestamp, bar: BarPrices, news: &mut News) {
        // Most orders rest on as they were. No other order's fill changes that, since what becomes
        // of an order doesn't depend on its size.
        let has_news = |order: &WorkingOrder| {
            let stop_reached = order.stop_reached;
            !order.is_answered() || order.trade(time, bar) != Outcome::Rests { stop_reached }
        };
        self.book.put_in_trading_order(has_news, &mut self.trading);
        // The claims whose stop this bar reached without filling it, as a limit on it can do. The
        // bar can't tell whether the price was at the target before that, so the target doesn't
        // fill.
        let mut reached = Vec::new();
        let mut unfilled = Vec::new();
        for &seq in &self.trading {
            // Another order's fill may have ended or cut it.
            let Some(order) = self.book.order(seq) else {
                continue;
            };
            match order.trade(time, bar) {
                Outcome::Filled(_) if order.is_target() && reached.contains(&order.roots.claim) => {
                    self.book.rest(seq, false, time, news);
                }
                Outcome::Filled(price) => {
                    if let Some(WorkingOrder { quantity, .. }) =
                        self.book.may_trade(seq, time, news)
                    {
                        self.book.fill(seq, Trade { quantity, price }, time, news);
                    }
                }
                Outcome::Ended if order.closes && !order.is_over(time) => unfilled.push(seq),
                Outcome::Ended => {
                    self.book.end(seq, Reason::Expired, time, news);
                }
                Outcome::Rests { stop_reached } => {
                    if stop_reached && !order.stop_reached {
                        reached.push(order.roots.claim);
                    }
                    self.book.rest(seq, stop_reached, time, news);
                }
            }
        }
        for seq in unfilled {
            self.book.end(seq, Reason::Expired, time, news);
        }
    }

    /// Takes in the rows of both orders inputs dated before the bar at `time`, in the order of
    /// their times. Of two rows with one time the strategy's comes first, so a user can cancel an
    /// order placed at the time of the cancel.
    pub(super) fn take_in_orders_before(
        &mut self,
        time: Timestamp,
        orders: &BySource<Orders<'_>>,
        news: &mut News,
    ) {
        let due = |source| {
            let times = orders.get(source).times;
            let unread = times.get(*self.next_row.get(source)..).unwrap_or_default();
            unread.iter().take_while(|&&order| order < time).count()
        };
        for _ in 0..due(Source::Strategy) + due(Source::Hand) {
            let next = |source| {
                let row = *self.next_row.get(source);
                Some((*orders.get(source).times.get(row)?, source, row))
            };
            let both = next(Source::Strategy).into_iter().chain(next(Source::Hand));
            let Some((_, source, row)) = both.min() else {
                return;
            };
            if let Some(instruction) = orders.get(source).instruction(row) {
                self.book.follow(&instruction, time, news);
            }
            *self.next_row.get_mut(source) += 1;
        }
    }
}
