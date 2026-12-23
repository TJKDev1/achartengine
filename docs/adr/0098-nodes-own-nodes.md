# 0098: Nodes that own nodes, and reopening an undo step

- Status: accepted
- Date: 2026-12-22
- Issue: #865
- Amends: [ADR 0045](0045-undo-history-across-reload-and-replay.md),
  [ADR 0062](0062-layered-settings-presets-and-sharing.md),
  [ADR 0064](0064-shell-role.md), [ADR 0066](0066-windows-in-workspace-json.md)

## Context

A watchlist needs a source node for each symbol that runs as long as the panel does. A chart or a
window can own a node ([ADR 0062](0062-layered-settings-presets-and-sharing.md)), but a node that a
window owns is one of its panels, and closing a panel leaves its sources running. The shell also
opens and closes panels without telling the app, so achart-app#121 finds out afterwards, takes the
step back and makes it again with the sources.

## Options

For the lifetime of the sources:

1. **A node owns nodes.** Removing the owner removes them, in the same undo step.
2. **The app removes them** when it hears that the panel closed. Each app writes this again, and an
   undo, a closed window or a removed chart needs the same care.
3. **The panel's plugin owns its sources** inside its own instance. They would then not be nodes, and
   a chart couldn't share one.

For the app's own edits, such as state of [ADR 0097](0097-app-state-in-the-workspace.md) that lists
what a panel shows:

1. **The app reopens the latest step** once it hears of the panel.
2. **The app is asked during the shell's call.** The call runs inside `Windows::input`, which the app
   itself called with its windows and host borrowed, so there is no app to ask.
3. **State scoped to a panel** that goes when the panel does. A watchlist outlives its panel, so its
   app would need the first option as well.

## Decision

Option 1 for both.

**`Owner::Node`.** `Graph::remove` removes the nodes that the node owns before the node itself, in one
group, so one undo puts back the owner, its sources and their wires. Closing a window or a chart does
the same for each node it removes. An owned node can also be removed by itself. Undo and redo replay
the recorded edits, which always add an owner before the nodes it owns.

**One level.** A node that a node owns owns none itself, so there are no cycles and no chains to
follow. The graph refuses an edit that would nest (`OwnerError::Nested`) and a load refuses a file
that does. A node can't own a series.

**A source that something else reads stays.** Closing one watchlist mustn't stop the prices in
another, or on a chart. The source goes to the first node that still reads it, or to the node that
owns that reader, and is removed when that one goes. If only series read it, it passes to the first
chart that draws it (#958), or stays with no owner if none does. A source that feeds another of the
panel's nodes stays if that one does.

**Settings.** The rules for all of the workspace reach a node that a node owns, and those of the
window or chart its owner is in don't. A panel that moves to another window therefore doesn't start
its sources again.

**A missing plugin.** While a panel's plugin is missing, its sources keep running and it stays their
owner, and the panel comes back under its id ([ADR 0074](0074-developer-control-channel.md)). If its
window closes in the meantime, the sources stay with no owner. If a source's plugin is missing instead
and its panel closes, the next save leaves the source out, and installing the plugin doesn't bring it
back. An undo of the close before the app quits puts it in the save again.

The host keeps the wires of an unbuilt node, so the graph doesn't see what it reads. Closing a panel
therefore removes a source that only an unbuilt panel reads as well. An undo puts it back.

**The file.** An owner may be `{"node": id}`, and the format version is 10. An engine that reads only
version 9 or older says the file is newer and leaves it alone. Without a new version it would call the
file damaged, and achart-app sets a damaged workspace aside.

**Reopening a step.** `Graph::reopen_step(node)` opens the latest undo step again as a group, if that
step added or removed `node` and there is nothing to redo. Edits up to `end_group` join it, and
abandoning the group takes back only those. The step keeps its label. The journal records it, so a
replay ends with the same history.

**Shell effects.** `ShellEffect::PanelOpened` and `PanelClosed` name the window, the node and the
plugin. The host reports panels that the shell opens or closes, those in a window it closes, and a
failed panel that the user closes from its notice. It doesn't report what the app does itself, nor an
undo or a redo, which the app runs. `ABI_VERSION` stays as it is: plugins don't see owners or effects.

## Consequences

- `Graph::remove` reaches the code for owners and layers through a function pointer, which the first
  owner or layer sets. The lite web build ([ADR 0068](0068-lite-web-build.md)) sets neither, so it
  leaves that code out.
- To open a watchlist from the shell, an app takes `PanelOpened`, calls `reopen_step`, adds the sources
  with the panel as their owner, sets its state and ends the group. Closing needs an edit only if the
  app's state changes with it.
- `Owner`, `OwnerError`, `LoadError`, `HostEdit` and `ShellEffect` gain variants, so a `match` on them
  needs new arms.
- `Graph::owned_by(Owner::Window(..))` still gives a window's panels alone.
- A source two panels share belongs to one of them at a time. An app that wants another lifetime sets
  the owner itself.
