# 0037: History never arrives as an append

- Status: accepted, amended by [ADR 0042](0042-feedback-edges.md) (over a feedback edge, a revise of no rows at the end doesn't count) and [ADR 0044](0044-live-rows-after-a-revise.md), and by [ADR 0047](0047-history-a-source-fetches-and-untimed-feedback.md) (a source's appends dated at or before the step it started on carry history)
- Date: 2026-12-09
- Issue: #192
- Amends: [ADR 0031](0031-order-ports-and-arming.md), [ADR 0028](0028-bar-replay-is-a-node.md)

## Context

The alert sink ([ADR 0029](0029-bus-and-sinks.md)) fires for each row appended to its input, and
the order gate of a live broker ([ADR 0031](0031-order-ports-and-arming.md)) passes an append's
rows at or after the last time it saw. Both take an append to mean new rows at the live end
(DESIGN §6.3).

Older rows reach a node as a revise at row 0, but a node whose output is still empty passes
them on as an append. `Recomputed` sends an append whenever what it sent before is a prefix of
the new output, and an empty output is a prefix of anything. `Ema`, `Resample`, `Align` and
`BarReplay` send one when the first changed row is the end of what they sent, which for an
empty output is row 0. A plugin can do the same. So a strategy that has made no orders yet,
fed by a source that loads older bars, appends the orders it would have made on them. The
alert sink fires for each, and an armed gate, with no time seen, passes them all to the broker.

Bar replay is history by design, but `BarReplay` appends the bars as the clock reaches them, so
a strategy behind it appends its orders too, and the same alert sink and armed gate take them
as live.

The gate had a second hole: it passes a revise's rows after the last time it saw, and with no
time seen that is every row. Even with no flattening, a strategy's first orders arriving as a
revise would pass. And with a time seen, older bars can still change a strategy's later rows:
an EMA's every value depends on where its data starts, so a cross can appear on a bar the
strategy had already seen, dated after its last order.

## Options

Where the line between history and live rows is drawn:

1. **The graph.** When any input of a node got a reset or a revise in an update, the graph
   passes on each append the node returns as a revise of no rows at the end of the output. It
   applies the same, so the cache and the consumers' datasets don't change. Only an append from
   an update whose inputs got appends and updates, or none, is new. This holds for every node,
   native or plugin, without any of them changing.
2. **Each node.** `Recomputed`, `Ema`, `Resample`, `Align` and `BarReplay` send a revise when
   their input was revised. A plugin can still flatten one, so it doesn't hold for every node.
3. **The consumers, by time.** The gate and the alert sink skip rows older than the latest input
   row they saw. Neither sees the strategy's inputs, only its orders, and a strategy with no
   orders gives them no time to compare with.
4. **A marker on each change** saying whether it's history. Every node would have to pass it on,
   across the ABI as well, which is the same trust as option 2 with more to build.

Which of a change's rows the gate passes:

1. **An append's rows only**, at or after the last time it saw. A revise or an update passes
   nothing, whatever its times.
2. **As before**, a revise's and an update's rows after the last time seen too. With option 1
   above, a cross that older bars move onto a later bar comes as a revise dated after the last
   order, and passes.

## Decision

Option 1 for both.

**The graph.** An update is driven by history when any of its inputs got a reset or a revise,
which includes starting over. The graph then turns each append the node returns into a revise
of rows `n..n`, where `n` is the output's row count, before applying and queuing it. The rest
of the node's changes go on as they are. A replay applies the same rule to the recorded
results, so it publishes the same changes; the journal keeps what the node returned. Sources
have no inputs, so a source's append stays an append: a source sends older rows as a revise
itself.

**Bar replay.** `BarReplay` sends the rows the clock reaches as a revise of rows `n..n` at the
end of its output, never as an append. Its input doesn't change when the clock moves, so the
graph's rule can't see that those rows are history.

**The gate.** Only an append's rows can pass, those at or after the last time the gate saw. A
reset, an update or a revise marks its rows as seen and passes none. The gate keeps its other
rules: a row passes once, only while armed, and the time only moves forward.

**The alert sink** already fires only for appended rows, so it needs no change.

## Consequences

History that arrives as a reset or a revise can't reach a live broker or fire an alert through
any chain of nodes, and neither can a bar replay. Tests through a graph show each: a
`Recomputed` node, an alert sink, an armed live broker behind a strategy that had made no
orders, and the T12 replay, whose strategy's orders never arrive as an append. Each fails
without its part of the fix.

The rule holds only for history the graph can see. A node that keeps older rows back and later
sends them as an append, from an update with no reset or revise on its inputs, gets past it, as
`BarReplay` did by its clock. No native node does so now. A plugin could, but a plugin with
`orders: live` is trusted with the orders it makes anyway (ADR 0031).

The rule is conservative. A step in which a node gets older rows on one input and new ones on
another, or a revise and an append together, sends all its new rows as a revise: they fire no
alert and pass no gate. So does a step in which a strategy changes the order on a forming bar
and adds one on a new bar, since `Recomputed` sends both as one revise. These cost one step.

ADR 0044 narrows this rule: a revise that rewrites only rows that arrived live, and dates
none before the first of them, carries no history, so `Align::new` mutes only the bar that was
forming when the session started.

Before ADR 0044, a node that revised older rows on every live step muted everything after it for
as long as it does. `Align::new` is one: while input 1's last bar is forming, each update of it
revises every output row that took it, so a strategy fed by it never sends a live order and an
alert sink behind it never fires. `Align::completed` takes only finished bars and sends appends.
A repainting indicator in `Recomputed` does the same. The graph can't tell such a revise from
one that carries history: a live update can rewrite rows that came from a load of older bars,
and a strategy with no orders yet would then append orders dated in that history. Missing an
alert or an order is safer than sending a historical one to a live exchange.

Indicators recompute from the first changed row, so a revise at the end costs them no more
than an append.
