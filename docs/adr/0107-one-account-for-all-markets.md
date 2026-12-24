# 0107: The host holds an account for all its markets, on paper as for real

- Status: proposed
- Date: 2026-12-24
- Issue: TJKDev1/achart-app#227, with #1092, #1134, #1141 and #1147
- Amends: [ADR 0105](0105-orders-placed-by-hand.md) (what `position`, `free`, `pnl` and `cash`
  count, who fills an order on paper, and what happens after a restart) and
  [ADR 0106](0106-live-orders-are-the-hosts.md) (an account has several markets, and the app's own
  paper broker is no plugin)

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
3. **The host,** beside the graph. The nodes are windows into it.

Who fills an order on paper:

1. **The broker node,** from the bars of its own source, as today. One market open twice fills an
   order twice, or somebody has to choose the node that counts. A market that is open nowhere has no
   prices.
2. **The account,** from one feed for each market that it opens itself.

What keeps paper apart from real money:

1. **A flag** in the account, checked before an order goes to an exchange.
2. **Types.** The code that sends takes only what a live account makes.

What Close sells, when some of the coins were bought in another market:

1. **Every coin of the kind,** as an exchange's own page does. One rule everywhere, and nothing is
   left afterwards.
2. **What was bought in this market.** Close undoes what the chart shows with its average and its
   gain. Selling too little can be put right with one more press, and selling too much can't. On a
   live account the other coins may be ones that somebody has held for years.

## Decision

