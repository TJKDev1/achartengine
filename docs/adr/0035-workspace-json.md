# 0035: What workspace.json holds, and the crate that writes it

- Status: accepted, amended by [ADR 0045](0045-undo-history-across-reload-and-replay.md),
  [ADR 0051](0051-chart-layouts-and-link-groups.md),
  [ADR 0066](0066-windows-in-workspace-json.md) (several windows, format version 5),
  [ADR 0062](0062-layered-settings-presets-and-sharing.md) (settings layers, format version 6),
  [ADR 0065](0065-series-plugins.md) (series and app edits in the saved graph and history) and
  [ADR 0074](0074-developer-control-channel.md) (the JSON reader and writer move to `achart-json`)
- Date: 2026-12-09
- Issue: #128

## Context

[ADR 0010](0010-workspace-folder.md) makes a workspace a folder with `workspace.json`, which holds
the graph and the layout with a format version, and says the engine reads every older version.
It leaves open how the file is written, which crate writes it, and how a graph comes back when a
node's plugin isn't installed. #128 asks for the nodes as their descriptions (DESIGN §6.2), the
wires, the viewport, the panes, the drawings and the seed.

The parts live in three crates below the one that will write the file: the graph in
`achart-core`, node settings as `achart-abi`'s `Settings`, and the viewport and panes in
`achart-view`. The engine has no serialization library (ADR 0018), and drawings don't exist yet
(T6).

A node's random numbers are seeded from the graph's seed and its id (DESIGN §7), and the app
names nodes by id, so a loaded graph has to give each node its old id. Ids of removed nodes are
gaps, and a node whose plugin is missing leaves one too.

## Options

For the crate:

1. **A new crate, `achart-workspace`,** that may depend on `achart-core`, `achart-abi` and
   `achart-view`, and turns a `Workspace` into JSON text and back. `achart-core` gets
   `Graph::save` and `Graph::load`, which work on plain data.
2. **No new crate:** core writes the graph and the view writes the layout, and the app puts the
   pieces in one file. Settings would stay opaque bytes, since core can't read `Settings`, and
   every app would repeat the assembly and the versioning.

For the JSON:

1. **Hand-written:** a parser and a writer of about 400 lines in `achart-workspace`, no_std.
2. **`serde` and `serde_json`:** less code to own, two new dependencies, and derives on engine
   types.

For the ids a load leaves empty:

1. **Renumber** the nodes on load. Every node after a gap draws other random numbers, and the
   app's references break.
2. **Keep the ids**, with a new journal edit, `HostEdit::Reserve`, that hands out an id with no
   node in it, so the journal of a session started from a workspace still replays from an empty
   graph.

## Decision

A new crate, hand-written JSON, and kept ids.

`achart-workspace` is `no_std` + `alloc` and does no I/O. `Workspace::to_json` writes the text
and `Workspace::from_json` reads it. Writing it to a temporary file and renaming it (ADR 0010)
is the host's job, as are where workspaces live and how they open.

`Graph::save` gives a `SavedGraph`: the seed, each node's id and description, and the
connections. `Graph::load` builds it through the host's factory. A node the factory can't build
is reported as `Unbuilt`, its id stays empty, and the rest loads; a connection the graph refuses,
such as one to an unbuilt node, is reported as `Unconnected`. `SavedGraph::keep_unbuilt` puts
the unbuilt nodes and their connections back into the next save, so opening a workspace without
a plugin and saving it doesn't lose that plugin's nodes. A connection the graph refuses between
two built nodes stays out, because the installed plugins say it can't be made; the app sees it in
`Loaded::unconnected` and can tell the user. A load leaves the undo history empty: it isn't an
edit the user made, and keeping undo across a reload is #155. ADR 0045 later saved the history in
format version 3, and a load puts it back.

The format is versioned by a `version` member. Each version gets its own reader, and readers stay
when a new version comes, so every older file opens. A test reads a frozen version 1 file in
`crates/achart-workspace/fixtures/`, and each later version adds its own. A version this engine
doesn't know is refused, since it may hold what this engine would drop. When an optional member
may join the current version instead of a new one is in
[ADR 0066](0066-windows-in-workspace-json.md).

Node settings are written as a JSON object when they are `Settings` that encode back to the same
bytes, so people can read and edit them. An integer has no decimal point and an `f64` always has
one or an exponent, so each reads back as its type; a NaN or infinite `f64` is
`{"f64": "NaN"}`. Any other bytes are kept as hex in `settings_msgpack`, since the factory must
get the bytes it was saved with. A drawing is its tool's kind and its MessagePack state in hex,
which the engine keeps without reading, as it does node settings. The drawings are part of the
`SavedGraph`, since the graph keeps them (ADR 0038), and `drawings` lists them in drawing order
without their ids.
The viewport and the panes are `null` when there is no chart, as in a headless run.

## Consequences

- Layering: `achart-workspace` may depend on `achart-core`, `achart-abi` and `achart-view`, and on
  nothing that brings in a window, a GPU or a WASM runtime.
- `HostEdit` has a `Reserve` variant. A journal with one replays only into a graph whose next id
  is the reserved one.
- `NodeId::from_index` and `NodeId::index` are public, so ids can be read from and written to a
  file.
- A load takes node ids up to 2^16 (`MAX_LOADED_ID`), because it fills the ids below each node's
  with empty slots and a file could otherwise name node 10^12.
- The saved graph doesn't record the next id, so after a load the ids above the highest saved one
  are handed out again, including those of nodes removed before the save. Nothing refers to a
  removed node, so no reference breaks.
- JSON parsing is engine code to keep correct. It is limited to RFC 8259, nests at most 64 deep,
  and keeps numbers as text so a `u64` seed or an `i64` timestamp reads back exactly. A number
  too large for its type is refused rather than rounded to infinity. It skips a leading
  byte-order mark, which some Windows editors write.
- The undo history isn't saved (format version 3 saves it, ADR 0045), and a loaded graph's
  outputs start empty: its sources bring their data in again.
- Output schemas derive from the inputs (ADR 0032), so `Graph::load` makes the connections into a
  node before those out of it, whatever their saved order: a connection that relies on a derived
  column fits only once its source is fed. A connection the rebuilt nodes' derived schemas no
  longer fit is refused and reported in `unconnected`, so `keep_unbuilt` and the app see every
  connection the load didn't make, and the loaded graph's `take_dropped` list starts empty.
