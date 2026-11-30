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

1. **Settings are fixed at creation, and a change replaces the node.** The new node keeps the id
   and the wires whose ports still fit, and starts from a reset. One edit, `replace`, covers every
   settings change, including ones that change ports.
2. **Nodes take settings while they run**, through a `configure` call. A change that alters the
   ports would still need the graph to rewire, so this adds a second path next to option 1 instead
   of replacing it.

## Decision

Option 1. A node is described by a **kind** (a plugin id and role, or a built-in name) and its
**settings** as MessagePack bytes, the encoding the plugin ABI uses (ADR 0001). The host turns a
description into a node through a factory it provides, so the same description can come from a
workspace file, a journal or the UI.

Host edits become journal entries in the step they come before: add, replace, remove, connect,
disconnect, and wakes of nodes that aren't journaled. `Graph::replay` applies them through the
factory before it runs the step.

## Consequences

- A settings change recomputes the replaced node and everything downstream from scratch. A full
  recompute is already allowed (D7), and indicators are cheap to rebuild.
- Every node a journaled or saved graph holds needs a description. A node added without one can
  run, but the journal records that it can't be replayed.
- Settings forms (DESIGN §9) edit the settings bytes, checked against a schema the plugin declares.
