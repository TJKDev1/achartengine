# 0044: A revise of live rows keeps appends live

- Status: accepted
- Date: 2026-12-09
- Issue: #199
- Amends: [ADR 0037](0037-history-never-arrives-as-an-append.md)

## Context

ADR 0037 passes each append a node returns on as a revise whenever any of its inputs got a
reset or a revise in that step, and the order gate of a live broker passes only appends
([ADR 0031](0031-order-ports-and-arming.md)). So no history reaches a live broker or fires an
alert, but neither does anything after a node that revises rows on every live step.
`Align::new` is the main case: while input 1's last bar is forming, each update of it revises
every output row that took that bar, so a strategy fed by it never sends a live order.

A narrower rule has to tell a rewrite of live rows from history arriving. History comes as a
reset, as older rows a source loads in front of what it has ([ADR
0036](0036-load-older-rows.md)), as the bars a replay's clock reaches ([ADR
0028](0028-bar-replay-is-a-node.md)), and as everything a node sends after it starts over: when
it's new, replaced, restarted, rebuilt on load or rewired. A live update can also rewrite rows
that came as history. At startup the forming hour's first minutes come with the source's reset,
and `Align::new` revises them each minute until the hour ends. A strategy with no orders yet
would then append orders dated in that history.

## Options

1. **Track the live rows of each output in the graph.** Rows an append from a step without
   history adds are live. A revise that rewrites only live rows carries no history, and the
   node it reaches keeps its appends as appends. Every node, native or plugin, gets the rule
   without changing, as with ADR 0037.
2. **Sources mark history**, with a flag on each change that every node passes on. The ABI and
   every source and plugin would change, and the rule would hold only for the nodes that pass
   the flag on correctly: the trust ADR 0037 turned down in its option 4.
3. **Keep ADR 0037's rule**, and point users to `Align::completed`. A repainting indicator in
   `Recomputed` still mutes everything after it.

## Decision

Option 1.

**Live rows.** For each output the graph records where the run of live rows at its end begins:
the rows that came as appends that carried no history. A reset leaves the output with none, and
every change that carries history does too, until the output's next append. Losing the live
rows the output already had is the cautious choice. A history change in the middle, such as
older rows loaded in front, therefore mutes the node until its next append.

**Which changes carry history.**

- A reset.
- Every change a node returns from a step whose inputs carried history: an input's change
  carried it, or the node is starting over. This now includes an update of the last row,
  which ADR 0037 passed on as it was.
- Every change a node returns after one of its own that carried history in the same step, on
  any port. A node can return older rows and then an append on the same port, and the append
  may be history too.
- A revise that doesn't keep the live rows: it rewrites a row before the first live one, or,
  once applied, the row at the first live index is missing or dated before the row that was
  there.

Any other append or update of the last row carries none, as before.

**Why the date check.** Rows a source loads in front of an output whose every row arrived live,
from an empty reset, come as a revise at row 0, which is the first live row. Rows that fill the
gap between the history and the first live row can come in the same revise that rewrites that
row. Both put rows dated earlier than the first live row at its index, and the check catches
them. A rewrite of live rows dates nothing before them, since keys are sorted. An output with no
key, or no live rows, has nothing to compare with, so its revises carry history.

The gate and the alert sink don't change: only an append's rows can pass or fire.

## Consequences

A strategy fed by `Align::new` sends live orders from the first bar of input 1 that starts after
the session does. The orders in the bar that was forming at the start stay back, since that
bar's first rows came with the reset, and so do the orders in the bar during which older rows
were loaded. `achart-trading`'s forming-bar test shows both, loading the older rows with
`Graph::load_older`, with the live orders on the other bars arriving as appends. The graph tests
cover each case of the rule, and a test in `achart-host` shows an armed gate passing an order
after a revise of live rows and none after one that reaches history.

Bar replay never appends, so its output never has live rows. It now sends an update of the
last bar it shows as a revise of that row too, since an update of the last row from a step
without history carries none: with a live source behind it, a strategy could otherwise append
an order on a replayed bar.

An update of the last row stays live even when that row came as history, as under ADR 0037. A
strategy fed straight by a source, or by `Resample`, acts on the bar that was forming when the
session started, since it's the live end. The bar stays back only behind a node that revises
the rows that took it, such as `Align::new`.

A revise of live rows can move a strategy's decision onto an earlier live bar, as a repainting
indicator does. The strategy then appends an order dated before the latest bar, and the gate
passes it if it's at or after the last time the gate saw. Its inputs changed only at live rows,
so the order follows from live data, as a decision made on the latest bar does.

The rule still trusts nodes as ADR 0037 does. A node that keeps rows back and releases them as
an append, that rewrites live rows with values worked out from history without any history in
its inputs, or that appends on one port before it returns history on a later one, gets past it. No native node does either. A plugin with `orders: live` is
trusted with its orders anyway (ADR 0031).

Each output port costs the graph one more `usize`, and each change a comparison of two keys.
