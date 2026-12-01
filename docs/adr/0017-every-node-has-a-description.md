# 0017: Every node has a description

- Status: accepted
- Date: 2026-12-01
- Issue: #119

## Context

ADR 0008 let the host add a node without a description through `Graph::add_node`. Such a node
runs, but a replay stops at it, since nothing says how to build it again.

Undo and redo (#119, DESIGN §4.1) hit the same gap. Removing or replacing a node takes the
node's description to put it back, so an undescribed node made those edits impossible to undo.
The first version cleared the whole history then, because the older steps expected a graph with
the node in it. Removing such a node wiped the user's whole undo history.

Every caller of `add_node` is a test, an example or the plugin test harness. The app doesn't use
the graph yet, and its nodes will come from workspace files and the UI, which hold descriptions.

## Options

1. **Keep undescribed nodes, and clear the history** when an edit can't be undone. The history
   can vanish in the middle of a session, and every journal can hold a node that stops a replay.
2. **`add_node` takes a description.** The host builds the node itself and says what it built
   from. Every edit can then be undone and every journal replayed, as long as the factory builds
   the same node from the description as the host did.

## Decision

Option 2. Every node in a graph has a description, so no edit loses its inverse, and no edit the
host makes clears the history. Only a replay clears it, and an undo that finds the history no
longer matches the graph, which would be a bug in the graph. Callers that build nodes themselves, such as tests, pass a
description their factory can build the same node from.

## Consequences

- `Graph::add_node(node, description)` and `HostEdit::Add { description }` hold a
  `NodeDescription`, not an `Option`. `ReplayError::Undescribed` is gone.
- A host that adds a node it built has to give a factory that builds the same node from the
  description, or a replay or an undo of the run fails with the factory's error.
- This replaces the consequence in ADR 0008 that a node added without a description can run but
  can't be replayed.
