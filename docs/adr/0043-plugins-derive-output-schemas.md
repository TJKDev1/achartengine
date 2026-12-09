# 0043: Plugins derive their output schemas

- Status: accepted
- Date: 2026-12-09
- Issue: #186

## Context

[ADR 0032](0032-output-schemas-derived-from-inputs.md) lets a node derive its output schemas
from the schemas feeding its inputs, with `Node::outputs_for`, and left plugins out: the compute
messages carry no schemas after Init, so a plugin node keeps the schemas it declared. A plugin
that passes its input's extra columns through, such as a bar replay keeping the volume, can't
tell the graph about them, and a node downstream that reads one can't be connected.

`Node::outputs_for` takes `&self` and may be called whenever the wiring changes, between
updates. The plugin's answer crosses the sandbox, so the host can't trust its tags: they are
granted (ADR 0031), and a pass-through would otherwise copy `orders` from its input.

`ABI_VERSION` has to match exactly, in the manifest and in Init. Raising it for a new message
would stop every plugin built before it from loading, though nothing they already answer has
changed.

## Options

1. **A new request, OutputsFor, with the input schemas, answered by a new Outputs response.**
   The SDK answers it from the node's own `outputs_for`. A plugin built before it can't decode
   it and answers with an error, which the host treats as "keep the declared schemas".
   `ABI_VERSION` stays 9.
2. **The same request, with `ABI_VERSION` raised to 10.** Every plugin must be built again, and
   the fallback for an older plugin never runs, since the host refuses to load it.
3. **The input schemas in Update.** The plugin answers with its schemas beside its changes. The
   graph needs the schemas when it is wired, before any update, so this can't serve
   `outputs_for`.

## Decision

Option 1.

**Layout.** OutputsFor is request tag 2, `[2, inputs: [schema, ...]]`, with the schema of the
output feeding each input port, in port order. Outputs is response tag 3,
`[3, outputs: [schema, ...]]`. A schema is written as everywhere else, tags included.

**Versioning.** A new request that a plugin may refuse doesn't change `ABI_VERSION`, as long as
the host keeps the plugin working when it is refused. The SDK has always answered a request it
can't decode with an error, so every plugin built for version 9 does that. A change to the
layout of a message a plugin already answers still raises the version.

**The host.** `PluginNode::outputs_for` sends OutputsFor on the node's fuel. The answer stands
only if it is an Outputs with one schema per output port. Each schema then gets the tags of its
declared port, which `PluginNode::new` already limited to the plugin's grants, so a plugin can't
add a tag, and can't drop a granted one either. Anything else, an error, a trap, running out of
fuel or the wrong number of schemas, keeps the declared schemas.

A refusal is harmless, but a failed call, such as a trap or running out of fuel, can leave the
plugin's state half changed, as a failed Update can. `outputs_for` can't return an error, so the
node remembers the failure, stops asking the plugin, and fails every later update with it. The
graph then reports the node as failed, and the app drops it, as after any failed update. The graph then checks that each
derived schema satisfies its port, as it does for a native node (ADR 0032).

The plugin is in a `RefCell`, since `outputs_for` takes `&self`. The request lends the plugin no
read licence, since it reads no rows, and its fuel isn't metered, since the meter records updates
(ADR 0034).

## Consequences

- A plugin built with the SDK derives its schemas as its native node does, so the bar replay
  plugin passes on columns it wasn't told about. The test plugin `achart-test-plugin-bar-replay`
  checks this over wasmtime, and that its output never carries a tag it wasn't granted.
- Every edit that derives a plugin's schemas runs a request in the plugin, two for a node the
  edit touched, since the graph first checks whether any schema changed. Most edits derive none
  (ADR 0032), and a request costs about as much as a `Noop`, 350 ns (ADR 0001), plus the node's
  own `outputs_for`.

The host can't check that an answer depends only on the settings and the input schemas, as
ADR 0032 asks. A plugin whose answer changed would only make the graph drop or keep a
connection, and the data it sends is still checked against its schema at each reset (ADR 0032).
