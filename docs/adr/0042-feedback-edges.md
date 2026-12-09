# 0042: Feedback edges hand a broker's fills back one step later

- Status: accepted
- Date: 2026-12-09
- Issue: #177

## Context

[ADR 0027](0027-orders-as-datasets.md) passes orders from a strategy to a broker over a wire,
and the graph has no cycles (DESIGN §6.2), so a strategy can't read the broker's fills.
`MaCross` gets by because a backtest broker fills every market order. A strategy that places
limit orders, or trades through a broker that can refuse or partly fill an order, has to see
what happened to each one. ADR 0027's option 3 named the way out: an edge that hands a broker's
outputs back to a node one step later.

That needs a rule for how the scheduler orders the nodes such an edge joins while the forward
graph stays acyclic, and the journal and a replay have to stay exact (DESIGN §7). "One step
later" has to mean something when a step brings several bars. And the edge must give a strategy
no way to send history to a live broker as new orders ([ADR 0031](0031-order-ports-and-arming.md),
and ADR 0037 in #197).

## Options

1. **A feedback edge, delivered per step.** The changes a node makes to an output in one step
   reach the input at the start of the next. The node fed back runs before the source in
   every step, so the dataset it reads on that input is the source's as the last step left
   it. The scheduler gets one rule more, and the journal one edit.
2. **A feedback edge, delivered per bar.** The graph splits a step that brings several bars
   into one sub-step per bar, so a strategy sees each bar's fills before the next bar. The
   core would have to know which rows are bars and run nodes several times per step, and the
   journal would have to record sub-steps. Bar replay ([ADR 0028](0028-bar-replay-is-a-node.md))
   already gives one bar a step where it matters.
3. **Host calls**, ADR 0027's option 2: the broker half outside the graph. ADR 0027 turned it
   down, and nothing here changes why.
4. **No edge: the strategy simulates its broker.** Works for a backtest, never for a live
   broker, whose fills come from outside.

## Decision

Option 1.

**The edge.** `Graph::connect_feedback(from, to)` feeds output `from` into input `to` over a
feedback edge, and the journal records it as `HostEdit::ConnectFeedback`. `disconnect` removes
either kind. An input takes one connection of either kind, and the schemas are checked as for
`connect`.

**Order.** A forward edge makes its source run first. A feedback edge makes its target run
first. The graph refuses any connection, of either kind, that would make that order a loop, so
a feedback edge from a node into itself, or from a node that already runs before its target, is
refused with `ConnectError::Cycle`. `Graph::order` stays a stable topological order, now of
both kinds of constraint.

**Delivery.** The changes a node publishes on an output go to its forward consumers in the same
step, as before, and to its feedback consumers' inboxes for the next step. At the start of each
step the graph moves them in with the other changes, which makes the node due without a wake.
`Graph::feedback_waiting` says whether any are waiting, so a host that steps only when it wakes
a node knows to step again. The node runs before the source, so its input's dataset is the
source's output with exactly those changes applied. Nothing is copied.

Until the source sends its first reset, the input reads as an empty dataset with the columns
of the source's declared schema, keyed by its first column of the key's type, instead of making
the node wait. The usual rule would deadlock the loop: a strategy
waiting for fills, and a broker waiting for orders.

**Edits.** Disconnecting the edge, or removing either node, drops the changes it held, and
connecting again gives the node a reset, as any rewiring does. Undo, replace and the restore of
a removed node put each edge back with its kind. A restart builds again every node its outputs
reach over either kind of edge, so the strategy restarts with its broker. The licence record
passes over a feedback edge as over a forward one.

**Journal and replay.** The changes a feedback edge holds are graph state that the steps before
produced, so the journal records nothing for them. A replay recomputes them: a journaled broker
gets its recorded result back, a backtest broker runs again, and either way it publishes the
same changes at the same step. A replay gives the same outputs hash, and the strategy sees the
same fills in the same steps.

**One step later.** The edge works by step. With one bar a step, as bar replay and a live feed
give, a broker answers an order decided at bar t at bar t+1, in the step that brings bar t+1,
and the strategy sees the answer when it decides at bar t+2. A strategy that decides at each
bar only from the fills dated before it never changes an order it sent. Given a history in one
step, such a strategy adds orders over the following steps and ends with what bar-by-bar steps
would have given, one order a step. The decision at bar t+1 can't use a fill at bar t+1's open,
which a live trader would know by its close: option 1 costs one bar against option 2.

**The backtest broker** keeps answering each order at the first bar after it. Orders gain a
`limit` column, missing for a market order. A limit order lives for that one bar: it fills at
the open if the open is at its limit or better, otherwise at its limit if the bar's low (for a
buy) or high (for a sell) reaches it, and is refused if not. A bar missing its open, low or
high answers no order, since it can't tell whether a limit was reached. Fills gain an `order` column, the
time of the order each row answers, and a refusal is a row with quantity 0 and no price. So a
strategy can tell a refusal from a fill and match each to its order. `LimitDip` is the strategy
that proves it: it buys a dip with a limit order, sells at a target above what it paid, and
places an order again after a refusal.

**Safety.** The edge carries data into a strategy only. Orders still reach a broker over a
forward edge, through the gate on a live broker's orders input, whatever feeds that input. The
gate passes each order once, and never one dated at or before the last it saw (ADR 0031). ADR
0037 (#197) will stop the gate from passing as new orders anything a node returns after a reset
or revise on any input, feedback inputs included. So fills fed back after a reconnect can
make a strategy rewrite its history, but the gate keeps the rewritten rows from the exchange. A
test in `achart-host` wires a gated broker's fills back into a strategy whose orders they
rewrite, and checks that only new orders pass.

## Consequences

A strategy reads its fills by wiring the broker's fills output back into one of its inputs over
a feedback edge. The edge is the graph's, so a plugin strategy gets it with no ABI change.

Every strategy and broker uses the new schemas: `MaCross` writes a `limit` column with no
values, and a broker's fills carry `order`.

Workspaces that save a graph (#128) have to record each edge's kind, and the app needs a way to
wire a feedback edge. Resting limit orders, stops and cancels, which the gate's "pass once"
rule would have to cover, are #201.
