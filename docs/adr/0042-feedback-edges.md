# 0042: Feedback edges hand a broker's fills back one step later

- Status: accepted, amended by [ADR 0044](0044-live-rows-after-a-revise.md) (the Safety rule in terms of live rows), [ADR 0047](0047-history-a-source-fetches-and-untimed-feedback.md) (the source's output must be keyed by time) and [ADR 0049](0049-resting-orders-stops-and-cancels.md) (resting orders)
- Date: 2026-12-09
- Issue: #177
- Amends: [ADR 0037](0037-history-never-arrives-as-an-append.md)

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
[ADR 0037](0037-history-never-arrives-as-an-append.md)).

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
   down because the host would route orders between nodes and a backtest would need a broker
   the host can call synchronously, and that still holds.
4. **No edge: the strategy simulates its broker.** Works for a backtest, never for a live
   broker, whose fills come from outside.

## Decision

Option 1.

**The edge.** `Graph::connect_feedback(from, to)` feeds output `from` into input `to` over a
feedback edge, and the journal records it as `HostEdit::ConnectFeedback`. `disconnect` removes
either kind. An input takes one connection of either kind, and the schemas are checked as for
`connect`, against the source's declared schema (see Schemas).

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
the node wait. The usual rule would deadlock the loop: a strategy waiting for fills, and a
broker waiting for orders. A declared schema that can't describe such a dataset, with no
column of its key's type or two columns of one name, would bring that deadlock back, so the
graph refuses the edge with `ConnectError::NoEmptyDataset`.

**Schemas.** A feedback edge hands on its source's declared schema
([ADR 0032](0032-output-schemas-derived-from-inputs.md)), never the one the source derives.
Schemas are derived in run order, and a feedback edge points the other way, so the target
would otherwise derive from a schema that its own outputs go on to change. With the declared
schema, an edit upstream of the source changes neither the target's schemas nor whether the
edge fits, so derivation stays one pass and never drops a feedback edge. The dataset the
target reads may have more columns than that schema lists, as with any input.

**Edits.** Disconnecting the edge, or removing either node, drops the changes it held, and
connecting again gives the node a reset, as any rewiring does. Undo, replace and the restore of
a removed node put each edge back with its kind, and so does `Graph::take_dropped`, which
lists `Connection`s with their kind. `Graph::save` records each connection's kind, and
`Graph::load` makes a feedback edge before the forward ones out of its target, since it needs
nothing connected first. `workspace.json` gains an `"edge": "feedback"` member on such a
connection, which is format version 2 ([ADR 0035](0035-workspace-json.md)): a version 1
reader ignores members it doesn't know and would load the edge as a forward one. A restart builds again every node its outputs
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
bar only from the fills dated before it never changes an order it sent.

Given a history in one step, such a strategy adds orders over the following steps, one order a
step, and ends with what bar-by-bar steps would have given. The decision at bar t+1 can't use a
fill at bar t+1's open, which a live trader would know by its close, so option 1 reacts one bar
later than option 2 would.

**The backtest broker** keeps answering each order at the first bar after it. Orders gain a
`limit` column, missing for a market order. A limit order lives for that one bar: it fills at
the open if the open is at its limit or better, otherwise at its limit if the bar's low (for a
buy) or high (for a sell) reaches it, and is refused if not. A bar missing its open answers no
order, and nor does one missing its low or high while a limit order is due, since it can't
tell whether the limit was reached; the orders wait for the next bar, in order. Fills gain an
`order` column, the time of the order each row answers, and a refusal is a row with quantity 0
and no price. So a strategy can tell a refusal from a fill and match each to its order, and a
reader that wants only trades skips the rows of quantity 0. `LimitDip` is the strategy
that proves it: it buys a dip with a limit order, sells at a target above what it paid, and
places an order again after a refusal.

**Safety.** The edge carries data into a strategy only. Orders still reach a broker over a
forward edge, through the gate on a live broker's orders input, whatever feeds that input. The
gate passes only an append's rows, each once, and never one dated before the last it saw
([ADR 0031](0031-order-ports-and-arming.md), [ADR 0037](0037-history-never-arrives-as-an-append.md)).

ADR 0037 makes every append a node returns a revise of no rows at the end when one of its
inputs got a reset or a revise. Over a feedback edge, that one kind of revise doesn't count. A
broker whose orders input got a revise sends its new fills on that way, so if it counted, a
strategy that got one would send its next orders the same way, the broker its next fills, and
so on: once history entered the loop, no live order would pass again. Such a revise only adds
rows at the end, as an append does, and an append fed back never counted. Every other revise
fed back counts, such as older fills loaded in at the start or a fill rewritten, and so does a
reset, such as the broker's first or one after a reconnect: the orders a strategy adds in the
step it gets one don't pass. Two tests in `achart-host` wire a gated broker's fills back into
a strategy, one revising an older fill in and one resetting the fills, and check that no
rewritten order passes and new ones do.

## Consequences

A strategy reads its fills by wiring the broker's fills output back into one of its inputs over
a feedback edge. The edge is the graph's, so a plugin strategy gets it with no ABI change.

Every strategy and broker uses the new schemas: `MaCross` writes a `limit` column with no
values, and a broker's fills carry `order`.

The app needs a way to wire a feedback edge, and a host that steps only when it wakes a node has
to step while `Graph::feedback_waiting` is true. Resting limit orders, stops and cancels, which the gate's "pass once"
rule would have to cover, are #201.
