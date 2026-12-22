# 0097: An app keeps state of its own in the workspace, under undo

- Status: accepted
- Date: 2026-12-22
- Issue: #867

## Context

An app has state that belongs to a workspace and should undo with it, such as the symbols of a
watchlist. Nothing in the engine is made for that. A plugin's store isn't undone and belongs to
the plugin. An app edit in the history (ADR 0065) carries bytes the app applies, but the graph
keeps no current value for a save to write. achart-app#121 writes a graph layer under a raw key
of its own. That is saved and undone, but nothing keeps the key from clashing with one the
engine makes, and each app would have to work out versions and limits again.

## Options

1. **Document the raw layer.** No new code. Each app picks keys and repeats the checks.
2. **An API over the graph's layers.** The graph already saves, journals and undoes layers under
   any key without reading them ([ADR 0066](0066-windows-in-workspace-json.md)), so only the key
   and the checks are new.
3. **A member of its own in `workspace.json`.** It needs new graph edits, a history form and a
   format version, for what a layer does already.

## Decision

Option 2: `Host::app_state`, `set_app_state` and `remove_app_state`, by name.

**The key** is `achart.app`, `state` and the name, as netstrings like every layer's key
([ADR 0062](0062-layered-settings-presets-and-sharing.md)). No settings layer has a scope called
`state`, so the host never resolves, migrates or resets the value as a plugin's settings. The name
follows the rule for plugin ids. Several apps may open one workspace, so an app starts its names
with its own, such as `achart-app.watchlist`.

**The value** is bytes the engine doesn't read, up to 64 KiB, the limit of every layer. Each undo
step that changes it holds a copy, so an app with more state splits it over several names. A
settings map is readable in `workspace.json`. The value belongs to the whole workspace.

**The version** is the app's. The host refuses to replace or remove a value at a version above the
one the app passes, so an older app keeps a newer app's value whole, through saves too. Undo and redo
aren't checked: in an older app they can still step back past a newer app's edit, and a new edit then
drops the way forward, as with any other step. An app
reads every version it ever wrote: an undo after an upgrade can bring an older value back, and the
engine can't convert it.

**Undo and saving** are the graph's. A change is one step or part of the open group, so an app
puts the edits that go with it, such as the nodes of a watchlist's sources, in one group. After
an undo, a redo or an open the app reads the value again.

**Share files and setups leave app state out.** An import shows what each line changes before it
applies it (ADR 0062), and the engine can't say what an app's bytes mean. They may also hold what
the user didn't mean to share. An app that shares its state writes a file of its own.

**Plugins** can't read or change it. An app passes a panel what it needs in the panel's settings.

**A layer an app wrote under a raw key** can move right after the app opens the workspace. Between
`Graph::begin_repair` and `end_repair`
([ADR 0045](0045-undo-history-across-reload-and-replay.md)), it removes the raw layer and passes
its version and values to `set_app_state`. The repair drops saved undo steps that name the raw key
and all steps before them, and redo steps from the first that names it. The engine doesn't do this
itself, because only the app knows its old key, and no released app has one.

## Consequences

- An app needs no engine change to add state. An app without the host, such as a headless tool,
  finds it in the graph's layers under the key above.
- The key, the name's rule and the limit are part of the saved format now.
- State of one window or chart has no API yet. An app can put the window's or chart's id in the
  value, and has to drop it when that closes.
