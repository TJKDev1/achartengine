# 0055: The desktop host opens and saves workspaces, and keeps each node's link

- Status: accepted, amended by [ADR 0066](0066-windows-in-workspace-json.md) and
  [ADR 0096](0096-one-rename-per-save.md) (how a save writes, and which stores it copies)
- Date: 2026-12-10
- Issues: #56, #239
- Amends: [ADR 0053](0053-desktop-host-layering.md)

## Context

A plugin's node in `achart-desktop` shares a `NodeLink` with the plugin's services, and the host
wakes the node when the link has results of its host calls. `Host::add_node` builds a node and
keeps its link under the node's id. The graph's other edits that build nodes, `undo`, `redo`,
`replace`, `restart`, `add_described`, `replay` and `load`, build them through a `NodeFactory`,
which gets a description and returns a node. A factory can make the link, but it isn't told
where the node goes, and an undo or a replay may build several nodes, or build one and then
fail to put it in place. So the host had no factory, and a plugin's node couldn't be put back
by an undo or rebuilt from a workspace (#239).

#56 asks the host to open and save workspaces: `workspace.json` (ADR 0035), now at format
version 4 with the chart layout (ADR 0051), and each plugin's store in the workspace's
`plugins/` folder (ADR 0010). Reopening must rebuild the same graph, so it gives the same
outputs. ADR 0045 puts the undo history in `workspace.json` and leaves journals without a stored
format. ADR 0053 left `achart-workspace` out of the host's dependencies until this work.

## Options

For tying a node to its link:

1. **The factory is told the node's id.** `NodeFactory::build` takes the id the graph will
   give the node. Every edit knows it: an add takes the next id, and the others put a node in
   a place that has an id. Closures from a description to a node stay factories.
2. **The host works out the ids after each edit** from the order the factory built nodes in
   and what changed in the graph. It would depend on how each edit orders its builds, and a
   restart builds nodes with the same descriptions they had.
3. **A second, provided method** on the trait that takes the id and calls the first. The host
   would have to write a `build` without an id that the graph never calls.

For dropping a link whose node is gone:

1. **Commit the links an edit built only if it succeeded.** An undo or a replay that fails part
   way keeps the edits it made, with their nodes, so this drops links the graph still needs.
2. **A token in each node.** The host wraps each plugin node in a node that holds an `Rc`, and
   keeps a link only while its `Weak` is alive. The graph drops a node when it's removed,
   replaced or restarted, and an edit drops a node it built but didn't put in place.

For where the stores go when the app saves to another folder:

1. **Copy them**, so the folder holds a whole workspace, and keep them there from then on, as
   "save as" does in other apps.
2. **Leave them** in the folder they are in. The saved workspace then opens with other stores,
   or none, and a source that caches its rows in its store starts over.

## Decision

Option 1 for the id, a token for the links, and stores that move with the workspace.

**The factory.** `NodeFactory::build(node, description)`. The node itself mustn't depend on the id:
the graph already gives each node random numbers derived from it (DESIGN §7), and an edit may
drop a node it built without putting it in place. `Host` has `undo`, `redo`, `replace`, `restart` and `replay`, each the
graph's edit with the host's factory, and `with_factory` for the others, such as
`add_described` and a hot reload. After each, and before each step, the host drops every link
whose node is gone. A node removed through `graph_mut` loses its link at the next step.

**Opening.** `Host::open_workspace(folder)` reads `workspace.json`, points the stores at the
workspace's `plugins/` folder, and runs `Graph::load` with the host's factory in place of the
graph. The plugins have to be loaded first, since the app asks the user about their permissions
(ADR 0020). It returns the layout and what the load reports: unbuilt nodes, refused
connections, and whether the history was dropped. The host keeps the unbuilt nodes and their
connections and puts them back into each save, so a workspace opened without a plugin keeps
that plugin's nodes. If the file doesn't read or its ids don't load, the host keeps its graph
and stores.

**Saving.** `Host::save_workspace(folder, layout)` writes `Graph::save`, with the unbuilt nodes,
and the layout as `workspace.json`, and copies each store into the workspace's `plugins/`. It
writes every file beside the one it replaces and flushes it to disk, as `FileStorage` writes a
store, and only once all are written renames each over its old file, `workspace.json` last.
Then it deletes the stores in `plugins/` of plugins that have none in the session, and keeps
the stores there from then on. A save that fails while writing, such as on a full disk, leaves
the folder as it was, and a crash during the renames leaves at worst some new stores beside the
old `workspace.json`, never a store deleted that the old one needs. Only folders named after a
plugin id count as stores, and links are skipped, so a workspace from elsewhere can't make a
save read or delete files outside it. Saving to the folder the stores are already in writes
each again in place, which is simpler than telling that folder apart from another by paths that
may not exist yet.

**What a workspace holds.** The graph with its drawings and undo history (ADR 0045), the layout,
and the stores. Journals stay out: they have no stored format yet (ADR 0045), and nothing in a
reopened graph needs them, since its sources bring their data in again and the stores keep
what plugins keep. A reopened graph stepped at the same times as the saved one gives the same
outputs, bit for bit, which a test with the test plugins checks.

**The demo** opens `workspace.json` from its data folder on start if there is one and saves
there on Ctrl+S. It saves no layout: its walk dates each bar at the time it makes it, so a
range from an earlier run would show none of the new bars. A file dialog needs a new dependency, so choosing the folder is the app's.

## Consequences

- `NodeFactory::build` takes a `NodeId`, which breaks every type that implements the trait.
  Closures don't change.
- Layering: `achart-desktop` may depend on `achart-workspace`, as ADR 0053 planned.
- A plugin node from the host's factory is a wrapper around the `PluginNode`, which passes on
  each method of `Node`. A method added to `Node` with a default has to be passed on there too.
- Every save writes every store, so a save costs the size of the stores, which their quotas
  bound.
- The app still builds the UI: choosing a folder, asking before a save replaces a workspace,
  showing the nodes a missing plugin left unbuilt, and saving the layouts of several windows
  (#131).
- Storing journals in `journals/` (ADR 0010) needs a format with a version (#244).
