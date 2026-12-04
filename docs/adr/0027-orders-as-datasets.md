# 0027: Orders pass from strategy to broker as datasets

- Status: accepted
- Date: 2026-12-04
- Issue: #19

## Context

T8 (DESIGN §10) needs a `strategy` that places orders and a `broker` that fills them, and a
backtest that gives the same result every time it runs. DESIGN §6.1 lists both roles, and §8
says a plugin with `orders` "can submit orders to a broker node", but nothing said how an order
gets from one node to the other.

The graph has no cycles (§6.2), so a broker's fills can't be wired back into the strategy that
placed the orders. [ADR 0020](0020-grants-and-typed-refusals.md) also requires each order's
result to say whether it ran on paper or for real, so a strategy granted paper can't report a
paper fill as a trade.

## Options

1. **Orders as a dataset.** The strategy writes an orders dataset on an output port, and the
   broker reads it on an input port beside the bars. The broker writes fills and positions.
   A backtest is an ordinary graph run, so the journal, replays and the outputs hash work
   unchanged. The strategy can't see its fills.
2. **Orders as host calls.** The strategy calls the host to submit an order, the host passes it
   to a broker node, and the fill comes back as a host call's result in a later update
   ([ADR 0014](0014-host-calls.md)). The strategy sees its fills, but the broker would be half
   outside the graph: the host would route orders between nodes, the journal would record the
   orders the host passed, and a backtest would need a broker the host can call synchronously.
3. **A dataset, and fills one step late.** Option 1, plus a new kind of edge that hands the
   broker's fills back to the strategy in the next step. The strategy sees its fills, but the
   scheduler gets a second kind of edge, and every step depends on the one before through it.

## Decision

Option 1. It needs nothing new in the graph, and T8 has to prove the flow and determinism, which
option 1 gets from the graph as it is. A strategy that needs its fills can get option 3 later as
an addition, without changing the datasets below.

The schemas live in a new crate, `achart-trading`, which depends only on `achart-core`. Markets
stay out of the core (DESIGN §1, principle 3):

| Dataset | Columns, keyed by `time` | Written by |
|---------|--------------------------|------------|
| Orders | `time`, `quantity: f64` | strategy |
| Fills | `time`, `quantity: f64`, `price: f64`, `live: bool` | broker |
| Positions | `time`, `position: f64`, `pnl: f64` | broker, one row per bar |

An order is a market order. Its quantity is signed: above 0 buys, below 0 sells. Its time is
the time of the row the strategy decided on, and a broker fills it after that row's bar, never
during it, so a strategy that read a bar's close can't trade at that bar's open. Limit and stop
orders, fees and slippage are later columns and settings.

`live` answers ADR 0020: each fill says whether it was a real trade. A backtest's and a paper
broker's fills are all `false`.

The crate has two nodes, both in the `Recompute` style:

- `MaCross` reads a fast and a slow average on two inputs and is long or flat. It buys when the
  fast one crosses above and sells what it holds when it crosses back. It doesn't see its fills,
  so it assumes each order fills, which a backtest's market orders do.
- `BacktestBroker` reads bars and orders, fills each order at the open of the first bar after
  it, and writes the position and the profit or loss at each bar's close.

Neither is journaled. The backtest broker's fills follow from its inputs, so a replay runs it
again. A paper or live broker depends on the outside world and must be journaled (DESIGN §7).

## Consequences

T8's test runs a random walk, two SMAs, `MaCross` and `BacktestBroker`: two runs with the same
seed give the same outputs hash, and so does a replay of the journal.

A strategy can't react to a rejected or partial fill. That waits for fills that come back one
step late (option 3), which needs its own issue and decision.

The `orders` grant isn't checked yet. No plugin can be a strategy or a broker until the host
knows which input port takes orders, and #166 decides how it learns that and refuses to wire a
plugin without the grant into one. #166 also gives a plugin its granted mode before its first
order, as ADR 0020 asks.
