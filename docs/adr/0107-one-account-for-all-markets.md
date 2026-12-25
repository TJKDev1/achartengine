# 0107: The host holds an account for all its markets, on paper as for real

- Status: accepted
- Date: 2026-12-24
- Issue: TJKDev1/achart-app#227, with #1092, #1134, #1141 and #1147
- Work: a trial of a second graph first, then the account, the paper broker, and the live broker
  with #1092
- Amends: [ADR 0105](0105-orders-placed-by-hand.md) (what `position`, `average`, `pnl`, `cash` and
  `fee` count, how a stop gives way on paper, orders at the market after a gap, how a panel is
  connected and asks, rule 4 of "Paper brokers and bars", and where a paper account is kept),
  [ADR 0106](0106-live-orders-are-the-hosts.md) (an account has several markets, and the app's own
  paper broker is no plugin) and [ADR 0049](0049-resting-orders-stops-and-cancels.md) (how long an
  order for one bar lives)

## Context

A paper broker is a node today. It has one market, and its account is in the plugin's store, which
belongs to a workspace. So each market has money of its own, every new workspace starts with a new
account, and a stop works only while a workspace with its broker is open.

At an exchange there is one balance. BTC bought for dollars can be sold for euros, an order in one
market lowers what is free in all the others, and a stop works whatever the user looks at. The user
wants paper to work like that. Trading for real needs the same: ADR 0106 has one live broker for
each account and market, and a key at an exchange has one balance for all of them.

## Options

Who holds the account:

1. **Each broker node, in a store they share.** `storage::claim` keeps all but one of them out, and
   a store answers in a later update. Two nodes would see the same free cash in between.
2. **One node for all markets.** A node lives in the graph of one workspace, and goes with it.
3. **The host,** beside the graph. The nodes are windows into it. The host gets more code, and the
   app's paper broker stops being a plugin.

Who fills an order on paper:

1. **The broker node,** from the bars of its own source, as today. One market open twice fills an
   order twice, or somebody has to choose the node that counts. A market that is open nowhere has no
   prices.
2. **The account,** from a price feed for each market that it opens itself. Each costs a connection,
   also when nobody looks at it.

What keeps paper apart from real money:

1. **A flag** in the account, checked before an order goes to an exchange.
2. **Types.** The code that sends takes only what a live account makes. Some code has to be generic
   for it.

What Close sells, when some of the coins were bought in another market:

1. **Every coin of the kind,** as an exchange's own page does. One rule everywhere, and nothing is
   left afterwards.
2. **What was bought in this market.** Close undoes what the chart shows with its average and its
   gain. Selling too little can be put right with one more press, and selling too much can't. On a
   live account the other coins may be ones that somebody has held for years.

## Decision

The host holds the account. A paper account fills orders from price feeds of its own. Types keep
paper apart from real money. Close sells what was bought in its market, which the user chose.

