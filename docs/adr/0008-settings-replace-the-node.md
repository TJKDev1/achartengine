# 0008: Changing a node's settings replaces the node

- Status: accepted
- Date: 2026-11-30
- Issue: #77

## Context

A node's settings decide its ports: an SMA of `high` is created with `high`, and its input port
asks for `high` (DESIGN §6.2). DESIGN didn't say how settings change after a node is added, and
the journal can't replay a run in which they did (#77, DESIGN §7).

A journal and a workspace both have to describe a node without holding the Rust object, because
`Graph::add_node` takes a `Box<dyn Node>`, which can't be written to a file or read back.

## Options

1. **Settings are fixed at creation, and a change replaces the node.** The new node keeps the old
   id and the wires whose ports still fit, and starts from a reset. One edit, `replace`, covers
   every settings change, including ones that change ports.
2. **Nodes take settings while they run**, through a `configure` call. A change that alters the
   ports would still need the graph to rewire, so `replace` would be needed anyway and
   `configure` would be a second path.

## Decision

Option 1, because a settings change can alter ports, so `replace` has to exist either way, and
one path is simpler to journal than two. A node is described by a **kind** (a plugin id and role,
or a built-in name) and its **settings** as MessagePack bytes, the encoding the plugin ABI uses
(ADR 0001). The host turns a description into a node through a factory it provides, so the same
description can come from a workspace file, a journal or the UI.

#77 adds `replace` and `remove` to the graph and makes the journal record host edits: add,
replace, remove, connect, disconnect and wake. Each step holds the edits made before it, next to
its entries, and `Graph::replay` applies them through the factory before it runs the step. Wakes
of journaled nodes are recorded too, so a replayed node is due in the same steps as the
recorded one.

## Consequences

- A settings change resets the replaced node. Downstream nodes get its new output as a reset and
  recompute (D7). The replaced node keeps its id, so its random generator restarts from the same
  seed (DESIGN §7).
- Every node a journaled or saved graph holds needs a description. A node added without one can
  run, but a replay of the run stops at it with an error. ADR 0017 later made a description
  required for every node.
- Settings forms (DESIGN §9) edit the settings bytes, checked against a schema the plugin declares.
