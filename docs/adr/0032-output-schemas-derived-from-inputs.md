# 0032: Output schemas derived from the inputs

- Status: accepted
- Date: 2026-12-09
- Issue: #70

## Context

A node declares its output schemas once, when it is added (DESIGN §6.2). A transform that
passes its input's extra columns through can't list them, because it doesn't know its input
yet: Heikin-Ashi keeps the volume and open interest, and `BarReplay` passes on every column but
promises only the ones it was built with. A node downstream that reads one of those columns
can't be connected, though the data would reach it.

The output schemas have to follow the wiring. When an upstream port is connected elsewhere,
what a pass-through promises can shrink, and the connections downstream that relied on a
column it no longer has must be found and reported. The graph is checked when it is wired, so
it stays well typed (§6.2). Replays and undo (§7, #119) remake the same edits and must reach the
same wiring.

## Options

1. **A node derives its outputs from its input schemas.** `Node` gets `outputs_for(inputs)`,
   which defaults to `outputs()`. The graph calls it once every input is connected, and again
   when a schema feeding the node changes. `outputs()` stays as what the node promises whatever
   feeds it, and the outputs fall back to it while an input is unconnected.
2. **Schemas come from the data.** The graph takes an output's schema from the first reset the
   node sends. Nothing downstream can be connected until data has flowed, which breaks wiring
   a graph before it runs, and loading a workspace.
3. **Wildcard schemas.** An output says "my input's columns, plus these". The graph resolves it
   without asking the node. That covers pass-through, but not a node whose outputs depend on
   its input in another way, such as one output per input column, and it adds a schema
   language to the core.

## Decision

Option 1. It is a default method, so no existing node changes, and the node knows best what
it passes on.

**The rules.** A derived schema must satisfy the declared one for its port, and the graph
replaces its tags with the declared port's. Tags are granted by the host (ADR 0031), so a
pass-through can't pick up `orders` from its input. A derivation with the wrong number of
schemas, or one that doesn't satisfy its port, is ignored, and the declared schemas stand.
The answer must depend only on the node's settings and its input schemas.

**When.** Output schemas are a function of the current wiring and nothing else. Every edit
that changes what feeds a node (connect, disconnect, add, replace, remove, restore) derives
that node's schemas again, then those of every node downstream of a schema that changed, in
topological order, so each node is derived once from its sources' final schemas. A restart
keeps the schemas, since its nodes come from the same descriptions and inputs. Each reset a
node sends is checked against its current schema, so a pass-through that drops a column it
promised fails like any other mismatch.

**What doesn't fit.** A connection out of a changed output that no longer fits is dropped,
and its input waits as after a disconnect. `Graph::take_dropped` hands the host the dropped
connections, so it can tell the user. A replace's dropped connections, which went unreported
before, are listed there too; a remove's own connections aren't, since the user removed them
with the node. Keeping a connection that doesn't fit, marked broken, would leave the graph
ill-typed until the user acted, and every check would have to skip it. A connection made
again, by an undo or by the host, leaves the list.

**Journal and undo.** Drops follow from the edits, so the journal records only the edits,
and a replay drops the same connections. An edit's inverse connects its drops again after
undoing the edit, in the order they were dropped, which is upstream first.

**Plugins.** The ABI doesn't change yet. A plugin node keeps its declared schemas, as it does
today. Plugins get a request (#186) that sends the input schemas and takes the output schemas
back, answered by the SDK from the same `Node::outputs_for`. `Recompute` gets the same default
`outputs_for`, which `Recomputed` forwards, so a Heikin-Ashi written with it can derive too.

## Consequences

- `BarReplay` derives its output from its input, so a node downstream can read the volume or
  open interest of the bars it replays.
- Because the schemas follow the wiring alone, disconnecting a source and connecting another
  drops the connections downstream that rely on passed-through columns, even when the new
  source has them too. Replacing the source with new settings (ADR 0008) keeps them, since the
  pass-through is never unfed. A host that wants to swap a source's wire in one edit needs a
  `reconnect` edit, which can come with the first user of it.
- An edit that changes an output schema walks the graph in topological order once:
  O(nodes + connections). An edit that changes none, the usual case, checks only the nodes it
  touched.
- `Node::outputs` is now the minimum a node promises. Its docs and the plugin docs must say so.
