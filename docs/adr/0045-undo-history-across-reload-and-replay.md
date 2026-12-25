# 0045: The undo history survives a reload and a replay

- Status: accepted, amended by [ADR 0098](0098-nodes-own-nodes.md) (a host can reopen the latest step), [ADR 0062](0062-layered-settings-presets-and-sharing.md) (the saved history holds chart and settings layer edits and each description's settings version), [ADR 0065](0065-series-plugins.md) (series edits and app edits) and [ADR 0075](0075-command-palette.md) (abandoning a group returns its app edits, #498), [ADR 0066](0066-windows-in-workspace-json.md) (a load cuts the steps that don't fit instead of dropping the history, #421), [ADR 0108](0108-view-wires.md) (view wires are in the journal and in no step), and below for repairs after a load (#465)
- Date: 2026-12-09
- Issue: #155
- Amends: [ADR 0035](0035-workspace-json.md)

## Context

Undo and redo (#119) live in memory, in `graph/history.rs`. Each edit is recorded with its
inverse, and an undo makes the inverse edits like any other, so the journal recorded an undo as
plain edits. It didn't say which edits an undo or a redo made, or which were grouped, so a
replay (DESIGN §7) cleared the history and kept its own edits out of it. A workspace load
(ADR 0035) left the history empty too. After reopening a workspace or replaying a journal, the
user couldn't undo anything from before.

The issue asks where the history belongs, how the undo limit (`Graph::set_undo_limit`) applies
to a rebuilt history, and whether the journal format changes. A replay must stay deterministic:
the graph it builds can't depend on what the history holds.

Journals aren't stored anywhere yet: the journal is the `Journal` value, and its format is the
`HostEdit` enum. A workspace is stored, in `workspace.json`, whose format has a version.

## Options

1. **In the journal only.** The journal marks groups, undos and redos, and a replay rebuilds the
   history from the marks. A workspace isn't a journal, so a reopened workspace still has no
   history unless it keeps the whole journal, which holds every result its sources returned.
2. **In the workspace only.** `workspace.json` stores the history as lists of inverse edits.
   Replays still lose it, and a journal of a session that started from a workspace can't undo
   the same steps when replayed.
3. **Both.** The journal marks groups, undos, redos and every time the history is set, which a
   load does with the saved history, so a replay rebuilds the same history. `workspace.json`
   stores the history as lists of edits, so a reload puts it back.

## Decision

Option 3.

**The journal.** `HostEdit` gets five variants. `BeginGroup` and `EndGroup` record
`begin_group` and `end_group`. `Undo { edits }` and `Redo { edits }` wrap the edits an undo or a
redo made, which are still the ordinary edits it made, so a replay makes the same edits whatever
its history holds. `SetHistory { history }` records a load putting a saved history in place, or
the history being cleared when an undo finds it doesn't match the graph. An undo that finds
nothing to undo, or whose factory fails, changes neither the graph nor the history, an open
group included, so it needs no mark; a redo never closes an open group, since while there is a
step to redo the group has no edits.

**The replay.** A replay records its edits into the history as the live graph did and follows the
marks: it opens and closes groups, and for an `Undo` it takes the top step off, makes the wrapped
edits, and puts what takes them back on the redo stack. It checks the step it takes off against the
edits the journal recorded. A different step means this history isn't the recorded graph's, and the
replay clears it before making the edits, so a history that doesn't match the graph is dropped.
Finding no step is not a mismatch: the replay started later, as when the journal was handed over in
parts, or keeps fewer steps. Its edits are made, and they can be redone. An `Undo` or a `Redo` that
wraps a mark is refused as a diverged edit, and so is one that wraps an edit an undo never makes,
such as an add.

**The undo limit** isn't journaled; it stays a setting of the graph, as before. A replay trims the
history to its own graph's limit as it pushes steps, so a replay with the same limit ends with the
recorded graph's history, and one with a lower limit ends with the history a live graph with that
limit would have. A loaded history is trimmed to the graph's limit too, and setting a lower limit
after the load trims it further.

**The workspace.** `SavedGraph` gets `history: SavedHistory`, the steps to undo and to redo as
lists of `SavedEdit`: remove, restore, replace, restart, connect (with the kind of edge, ADR 0042),
disconnect, and the add, set and remove of a drawing (ADR 0038), the kinds of edit an undo makes. An open group's edits so far are saved as the latest step. The live history
also keeps the ports each node it puts back declared, so an undo can check them before it makes
any edit; a saved history doesn't, because writing schemas into `workspace.json` would add a
format for them that nothing else needs. An undo of a loaded step relies on the factory building
the same node from a description, which a replay already relies on, and it still builds every
node before any edit, so a factory that fails changes nothing. `workspace.json` goes to format
version 3, which adds a `history` member to version 2's feedback edges. Versions 1 and 2 still
open, with an empty history.

**Drawing ids.** A workspace doesn't save drawing ids: a load numbers the drawings from 0 in
drawing order (ADR 0038). The saved history names drawings by those numbers. A drawing only the
history names, one removed before the save or added and then undone, has no number among them,
so `Graph::save` numbers those after the graph's drawings, in the order of their ids. Setting a
history also moves the graph's next drawing id past every id the history names, so a drawing
added after a load never takes one. The cost is the drawing order: a drawing an undo puts back
after a reload is drawn above the drawings saved with the graph, where in the live graph it
returns to its old place. Saving drawing ids instead would keep the order, but it would change
the format of `drawings` and the numbering ADR 0038 chose, for a difference the user sees only
where drawings overlap.

**The check on load.** `Graph::load` puts the history back only if the graph loaded whole, with
no unbuilt node and no connection refused, and the history fits it: going back through the
steps to undo, and forward through the steps to redo, each edit finds the nodes and drawings it
names there, or absent for a restore or an add of a drawing, and no node id is above
`MAX_LOADED_ID`. Otherwise the graph starts with an
empty history and `Loaded::history_dropped` says so. The check covers which nodes are there, not
the wiring; a hand-edited history that passes it and still fails when undone clears the history
then, as `UndoError::Diverged` already does. The ids the history puts nodes back in that are
above the highest saved node are reserved, as the ids of removed nodes are.

## Consequences

- `HostEdit` and `SavedGraph` change, which breaks code that matches every variant or builds a
  `SavedGraph` without `..`. Journals have no stored format yet, so no old journal needs reading;
  when they get one, it carries a version as `workspace.json` does.
- A journal without marks, such as one built by hand, replays with each edit as a step of its
  own, as if the host had made it live.
- A replay no longer clears the history first: it continues the history of the graph it
  replays into, as the edits continue its graph.
- Every `begin_group` and `end_group` is journaled, including groups with no edits.
- `Graph::abandon_group` ends a group a host gives up on partway, taking back only that
  group's edits and keeping nothing of them to redo (#321). It puts back the steps to redo
  that an edit in the group cleared, as they were when the group started (#636). The journal
  records the abandon as an `AbandonGroup` mark with the edits it made, in place of
  `EndGroup`, and a replay takes the
  same group back the same way, so the replayed history matches the live one. A group starts
  with nothing to fold its first replace into, so an abandon never leaves one of its edits
  made.
- A load journals its whole saved history once, in `SetHistory`, so a replay of a session that
  started from a workspace undoes the same steps. That makes the first step's journal entry
  larger, by at most the limit's worth of steps.
- Drawing edits (#203) and feedback connections (#206) go through the same marks: an `Undo` or a
  `Redo` may wrap them, and nothing else about them changes.
- The first undo of a loaded step can't detect a factory that builds a node with other ports
  than before the save. The redo it leaves has the ports again, from the live graph.

## Amendment: repairs after a load (#465)

An app often fixes what it loaded before the user does anything. AChart gives each chart saved
before charts drew series its candles, and shows the graph's charts no window has (achart-app
#19, #44). Made as ordinary edits, the fix is the first step an undo takes back, so the user's
first undo after opening makes the candles vanish. The issue offers two shapes:

1. **A repair step passed to `Host::open_workspace`**, made as part of the load, as the
   conversion of an older file is.
2. **A repair on `Graph`**: edits made in it change the graph and its revision but leave no
   step and keep the steps to redo, allowed only before the first edit after the load.

**Decision: option 2.** `Graph::begin_repair` and `Graph::end_repair` bracket the repair. Option 1
would run the app's code inside the open, before it has the windows the open returns, and
AChart's repair reads them: it places candles on the charts the windows' layouts show, and on
their first pane. The app would have to rebuild its windows inside a callback, and every host
built on `achart-core` without `achart-desktop` would need its own hook. Option 2 is one pair of
calls on the graph, which every host has, and it works after any load, or on a new graph.

**What a repair does.** Its edits are ordinary host edits: the graph checks them, they change
the revision, the journal records them, and groups and `abandon_group` work in a repair as
outside one. While it is open, `undo` and `redo` walk nothing, and `can_undo` and `can_redo` are
`false`. `end_repair` ends any group still open in it and puts back the history as it was when
the repair began, journaled as a `SetHistory` mark. A repair that made no edit journals no mark.
A save in a repair saves the history `end_repair` would leave.

A repair that changes the app's own state too, as AChart's adoption of unshown charts changes
layouts, ends with `end_repair_with`, which takes a test for the saved steps the app's state no
longer fits, such as those whose app edits name the layouts it changed. Those count as clashing
too. The history it leaves is journaled, so a replay never runs the test.

**When a repair may start.** Only at load time: before the first edit, undo, redo, group or step
made outside a repair since the graph was made or loaded. `begin_repair` refuses one after that
with `RepairError::Edited`, so an app that adds a source the workspace lacks right after the
open makes that add inside the repair, or starts the repair first. After an edit the history holds the user's own steps, recorded against the
graph before the repair, and the repair would land under them. Several repairs can follow each
other, since a repair's own edits don't count.

**The history's floor.** The saved steps were recorded against the graph without the repair, and
after it each one is undone or redone on top of it. Most still apply: a step that changes the
symbol of a chart the repair didn't touch doesn't care that the repair added a series. Some
don't. Undoing the add of a chart removes it, which fails once the repair has placed a series on
it, and taking back a symbol change the repair made again would quietly undo the repair. So
`end_repair` keeps the steps to undo from the latest down to the first that clashes with the
repair, and the steps to redo from the next up to the first that clashes, and drops the clashing
step and every step beyond it. The repair becomes the floor of the history: the user can undo
back to it and no further. `Repaired` says how many steps each side lost, counting those the
undo limit trims when the history is set.

A step clashes when one of its edits names something the repair named, or removes something the
repair's edits need: a chart's window, a node's or a series' owner, the chart a series is placed
on, or a layer's scope. What the repair named covers what its edits name, such as a chart it
added, changed or removed or a node it connected, and what the edits that take them back name.
A remove takes back the connections it dropped, and a replace whose ports changed the
connections downstream it dropped, so a saved disconnect of such a wire clashes too, where
undoing it would fail. A repair that removed or moved a series also clashes with every saved add
or move of a series, since those put it at a position in the order the repair changed. A repair
that made a connection clashes with every saved connection, since one between nodes the repair
didn't touch could still close a cycle through the repair's. The edits of a group abandoned in
a repair stop counting once the abandon takes them back. A repair that only adds new
things, as AChart's does, keeps every step that doesn't remove what it builds on. In AChart that
is every saved step but the adds of the windows and charts the candles go on, which are the
oldest steps of a workspace.

A repair's adds of series don't count as reordering. They go after the others, so a saved add
or move still finds every position it names. A saved move's position now counts the repair's
series too, so after an undo or a redo of one the order can differ from the one the user saw
before the save, but nothing fails. Counting the adds would drop every saved series edit after
AChart's repair.

The check works on names, like the check on load, with the connections a repair's edits dropped
among them. An undo it misses that still fails clears the history, as `UndoError::Diverged`
already does.

**The journal and replay.** A replay makes the repair's edits as ordinary edits, recording them
in its history like a live graph outside a repair, then meets the `SetHistory` mark and sets the
history the live graph had. So a replay of a session, the load, the repair and the user's edits,
builds the same graph and the same history, and the journal format doesn't change. A replay has
no repair of its own, and needs none.

**Ids.** The load sets the saved history first, which reserves every chart, series and drawing id
it names and every node id it puts a node back in, so a repair hands out ids above them, and a
replay, which sets the same history at the same point, hands out the same ones. Dropping steps
at the floor doesn't give their ids back. A reopened workspace's history names only the kept
steps. A later session may hand out ids the dropped steps named, since nothing names them any
more.

**Saving after a repair.** The save holds the repaired graph and the floored history, which
applies on top of it: the next open loads it, its fit check passes, and the user undoes the same
steps as before the save, down to the same floor.

The rejected option for the floor was keeping the whole saved history. An undo of a step under
the repair would then fail partway, or take back part of the repair, and the first failure
would clear every step.
