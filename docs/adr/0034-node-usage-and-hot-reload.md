# 0034: What each node used, and hot reload of a plugin

- Status: accepted, amended by [ADR 0062](0062-layered-settings-presets-and-sharing.md) (a reload that changes a plugin's settings version stays out of the undo history), #263 (`LogLine::step` carries the step's time, or `None` outside a step) and #261 (the desktop host watches a plugin's file, and its reload keeps the kind)
- Date: 2026-12-09
- Issue: #129

## Context

DESIGN §9 lists plugin dev tools: per-plugin logs, a graph inspector and profiler, and hot
reload. The host is where their data comes from.

Logs exist already: a plugin writes them with the `log` host call, and the app drains each
node's `Logs`, which keeps at most 1000 lines and 1 MiB ([ADR 0014](0014-host-calls.md)).

A profiler needs what each node used in a step: the fuel a plugin spent and the wall time the
update took. Fuel is deterministic (DESIGN §7), but wall time differs between runs, so it must
stay out of everything a replay compares: node state, outputs and the journal. `achart-host` is
`no_std` and reads no clock, and the engine crates may not call `Instant::now`.

Hot reload replaces a plugin's module while the app runs, for a plugin author who has just
rebuilt it. ADR 0008 says a node is built from its description through the host's factory, and a
settings change replaces the node. The factory must build the same node from the same
description every time, so a replay and an undo rebuild the nodes the run had. If a reload left
the descriptions as they were, a journal that spans it would replay its earlier steps with the
new module, and an undo across it would put back nodes running the new module.

## Options

Where wall time is measured:

1. **In the host, with a clock the app gives.** Each node's link holds a `Meter`, and the app
   gives it a clock, a function returning ticks. A `PluginNode` reads the clock around each
   update and records the ticks and the fuel it spent; `Metered` wraps any other node and
   records its ticks. Nothing else sees the record.
2. **In the graph**, which would time every node in `step`. The core would need a clock, which
   it may not read (ADR 0002), and the times would sit next to state the journal records.
3. **In the app alone**, around `Graph::step`. It sees the whole step, not each node.

What a reload does to descriptions:

1. **The kind names the module.** The app gives each module version its own kind, such as the
   plugin's id and role with a content hash, and keeps every module its journal and undo
   history may name. A reload replaces each node of the old kind with one of the new kind and
   the same settings. The journal records the new descriptions, so replays and undos build the
   module each step ran.
2. **Descriptions stay as they were.** Simpler for the app, but a replay across a reload runs
   the new module where the old one ran, and an undo puts back a node of the new module.

## Decision

Measure wall time in the host with a clock the app gives, and make a plugin's kind name its
module version (option 1 for both).

`Meter` in `achart-host` holds what a node used in its latest update, as a `Usage` of the step's
time, the fuel spent and the clock ticks it took; the app takes it after each step. One usage per
node, so a profiler that falls behind loses old usages without holding more memory. Fuel is
`None` for a native node or a backend that can't meter it, and ticks are `None` until the app
gives the meter a clock. Each `NodeLink` has a meter, and a `PluginNode` records into it for
every update that reaches the plugin, whether the update succeeds or not. Init isn't an update
and isn't recorded. `Metered` records the ticks of any other node, so a host's factory can wrap
its native nodes.

`achart_host::reload(graph, from, to, factory)` builds every node of kind `from` again as kind
`to`, with the same settings, and puts each in its node's place with `Graph::replace`, inside one
undo group. It builds every node before it replaces any, so a module that fails to start leaves
the graph as it was. `Graph::descriptions`, which lists the nodes with their descriptions, is how
it finds them, and a graph inspector can list nodes with it too. With `to` equal to `from` it
rebuilds from the same descriptions, which an app that doesn't version its kinds can use, with
the replay problem of option 2.

## Consequences

- A profiler or graph inspector reads per-node fuel and time without any change to the ABI, the
  journal or the core's determinism rules.
- Ticks count the host calls a plugin makes during the update, and the time the host spends
  encoding its request and decoding its answer.
- A node's meter lives in its link, so a node the factory builds again (a reload, an undo, a
  replay or a settings change) has a new meter without a clock. The app gets the new node's
  meter and gives it the clock again.
- An update whose fuel the host couldn't set records no fuel, since the plugin's gauge still
  shows what the previous request left.
- A node that a reload builds again starts over, as after a settings change: its plugin's
  memory is gone, and the nodes it feeds get resets. State a plugin keeps in its store survives.
- The factory must keep building every kind the journal and the undo history name, so an app
  that reloads often holds each module version it ran until it drops the journal and history.
- Kind names are the app's: the engine compares them as strings and never parses them.
- Watching a plugin's files and rebuilding it is the app's work; the engine only replaces the
  nodes. (Amended by #261.) The desktop host watches a plugin's `.wasm` file and reloads it
  for the apps on it, and keeps the plugin's id as its nodes' kind: see ADR 0074's amendment
  for reloads.

## Deferred

- ~~**Logs and steps.**~~ **Resolved** (#263): `LogLine::step` carries the time of the step the
  plugin wrote the line in (`Option<Timestamp>`), or `None` for a line written outside a step,
  such as during Init or a panel, shell or tool message.