The words are those of [ADR 0105](0105-orders-placed-by-hand.md#terms), and these:

- A **currency** is anything a balance counts, coins included. A market trades its **base** for its
  **quote**.
- An **executor** takes, changes and cancels orders for an account, and says what filled or ended.
  The paper executor matches them against bars. For a live account it is the `Exchange` of ADR 0106.
- A **price feed** is the source of one market's prices for a paper account.
- An **origin** is who placed an order: the user, or one strategy in one workspace.

### What differs between paper and live

Balances, claims, the names and states of orders, the record on disk, orders by hand, a panel's
connection, the questions, Cancel all, the lock and the outputs of a broker node are the same code
for both. These differ:

| | Paper | Live |
|---|---|---|
| Whether, when and at what price an order fills | bars of the price feed | the exchange |
| When a stop gives way to a sale | as the sale fills | before the sale is sent (ADR 0106) |
| Checks 1 and 3 to 6 of ADR 0106 | yes | yes |
| Checks 2 and 7 to 9, the confirm screen, arming | no | yes |
| After a gap | goes through the missed bars | asks the exchange (ADR 0106) |
| If the record can't be read or written | takes nothing new | cancels and closing orders still go out (ADR 0106) |

So the user practises on the code that keeps the books and carries out what they press. How orders
fill stays a model on paper, and the paper account says nothing about how well the code for an
exchange works.

**Rules of ADR 0106 that speak of one market** hold like this for an account with several:

| Rule | Now |
|---|---|
| Check 5, the market of the account | The order's market is one the user set up for this account, with the same id, base and quote as then |
| No opening orders while an outcome is unknown or a stop is missing | In every market that shares a currency with that order |
| The maximums | For each market, in its quote |
| What stops should cover | For each base, over all its markets |
| Cancel all takes every order in the account's market | In every market that is set up. It says how many rest in others |

### Paper can't reach an exchange

- An account has its kind in its type, `Account<Paper>` or `Account<Live>`, and so have its orders.
  There is no conversion, no common type that holds either, and nothing that reads the kind from a
  file and goes on with it.
- What goes to an exchange is made in one place, from an order that passed the checks of a live
  account. Only that place can make the type that the sending code takes.
- The paper executor is in a crate that depends neither on the network nor on the keys.
- The records are in different folders with different marks at the start of the file. Each kind
  refuses the other's.
- **Which account is meant is decided while the app runs,** where a type can't help. So a broker
  node, a panel's connection, an order by hand and Cancel all name an account by its id and its
  kind, and the account checks both before it does anything.

### The account

**It belongs to the app's data folder,** which the app names, and to no workspace, preset or share
file. Opening another workspace leaves it as it is. It has a random id that was made on this
computer. A broker node keeps that id and the kind. If the account isn't there, as in a workspace
from somebody else, the node says so and takes no orders. It never makes one.

**What a new paper account has:** one amount in one currency, a fee and a slippage, which the user
chooses in the app and can change later for what comes after. The app has one paper account to start
with, and the record allows several. A reset ends every order, empties the history and starts with
the amount again, in one write. The app asks before it.

**The balance** has one amount for each currency, and what is free of it. Amounts are whole numbers
of 10^-12 of any currency, so markets with different steps never disagree about what is there.

**When are two currencies the same?** If their codes are equal and both come from sources that the
app names as sharing currencies, such as those of the exchanges it knows. The currencies of any
other source are its own. Otherwise a source with made-up prices could sell the user's `BTC`, and a
share called `T` would be a coin of that name. `USD` and `USDT` differ.

**The source says what a market trades** in an output `market` with one row, beside its bars.
Plugins need no new call for it. A source without it can be charted and not traded.

| Column | Meaning |
|--------|---------|
| `time: timestamp` | When the source last learned these |
| `market: str` | The market's id at the source. Everywhere else a market is named by its source and this id, in every output, request and check, since two exchanges can both call one `BTC/USD` |
| `base: str`, `quote: str` | The codes of its two currencies. Nothing reads them out of a name such as `BTC/USD` |
| `size_step`, `price_step`, `min_size`, `min_value: f64` | As in `terms`, missing until the source knows them. The broker's `terms` repeats them for panels |
| `exits: i64` | As in `terms`: how many of a stop and a target an order may carry. Missing counts as 2 |
| `complete_to: timestamp` | While bars are missing in between: up to when they are complete. Otherwise missing |

The account keeps the row of a market in which something rests or is held. If the base or the quote
changes later, nothing fills there and the user is told.

### What an order claims

An opening order claims its quote with fees and slippage, and a closing one its base. The account
takes the claim in the call that accepts the order, before anything else runs. The host steps on one
thread, so the second of two orders sees what the first has left. An order whose outcome is unknown
claims in every market until the outcome is clear.

Claims are counted for each currency, whichever side of a market it is on. A stop in BTC/USD, a sale
in BTC/EUR and a buy in ETH/BTC all count on the same BTC.

**A sale at the market that waits** on paper lets every resting order stand as it is, stops, targets
and others. They give way as it fills, in the same write. So if the sale never fills, no order was
ever smaller. It takes what nothing claims first, and only then what others claim too, and `free` is
what neither claims: with 0.10 held, a stop for 0.06 and a waiting sale of 0.06, it is 0.

**If less is there than is claimed,** orders are cut in this order:

1. those of the origin that sold, first the ones without a stop price, then its stops;
2. those of other origins in the same way, if the user sold.

Within each, those of the market that sold go first, and then the newest. A strategy's sale never
cuts an order of anybody else and takes nothing that others claim. That is the order of ADR 0105,
for more than two origins and markets.

**A strategy's closing orders are never for more than it has left to sell.** When somebody else sold
some of that, they are cut in the same write. Otherwise its stop would sell the user's coins.

### Position, average and gain

On a spot market a position is the whole balance of the base (ADR 0106). A stop or a sale in one
market can sell coins that were bought in another, and `free` counts them all.

What was paid is known only in the market where it was paid. So the account keeps what of a currency
was **bought here:** how much in each market, by which origin, and at what average. Coins that came
in another way have no market, such as BTC from selling ETH in ETH/BTC, or what a live account held
before.

**Whenever a currency leaves,** through a sale, a buy that spends it or a fee, it is taken from
there in this order:

1. what was bought in the same market: by the user first and then by strategies, or for a strategy's
   sale only its own;
2. what has no market;
3. what was bought in other markets: first the user's in all of them, then what strategies bought
   and no closing order of theirs claims, and only then the rest. Within each, in proportion to what
   each market has left. What rounding leaves over goes out one unit at a time, each from the market
   that then has the most, of equal ones from the first by its id.

- Coins that left through another market leave their own at their average. That market shows no gain
  and no loss for them, since nothing was paid back in its quote.
- A strategy can sell what is left of what it bought. If the user sold some of that, it is less.
- A fee counts whole and at once in the market of its fill.
- Nothing is converted. There is no total over several currencies, unless the app works one out and
  says at which price.

| Output | Column | Meaning |
|--------|--------|---------|
| `positions` | `bought_here: f64` | How much of `position` was bought in this market |
| `positions` | `bought_here_average: f64` | Its average cost, over all origins. The open gain is `bought_here * (price - bought_here_average)` |
| `positions` | `average: f64` | As in ADR 0105, and missing unless `bought_here` is the whole position. So a panel that doesn't know the two columns above shows no gain, and never a wrong one |
| `positions` | `pnl: f64` | For this market in its quote: what was gained on coins bought and sold here, after fees, and the open gain |
| `positions` | `cash`, `free_cash: f64` | The balance of this market's quote, as in `balances` |
| `balances` | `currency: str`, `amount`, `free: f64` | A new output, keyed by `currency`, with a row for each. A list of what is held reads this one, since both markets of a coin have the same coins in `positions` |
| `fills`, `hand_fills` | `fee_currency: str` | Missing if the fee is in the quote. An exchange may take it in the base: then a buy brings fewer coins than its size, and its stop covers fewer |
| `fills`, `hand_fills` | `filled_at: timestamp`, `unseen: bool` | For a fill that was found afterwards: when it was, and that it was so. The row's own time is that of the step, since times in a dataset don't go back |
| `open_orders`, `hand_orders`, `hand_fills` | `origin: str` | Which strategy an order with `strategy` set belongs to. Two strategies can both have an order of 13:00 with the id 0. A cancel without it that fits two orders is refused |

An example without fees. The account starts with 10,000 USD. "–" means that nothing was bought
there.

| What happens | USD | EUR | BTC | ETH | Bought in BTC/USD | in BTC/EUR |
|---|---:|---:|---:|---:|---|---|
| Start | 10,000 | 0 | 0 | 0 | – | – |
| Buys 0.10 BTC at 60,000 USD | 4,000 | 0 | 0.10 | 0 | 0.10 at 60,000 | – |
| Sells 0.04 BTC at 56,000 EUR | 4,000 | 2,240 | 0.06 | 0 | 0.06 at 60,000, no gain | – |
| Buys 0.02 BTC at 55,000 EUR | 4,000 | 1,140 | 0.08 | 0 | 0.06 at 60,000 | 0.02 at 55,000 |
| Buys 1 ETH at 0.04 BTC | 4,000 | 1,140 | 0.04 | 1 | 0.03 at 60,000 | 0.01 at 55,000 |
| Sells 0.02 BTC at 62,000 USD | 5,240 | 1,140 | 0.02 | 1 | 0.01 at 60,000, gain 40 USD | 0.01 at 55,000 |

**Close** sells what was bought in its market, by whichever origin, and the control names the size.
Where nothing was bought, or less than the smallest order, Close isn't offered. Every coin of the
kind is sold with 100% in the ticket.

**A market's position is zero** once the whole balance of the base is below that market's size step.
Then its closing orders end as `flat`. Those of another market of the coin stay, as long as its own
step still fits.

### How long an order lives

ADR 0049 counts an order's lifetime in bars, and those are the strategy's. The price feed has
shorter ones. So a broker node has an optional input `bars` for the bars of its strategy, from which
it takes nothing but their length: it turns "one bar" and `until` into the moment at which that bar
ends.

- **Only a limit or stop order that lives for bars needs it.** Without `bars` such an order is
  refused as `invalid`. An order at the market, one that is good until cancelled, and a stop's
  replacement that keeps the old lifetime go through. So a strategy can always sell.
- For an order by hand, the bar is that of the chart it was placed on, and the app says how long
  that is.
- If the market has no bar in that time, as over a weekend, the order's last bar is the next one
  that trades, as in ADR 0049.
- The bars of the price feed are never longer than those of a strategy that trades there. An order
  whose time ends inside a missed bar doesn't fill in it, since nobody knows which came first.

### Prices of a paper account

This part and the next are about paper only.

**One price feed for each market** in which something rests, something is held or a broker node is
open. It is the market's source as an ordinary node, with bars of 15 minutes at most, in a small
graph of the account's own, outside every workspace, without undo history, and nobody can wire
anything to it. It alone fills orders, whatever a chart shows and however often a market is open. So
a stop works as long as the app runs.

**The executor knows** bars, when a price reaches an order, slippage, and from which bar an order
counts. Everything else is the account's.

- It says one event at a time: this order may fill at this price. The account answers how much, does
  its part, and only then does the executor go on, also within one bar. Otherwise a stop would sell
  coins that a sale in the same bar has taken, and a buy would spend more than there is when the
  price has risen since its claim.
- What it has to remember is saved with the account.

**At most 20 markets** have a price feed for opening orders. One in which nothing rests and nothing
is held gives way to one that needs it, also while a node of it is open. If all 20 are needed, an
opening order in one more is refused as `too-many`. A closing order never is: it gets a feed in any
case. What is left of a coin below the market's smallest order holds none.

A strategy goes on reading the bars of its chart, so its orders can fill at slightly other prices,
as at an exchange. `BacktestBroker` stays as it is, apart from #1141.

### Catching up on paper

The account misses prices when the app wasn't running, when the computer slept, and when a source
lost its connection. A market is **behind** from then on until the account has gone through
everything in between (#1134). The account learns of it from its own start and clock, from the
source's connection, and from `complete_to`: no price after that time counts before the bars up to
it are there. A source that doesn't tell of its gaps can't be traded.

| Order | What happens |
|---|---|
| Rests | Fills at the missed bars, at their times and prices |
| At the market, waiting, in a quiet market | Waits for the next price |
| At the market, waiting, and its market is behind | Goes on waiting if that is over within ten seconds. Otherwise it ends as `no-price`, a close too, before the first missed bar, and fills neither at that nor at the first price after the gap |
| New opening order | Waits until every market that shares a currency with it has caught up, and is refused as `late` after ten seconds |
| New closing order, change or close | The same, but only for the markets that trade its base on either side. A stop that was reached in BTC/EUR yesterday may have sold the coins that somebody closes in BTC/USD now, and a buy in ETH/BTC may have spent them |
| Cancel, Cancel all | Taken and saved at the press, also while the app is locked, by the rules of ADR 0106. What a missed bar filled before the press stays filled, and the answer says so: "Filled at 60,900 on Tuesday, before you cancelled". Nothing fills after it |

**In the order of time.** The missed bars of all markets that are behind are gone through together,
by the times at which they end, since a fill in one can take the money of an order in another.

**A market without prices for ten seconds is left out.** The user hears it, and it holds nothing up
any more, also when it comes and goes. A cancel there is final from then on: no bar that comes later
fills that order, whenever it is from. When the bars come, the account goes through them with the
money that is there then. What the others did meanwhile stays.

**A gap longer than the source's history.** Kraken has the newest 720 bars of each length:

| Bars of | reach back |
|---|---|
| 15 minutes | 7 and a half days |
| 1 hour | 30 days |
| 4 hours | 120 days |
| 1 day | almost 2 years |

So the account asks for longer bars for the part that the shorter ones don't reach, only when it
needs them and one market after another. A shorter kind takes over where the last longer bar ends,
so no time counts twice. A longer bar says as surely that a price was reached. What it can't say is
what came first within it. There ADR 0049's table has its rules: of a stop and a target in one bar
the stop fills. The user is told that a fill was found in a bar of a day.

**The bar in which the account stopped** counts only as far as its high or low goes beyond what it
had by then. The account keeps that for the bar of each length, taken from the source's bars since
that bar began and not from the prices it saw itself. Otherwise a price from before an order was
placed would fill it: a user starts the app at 14:00, places a sell limit, quits at 15:00 and comes
back after 40 days, and the day's high is from 10:00. The bar of a cancel is handled as #1134 says.

**When was an order placed, and when was a cancel pressed?** The source's bars say it, and not the
computer's clock, which may be wrong.

- An order that was accepted while its market was behind or left out counts only from the first new
  price after the gap. No missed bar fills it.
- A cancel pressed while the market is behind is saved with the computer's time and how far that was
  off the source's when the two were last compared. If the bars come before the market is left out,
  that says which of them were over before the press. If it isn't known, the order doesn't fill.

**For what no bar reaches,** nothing fills and no price is made up. The account goes on with the
oldest bar there is, whose open counts as a price after a gap. The user is told from when to when
prices are missing.

**The user is told once,** before the first new order, what filled meanwhile and which prices are
missing. Either counts as told when the app says that it was shown, so a crash in between doesn't
lose it.

### Broker nodes

A broker node in a workspace is native and has the ports of ADR 0105, with `balances` and `bars`. It
hands its rows to the account, and gives out what the account says of its market: the orders of
every origin in `open_orders`, the answers to its own strategy in `fills`, and to orders by hand in
`hand_fills`.

- **Names.** Orders by hand get theirs from the account. A strategy's order has its origin: the
  workspace's random id and the node.
- **What the account hasn't seen starts switched off** (#1018). For each origin it keeps the
  workspace's id and folder, and the strategy's plugin and settings. It compares them when a
  workspace opens and when a plugin comes in another version. If one of them is new, the strategy
  starts off, the account says which of them it was, and the user switches it on. So a workspace
  from somebody else can't trade the user's money by being opened, nor one of the user's own that
  somebody changed and sent back. Share files leave out the ids of the account and of the workspace.
  After the update that brings the shared account, every strategy of the user's own is off once, and
  the app says so.
- **What the user changes in the running app doesn't switch a strategy off:** another setting, or
  the undo of it. The account notes the new settings in the same step.
- **"Save as"** makes a new id for the copy that goes on running, and the account hands it the
  orders and purchases of the old one. The folder is written first, with the old id noted in it, so
  a crash in between can be finished at the next start. The folder that stays behind counts as not
  seen. So does one that was copied by hand while the first is still there.
- What changes in one market shows in the others one step later. The account itself is always right.
- What a node gives out depends on other markets and workspaces, so it is journaled, and a replay
  shows what was.

### Panels and the whole account

A panel has to show every market of the account, also those without a broker node in the workspace,
and to act on them: a sale in BTC/USD can end a stop in BTC/EUR, and the ticket names it before.

**An account node** is a native node that names an account and no market. It has these outputs, and
takes no orders:

| Output | A row for each |
|--------|----------------|
| `account` | one row: the account's id and kind, whether it is fine, catching up, in use by another copy or can't be saved, the amount and currency it starts with, and how many entries its history has |
| `balances` | currency, as above |
| `markets` | market in which something is held or rests, or that the app has set for a panel: `market`, `base`, `quote`, `bought_here`, `bought_here_average`, `pnl`, the last price and its time, whether it is behind or without prices, and the columns of `terms` |
| `all_orders` | resting order of the account: the columns of `open_orders`, and `market` |
| `all_fills` | fill of the account, the newest 500: the columns of `hand_fills`, and `market` |
| `missing_prices` | time for which a market had no prices while something rested or was held, until the user was told: `market`, `from`, `to` |

`open_orders` of a broker node goes on having only its own market's. A reader that knows no `market`
would take the others for its own.

The outputs of an account node all come from one state of the account.

**A panel is connected to an account,** and not to a broker node. The user chooses the account for
it, and the app sets the market in which the panel places new orders, such as that of the chart in
use. That is no edit of the graph, and the panel's wires lead to the account node and stay there. So
nothing is rewired when the user clicks another chart (#1147).

- **What it shows and where it orders is one account.** The host connects a panel only to the
  account of the account node it is wired to. The connection ends as soon as that wire or node goes,
  or the node names another account, also by an undo.
- **Every request names its market.** The host tells the panel which one is set before its next View
  or Input. A new order has to be for that one, or it is refused: the user may have changed the
  chart between looking and pressing. A change, a cancel and a close name the market of that order
  or holding, and an order of a strategy is named with its `origin`.
- When the app sets another market, everything the user holds down in the panel ends, as with
  another connection.
- **Orders by hand go straight from the host into the account,** those of the app and of a panel,
  and through no `hand_orders` of a broker node. So they reach a market that has no broker node in
  the workspace. If there is one, it shows the answers.
- The rest is as in ADR 0105: one request for each press, and the questions about a stop.
- **Before a sale,** the host says which orders it would cut or end, in which markets, by the same
  code that does it. A panel may ask that for the market set for it, if it is wired to the account
  node, which shows it those orders anyway. The answer changes nothing, saves nothing and comes at
  once, so it can be asked for each size that the user types. The user doesn't depend on the panel
  for it: the host gives the same with the order it shows, on the confirm screen and on paper.

### Saving

Each account has one record, a file that is only added to. One write has everything that an event
changed: balances, claims, orders, fills, names, what the executor remembers, and what the user was
told. The host waits until it is on the disk before anybody hears of it. So after a crash either all
of it happened or none.

- **What is saved when:** an order, a fill, a cancel and a switch at once. Prices alone are saved
  with those, and otherwise every ten seconds. After a crash the last seconds of prices are gone
  through once more. Nothing that was saved happens twice, since every fill saves the prices with
  it.
- **Each entry has a number, its length and a checksum.** A last entry that a crash cut short is
  left out. One that is damaged further up stops a paper account and the user is told: the host
  doesn't guess.
- **If a write fails,** the host cuts the file back to its last good entry before it tries again.
  Until a write succeeds, a paper account takes no order, says so, and shows what the record has. A
  cancel works all the same, in memory, and the user hears that a restart may bring the order back.
  The executor stops at the first thing it can't save, and all markets count as behind from there.

- From time to time the host writes the whole account to a new file and renames it over the old one.
- The history keeps the last 5,000 fills on paper, and every one that a position still counts on.

### What happens when

| | |
|---|---|
| A second copy of the app starts | The record is locked. It gets `in-use`, shows nothing it can't know and takes no order |
| A workspace closes | Its strategies' opening orders are cancelled, their closing orders stay, as when the app quits (ADR 0106) |
| A source's plugin stops | Nothing fills in its markets, the panels say so, and claims stay |
| The user removes a source's plugin | The question names the orders and positions that would lose their prices |
| The app is locked | As in ADR 0106. Stops work |

### Other paper brokers

A plugin can still be a paper broker, with the ports of ADR 0105 and an account of its own in its
store. It has no call that reads or changes an account of the host's. The host's list of accounts
shows which plugin an account belongs to.

### The first accounts

The first version of the app gives each market an account of its own, in the workspace. They aren't
read and aren't deleted: the shared account starts fresh, and the app says so once.

### Where the code lives

- `achart-accounts`, a new crate of the engine: balances, claims, names, the record and the trait of
  an executor. It is `no_std` with `alloc` but for the file, and knows no plugin. It starts with the
  account of TJKDev1/achart-app#199.
- The paper executor is a crate that knows no plugin. `scripts/check-layering.sh` sees to it that it
  reaches neither the network nor the keys.
- The exchanges are where ADR 0106 has them.
- The price feeds and the native broker node are in `achart-desktop`.

### What checks it

Until now the engine's backtest and the paper account were two implementations that had to agree.
Now paper and live share one, so a mistake in it would be in both. Against that:

- **The shared test cases** of `achart-trading` stay, and `BacktestBroker` with them, which shares
  no code with the account. Every case also runs with a second market beside it.
- **A model of its own** for the random runs, written from this page and never calling the account's
  code: several markets with common currencies on either side, several origins, restarts, gaps and
  crashes. It compares balances, claims and orders after every event.
- **Sums that always hold,** checked after every event in tests and in a debug build: no currency is
  below zero, claims are never more than what is there, and what was bought somewhere and has no
  market makes up the balance.
- **A crash after every write,** and between two, also while the account catches up.
- **Paper and live:** each way from one to the other is a test that must fail to compile, with the
  error that is expected.
- **Getting out:** 20 markets with a position each, and a close and a stop in every one. A sale in a
  market that has no feed yet.

## Consequences

Paper behaves as an account at an exchange does: one balance, stops that work without a chart, and
orders in one market that can be refused because of another.

A strategy and an order by hand share the money, so a strategy can find none left, and its results
depend on what else the user does. Somebody who wants to try a strategy by itself uses the backtest.

A position is every coin of a kind, and Close sells only those bought in its market. So a position
can be left after a close, and the app has to show whose coins they are.

Each market with an order or a position keeps a connection open, also when nobody looks at it.

A panel that is connected to an account can close a holding and cancel an order that is no stop in
all of its markets, one for each press. The control that connects it says "all markets of this
account".

The first paper broker is a plugin and becomes a part of the app. Its matching and its account stay
as code, and its store goes.

An older version of the app can't read the new account, and goes on with its own old ones.

A source has to say when bars are missing before it can be traded, which those of today don't.

## The graph of the price feeds

This page first asked whether the host can run a second graph. It can. A trial showed it, and #1160
built it (`achart-desktop/src/host/feeds.rs`).

**What it shares, and what it doesn't.** The feeds share the loaded plugins, the network and the log
with the workspace. They have links, a store, claims and a bus of their own: a node's id is its place
in one graph, so with one store a feed and a node of the same id could hold the same claim at once.
The store is a folder beside those of the workspaces, with a store for each plugin. The graph keeps
no undo history and no journal, which would grow for as long as the app runs. A feed has one place in
it, which the next feed gets once it is removed, so failures and restarts don't make it grow either.

**A feed has a number of its own,** which its log lines and its stops name. It isn't a node's id,
which would name a node of the workspace.

**What can be a feed.** A source, with resolved settings from the account, which keeps them with the
settings version they are for. No layer of a workspace reaches a feed. A source that declares no
settings is refused: it can't say which market it shows. If a later version of it had a setting for
that, the feed would run on with its default. A source that needs another plugin's service is refused
too, since no plugin answers on the feeds' bus. It may offer commands and
report on them there, and nobody sends it any. One without the output `market` runs, and its market
can't be traded.

**In a step** the feeds go first, then the account, then the workspace's graph. Otherwise a panel
would show a fill one step late. A feed updates when the network or its store has something for it,
and otherwise once a second, so a source can time its own reconnect. The event loop wakes for that
and for a feed that is due to start, as after a failure or once its plugin is loaded again. So feeds
run as long as the app does, also while its windows are minimised or covered.

**A feed that fails** starts again after the waits that a source of quotes has
([ADR 0102](0102-quotes-from-a-source.md)). It is a new instance, whose bars begin anew, and a number
that goes up with each start says so. A lost connection is no failure: the source connects again by
itself, and the feed says how it is connected and since when.

**The bars** reach the account as the source sent them. The host can't tell a quiet market from a
source that is stuck, leaves out a bar or sends an old one again. What the account makes of that is
#1166.

**A new version of the plugin** starts each of its feeds again, also one that waits or has stopped,
and upgrades its settings. A setting it can't take over stops the feed with a reason, and so does one
that is gone: it may be the market, and the feed would then have the prices of another one. No feed
goes on with the old module, nor with one that declares no settings. A feed whose plugin is removed stops too, and comes back with the plugin. Only the account
ends a feed for good.

**Requests.** The network's limits are for each plugin, so a chart that loads a lot of history can
delay a feed of the same source. The feeds' requests are to go first (#1161).

**What 20 feeds cost,** measured with a debug build on an M1 Max that was busy with other work. The
source is a small one made for tests, and each had a connection to a server on the same machine:

| | No feed | One | 20 |
|---|---|---|---|
| A step without news | 4 µs | 5 µs | 28 µs |
| A step with a bar for each | 0.1 ms | 0.4 ms | 1.2 to 1.3 ms |

Each took about 0.45 MB of memory. A real source keeps more history, and does more for each bar.
