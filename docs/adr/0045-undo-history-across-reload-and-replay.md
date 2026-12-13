# 0045: The undo history survives a reload and a replay

- Status: accepted, amended by [ADR 0062](0062-layered-settings-presets-and-sharing.md) (the saved history holds chart and settings layer edits and each description's settings version) and [ADR 0065](0065-series-plugins.md) (series edits and app edits)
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
  group's edits and keeping nothing of them to redo (#321). The journal records it as an
  `AbandonGroup` mark with the edits it made, in place of `EndGroup`, and a replay takes the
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
