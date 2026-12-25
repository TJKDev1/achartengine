# 0105: Orders placed by hand reach a broker through the host

- Status: accepted, amended by [ADR 0107](0107-one-account-for-all-markets.md) (an account the host holds has
  several markets: what its columns count, how a stop gives way on paper, and what happens after
  a gap)
- Date: 2026-12-24
- Issue: #1012
- Work: #1016, #1017, #1116, #1018 and #1019, in that order
- Changed on 2026-12-24, before #1017 was built, to the trading design the user chose: paper orders
  have no screen by default, only the cancel of a stop asks, ⌘ or Ctrl with Enter confirms, and an
  order can have a target. Cancel all concerns every account and switches every strategy off
- Amends: [ADR 0031](0031-order-ports-and-arming.md) (two more port tags, and what a reset or a
  disarm touches), [ADR 0049](0049-resting-orders-stops-and-cancels.md) (new columns and outputs,
  and what a paper broker does with an order placed during a bar) and
  [ADR 0063](0063-panel-role-and-achart-ui.md) (how a panel asks for an order)

## Context

Orders come from strategies: a node writes rows to an orders dataset, and a wire takes them to a
broker ([ADR 0027](0027-orders-as-datasets.md)). A user who fills in an order ticket has no way to
send that order.

The gate on a live broker's orders passes a row only if it isn't dated before the last row it saw
([ADR 0031](0031-order-ports-and-arming.md)). A strategy dates a row by the bar it decided on, so an
hourly strategy's row at 13:00 carries the time 12:00. If an order placed by hand at 12:30 went
through the same gate, the strategy's row would be dropped, and it might be a stop-loss.

A strategy also works out what it holds from its broker's fills
([ADR 0042](0042-feedback-edges.md)). A fill of the user's own order must not look like one of its
own.

## Options

How the order travels:

1. **The host calls the broker** with a message of its own. The broker learns a second way to get an
   order, and the journal and the paper broker each have to handle both.
2. **A row in the strategy's orders dataset**, added by a node between the strategy and the broker.
   The two kinds of row share the gate's time and the strategy's fills. A dataset's times can't go
   back, so the strategy's row of 12:00 couldn't even be added after 12:30.
3. **A second pair of datasets**: an input for the orders placed by hand, and an output for their
   fills.

Who confirms:

1. **The panel**, with a button of its own. A panel is a plugin, so it could send an order the user
   never saw.
2. **The host**, on a screen it draws.

How an order is changed:

1. **Two rows**, a cancel and a new order, with the host waiting for the answer to the first. Each
   point at which this can stop leaves two orders at the exchange or none.
2. **One row that replaces an order.** The broker knows how its exchange does that best, and many
   change an order in place.

## Decision

Orders travel in a second pair of datasets, the host confirms them, and one row replaces an order.

### Terms

This page and [ADR 0106](0106-live-orders-are-the-hosts.md) use these words in one sense only:

- An **opening order** can open a position or make it larger. On a spot market that is every buy.
- A **closing order** can only make a position smaller. On a spot market that is every sale, whether
  or not its `closes` column is set.
- A **resting order** is with the broker or the exchange and can still fill.
- An **ended order** has filled, expired, or been cancelled or refused.
- An order **ends at once** if it has no `until`, or neither a limit nor a stop price. It fills or
  ends the first time it can trade, though it may wait for a bar that has a price.
- A **stop** is a closing order with a stop price, whoever placed it. It stays one after the price
  has reached it, for as long as it rests. An opening order can have a stop price too, and isn't a
  stop.
- A **target** is a closing limit order that the broker makes for an order's `take_profit`, or a
  limit order that took the place of a target directly. One that was a stop in between isn't a
  target any more.
- A **closing price** is the `close` of a bar, which changes while the bar forms.
- A **start** of a broker goes from when it starts over until its next reset of `open_orders`.

What kind an order is follows from the market and its side. On a spot market a buy with `closes` set
is refused.

### Ports and columns

| Port | Kind | What it holds |
|------|------|---------------|
| `orders` | input, optional | A strategy's orders, as before |
| `hand_orders` | input, optional | Orders placed by hand |
| `fills` | output | Answers to `orders`, as before |
| `hand_fills` | output | Answers to `hand_orders`, with the columns of `fills` |
| `open_orders` | output | A row for each resting order |
| `positions` | output | The whole account, whoever placed the order |
| `terms` | output, optional | What an order costs and may be, in one row |

A strategy is wired to `fills`. The host reads the other outputs from the graph and draws its lists
and lines from them. A broker without the three new ports takes no orders by hand.

`fills` and `hand_fills` have the same columns. Of a broker's outputs with those columns, the first
answers `orders` and the second `hand_orders`, and the host tells them apart by that. So
`BacktestBroker` has `fills`, `positions`, `hand_fills` and `open_orders`, in that order, and a
saved wire keeps its port.

These columns join the orders. A broker reads those of both inputs if they are there, so an older
strategy still connects.

| Column | Found in | Meaning |
|--------|----------|---------|
| `closes: bool` | both inputs | This is a closing order. The broker cuts it down to what is held, and refuses it if nothing is. |
| `replaces: timestamp` | both inputs | The order replaces the resting one placed at that time with the row's id, as `cancels` names one. Its quantity is what may still fill at the row's time. |
| `stop_loss: f64` | both inputs | A price at which what this order buys or sells is closed again, at a loss. |
| `take_profit: f64` | both inputs | A price at which it is closed again, at a gain. |
| `strategy: bool` | `hand_orders` | The order that `cancels` names came from `orders`. The broker answers in `fills`. |

`open_orders` is a list of what rests now. It is keyed by the order's own time and sorted by `time`,
`id` and then `strategy`, and a row goes away when its order ends. It has for each order its name
(the input as `strategy: bool`, `time` and `id`), the size left as `remaining`, the limit, the stop,
`until`, `closes`, `stop_loss` and `take_profit`. Two columns say more about a stop or a target:

- `of: timestamp`: the time of the order it came with, so a stop and its target can be shown as a
  pair. Its replacements keep it, whatever kind of order they are. A stop that was placed on its own
  gives its own time. It is missing for any other order.
- `kept: bool`: the broker holds the order itself, not the exchange, so it does nothing while the
  app isn't running.

The outputs say more than a strategy needs, for whoever shows them. A broker that doesn't know a
value leaves it missing, and a reader connects to a broker without the columns too.

| Output | Column | Meaning |
|--------|--------|---------|
| `positions` | `average: f64` | The average cost of what is held, before fees. A trade that makes the position smaller doesn't change it, and one that changes its side starts it again at that trade's price. It is a price, so above 0 for a short position too. The open gain is `position * (price - average)`. Missing when nothing is held, or when the broker doesn't know what was paid, as for coins bought elsewhere. |
| `positions` | `free: f64` | The part of `position` that no closing order in `open_orders` is there for, with its sign and never past 0. A stop and its target count once. An order that waits for a price counts too, also one that ends at once. |
| `positions` | `cash: f64`, `free_cash: f64` | The money in the account, in the quote currency, and the part of it that no resting order claims. |
| `open_orders` | `filled: f64` | What has filled of this order so far, with its sign. Its whole size is this and `remaining`. |
| `fills`, `hand_fills` | `asked: f64` | The size the order's row asked for, with its sign, before any cut. In every row, so a refused order still shows its side and size. What the old order or its partner filled since a replacement's row comes off without a reason, so an `asked` of 3 with a `remaining` of 1 can appear. For a stop or a target that the broker makes, the size it was made for, which grows as more of its order fills. Missing if the row had no valid size. |
| `fills`, `hand_fills` | `fee: f64` | What this fill cost in fees, in the quote currency. Below 0 if the exchange paid. Missing in a row that fills nothing. |
| `fills`, `hand_fills` | `limit: f64`, `stop: f64` | The order's own. Missing if it has none, or if its row gave a price that is no number. |
| `fills`, `hand_fills` | `closes: bool` | Whether it is a closing order. A refused replacement of a closing order says so too, also if its row forgot it. If the broker doesn't know the old order any more, it is what the row said. |
| `fills`, `hand_fills` | `of: timestamp` | The time of the order that a stop or a target came with, as in `open_orders`. A refused replacement has that of the order it names, and none if the broker doesn't know it. |
| `fills`, `hand_fills` | `reason: str` | Why the order was refused, ended or cut down. Missing for an ordinary fill. |
| `fills`, `hand_fills` | `message: str` | The exchange's own words, if it gave any. They come from outside, so a panel shows them as plain text, and the host limits their length. |