Option 3, then option 2 each time. The user chose the last one. The words are those of
[ADR 0105](0105-orders-placed-by-hand.md#terms). A **currency** is anything a balance counts, coins
included. A market trades its **base** for its **quote**.

### What is shared and what isn't

| Part | Paper | Live |
|------|-------|------|
| Balances, and what orders claim of them | shared | shared |
| Names of orders, their states and the news of them | shared | shared |
| The record on disk, and the start after a crash | shared | shared |
| Orders by hand, a panel's connection, the questions, Cancel all, the lock | shared | shared |
| The outputs of a broker node | shared | shared |
| Whether, when and at what price an order fills | bars of the account's own feed | the exchange |
| Which orders give way when a sale needs their coins | shared | shared |
| The checks 6 to 9 of ADR 0106, the confirm screen, arming | no | yes |

So the user practises on the code that keeps the books and carries out what they press. How orders
fill stays a model on paper, and the paper account says nothing about how well the code for an
exchange works.

The account asks a **venue** to take, change and cancel an order, and hears from it what filled or
ended. There are two kinds: the paper venue, which matches orders against bars, and one for each
`Exchange`. The paper venue knows bars, when a price reaches an order, slippage, from which bar an
order counts and how long it lives. Everything else is the account's.

- **One event at a time.** The venue says that one order may fill, the account does its part, and
  only then does the venue go on, also within one bar. Otherwise a stop would sell coins that a sale
  in the same bar has taken.
- **The account says how much may fill.** A buy at the market fills at the next price, which can be
  above the one its claim was made with. The venue names the price, and the account answers with the
  size that the money pays for.
- **What the venue has to remember** goes into the account's record with the same write: the newest
  bar, which stops were reached, from when an order counts. Otherwise an order could fill after a
  crash at a bar from before it was placed.

ADR 0105 has a paper broker set a stop aside while a sale needs its coins, and ADR 0106 makes it
smaller. The account does it the second way for both, so that the user practises on the rule that
holds with real money. The table of cases has to allow it. If it doesn't, this comes back here.

### Paper can't reach an exchange

- An account has its venue in its type, `Account<Paper>` or `Account<Live>`, and so have its orders.
  Neither turns into the other. There is no conversion, no common type that holds either, and
  nothing that reads the kind from a file and goes on with it.
- What goes to an exchange is made in one place, from an order that passed the checks of a live
  account. Only that place can make the type that the sending code takes.
- The paper venue is in a crate that depends neither on the network nor on the keys, and
  `scripts/check-layering.sh` sees to it.
- The records are in different folders with different marks at the start of the file. Each kind
  refuses the other's.
- A panel's connection and a strategy's wire lead to one broker node, whose kind the host knows.

A test tries to compile each way from paper to an exchange and has to fail.

### The account

**It belongs to the app's data folder.** The app names the folder, and the host keeps the account
there and in no workspace, preset or share file. Opening another workspace leaves it as it is. A
workspace holds broker nodes, which name an account and a market. If that account isn't there, as in
a workspace from somebody else, the node says so and takes no orders. It never makes one.

**One running app has it.** The record has a lock, as a claimed name has
([ADR 0021](0021-storage-host-calls.md)). A second copy of the app gets `in-use`, shows nothing it
can't know, and takes no order.

**Balances.** The account has one amount for each currency, and what is free of it. A currency is
the code that the market's source gives, such as `BTC`, and two codes are the same currency only if
they are equal. `USD` and `USDT` aren't.

**The source says what a market trades,** as ADR 0106 asks it of an `Exchange`: an output `market`
with one row, beside its bars, has the base, the quote, the steps of sizes and prices, and the
smallest order. That is a dataset like `terms`, so plugins need no new call. Nothing reads the
currencies out of a name such as `BTC/USD`. A source without that output can be charted and not
traded.

**What an order claims.** An opening order claims its quote with fees and slippage, and a closing
one its base. The account takes the claim in the same call that accepts the order, before anything
else runs. The host steps on one thread, so the second of two orders sees what the first has left.
An order whose outcome is unknown claims in every market until it is known.

The order in which claims are cut (ADR 0105, "Closing while a stop rests") goes over all markets
with the same base. So a stop in BTC/USD never counts on coins that a sale in BTC/EUR has taken: it
is cut or ends in the same step, and the app can work out beforehand what a sale would do to it.

### Position, average and gain with several markets

At an exchange a position on a spot market is the whole balance of the coin (ADR 0106). That holds
here too: a stop or a sale in one market can sell coins that were bought in another, and `free`
counts them all.

What was paid is known only in the market where it was paid. So the account keeps, for each market,
how many of the coins still held were bought there and at what average.

- A sale takes the coins that were bought in its own market first, and then those of the others, in
  proportion to what each has left. Each part is rounded down to the currency's unit, and what is
  left over comes from the market that has the most, of equal ones from the one that comes first by
  its id.
- Coins that another market sold leave their market at their average. That market shows no gain and
  no loss for them, since nothing was paid back in its currency.
- Nothing is converted. There is no total over several currencies, unless the app works one out and
  says at which price.

| Output | Column | Meaning |
|--------|--------|---------|
| `positions` | `known: f64` | How many of the coins in `position` were bought in this market |
| `positions` | `known_average: f64` | Their average cost. The open gain is `known * (price - known_average)` |
| `positions` | `average: f64` | As in ADR 0105, and missing unless `known` is the whole position. So a panel that doesn't know the two columns above shows no gain, and never a wrong one |
| `positions` | `pnl: f64` | For this market in its quote: what was gained on coins bought and sold here, after fees, and the open gain. No longer that of the whole account, for which there is no number with several currencies |
| `balances` | `currency`, `amount`, `free` | A new output with a row for each currency. A list of what is held reads this one, since both markets of a coin list the same coins in `positions` |

An example without fees. The account starts with 10,000 USD.

| What happens | USD | EUR | BTC | BTC/USD | BTC/EUR |
|---|---:|---:|---:|---|---|
| Start | 10,000 | 0 | 0 | | |
| Buys 0.10 BTC at 60,000 USD | 4,000 | 0 | 0.10 | 0.10 known at 60,000 | none known |
| Sells 0.04 BTC at 56,000 EUR | 4,000 | 2,240 | 0.06 | 0.06 known at 60,000, no gain | none known |
| Buys 0.02 BTC at 55,000 EUR | 4,000 | 1,140 | 0.08 | 0.06 known at 60,000 | 0.02 known at 55,000 |
| Sells 0.05 BTC at 62,000 USD | 7,100 | 1,140 | 0.03 | 0.01 known at 60,000, gain 100 USD | 0.02 known at 55,000 |

Both markets show a position of 0.03 BTC at the end. BTC/USD shows an open gain for 0.01 of it and
BTC/EUR for 0.02.

**Close sells what was bought in its market,** at most `known`, and the control names the size. Where
nothing was bought, Close isn't offered. Every coin of the kind is sold with 100% in the ticket.

**A strategy sells at most what it bought** through its own broker node, less what it sold, on paper
as on live (ADR 0106). Otherwise one that sells its `position` would sell the coins of the user or
of another strategy.

**Different steps.** Amounts are whole numbers of a unit that is fixed for each currency, so markets
with different steps never disagree about what is there. A market's position counts as zero once the
whole balance of the coin is below that market's size step. Then the closing orders of that market
end as `flat`. Those of another market of the coin stay, as long as its own step still fits.

**The fee** has a currency of its own in each fill. On paper it is the quote. An exchange may take
it in the base: then a buy brings fewer coins than its size, and its stop covers fewer.

### Prices

**The account has one feed for each market** in which something rests or is held, or a broker node
is open. The feed is the market's source as an ordinary node, with bars of 15 minutes at most, in a
small graph of the account's own. It is outside every workspace, has no undo history, and nobody can
wire anything to it. It alone fills orders. What a chart shows doesn't matter, nor how often a
market is open.

- **A stop works as long as the app runs,** also after the user closed every chart of its market.
- The source has the permissions it was approved with, and its store beside the account's. If its
  plugin stops or is removed, nothing fills in that market. The panels say so, and what its orders
  claim stays claimed. Before the user removes a plugin, the question names the orders and positions
  that would lose their prices.
- At most 20 markets have a feed. One in which nothing rests and nothing is held gives way to one
  that needs it, also while a node of it is open, and gets it back with its next order. Only if all
  20 are needed does the account refuse an order in one more, with the reason `too-many`.
- **That never keeps the user from getting out.** Every coin that is held was bought in some market,
  which keeps its feed for as long as it has one of them. So a close and a stop there are never
  refused for want of a feed. If somebody wants to sell in another market that has none, the refusal
  names the one where it works. A test fills all 20, and closes and protects a position in each.
- A strategy goes on reading the bars of its chart. Its orders fill at the account's prices, so the
  two can differ a little, as at an exchange. `BacktestBroker` stays as it is.

### Catching up

The account misses prices when the app wasn't running, when the computer slept, and when a source
lost its connection. It is the same thing each time, and it is handled the same way (#1134). A
market is **behind** from the moment its last price is older than what its source has by now, until
the account has gone through everything in between.

**In the order of time.** The missed bars of all markets that are behind are gone through together,
by their times, since a fill in one can take the money of an order in another. Only then does a live
price count. A market whose source gives nothing within ten seconds is left out, the user hears that
its prices are missing, and it holds up no other. If its bars come later, it goes through them then,
with the money that is there at that moment. What the others did meanwhile stays.

**No order fills at an old price.** Orders that rest fill by the table, at the times and prices of
the bars. An order at the market is different: it is meant for the price the user saw. In a quiet
market it waits for the next price, as today. But if its market falls behind while it waits, or the
source says that it has no connection for longer than ten seconds, it ends as `no-price` and the
user is told, also a close. It never fills at a missed bar, nor at the first price after the gap.
That changes ADR 0105, where such an order trades at the first price it gets.

**A gap longer than the source's history.** A source gives only so much. Kraken has the newest 720
bars of each length:

| Bars of | reach back |
|---|---|
| 15 minutes | 7 and a half days |
| 1 hour | 30 days |
| 4 hours | 120 days |
| 1 day | almost 2 years |

So the account asks for longer bars for the part that the shorter ones don't reach, and always uses
the shortest that do. A longer bar says as surely that a price was reached, since it has the high
and the low. What it can't say is what came first within it. There the table has its rules already:
of a stop and a target in one bar the stop fills, and a stop that came with an order acts in the bar
of the fill only at its close. With longer bars that happens more often, and the user is told that a
fill was found in a bar of a day.

A bar in which the last price was seen counts only as far as its high or low goes beyond what was
seen, since the rest may be from before.

For what no bar reaches, nothing fills, and no price is made up. The account goes on with the oldest
bar there is, whose open counts as a price after a gap. The user is told from when to when prices
are missing, if something rested or was held then.

**What the user sees and can do meanwhile.** The account says that it is catching up and which
markets are left. It takes no new order, change or close until every market has had its turn.

- **Cancel and Cancel all work at once,** also while the app is locked, by the rules of ADR 0106. A
  cancel has the time of the press. What the missed bars filled before that stays filled, since an
  exchange would have filled it too, and the answer says so: "Filled at 60,900 on Tuesday, before
  you cancelled". Nothing fills at a bar after the press.
- **A cancel that was confirmed is final.** It is confirmed once the market is no longer behind. If
  its prices don't come within ten seconds, the order is cancelled all the same, the user hears that
  it may have filled at an exchange, and bars that come later don't fill it any more.
- **Before the first new order,** the user is told once what filled meanwhile and which prices are
  missing. The rows have `unseen`, and what the user has closed is saved with the account (#1134).

### Broker nodes

A broker node in a workspace is native and has the ports of ADR 0105. It hands the rows of its
inputs to the account, and gives out what the account says of its market: the orders of every
workspace and window in `open_orders`, the answers to its own rows in `fills`, and to those by hand
in `hand_fills`.

- Orders by hand get their names from the account, so no two in one account have the same. A
  strategy's order is named with the workspace and the node it came through. A workspace has a
  random id for that. "Save as" gives the copy a new one, and so does opening a folder that was
  copied by hand while the first is still there, or two strategies would share their orders.
- What changes in one market shows in the others one step later. The account itself is always right.
- **When a workspace closes,** its strategies stop, and it goes as when the app quits (ADR 0106):
  their opening orders are cancelled, and their stops and other closing orders stay.
- What a node gives out depends on other markets and other workspaces, so it is journaled, and a
  replay shows what was.
- The host may have a panel that is connected to an account read that account's rows without wires
  (#1147). That is decided when the panels need it.

### Saving

Each account has one record, a file that is only added to. One write has everything that a step
changed: balances, orders, fills and names. The host waits until it is on the disk before anybody
hears of it. So after a crash either all of a step happened or none of it, and never the coins
without the money.

- Each entry has its length and a checksum. A last entry that a crash cut short is left out. One
  that is damaged further up stops the account, and the user is told: the host then doesn't guess.
- From time to time the host writes the whole account to a new file and renames it over the old one.
- If a write fails, the account takes nothing back and nothing new in: it says that it can't save,
  goes on showing what the record has, and tries again.
- The history keeps the last 5,000 fills on paper, and every one that a position still counts on.

### Other paper brokers

A plugin can still be a paper broker, with the ports of ADR 0105 and an account of its own in its
store. It has no call that reads or changes an account of the host's, and can't take the name of
one. The host's list of accounts shows which plugin an account belongs to.

### Where the code lives

- `achart-accounts`, a new crate of the engine: balances, claims, names, the record and the venue's
  trait. It is `no_std` with `alloc` but for the file, and knows no plugin.
- The paper venue is the app's crate for matching, which knows no plugin already
  (TJKDev1/achart-app#199). Whether it moves into the engine is open.
- The exchanges are where ADR 0106 has them.
- The feeds and the native broker node are in `achart-desktop`.

### What checks it

Until now the engine's backtest and the paper account were two implementations that had to agree.
Now paper and live share one, so a mistake in it would be in both. Against that:

- **The shared table of cases** stays, and `BacktestBroker` with it, which shares no code with the
  account. Every case also runs with a second market beside it.
- **A model of its own** for the random runs, written from this page and never calling the account's
  code: several markets with common currencies, orders by hand and a strategy's, restarts and
  crashes. It compares balances, claims and orders after every step.
- **Sums that always hold,** checked after every step in tests and in a debug build: no currency is
  below zero, claims are never more than what is there, and what left one currency arrived in
  another, but for the fees.
- **A crash after every write,** and between two, also while the account catches up.

### The first accounts

The first version of the app gives each market an account of its own, in the workspace. They aren't
read and aren't deleted: the shared account starts fresh, and the app says so once.

## Consequences

Paper behaves as an account at an exchange does: one balance, stops that work without a chart, and
orders in one market that can be refused because of another.

The app has one paper account to start with. The record and the types allow several.

A strategy and an order by hand share the money, so a strategy can find none left, and its results
depend on what else the user does. Somebody who wants to try a strategy by itself uses the backtest.

A position is all coins of a kind, and Close sells only those bought in its market. So a position
can be left after a close, and the app has to show whose coins they are.

Each market with an order or a position keeps a connection open, also when nobody looks at it.

The first paper broker is a plugin and becomes a part of the app. Its matching stays, its account
and its store go.

An older version of the app can't read the new account, and goes on with its own old ones.

## Open question

**Can the host run a second graph?** From reading it looks possible: the host's factory gets what it
needs part by part and not the whole host. Before anything else is built, a trial has to show it,
with a source that connects, one that stops, and one whose plugin is loaded anew. If it doesn't
work, the feeds could be instances without a graph, as those for quotes are
([ADR 0102](0102-quotes-from-a-source.md)), which then need bars and history. That would be decided
then.
