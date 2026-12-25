# 0049: Resting orders, stops and cancels

- Status: accepted, amended by [ADR 0105](0105-orders-placed-by-hand.md) (three columns of the
  orders, the open orders as an output, orders placed during a bar, and whose turn it is within
  one) and by [ADR 0106](0106-live-orders-are-the-hosts.md) (a live broker's names, lifetimes, and which orders a
  reset cancels) and by [ADR 0107](0107-one-account-for-all-markets.md) (whose bars an order's lifetime counts)
- Date: 2026-12-10
- Issue: #201
- Amends: [ADR 0027](0027-orders-as-datasets.md), [ADR 0042](0042-feedback-edges.md)

## Context

[ADR 0042](0042-feedback-edges.md) gives orders a `limit` column, and the backtest broker
treats every limit order as good for the one bar after it. An exchange keeps a limit order open
until it fills or is cancelled, or until a time the order names, and has stop orders. A strategy
that rests orders has to be able to cancel them, and to learn from its fills which of its orders
still rest.

Orders reach a live broker through the gate of [ADR 0031](0031-order-ports-and-arming.md): only
an append's rows pass, each once, while the broker is armed, and never one dated before the last
the gate saw. History never arrives as an append ([ADR 0037](0037-history-never-arrives-as-an-append.md),
[ADR 0044](0044-live-rows-after-a-revise.md)). The gate has no notion of an order that changes
after it was sent, so a cancel can't be an edit of the row that placed the order: the gate drops
every update and revise.

A cancel needs a name for the order it cancels. Fills name an order by its time, and a strategy
may place two orders at one time, such as a stop-loss and a take-profit. The name has to stay
the same when history changes: after older bars load, a strategy works out all its orders
again, and a cancel it sends afterwards must still reach the order it means.

## Options

How a cancel is expressed:

1. **A row of the orders dataset** that names the order it cancels. It passes the gate as an
   append, under the same rules as an order, and the gate stays as it is.
2. **An edit of the order's row**, such as setting its quantity to 0. The gate drops every
   update and revise, so it would have to learn which edits are cancels and read the columns,
   and a revise is also how history arrives.
3. **A second dataset of cancels** on another port. The broker would need a second gated input,
   and a cancel and an order placed at the same time would arrive in no defined order.

How an order is named:

1. **A counter**, one id per order in the order placed. Simple, but loading older bars shifts
   every id after them, so a cancel sent after the load would name another live order, or one
   that never passed.
2. **Its time and an id** among the orders of that time. The time is the bar the strategy
   decided on, which history doesn't move, and the id only tells apart orders of one bar.

Whether a cancel that arrives as history passes the gate:

1. **It stays back**, as any row that arrives as history does.
2. **It passes**, on the grounds that a cancel only takes an order away.

## Decision

A cancel is a row of the orders dataset, an order is named by its time and its id, and a
cancel that arrives as history stays back.

**Orders.** The orders dataset gains `id: i64`, `stop: f64`, `until: timestamp` and
`cancels: timestamp`. An order is named by its `time` and its `id`. A row with a value in
`cancels` places nothing: it cancels the order placed at that time with the row's id, and its
other columns are ignored. A strategy leaves a cancel's quantity missing, so a broker that
doesn't know cancels reads it as no order. A row with no id is no order. Which rows get an answer is
in [ADR 0105](0105-orders-placed-by-hand.md#answers).

`stop` holds an order back until the price trades at it or beyond. An order with neither a limit
nor a stop is a market order, and one with both is a stop-limit order, which becomes a limit
order at its stop.

`until` is the order's lifetime. A missing `until` makes an order for one bar, the lifetime
ADR 0042 gave limit orders, so a strategy written for ADR 0042 keeps its meaning by writing
`until` missing. An order with an `until` rests in every bar dated at or before it and closes
unfilled at the first bar dated after it, without trading there. `UNTIL_CANCELLED`, the latest
time a timestamp holds (the year 2262), makes an order that rests until it fills or is
cancelled. A sentinel time needs no fourth kind of lifetime and no extra column, and no bar
reaches it.

**Fills.** The fills dataset gains `id: i64`, which with `order` names the order a row is about,
and `remaining: f64`, the quantity still open after the row, with the order's sign. An order
rests while its last row's `remaining` is not 0. A broker writes a row for each order in the
first bar after it: a fill, a close, or a row of quantity 0 that says it rests. Later rows
report a fill, a cancel or an expiry, each with `remaining` 0. A cancel of an order that isn't
open writes nothing, so the order's own last row stays the answer. A refusal is now a row of
quantity 0 and `remaining` 0; ADR 0042's rule that quantity 0 means a refusal no longer holds.

**The backtest broker.** At each bar it first takes in the rows dated before the bar, in row
order: it places orders, applies cancels and refuses an order whose limit or stop isn't a
number. A second order with the name of one taken in before is skipped, since its rows couldn't
be told apart. Then the orders it holds trade in the bar, in the steps of
[ADR 0105](0105-orders-placed-by-hand.md#whose-turn-it-is-within-a-bar). A cancel decided at a
bar's close reaches the broker before the next bar opens, so a cancelled order never trades in the
bar after its cancel. Orders fill in full.

The fill rules, with the open, high and low of the bar:

| Order | Buy | Sell |
|-------|-----|------|
| Market | the open | the open |
| Limit `L` | the open if at most `L`, else `L` if the low reaches it | the open if at least `L`, else `L` if the high reaches it |
| Stop `S` | the open if at least `S` (a gap past it), else `S` if the high reaches it | the open if at most `S`, else `S` if the low reaches it |

A stop-limit order whose stop the open is past trades as a limit order over the whole bar. One
whose stop is reached during the bar fills at its stop if its limit allows that price, and
otherwise rests as a limit order from the next bar: a bar's prices don't say whether the price
came back to the limit after it reached the stop, and the broker never fills at a price it
can't show was traded after the order could act.

A market order needs the open. Any other order needs the open, the high and the low. A bar
missing a price an order needs isn't one of its bars: an order for one bar waits for the first
bar that has them, and a resting order skips it. Each order waits on its own. ADR 0042 held back
every order while a limit order waited, which with resting orders would let one open limit
order stop every market order for as long as bars lack a high or low.

**History stays back.** A cancel that arrives as a reset, an update or a revise doesn't pass, as
any such row doesn't. A cancel only takes an order away, but taking an order away isn't safe
on its own. Cancelling a stop-loss leaves a position with no protection, and a strategy that
moves its stop cancels the old one and places a new one in one step: if history let the cancel
through and held the new stop back, the position would be left unprotected, while holding both
back keeps the old stop, which a live decision placed. The order a held-back cancel leaves
resting passed the gate while the user had armed the broker, and the broker's last row for it
still says it rests, so a strategy that reads its fills can cancel it again with a live row. Letting history through only for cancels would also make the gate read the
orders' columns and tell cancels from orders, where now it reads only the time key and is the
same for every broker.

ADR 0031's other rules hold for cancels too. A disarmed broker drops cancels as it drops orders, and arming doesn't send them later. Disarming stops what the
strategy sends; it doesn't touch orders resting at the exchange, which a live broker must show
the user. And a cancel dated before the last row the gate saw never passes, so a strategy cancels
an order at the bar it decides at, as `LimitDip` does.

**`LimitDip`** proves it. Holding nothing, it bids a dip with a limit order until cancelled, and
cancels it once the broker has said it rests and it has rested a set number of bars. Holding a
position, it protects it with a stop-loss until cancelled; when a close reaches its target it
cancels the stop and then sells at the target, for one bar. It has at most one order out, and
waits for the broker to close an order before it places the next, even after sending a cancel:
the order may fill before the cancel arrives, and two orders out could sell more than it holds.
For the same reason a row with no `remaining` doesn't end an order. While a cancelled order is
still out and still stale, it sends the cancel again every few bars, so a cancel a disarmed gate
dropped is sent again once the user arms the broker. An order the broker never answers keeps it
waiting, placing nothing more.

## Consequences

The orders and fills schemas change, so every strategy and broker changes with them: `MaCross`
writes an id of 0 and no stop, `until` or `cancels`, and `LimitDip` takes a
`LimitDipSettings`. A plugin strategy or broker has none yet.

Tests in `achart-trading` cover each fill rule and lifetime, cancels and `LimitDip` in a
backtest loop with replay, and a test of the gate shows a cancel passing only as a live append.

The backtest broker has no partial fills and no one-cancels-other order. A strategy that rests
a stop-loss and a take-profit together can see both fill in one bar, so `LimitDip` keeps one
order out at a time and pays for it in a step of latency when it swaps one for the other. A
close that crosses the target and falls back can make it cancel its stop and place one again,
which leaves the position unprotected for two bars each time.

A live broker maps an order's name to the exchange's order id, and must answer every order it
takes in with a row that has `remaining`, so a strategy reading its fills knows what rests. It
skips a second order with a name it has seen and ignores a cancel for a name it doesn't hold,
with names scoped to one arming. Resting orders outlive a disarm, which before this change bounded
what stayed at the exchange to one bar, and a disarmed gate drops the cancels a strategy sends.
So before a live broker accepts orders that live past one bar, it must cancel what it holds when
its orders input resets, and the host must let it learn of a disarm (#217).