For an account that the host holds, [ADR 0107](0107-one-account-for-all-markets.md) says what `position`,
`average`, `pnl`, `cash` and `fee` count, since it has several markets and currencies.

`pnl` in `positions` stays the profit or loss of the whole account since its start, after fees where
there are any.

`reason` is one of these words, which `achart-trading` has as constants. A broker may have words of
its own.

| The order was | Words |
|---------------|-------|
| refused | `late` (it came too late to act on, such as one by hand older than 10 seconds, or it is a replacement whose own time is over), `invalid`, `too-small`, `too-large`, `no-cash`, `nothing-free` (nothing is there for it to close that no other order claims), `no-price`, `too-many`, `gone` (the order it was to replace has ended, which may be because it filled whole), `already-filled` (that order still rests, and has filled as much as this one asks for), `no-account` (the saved account can't be read, or is newer than the broker), `in-use` (another node has the account), `exchange` (the exchange refused it, see `message`) |
| cut down | `cut-to-cash`, `cut-to-free` |
| ended | `cancelled`, `replaced`, `expired` (its time was over), `flat` (it rested, and the position reached zero or changed side), `partner-filled` (its stop or its target sold all that both would close), `nothing-free` (another order sold what it was there for), `reset` (the strategy started over, and this order could have opened a position) |

What a row with a reason says follows from its other columns. If its `quantity` or its `remaining`
isn't 0, it tells of a cut. If both are 0, the order is over: it was refused if this is its first
row, and ended otherwise. So a reader that doesn't know a word can still say what happened, and
`nothing-free` can mean either. A stop or a target that the broker makes is never refused, so its
first row can say that it ended. Its `id` is 2^32 or more and its `of` is its own time, `order`. A
replacement of such an order has its id too, but an earlier `of`, and it can be refused.

A cut is told in the next row about the order, whether that row fills it or says that it rests, and
only there. If that row ends the order without a fill, it tells the end instead. What rounding takes
off is no cut.

These rules say which word an order gets if more than one is true:

- An order whose time is over ends as `expired`, whatever else happens in that bar, unless a row
  replaces it. A new one says so in its first row. Only a replacement whose time is over is refused,
  as `late`, since the old order stays.
- The time of an order for one bar is over once everything in that bar has traded. What ends it
  before that counts, whichever row came first.
- Of the others, the first of `partner-filled`, `flat` and `nothing-free` counts.
- `flat` is only for an order that rested, as far as the broker has said. If one bar sells
  everything and another closing order has no row yet, that one is refused as `nothing-free`. A stop
  or a target that the broker makes rests from the start, since no row asks for it.

`terms` has one row, which is replaced when something changes. The broker is the one that knows: a
paper broker from its settings and its market, a live one from the exchange. A ticket shows the fee
and the cost from it before the order goes. It decides nothing: the broker, and for a live order the
host, check each order themselves.

| Column | Meaning |
|--------|---------|
| `time` | When the broker last learned these |
| `taker_fee: f64`, `maker_fee: f64` | A share of an order's value, so 0.0026 is 0.26 %. A `maker_fee` below 0 is a rebate |
| `slippage: f64` | The share of the price that the broker adds when it checks whether the cash pays for a buy without a limit, at the market or with a stop. Missing or 0 if it adds none |
| `min_size: f64`, `min_value: f64` | The smallest order, in units and in the quote currency |
| `size_step: f64`, `price_step: f64` | The steps of sizes and prices |
| `exits: i64` | How many of a stop and a target an order may carry: 0, 1 for either of them but not both, or 2 |

The most that a buy without a limit can be is
`free_cash / (price * (1 + slippage) * (1 + taker_fee))`, rounded down to `size_step`. A ticket that
left the slippage out would offer a size that such a broker always refuses. The broker may round the
price with its slippage up to the next `price_step`, and the fee up. So a ticket rounds the same way
and checks the cost again, or offers one `size_step` less.

In a row that replaces a stop, `take_profit` sets the price of the one target that shares its claim,
and makes it if there is none. If `take_profit` is missing, the target stays as it is. A target made
beside a stop that a row places or moves lives as long as that stop. In a row that replaces an
opening order, a missing `stop_loss` or `take_profit` means none for what still fills, and what has
filled keeps its own.

**Optional inputs.** An input of any node may now be optional, so a broker runs without a strategy,
and beside one that has failed. A node declares it with `Node::input_is_optional`, and a plugin in
its Ports response. An optional input's schema names its key column.

While nothing is connected to it, it reads as an empty dataset with its declared columns. While its
source has no dataset yet, the empty dataset has the source's columns, since the node derives its
output schemas from them ([ADR 0032](0032-output-schemas-derived-from-inputs.md)). If those columns
change before the source's first reset, the node starts over.

Connecting and disconnecting the input, and an undo of either, make the node start over. The gate
never passes a reset's rows, so a row that comes with one is lost. The host must not write any row
of `hand_orders`, a cancel included, in a step with an edit that makes the broker start over,
whether the edit is to the broker's own wires or to any upstream of it. It writes the row in the
next step.

A source that fails after its first reset leaves its last dataset. If the source is replaced, the
node starts over and reads an empty dataset until the new source sends a reset.

While none of a node's inputs has a dataset, the graph dates its rows as it dates a source's: by the
time it last started over ([ADR 0047](0047-history-a-source-fetches-and-untimed-feedback.md)) and by
its live window ([ADR 0050](0050-rows-a-source-brings-in-late.md)). The live window stops counting
with the first dataset on an input. The start time stays a bound until the node starts over again,
so bars a feed fetches after that dataset came are still history if they are dated before its start.
It can also hold back an order on the bar that was forming then, which is the safe side.

A plugin can't declare a live window, so a broker plugin has one of 0. While none of its inputs has
a dataset, a fill that the exchange dates before the step counts as history, and an alert on it
stays silent. That ends when any input gets a dataset.

### Names

An order's name is its input, its time and its id.

| Order | Time | Id |
|-------|------|----|
| New, by hand | that of the step in which the user confirmed it, or asked for it on paper | 0 |
| New, from a strategy | the bar it decided on | from 0 up to 2^32, chosen by the strategy |
| Replacement | the row's | that of the order it replaces |
| The stop of an order | its order's | its order's id + 2^32 |
| The target of an order | its order's | its order's id + 2 × 2^32 |
| The next stop, once that one has ended | its order's | its order's id + 3 × 2^32, and so on with odd multiples |
| The next target, once that one has ended | its order's | its order's id + 4 × 2^32, and so on with even multiples |

The multiple is added to the lower 32 bits of the order's id. A target added to an order's stop is
that order's target and takes its time. Whether an order is a stop or a target follows from its
columns, never from its id. If the name of a stop or a target the broker makes is taken, it uses the
next free odd or even multiple of 2^32. A replaced stop hasn't ended: its replacement is the order's
stop from then on, and grows with later fills. The same goes for a target. A row that only cancels
uses up no name.

A replacement has the id of the order it replaces, so two orders with the same id have stops with
the same id. If a strategy moves both stops in rows of one time, the two rows give one name, and the
second is skipped. A strategy with several open orders has to give them different ids if it wants to
move their exits.

If the clock went back, a row by hand is dated just after the row before it, or after the start of
the host's node if there is none. Rows of `fills` are dated by the bar, as before. A broker that
keeps an account dates its rows of `hand_fills` by the step, and `BacktestBroker` by the bar, so the
same bars give the same rows whichever way they arrive. None is dated before the last row of its
output.

### The host's node and its gate

The host owns the node that writes `hand_orders`, one for each broker node. The input needs the tag
`orders-by-hand`, or `orders-by-hand-live` on a broker that trades for real. The host drops both
tags from any plugin's output, and gives its own node the tag of its own broker. So no plugin can
feed the input, and a node for paper can't be wired to a live broker. The node has no inputs. It
declares a live window, so its rows count as live ([ADR
0047](0047-history-a-source-fetches-and-untimed-feedback.md)).

The app has the host add the node in the undo group in which it adds the broker, so one undo takes
back both (#1018). If the host added it by itself, the user could never undo past that. The broker
owns the node, so removing or restoring one takes the other along
([ADR 0098](0098-nodes-own-nodes.md)).

**Waiting for a broker that starts over.** That can take more than a step. A new order or a
replacement waits at most 10 seconds and is then dropped, since one that comes late is dangerous.
Time the machine slept counts. This holds on paper too, before the broker's gate. Check 1 of
[ADR 0106](0106-live-orders-are-the-hosts.md) has the same number for a live order, counted from the
gate on. A cancel waits as long as it takes, since a lost cancel is dangerous too, and ends if its
order does. One that takes a stop away waits no longer than a new order, since the user said yes to
what they saw. While something waits, the host wakes a broker whose last update failed, and the user
can take the request back.

**A request is for the broker the user saw.** After an edit, an undo included, the same node may
trade another market or hold another account:

- A new order or a replacement that waits is dropped as soon as a step finds a difference in the
  broker's description, or in the nodes, wires and descriptions its inputs come from, all the way
  up. A wire that was taken off and put back between two steps is no difference. The inputs for
  orders don't count, so connecting a strategy changes nothing here.
- A cancel is dropped only if the broker's own description differs, since only that names the
  account.
- What another account's broker says is no answer to a request that went out before.

If another workspace is opened, nothing that waited is sent.

**Without an answer.** If a broker starts over before it has [answered](#answers) an order that went
out, nobody knows whether it took it. The host calls the order unknown and never sends it again. If
the order shows up at the broker later, the broker has answered after all. A cancel is answered only
once nothing it went to rests and no order it concerns is still without an answer, since that one
may turn up.

**A cancel right after a change.** A user who cancels means that nothing rests. While a replacement
has no answer yet, the host can't tell whether it rests or the order it replaces. So a cancel of
either goes to both, and through several replacements to all of them that have no answer and to the
first old order. A replacement that still waits is taken back. Taking back a replacement by itself
leaves the old order.

A cancel that waits still goes out if the answer to its order was lost meanwhile. The host then
judges by what it sent itself whether the order is a stop.

**What counts as a stop.** A stop is removed only once the user has said so
([below](#cancelling-changing-and-closing)). Until then the host refuses to cancel one, and to
replace one with an order that protects the position less. It checks when the user asks and again
right before it writes the row. The app asks the user, with a question that its own code draws, and
then calls a function of its own for a yes. A resting order counts as a stop if it has a stop price
and one of these holds:

- it has `closes` set, whatever the account holds;
- it trades against the position;
- it trades against an order that may fill first: one by hand that was asked for before and waits,
  or went out and has no answer yet, a replacement included, or a listed order without a limit and a
  stop price, whoever placed it, which fills at the next price;
- the broker doesn't say what it holds, or the host can't read the order.

An unknown order doesn't count for the third: the broker has run since, so its position has what it
took, and one lost answer would otherwise hold up every later cancel. For a cancel right after a
change, these rules hold for every order it goes to. An unknown stop is left out if the user named
another order, so a stop that may rest stays. If they were asked about the order they named, which
is a stop itself, and chose Remove, it goes too.

A stop can be moved without a question. The new order protects the position as well as the old one
if it

- is a stop marked with `closes`, on the same side;
- is for at least as much as the old one has left, or for all that is held if that is less. While
  an order is on its way, only the former will do;
- may fill for as long as the old one. One without `until` keeps the lifetime of the closing order
  it replaces ([below](#replacing)). If the broker lists no `until` for the old one, the host takes
  it to rest until it is cancelled;
- has no limit price beside its stop price, unless the old one had one. The market can go past a
  limit without filling it.

Any other change of a stop, such as to a size of next to nothing, would remove it in all but name.

The app may move the price anywhere, since there the user drags the stop in the app's own code and
sees where it goes. A panel may only move it closer to the market: up for a stop that sells, down
for one that buys, and with the same limit. A stop at next to nothing protects nothing either, and
the user sees only what the panel draws. So the user is asked first.

A panel can still change an entry that hasn't filled so that it loses its `stop_loss`, and nobody
asks. The app shows what was requested. That has to be settled before live orders (#1144).

One case stays open. An order with a price of its own, or one a strategy sends just then, can fill
in the very step that brings the cancel, and the host learns of it only afterwards. Then an order
with a stop price that isn't marked with `closes` can be cancelled although it has just begun to
protect a position.

**Closing.** The host takes the side and the size from what the broker holds in the step in which
the order goes out, not from when the user asked. It refuses to close if nothing is held. It also
refuses while it can't be sure how much there is: an order by hand from before waits or has no
answer yet, or the broker lists an order at the market that hasn't filled. One listed with `closes`
doesn't hold it up, since it can only make the position smaller and a closing order never sells more
than is held. Otherwise a strategy whose closing orders keep waiting for a price could hold up the
user's close for good. An unknown order doesn't hold it up either, for the reason above. The app
hears that there is one, so it can tell the user. A broker that doesn't say what it holds can't be
closed this way, and that has an error of its own. The close sells what a stop or a target claims
too, and once nothing is held, the broker ends every closing order that rests, as `flat`.

The account may still hold something after the close was answered. A strategy may buy in the same
step, and an entry that rests may fill before the close does, since on paper the close waits for the
next price. So the app reads `positions` before it says that the position is closed.

**What the host refuses besides.** Numbers that aren't finite, a size of 0, a price on the wrong
side, and a stop-loss on the wrong side of the target, also for an order at the market, which has no
price to compare them with. It doesn't compare `until` with the time: an order may be placed or
replaced during its last bar, which opened before now, and only the broker knows its bars. So the
broker refuses one that comes too late. For one broker at most 64 new orders wait.

`hand_orders` has a gate of its own, so its times don't touch the strategy's. The gate passes an
append's rows and never a reset's. It doesn't wait for the broker to be armed: arming is how the
user approves a strategy's orders, and the user has confirmed each of these rows, or asked for it on
paper. A reset or a disarm of `orders` concerns only the orders that came from `orders`. A broker
never cancels an order placed by hand because something about the strategy changed.

**When something starts over.** If the strategy's rows arrive as a reset and the broker isn't
starting over itself, the strategy has started over and may not know the orders it had. Its opening
orders end with the reason `reset`. Its stops, its targets and every other closing order stay, since
they protect a position. If the broker starts over itself (`Context::starting_over`), each input
arrives as a reset and that says nothing about the strategy. Then no order ends, opening ones
included.

**The switch on a paper broker's strategy.** Every plugin with an `orders` input for paper has a
gate there, which the user switches. It is there from the start, whether the plugin also takes
orders by hand or not, so that nothing about the node depends on whether the switch was used. As
long as the strategy was never off, the gate passes every change as it is, history included, and the
strategy trades as before. A node of the app's own, such as `BacktestBroker`, has no gate and no
switch.

- While it is off, no row passes. A reset passes at once as an empty one with the strategy's
  columns, so the broker ends the strategy's opening orders by the rule above. Every other order
  stays, and so does the position.
- Once it is on again, only rows that are appended after that pass. Rows that came meanwhile never
  do. A reset still passes empty, and an update or a revise not at all, since each could bring one
  of those rows.
- A reset also sets the gate's time back to that of its last row, which a live broker's gate never
  does. After a change from minutes to hours, the strategy's next order can be dated 13:00 although
  the gate has seen one at 13:05, and it may be a stop. So a row passes once for each instance of
  the broker and each reset, and a broker skips an order whose name it has seen. A row from the time
  the strategy was off can still pass if the reset leaves it out and an append brings it later: from
  a strategy that starts over by itself, from bars that start over with fewer rows and append the
  rest, or from a strategy that is built again and waits for its store or the network before it
  sends. That does less harm than a lost stop.
- Building the broker again keeps the switch, with other settings and with another version of its
  plugin. A live broker that was switched off is off too if it is built again as a paper one. A new
  broker, a copy and another graph start with the strategy on.
- An undo that brings a removed broker back brings its switch back. If the broker was removed before
  the workspace was opened, the host can't tell how the user left it, so it starts off. So does a
  node of the graph that wasn't a paper broker when the workspace was opened and that the history
  names, whether an undo, a redo or a new setting makes it one. A node that the history doesn't name
  starts on if a new setting makes it a paper broker after a restart, also if the user pressed
  Cancel all before.
- Cancel all switches every strategy off, and holds for every node that was ever in the graph. One
  that becomes a paper broker later, by an undo or another setting, starts off, whatever it was
  before. A node added after Cancel all starts with its strategy on.
- Every plugin that takes a strategy's orders has a switch of its own, also one between the strategy
  and the broker that passes them on. Orders arrive only if all of them are on.

The wire into `orders` is an ordinary one, not a feedback edge. The rules above hold for what an
ordinary wire brings.

The host doesn't save the switch, so the app does. After it opened a workspace it switches the
strategies off again before the first step, or their history would reach the broker. If the user
switched a strategy on again before the app ended, the next start doesn't know that it was ever off.
Its whole history then arrives as a reset, which a broker that keeps an account doesn't trade
([After a restart](#after-a-restart)).

An edit to the wire makes the broker start over itself: taking it off, putting another strategy on
it, or building the strategy again, as for another setting. So the opening orders of the old
strategy stay, although no strategy knows them any more. Until the broker learns why it starts over
(#217), the user cancels them.

### Replacing

A broker replaces an order in one step where it can. It never leaves two opening orders resting
where there was one. It takes off what the old order, and any that one replaced, filled at or after
the row's time. What a stop or a target grew by since then is added, so a user who moves a stop
while its order fills loses no protection. If its partner sold since then, the new order is cut to
what both would still have closed: a stop for 2 whose target has sold 1 can be moved with 1 left. If
that leaves nothing, or the old order has ended, it places nothing and answers that the row was
refused. The answer's `reason` says which it was. Every row that replaces an order gets an answer,
unless its name is taken, so none looks as if it were still on its way.

An opening order whose time is over counts as ended here, though the broker may not have ended it
yet. A closing order that ended only because its time was over can still be replaced, by a row
dated no later than the last time at which it could fill. A strategy that places a stop for one bar
decides on that bar's close whether to move it. It can't send the row sooner or know yet whether
the stop filled, and a refusal would leave the position without a stop for the next bar. The row is
refused all the same if

- another stop rests on the old order's claim, or, for a target, another target;
- the position has reached zero or changed side since, which ends the closing orders that rest too.

A cancel of a closing order whose time is over does nothing, whether or not the broker has ended it
yet, and a later row of the same step can still move it. So a stop is kept rather than lost.

If it leaves nothing and the old order still rests, what follows depends on that order. An opening
order ends too, as `replaced`: the row asked for no more than has filled, and the old order would go
on for its larger size. A closing order stays, so that no stop is lost. A row that is wrong
by itself changes nothing, such as one with no quantity or with a price that is no number. Nor does
one whose own `until` has passed when the broker takes it in: it is refused, and the old order
stays, whatever kind it is. Whether a time has passed is judged by the bars the broker trades in,
not by the clock. A row by hand is dated by the clock, so during the bar that its `until` names it
is dated after that. A broker that keeps an account still fills in that bar and takes such a row.
`BacktestBroker` acts from the next bar on, so it refuses it.

A replacement trades the same way as the old order and comes on the same input, or it is refused.
One whose name is taken is no replacement: it is skipped or refused ([Answers](#answers)), since its
answer couldn't be told from the other's.

These rules hold for what replaces a closing order:

- It is a closing order too, whether or not its row sets `closes`. A row that moves a stop and
  forgets the column would otherwise leave an order that can open a position once its target has
  sold everything.
- It stays on the claim of the old order, so it shares with the same stop or target, and counts as
  old as that order.
- A limit or stop order without `until` that replaces a stop or a target keeps the lifetime of the
  order it replaces, so that a strategy which moves its stop and forgets `until` still has one after
  the next bar. An explicit `until` counts. Without one, any other order lives one bar, also one
  that replaces an opening order.
- There is at most one stop and one target on a claim, so a row that would put a second one there,
  such as by replacing the target beside a stop with a stop, is refused.
- If it takes the place of a stop and isn't one, such as a limit order, the parts of the opening
  order that fill later get no stop, as after a cancel.

A closing order that replaces an opening one has a claim of its own, as if it were new: the stop and
the target that the opening order already has keep theirs.

### The stop and the target of an order

An order with `stop_loss` gets a stop order, with `closes` set, that the broker makes itself:

1. It places the stop as soon as a part of the order fills, and makes the same stop larger as more
   fills. A part below the market's smallest order waits for the next one.
2. If the price is already past the stop when the broker sees the fill, it closes at the market.
3. If the order is cancelled, the part that filled keeps its stop.
4. If more fills after the stop has ended, that part gets a new stop at the last price the user set.
   If it ended because the user cancelled it, later parts get none.

An order with `take_profit` gets a target by rules 1, 3 and 4. An order may have a stop, a target or
both. On a spot market both claim the same coins, so the two are one claim:

- What one of them sells comes off the other. The other stays for what is still unsold, and is
  cancelled when nothing is. So a target that is smaller than its stop leaves the stop for the rest,
  and the other way round.
- A broker that can't rest both rests the stop, and keeps the target itself. When the bid reaches
  the target of a sale, or the ask that of a buy, it sets the stop aside, sends the target as a
  limit order that ends at once, and places the stop again at once for what is left. While the price
  stays there, it tries again at most once a minute. It never leaves the target resting in place of
  the stop.
- When only the target is left, the broker rests it.
- If one bar reaches both, the stop fills. If the target is larger than the stop, what the stop
  leaves of it fills at the target: of 2 held with a stop for 0.5, 0.5 sell at the stop and 1.5 at
  the target. A stop with a limit that is reached and can't fill in that bar keeps the target from
  filling there too.

The host refuses a price on the wrong side of the order's own. A closing order can have no
`stop_loss`, and a `take_profit` only if it is a stop that rests. The target of a stop that ends at
once would outlive it and claim what others are there for. The market must not have reached that
`take_profit` yet, which the broker checks too, since a strategy's rows don't pass the host's
screen. That is how a position that has a stop gets a target later: the user replaces the stop with
one that has it. A position that has only a target gets a stop the same way: the user replaces the
target with a stop that has a `take_profit`. The user can move either, or cancel it.

### Whose turn it is within a bar

One order's fill can end or cut another, so the order in which they trade counts. A broker that fills
by whole bars takes them in these steps:

1. closing orders by hand that [end at once](#terms);
2. a strategy's closing orders that end at once;
3. all others, whichever input they are from;
4. targets.

Closing orders that end at once come first since they set aside what rests, so what rests may only
count on what they leave. Where a position can go below zero, a sale without `closes` isn't a
[closing order](#terms) and trades in step 3, also if it only makes the position smaller.

[Targets](#terms) come last, so that the stop fills if one bar reaches both. A closing limit order
that was placed by itself is one of step 3.

Within each step, orders trade as the broker took them in: by the time of the row, then the
strategy's first, then in the order of the rows. The strategy's come first so that a user can cancel
a strategy's order that has the time of the cancel. What a bar filled came before a row with that
bar's time, so a stop made by a fill comes after every order taken in before the bar and before
every row taken in later. An order that takes the place of another comes when its own row is taken
in. It keeps its age when claims are [cut](#closing-while-a-stop-rests), which is a different
question.

### Closing while a stop rests

[ADR 0107](0107-one-account-for-all-markets.md) has two rules of its own for an account the host holds: on paper
a stop gives way only as the sale fills, and an order at the market ends if its market falls behind.

An order with neither a limit nor a stop price ends at once whatever it replaces, and trades at the
first price it gets. An `until` still ends it if that price comes later.

A closing order may need coins that resting orders claim. If it fills or ends at once, the broker
**sets those orders aside**: it cancels them, sends the closing order, and places them again, under
their names, for what stays unsold. A closing order that may rest, such as a limit above the market,
is cut down to what is free, unless it names the stop in `replaces`. The screen then says that the
position has no stop. A row of `orders` never sets aside an order placed by hand.
With real money the broker makes a stop smaller instead of setting it aside
([ADR 0106](0106-live-orders-are-the-hosts.md#stops)).

An order by hand goes before a strategy's, also before one that is already waiting. A strategy's
closing order that ends at once may still wait for a price when the user places a closing order by
hand. When it trades, it is cut to what the orders by hand leave, and ends if that is nothing. If
both trade in one bar, the one by hand has the
[earlier turn](#whose-turn-it-is-within-a-bar): a strategy's sale would otherwise take coins that a
sale and a stop by hand both count on, and the stop would end.

If less is held than the resting closing orders claim, the broker cuts them down to it, in this
order:

1. those without a stop price of the input whose order closed a part, the newest first;
2. that input's stops, the newest first;
3. the other input's, in the same order.

So what is left keeps its stop as long as it can. An order belongs to whoever placed it, and so do
the coins behind it: stops go last among the orders of one input, and not across both. When the
strategy sells its coins, what is left is the user's, with the orders the user chose for it. A fill
that makes the position larger cuts no claim. An order that ends at once sets the others aside, so
it is cut only by what is held. If a strategy placed it, what orders by hand claim cuts it too, here
and again when it trades.

A stop or a target that came with an order is as old as the fill that made it, and not as that order.
So what was bought last gives up its stop first, which is also the one that appeared last among the
open orders. A is ordered first and rests, B is bought, then A fills. A's stop is cut first. If the
order fills in parts and its stop grows, the stop stays as old as at the first part. A closing order
that took the place of another is as old as that one. A target that a row puts beside a stop is as
old as that row. One that it only moves keeps its age.

A target beside a stop is cut with it. While both rest, they count as old as the older of them. Once
one is gone, the other has its own age.

An order whose `until` has passed claims nothing, though the broker may not have ended it yet. What
rounding leaves of the largest position since there was none is no position, and closing orders end
with it.

When a position reaches zero or changes side, the broker cancels every resting closing order. An old
stop would otherwise sell the next position.

### Asking

For an account that the host holds, a panel is connected to the account and not to a broker
node, and every request names its market
([ADR 0107](0107-one-account-for-all-markets.md#panels-and-the-whole-account)).

The user connects a panel to a broker node, on a control of the app's own code and never of a
plugin's. A panel has one broker at a time, and a broker can have many panels. Connecting isn't an
edit: it takes no undo step, and the panel doesn't start over. It isn't saved with the workspace
either, since a file from someone else could then connect a panel to the user's account.

**The choice is bound to what the user saw.** The host makes it when the user picks a broker, and
connects a panel only by such a choice. It holds the panel, its plugin and that plugin's code, the
workspace that is open, and the broker with its settings and everything its prices come from. Once
any of that has changed, the choice connects nothing and the user chooses again. Otherwise an app
that connects its panels again by itself would order at another account or in another market.

A connection ends by itself when what the choice is bound to changes, when the panel, its plugin or
the broker is gone, when the panel's instance is built again, and when other wires feed the panel
than before, since it may then show another account ([ADR 0108](0108-view-wires.md)). After those
last two, the same choice connects it again. The app disconnects its panels when it locks or the user
blocks one. Each connection has a number of its own that is never used again, so a request belongs to
one connection and not only to one broker.

Once a connection has ended, no new order, change or close that was requested with it goes out any
more, whether it waits for the app or for the broker, and the panel hears that at once. A cancel
that the broker was asked for goes on: the user wanted the order gone, and has no less reason to
when the app locks. An open question about a stop is over. The panel still hears what becomes of its
orders that went out, since they were its own.

**The app hears of a request** before anything goes out. It carries out what waits after each input,
and gets what the host did with each: asked the broker, asks about a stop, or refused it and why.
One that waits for longer than 10 seconds after the press isn't sent, except a cancel, and these are
the same 10 seconds it may wait for the broker. Two clocks count them, and the first to pass them
ends the order: the wall clock, so a sleep counts too, and one that never goes back, so setting the
wall clock back gives no more time. If the app carries
none out, a step ends each request that is too late, and the plugin's log says once for each
connection what the app has to call. A request that ended is gone for good: nothing can send it
after the panel heard that, or the user would order twice.

**The panels can't crowd out each other or the user.** Up to 64 requests wait for the app, and any
more are refused and counted. One panel has at most 8 orders waiting for a broker and one open
question about a stop. All panels together have at most 64 orders waiting for one broker, and those
the app places itself have places of their own.

**The panel requests** an order with a host call, 43, which gives the side, the kind and the
numbers: a new one, one in place of another, a cancel or a close. It has no field for a broker, so a
panel can't name one, and it never learns which it has. It can ask only whether a request can reach
one, with call 44. It needs the `orders` permission, and `orders: live` for a broker that trades for
real. With its request it can say where the control is that the user pressed, so the app can draw a
question beside it. That decides nothing else.

**One request for each press or key.** The host counts, before the plugin sees the event:

- The primary button, a finger and a key each have one request, from the event in which they go down
  to the one in which they come up. So a button can act on release, and a drag can end with a
  request, or use it while it moves, also outside the panel.
- Several that are down at once have one each, since each is a press of its own. One for everything
  that is held could block a panel for good after a release that the host missed.
- A held key's repeats can't request anything, not even with the key's unused request: nobody
  presses anything at that moment. A key that is down already when the window gets the focus counts
  as held.
- Shift, Control, Alt, Meta and keys without a name have none, so ⌘ with Enter has one.
- Nothing else has any: other buttons, a pointer that moves with nothing pressed, the wheel, typed
  and pasted text, focus, and every message that isn't an input.
- The button's press loses its request when the pointer leaves the panel while the host doesn't hold
  it for a drag, or when the system says that it left the window. The panel may then never hear the
  release. Every press loses it when the panel loses the focus, and when it is connected to another
  broker or none.
- A request uses up its press, also if it is refused because no broker is connected. Otherwise the
  panel could try again until one is, and order with a press from before.

**The window has to be in front.** A click on a window behind another brings it to the front, and
the system gives the window that click too. It may land on a Buy button that the user hardly saw. So
a press gives no request if its window isn't active, or became active less than 0.3 seconds before
it began. It doesn't matter what brought the window forward, or whether the press is a button, a
finger or a key.

- It goes by the panel's own window. Two windows of the app are no nearer to each other than to
  another app's.
- It holds for the whole press, a drag and its release included. The next press is judged anew.
- A window that goes away and comes back starts the 0.3 seconds again, and what was held down in it
  counts for nothing.
- The time is the one the user had. The systems give no usable time with a press, so one that waited
  behind a slow redraw would look late. The host counts the time its loop waits in full, and each
  stretch of work as 50 milliseconds at most.
- The panel gets every event as before, and the refusal reads like that of a press it has used, so
  it learns nothing about the window. The app hears the reason.

The time is needed because the focus and the press come as two events with nothing that ties them
together. On macOS the window became active 0 to 3 milliseconds before the click that brought it
forward, tried by hand with the example `press_log`. That Windows, X11 and Wayland behave alike is
only read in winit's source. Live orders wait until it was tried on each (#1140).

If a system never says which window is active, no press counts. That is so on X11 without a window
manager and on Wayland without a keyboard, on paper too. The app can ask whether presses count in a
window, and say so. The panel's button stays enabled there for now.

**A panel's presses end** when it leaves its window, also by an undo, and when it loses the
keyboard. The host does this itself and not only through the events, since the panel may never get
the release. The app can end every press too, for when it opens a dialog.

**The app asks by the same record** whether the press it handles was meant for what is on the
screen. For a dialog it gets the stricter answer: the press also has to begin a second after the
dialog opened, or after a number in it changed, and a second after any other press. The second also
starts again when the window becomes active. It is there for reading, and a dialog that opened while
the user was in another app is new to them when they come back. The other answer goes by the window
alone, for what needs no reading, such as unlocking.

Only the event loop notes a press. A command, a palette's plan and the developer channel can't make
one. One that runs while a press is handled, such as a plan the user picked with Enter, doesn't see
that press: it is no answer to what the steps ask. The host does this for the shell's commands and
for plans, and the app for its own commands, with `Host::without_input`.

On Windows and X11 winit makes up a release of each key that is held when the window loses the
focus, and says only afterwards that it did. The loop takes such a release for the end of the
window's turn, so switching away with a key held isn't letting it go on a button.

The actions that a screen reader sends through the semantic tree are meant to count like a
key's press, with the same waits, once the host passes them on. Before that, a security review has
to settle what it means for live orders that other programs can send such actions. Until then they
don't count.

Each request belongs to the connection it was made with, so one for the old broker never goes to the
new one. If the plugin fails in the event in which it requested an order, the request is dropped
with the event.

The host counts what it refuses, and the app hears how often and why, so a panel that asks all the
time can't flood it. The panel hears what became of each of its own requests, and the names of its
own orders only. The words for an order that wasn't sent can tell it a little of the account
besides, such as that nothing is held. That stays, since the user gave the panel the permission and
connected it. The rest it reads from the broker's outputs, if it is wired to them.

On a live broker a request for an order, a change or a close opens the host's screen and does
nothing else. On a paper broker it is carried out at once, unless the user turned the screen on for
paper. A request to cancel is carried out at once on both, but for a stop the host asks first. A
change that protects the position less than the stop did asks the same question, and so does a
panel's request to move a stop away from the market or to give it another limit.

After a panel's cancel or paper order, the host shows what was done and which panel asked, with the
control that blocks the panel's requests. What the screen would warn of, it says beside the order
where no screen opens.

A broker node trades one market, fixed with its account. Its prices come from a source fixed there
too, whatever the panel or a chart shows.

One screen is open at a time. The user can block a panel's requests on it. Something the user asks
of the host itself, such as closing a position, takes the screen over.

### The screen

It says in the host's words what the broker will get: the exchange and account, paper or live, the
market, the side, the size, the kind of order and its prices, its stop and the loss there, how long
it lives, its value, which panel asked, and whether an armed strategy trades the same market. If the
host has no price from the last 10 seconds, it shows no value and doesn't let through a live opening
order.

The press on the confirm button counts only if

- it starts and ends on the button;
- a second has passed since the screen opened, since its window became active, since the last press
  anywhere, and since the last number changed;
- it isn't the press that brought the window to the front.

The button isn't where the pointer was when the screen opened. From the keyboard, ⌘ with Enter
confirms on macOS and Ctrl with Enter elsewhere, by the same rules about the second. A held key
doesn't count. The focus starts on Cancel, but Enter alone does nothing, and Escape cancels.
Commands, the palette's plans and the developer channel can't press it.

The screen counts once, and closes a minute after it opened, on a clock that doesn't go back and
counts time asleep. If the value has changed by more than 1 % from the one shown, it shows the new
one and the second starts again. It is void as soon as

- the broker node, its wires, its account or its market changed;
- the panel lost the permission it asked with;
- the host's node feeds anything but its one broker.

After the press, the host shows the order as not sent, sent, or unknown until the broker answers. If
no answer comes, it says so and never sends the order again. For paper the screen is off unless the
user turns it on. Nothing turns it off for a live order.

### Cancelling, changing and closing

What this part says of a paper account that no open workspace uses, and of a second broker node with
the same account, holds for plugins. The app's own is always there
([ADR 0107](0107-one-account-for-all-markets.md)).

| The user | What happens |
|----------|--------------|
| clicks the host's cancel control | The order is cancelled at once, a strategy's too. If it is a stop, or the broker can't tell, the host asks first. |
| presses the host's Cancel all | On every account, every resting order except the stops is cancelled at once, a strategy's too. Every strategy is switched off. |
| clicks Stops too, beside an account in the result | The host asks about that account's stops, which are cancelled when the user confirms. |
| asks through a panel to cancel | The same as with the host's cancel control. A panel can't ask for Cancel all. |
| moves a line, or edits an order | On a live broker the screen shows the old and the new. One row with `replaces` is written. |
| closes a position | On a live broker the screen opens. The host works out the side and the size and sets `closes`. |

**The question about a stop** is drawn by the app's own code and never by a plugin's, on paper too,
and whoever asked for the cancel. For a panel's request the host tells the app that it has to ask,
and carries the request out only once the app says that the user chose Remove. For a change to an
order that protects the position less, Remove carries out that change, in one step.

The question is drawn beside the order, or on the panel beside the control that the plugin named,
which the host cuts to the panel. The plugin hears only that the user is asked, and then what came
of it. It has Keep and Remove, and the app shows one question at a time. It says that the position
is left without a stop, and that parts of its order that fill later get none. The focus is on Keep,
which is also what Enter and Escape do. For Remove, the rules of the screen's confirm button and its
keys hold. The question counts as a screen: only one of the two is open at a time, and a panel's
request can't replace one that is open. It closes after a minute too, and is void once the stop has
changed or ended.

There is one question for each order. Who asks for the same again, in that panel or another, joins
it, and hears the same answer. Another request about that order is refused while the question is
open. The answer is about the stop as it was when the question opened. If it has another size, price
or lifetime since, or has ended, the question is over and the panel hears that nobody answered. For
a change of a stop, that also holds if another size would now protect what is held. It is over as
well when the position changes side, and when the user asks the host itself for a change of that
stop.

**The user's yes is about what the question showed.** The host compares that once more right before
the request goes out, since the broker may have started over, or a change of the stop may have gone
out in the same step. If it differs, nothing goes out and the panel hears that nobody answered. If
the stop has ended, the panel hears that instead. The same holds for a stop the user removes in the
app itself, as it was when the app asked the host. While the broker starts and says nothing, the
request waits, and a question that is still open stays open. A yes doesn't wait for good either:
unlike a plain cancel, one that takes a stop away is too late after 10 seconds, whoever asked. So it
is a request of its own, also beside a plain cancel of the same order.

**Cancel all** is the app's panic button. One press concerns every account, live and paper,
whichever is selected:

- It switches every strategy off first, so none places its orders again. A strategy on a live broker
  is disarmed. A paper broker's `orders` input has [a switch](#the-hosts-node-and-its-gate) instead.
  It stays off, also after a restart, until the user turns it on, on the host's own control and with
  the app unlocked. Neither is an edit to the graph.
- It asks nothing. The user holds the button for 0.6 seconds, or presses ⌘ ⇧ ⌫ on macOS and Ctrl
  Shift Backspace elsewhere. The keys work in every window of the app, whatever has the focus and
  whatever is open. A held key counts once. Commands, the palette's plans and the developer channel
  can't press it.
- It keeps the stops, since they protect the positions, and any order that the broker can't tell
  from a stop. A target isn't a stop, so it goes.
- Each account is cancelled by itself. One that doesn't answer holds up no account with another key,
  and one with the same key only until the request is given up.
- A live account is reached also while no open workspace uses it, since its orders can still fill.
  For a paper account that no open workspace uses, the host saves the press and switches its
  strategy off, and cancels the orders when a workspace next opens it, before any of them can fill.
- One that isn't finished is saved with each account and goes on after a restart, for the orders it
  had taken and no others. The result is shown again then.

**The result** names each account, the live ones first. For each it says which orders are cancelled,
which are still open and why, which it knows nothing certain about, and which stops it kept. It says
what the account holds, and whether a position has no stop. For an account that didn't answer, it
shows holdings and stops as last seen, with the time.

An account isn't reached if its key is missing or has changed since setup, if its exchange is
switched off, if another running copy of the app holds its key or has the paper account open, or if
its broker failed or takes no orders by hand. The result gives the reason and says that nothing was
cancelled there. If another copy has the account, it says that strategies there may still be on. For
a paper account that isn't open anywhere it says that the orders are cancelled when it opens.

The result says that all is cancelled only if every account was reached and no order is left there,
of whatever kind. Trying again concerns only what is still open or not certain, and every account
that wasn't reached.

**Stops too** stands in the result beside the stops an account kept, and takes them on that account
alone, with the orders that the broker can't tell from a stop. It asks the question about a stop
once for all of them: the question names each, and Remove takes only those it shows.

An order may be on its way at the moment of the press. Cancel all takes it too, but a stop only once
the user confirmed it in the question of Stops too:

- An order that is set aside isn't placed again.
- One that is confirmed or past its gate, and not sent yet, isn't sent.
- Of a replacement, neither the old order nor the new one is left, unless one of them is a stop.
  Then a stop is left: the new one if both are, and the old one is placed again if it was already
  cancelled and the new one isn't a stop.

A stop that is kept is placed again, or replaced, as if nothing had been pressed. The broker saves
what it is about to cancel, so a restart doesn't place such an order either. If it can't save that,
it cancels anyway, and the host says that a restart may place the order again.

An order counts as cancelled once the broker says that it has ended. The host also names each order
that filled first.

The host's cancel control and Cancel all also work while the app is locked. Then they take only
opening orders, on paper too, and there is no Stops too
([ADR 0106](0106-live-orders-are-the-hosts.md#cancelling-and-the-lock)). A paper account takes no
new order, change or close from the user then either.

A strategy's order can be cancelled by hand and not moved, since the strategy would place its own
again. If that strategy is armed, the host says that it may.

### Answers

**Every row that asks for an order gets an answer.** An order is answered once `open_orders` lists
it, or once a row about it in `fills` or `hand_fills` says that nothing is left of it, as for a
refusal. A row that says how much still rests is no answer yet. The answer may come in a later step,
for example because the broker first saves the order.

| A row | Gets an answer |
|-------|----------------|
| without an `id` | no, since no answer could name its order |
| that sets `cancels` | none of its own: the rows about the order it names say what became of it |
| whose name the broker has taken before | only a refusal, if at all: see below |
| that sets `replaces` | yes. One without a size is refused as `invalid`, and the old order stays |
| with no size, or one that is 0 or no number | no, it asks for nothing |
| any other | yes |

The first line that fits counts. The host asks `achart_abi::orders::asks_for_order`, which can't
know the taken names. `BacktestBroker` can't call it, since its crate depends only on `achart-core`,
so a test checks that it answers the same rows. A cancel can name an order that has no answer yet,
and the broker cancels that one too.

**The row that ends an order has exactly 0 in `remaining`.** If the number is missing or rounding
left a speck, and `open_orders` never listed the order, it stays on its way for the host. A close by
hand is then refused, since the order could still change the position.

**A broker never places a second order under a name it has taken before.** What it does with such a
row depends on the first order:

- If that one rests or is still being saved, the broker skips the row. It mustn't refuse it: the
  refusal would look like the end of an order that can still come to rest.
- If that one has ended, the broker skips the row if its outputs show that order, and refuses it
  otherwise, for example as `late`. It may refuse it in the first case too.

So the outputs show every name that is skipped, or will once its order is saved. A broker that no
longer knows its old names can refuse every row that is dated before the last one it took and
doesn't name an order that rests or is being saved.

**The host keeps the orders of a strategy that have no answer.** A paper broker's node notes each
order as its row passes the gate, with its size, prices and `closes`, since a broker may never list
it. It takes the order out with its answer. The host notes only appended rows, also one dated before
the last, so the broker answers those too. For a node that lacks `fills` or `open_orders` it keeps
nothing.

**In doubt the host notes an order too many and never one too few,** since one that is missing could
turn up after everything seemed cancelled. So before it says that nobody knows of an order, it looks
for the name in all of `fills` and `open_orders`.

- A row that repeats a name that was answered since the last start isn't noted. After a start it is,
  since the host can't tell whether the broker took the first one.
- At most 4,096 orders are kept for one broker. If there are more, the latest are dropped, and the
  list says that some are missing until a start that began later has ended. The host remembers as
  many answered names. A strategy that sends more answered orders again can fill the list with them,
  and it then says so although none is missing.
- If a broker has several inputs for a strategy's orders, two orders can have one name, and an
  answer doesn't say whose it is. So its list always says that some are missing.

A broker should append to `fills` and send the whole output as a reset only at the end of a start,
since the host reads every row that changes. A reset of `open_orders` with each change is fine,
since that list is short.

A node that is built again from the same description takes these orders over, also on a new module
or after an undo of its removal. They are unknown then, as after any start. With other settings it
can have another account, so it begins with none. The host saves none of this. The app's own account
in the host has no such node, and orders of several strategies. It keeps this list itself, by
`origin` ([ADR 0107](0107-one-account-for-all-markets.md), #1166).

### Paper brokers and bars

This is for a plugin that keeps an account. For the app's own paper broker, [ADR 0107](0107-one-account-for-all-markets.md)
says how it goes through the bars it missed, in place of rule 4.

[ADR 0049](0049-resting-orders-stops-and-cancels.md)'s table fills an order from the first bar after
it. An order placed during a bar can't wait for that, and the bar's high and low may come from
before it. So a broker that keeps an account between runs, as a paper broker does, follows these
rules:

1. It takes in a row of `hand_orders` in the step that brings it. The answer may come later
   ([Answers](#answers)). A cancel of an order that the broker already has is taken in before the
   price of that update. Every other row is taken in after the price, in the order of the rows. A
   cancel whose order comes in the same update so stays behind it: taken first, it would find
   nothing.
2. Until the bar ends, it fills the order only at a closing price that arrives in a later step, if
   the order's prices allow it. From the next bar the table applies.
3. The stop and the target of an order count as placed when the order fills, so rule 2 holds for it
   from then on.
4. After a gap in the feed, or a reset or revise of the bars, it goes on from the first price that
   arrives, and uses only closing prices until the next bar.

`BacktestBroker` keeps no account and works out its fills from the bars alone, whichever way they
arrive. There an order's stop and target act from the bar after the fill. It allows a short position,
so it isn't a spot market, and only an order with `closes` set is a closing order there. It has no
fees, no cash and no `terms`.

### After a restart

Where an account that the host holds is kept is in [ADR 0107](0107-one-account-for-all-markets.md).

The host's node starts with no rows, so an order that was confirmed but didn't reach the broker
isn't sent then. The broker keeps its resting orders and its position, and places no second order
under an old name ([Answers](#answers)). For a paper broker the account has a name in the node's
settings, and the store holds its state under that name. Such a broker takes from `orders` only rows
that are appended, as the gate does for a live one. Otherwise a strategy's whole history, which
arrives as a reset, would trade again.

A broker that keeps an account sends nothing on `hand_fills`, `open_orders` and `positions` until it
has read the account. An empty list would say that every order has ended. Until the first list the
host takes no order for that broker, a request waits, and an unknown order stays unknown. A node
that is built again has no outputs until it sends some, so the broker only has to leave out their
changes, which a node may do when it starts over. A broker that starts over without being built
again still has the account in memory, and its outputs stay as they were until it sends a reset.

The host's node is journaled, and so is every broker that trades for real, so a replay shows the
orders and sends none. A plugin that takes a strategy's orders on paper is journaled too, since what
reaches it depends on when the user switched the strategy, which a replay can't know. Placing an
order isn't an edit, and undo doesn't touch it.

### The end of a start

**The next reset of `open_orders` ends a broker's start.** Until then the graph still has the list
from before, which counts for nothing. With that reset the broker has sent what it has: the orders
that rest, and in `fills` and `hand_fills` each at least the latest 256 orders that ended before the
start, or all that it still has.

**With it a paper broker promises that no order from before the start turns up any more.** So an
order whose outcome was unknown, and that `open_orders` doesn't list, doesn't rest, whatever the
other outputs say of it. They only say what became of it: it filled, or it ended in another way. If
they have no row about it that leaves nothing, the broker doesn't have it. It never arrived, or it
ended longer ago than they go back. The host doesn't conclude any of that by itself. A live broker
promises nothing of the kind ([ADR 0106](0106-live-orders-are-the-hosts.md)): the end of its start
says only what rests by the exchange's own list.

**A paper broker ends its start only once every row it took before the start is saved and listed, or
refused.** It needn't wait for later rows, and must not wait for them without a limit: a strategy
that sends a row in every step would keep the start from ever ending. The host sends nothing by hand
during a start, so an unknown order is always from before it, and a strategy's later orders wait for
their own answers.

A broker that starts over without being built again keeps its memory, as after an edit to one of its
wires or an update that failed. If it didn't wait, this could happen:

1. The broker has taken an order and is saving it. It says nothing of the order yet, since one that
   is listed and then lost in a crash would be worse.
2. It starts over and sends its list without the order.
3. The host takes the order for one that isn't there.
4. The save goes through, and the order rests.

A new instance can't do this. The gate gives it no row from before, and what the old one saved is in
the store before the new one reads it.

**At a paper broker that keeps an account nothing fills during a start, nor in the update that ends
it.** Until then the host doesn't know what rests, so its cancels can't go out, and an order that
the user has cancelled would fill. That holds for a stop too. It goes on in the next update, and
fills at the first price the broker looks at then, as after a gap. `BacktestBroker` keeps no account
and fills in its first update, and an exchange fills at any time.

**A row in `positions` says that the account is there.** While a broker has said nothing, a panel
reads an empty `open_orders`, which looks like that of an account without orders. So:

- A broker sends no row of `positions` before it has sent `open_orders`. Both may come in one
  update. While it holds back its first `open_orders`, it holds back `positions` too.
- An account that has been read has a row in `positions`, also when nothing is held. With that row,
  an empty `open_orders` means that nothing rests.

`BacktestBroker` sends all its outputs in one update and has a row in `positions` for each bar. So
it has none before the first bar, and a panel takes its account for one that isn't there yet.
Nothing can trade before that bar either.

## Consequences

A ticket is an ordinary panel plugin. On a live broker a hostile one can bring up a screen with a
wrong order on it, which the user still has to read. It can also cancel an order that isn't a stop,
one for each press or key in the panel, since cancelling asks nothing. On paper it can place orders
the same way.

A strategy that knows nothing of the new columns works as before.

A strategy doesn't learn what the user trades by hand in its market. If the user sells coins, the
strategy may still sell as many as it bought, as long as the account holds them. The screen warns
when an armed strategy trades the same market.

The stop of an order exists only once the broker has seen the fill, unless the exchange holds it
together with the order. Without that, a resting order that fills while the app isn't running leaves
a position with no stop. The screen says so for each such order, and the host marks every position
that has none.

In a backtest, a bar that reached both the entry and its stop fills only the entry, which can make
the result look better than trading would have been.

On a spot market the position is the whole balance of the coin, including what the user bought
elsewhere. The screen for closing shows how much that is.

Two broker nodes can name one paper account: in one graph, or because the workspace is open twice.
So a broker claims its account with `storage::claim` before it reads it
([ADR 0021](0021-storage-host-calls.md)), and only the first gets it. Without the claim, a broker
writes nothing and refuses each order as `in-use`. A broker that crashed keeps its account until it
is removed or built anew.

Apart from the lock, paper trading needs nothing from the keys or from ADR 0106.
