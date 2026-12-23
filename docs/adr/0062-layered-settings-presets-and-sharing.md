# 0062: Plugin settings resolve from a stack of layers, and presets and setups are shared as data

- Status: accepted, amended by [ADR 0098](0098-nodes-own-nodes.md) (a node may own nodes), #958 (a node passes to a chart that still draws it), #331 (a series carries its settings version), #296 and #381 (a settings layer's scope and settings version are typed fields the graph keeps), #600 (an import applies only the preview lines the user keeps), #615 (an undo of an edit of your defaults restores the preferences file), #616 (a form for a plugin with no node, in a chart's context), #617 (resetting a chart is one undo step across the workspace and the preferences file) and #329 (the layout of the preferences file's version 2, and the copy of your defaults on every add)
- Date: 2026-12-12
- Issue: #267
- Amends: [ADR 0034](0034-node-usage-and-hot-reload.md), [ADR 0035](0035-workspace-json.md),
  [ADR 0040](0040-settings-schemas.md), [ADR 0045](0045-undo-history-across-reload-and-replay.md),
  [ADR 0051](0051-chart-layouts-and-link-groups.md), [ADR 0056](0056-keymap-and-preferences.md),
  [ADR 0058](0058-several-windows-on-one-host.md)

## Context

A node's settings are one flat set of values, fixed when the node is built; changing them
replaces the node ([ADR 0008](0008-settings-replace-the-node.md)). The plugin's schema gives
each setting a type, limits, a label and a default, and the host checks a node's settings
against it before it builds the node ([ADR 0040](0040-settings-schemas.md)). The desktop host
keeps the settings each new node of a plugin starts with in the preferences file, and a change
there leaves running nodes alone ([ADR 0056](0056-keymap-and-preferences.md)). A form can show
a value, and reset the whole node to the plugin's defaults.

Themes got much more in [ADR 0060](0060-theme-layers-and-knobs.md): a stack of layers from the
engine's base up to one pane's overrides, where the topmost layer that sets a token wins and the
theme records which layer that was. The app wants every plugin to be as customizable as its
themes (the app's VISION §4, and its design system's definition of done for first-party
plugins): change the RSI period on one chart, on every chart, or only while a chart shows BTC;
see "set on this chart, default is 14"; reset one setting; keep a named preset; and send any of
it to someone else as a file. Every app on the engine would need the same, so it goes here
([ADR 0023](0023-open-app-and-desktop-host.md)).

A theme changes how outputs look, and no node runs again when it changes; settings change what
nodes compute. A node's description is its kind and its settings as bytes. It is what the journal
records, what an undo puts back and what a workspace saves (DESIGN §6.2, §7,
[ADR 0017](0017-every-node-has-a-description.md)). A replay builds each node from those bytes
alone, and a reopened workspace has to give the outputs it gave before it was saved
([ADR 0055](0055-desktop-workspaces-and-node-links.md)), so a node can't read a stack of layers
while it runs.

Which layers apply to a node depends on where it is: its chart, the chart's symbol and
timeframe, and the chart's window. Today all of that is app state the journal doesn't record
([ADR 0051](0051-chart-layouts-and-link-groups.md)), and nothing records which chart a node
belongs to.

A plugin that changes its settings has nothing to say so with. A saved setting that no longer
fits its schema falls back to the default without a word (ADR 0056), and one whose meaning
changed while its type stayed the same carries over with the wrong meaning.

## Options

What a node's description holds:

1. **The stack**, and the plugin resolves it. Every SDK would carry the resolver, and the bytes
   would depend on files outside the graph, so a replay would need them too.
2. **The resolved settings**, and the layers are app state outside the graph, like the
   viewport. An edit to a layer replaces the nodes it changes, but undo takes back the replaces
   and leaves the layer, so the next edit puts the undone values back.
3. **The resolved settings, with the layers and the chart state they depend on kept in the
   graph**, the way it keeps drawings ([ADR 0038](0038-drawings-and-tools.md)). A layer edit and
   the replaces it causes are one undo step, the journal records both, and a workspace saves
   both.

Where the layers that live outside a workspace, the user's defaults and preset files, take
effect:

1. **Directly**, as the user's theme changes do. Reopening a workspace after changing a
   default, or opening one someone sent, would build its nodes with other settings than it was
   saved with, and an undo in the workspace can't take back an edit to a file outside it.
2. **Through a copy in the workspace.** The workspace keeps the values it took from each such
   layer, reopens as it was saved, and travels with them. When the source changes, the open
   workspace's copy changes with it as an edit, and a workspace opened later reports the
   difference and updates when the user says so.

How a plugin moves settings to a new version:

1. **No versions**, as now: what no longer fits resets without telling anyone, and a setting
   whose meaning changed keeps a value that is now wrong.
2. **A migration request the plugin answers in code.** Anything is possible, but migrating a
   shared file would run the plugin, the host couldn't preview an import without running it,
   and the plugin would need a new ABI message.
3. **Declared steps in the schema**: renames, a few transforms of values, and the settings reset
   on purpose. The host applies them without running the plugin, and can tell the user exactly
   what each step reset.

How a setting varies by symbol or timeframe:

1. **One more scope at the top** of the stack. "RSI 9 on BTC" would then beat a value the user
   set on one chart, wherever that chart's RSI came from.
2. **A variant of each scope.** Each scope can hold values for one symbol, one timeframe or both,
   which sit just above its values for every symbol, so "on this chart, for BTC" and "in this
   workspace, for BTC" both exist and the narrower scope still wins.

The share format:

1. **JSON**, as `workspace.json` is. The parser exists, but JSON has no comments and is tiring
   to edit by hand.
2. **An archive** such as a zip. One file to send, but nobody can read it without unpacking it,
   and the engine would need a decompressor.
3. **The TOML dialect of theme files and the preferences file**, one file per item, or a folder
   of such files for a whole setup. A theme file is already one.

## Decision

The description holds the resolved settings, and the graph keeps the layers and the chart state
beside it. Layers from outside a workspace take effect through a copy in the workspace. Plugins
declare migration steps in their schemas. Each scope has variants for a symbol and a timeframe.
Shared items are files in the TOML dialect of theme files.

### The stack

A plugin's settings resolve from a **base** and an ordered list of **layers**, as a theme does.
The base is the defaults in the plugin's schema. A layer has a name the host gives it, such as
"Your defaults" or "This chart, BTC", and the values it sets, a `Settings` that may hold any of
the schema's fields or none. For each field, the topmost layer that holds a value that fits the
field wins, and the base gives every field a value at the bottom. The engine doesn't know what a
layer stands for; the host decides the order.

A value that doesn't fit its field, such as a period past the range or a choice the schema no
longer offers, is skipped, and the field takes its next value down, as 0060's resolver drops a
value of the wrong type. A name the schema doesn't have is skipped too. Both appear in the
result's warnings with the layer and the field, and stay in the layer.

Resolving gives a `Resolved`: settings with every field of the schema, the layer each value
came from, and the warnings. `Resolved::source(field)` names the layer that set the field, or
the base, and `Resolved::setters(field)` lists every layer that holds a value for it, topmost
first, so an inspector can show "set on this chart, 21 in the workspace, default 14". Resetting a
setting in a layer removes it from that layer, and the field takes whatever the layers below it
give.

`achart-host` holds the resolver, beside `check_settings` and `SettingsForm`. `SettingsForm` is
built for one **target** layer, the one the user edits: each entry has the resolved value, the
layer that set it, and whether the target holds a value of its own, which an app shows as a dot
with a reset. A change sets the value in the target. If a layer above the target sets the field,
the entry says which, so "every chart" can show that this chart overrides it.

A plugin without a settings schema has no stack: its nodes keep the settings they were added
with, as now.

### The bytes a node is built from

A node's description holds the resolved settings: every field of the schema, each from the
layer that won, encoded with `Settings::encode`, which writes the fields sorted by the bytes of
their names. The same stack always gives the same bytes, and those bytes always pass
`check_settings`. The factory builds the node from them, and the plugin's Init gets them, as
now, so neither knows layers exist.

The graph keeps the layers too, as **settings layers**: each under a key the host chooses, with
a scope, the settings version the values were written for (below), and the values as bytes the
graph doesn't read, as it keeps a drawing's state. The key names the plugin, the scope and any
symbol or timeframe, and the graph compares keys as bytes. The scope is a typed field the graph
does read, the workspace or a chart, a window or a node by its graph id, so removing one takes
its layers; the settings version is a typed `u32`. Setting and removing a layer are host edits
with inverses, which the journal records and the undo history takes back, and `Graph::save`
saves them. (Amended by #296 and #381: this first had the graph read nothing but the key, and
the settings version inside the bytes.)

When a layer changes, the host resolves the stack again for every node the layer reaches, and
replaces each node whose bytes changed (ADR 0008), in one undo group with the layer edit. It builds
every replacement before it makes any edit, and refuses the layer edit if one fails to build, as an
undo does ([ADR 0045](0045-undo-history-across-reload-and-replay.md)). A node whose bytes stayed
the same isn't touched and keeps its state. A series ([ADR 0065](0065-series-plugins.md), #270) has
an owner under the rules below and resolves its settings from the same stack by that owner alone,
and a layer change sets the series it changes in the same group.

A series carries the version of the schema that resolved its settings (#331). The host records
it when adding a series or replacing its settings. A switch of chart type uses the new kind's
schema. A move or a change of inputs that keeps the settings keeps their version too. When the
schema is unknown, the version is `None`. This includes series read from workspaces saved before
[version 8](0066-windows-in-workspace-json.md): the installed schema cannot tell us which
version produced the saved bytes.

On open the host resolves a series with a known version like a node. An explicit own layer
takes precedence over the cache. Without one, the cached settings supply the own layer at the
saved version. The host writes the new version with the resolved bytes. An unknown version
leaves the cache intact. A series in undo or redo with a known version that differs from the
installed schema invalidates the history like a node description.

The journal records the layer edits and the descriptions of the adds and replaces, with the
resolved bytes. A replay builds each node from the recorded bytes and never resolves, so it
doesn't depend on the preferences, the preset files or the resolver's code. The layer edits are
in the journal for ADR 0045's undo marks, and change no output.

### Charts and owners in the graph

Whether a layer reaches a node depends on the node's chart, that chart's symbol and timeframe,
and its window, so the graph records these as well. This record follows the rule for which UI
state is undoable in [ADR 0065](0065-series-plugins.md#what-the-history-holds) (#270): typed graph
host edits hold what the graph must check, cascade on removal or resolve settings from (nodes,
wires, drawings, series, charts, which windows exist, owners and settings layers); app edits
(#317), in the same group, hold the user's edits to an arrangement the engine doesn't read (the
pane layout, the chart layout's split tree and its divider shares, and link-group membership); and
view state alone stays outside the history.

- **Windows.** The graph keeps each window's id, which the host gives. Adding and removing a
  window are host edits with inverses; its size and position stay app state. Closing a window is
  one group that removes its charts, the nodes and panels they and it own, and their layers, so
  an undo brings all of it back. A window that still holds panels stays open when its last chart
  moves out; one left with nothing closes, and that close is part of the move's group, which
  amends ADR 0058's rule that a window closes with its last chart.

- **Charts.** The graph keeps each chart's id, its symbol, its timeframe and the window it is in.
  Adding and removing a chart, setting its symbol or timeframe and moving it to another window
  are host edits with inverses, journaled, undone and saved, like drawings. A symbol and a
  timeframe are strings the engine doesn't read, such as `BTCUSDT` and `1h`; a window is an id
  the host gives. Chart ids are unique across windows and never reused: the graph hands them out
  counting up, and reserves every id its history names, as ADR 0045 does for drawings.
  `ChartId` moves from `achart-view` to `achart-core`, and the view re-exports it.
  `ChartLayout`'s split tree and divider shares, each chart's panes and its link group are app
  edits (#317) in the group of the edit they go with, and each chart's viewport is view state
  outside the history.
- **Owners.** The graph records an owner for each node: a chart, a window, or none. The host
  sets it when it adds a node for a chart or a panel for a window, and the graph saves and
  journals it with the add. Moving a panel to another window sets its owner by a host edit with
  an inverse. A strategy, a sink or an alert added on its own has none. The owner is the one
  record of which window a panel is in (#326). A series has an owner by the same rules.

A node with no owner resolves from the plugin's defaults, your defaults, the workspace, a preset
and its own values, with no variants. A node owned by a window, such as a panel, adds the
window's layers. A node owned by a chart adds the chart's and its window's, with the variants for
the chart's symbol and timeframe. A node that feeds several charts resolves by its owner alone.

A switch of symbol or timeframe is a chart edit, so the host resolves every node and series the
chart owns again and puts the replaces and series edits in the switch's group, with any the
switch makes to the chart's sources. Layer keys name a chart by its id, which a move keeps, so moving a chart or a panel to
another window re-keys nothing. The window's layers that reach it change, and the host replaces
in the move's group every node whose bytes changed, so a move may restart nodes. Charts in a
link group that follow a symbol (ADR 0051) each get a symbol edit, and the edits a symbol
change on `symbol.1` makes in other windows join the group of the edit that caused it.

Since the layers, the windows, the charts, the owners, the series and the descriptions change
only through host edits,
and every edit that changes what a node resolves from replaces it in the same group, an undo or
a redo puts all of them back together. After every host edit, undo and redo, each node's
description holds exactly what its stack resolves to. A layer from a newer settings version
leaves this true, since the stack resolves without it (below). A description edited by hand in
`workspace.json` breaks it until the desktop host resolves the node again on open.

### The desktop host's stack

For a node of plugin P owned by chart C in window W, the desktop host stacks, from the bottom:

1. the base, P's defaults;
2. your defaults for P, as the workspace's copy;
3. the workspace's values for every node of P;
4. W's values for every node of P;
5. C's values for every node of P;
6. the preset the node follows, as the workspace's copy, if it follows one;
7. the node's own values.

Each layer from 2 to 5, and 7, may have **variants** for the chart's timeframe, for its symbol,
and for both, which sit just above it in that order. The host includes a variant only while C
shows that symbol or timeframe, and matches the strings exactly. A chart with no symbol or no
timeframe has no variant for it (#904). "RSI 9 on BTC" set on one
indicator is the node's symbol variant, and set for every chart it is the workspace's. A scope
wins over a variant of a broader scope: a value set on this chart beats the workspace's value for
BTC, since the user set it while looking at this chart. A node owned by a window skips layer 5 and
every variant, and a node with no owner skips layers 4 and 5 and every variant.

A node's form offers these targets: the node, its chart, its window, the workspace, your
defaults, and the preset it follows. Each target is for every symbol and timeframe, or for the
chart's current symbol, timeframe or both. A target the node has no owner for isn't offered. The
form has two views: **primary**, the primary fields only, for a quick panel, and **full**, every
field, with the advanced ones behind a switch. The shell's call that opens a settings form
(ADR 0064, #269) takes a target and a view. Editing your defaults or a preset writes its file
and updates the workspace's copy.

The app's full settings page edits a plugin's layer, such as your defaults, often with no node of
the plugin in view, and still has to say when a narrower layer wins on the chart the user is
looking at. Its form is for the stack that a new node of the plugin would resolve from, owned by
that chart, a window or nothing: the same layers and variants, without a node's own.

Your defaults in that stack come from the workspace's copy if the graph holds any of its layers
there, even only a variant, and otherwise from the preferences file, as a catalog reads them
([ADR 0067](0067-sources-list-what-they-can-load.md)). The form includes the stack. Each entry
names the layer that wins it, which the app can open a form on ("Edit there"), and the form lists
for each field every layer above the target that sets it, from the one that wins down, with its
value.

Your defaults live in the preferences file, which goes to format version 2: each plugin's
section holds only the values the user set, with their variants and the settings version. A
version 1 file reads each plugin's settings as your defaults, keeping the values that differ
from the plugin's defaults. Before its first version 2 write, the host keeps the version 1 file
beside it as `preferences.v1.toml`: an older app refuses a version 2 file, starts from empty
preferences and replaces the file on its next save (ADR 0056), and the copy is what the user can
go back to.

(Amended by #329.) Version 2 nests a plugin's variants as a share file of your defaults does,
`[plugin."<id>".timeframe."<timeframe>"]`, `[plugin."<id>".symbol."<symbol>"]` and
`[plugin."<id>".symbol."<symbol>".timeframe."<timeframe>"]`, and lists each plugin's settings
version in one `[settings-versions]` section, `"<id>" = <version>`, since a version line in the
plugin's own section could clash with a setting named `version`. A plugin the section doesn't
list reads as a version 1 section does. The reader has no schemas, so it can't drop the values
equal to the defaults itself: a version 1 section that no edit touched is written back without
a settings version and keeps that meaning, and the first edit of it drops them and records the
version. Opening a version 1 file writes nothing. The first save of any change, to the app's
settings or keys as well as to your defaults, writes version 2 and keeps the copy, unless one is
there already. A file of a newer version is refused whole and never overwritten, as ADR 0056
refuses one now.

An edit of a plugin's section migrates the whole section, variants too, to the loaded plugin's
settings version first. A section written for a newer settings version is kept as it is and
refused for edits, as a layer from a newer version is in the form, and an undo through the
preferences leaves it alone. Keeping a copy of a file whose migration dropped values is #331's.

A workspace copies your defaults for a plugin or series kind on the first add.
It also copies each preset its nodes follow. A copy is a settings layer, so it is saved,
journaled and undone like any other. A change to your defaults or a preset in the app's settings
screen updates the open workspace's copy as one edit with the replacements it causes. When a
workspace opens and a copy differs from the file it came from, the host keeps the copy and lists
the difference. The app can offer to update it.

(Amended by #329.) The desktop host takes the copy on every path that adds a node: opening a
catalog entry, adding to a chart, `Host::add_resolved` and `Host::add_node`. The app passes
`YourDefaults` for the node. The new node resolves over the copy, and both are one undo step.
A workspace that holds a node or series of the plugin or a layer of the copy, even only a
variant's, takes no other. An empty copy needs no layer: the node or series records first use.

For series (#807), `Host::add_resolved_series` and `Windows::add_to_chart` read the series
kind's defaults from the host's preferences. These methods had no argument for series defaults,
so existing callers get the copy without changing how they add lines. Apps can supply values
through `Host::add_resolved_series_with_defaults` or `Windows::add_to_chart_with_series_defaults`.
On a chart add, `AddToChart::your_defaults` supplies the indicator's settings separately.
All output lines share one copy and each line's output column wins over the stack. The copies
and the add form one undo step.

`Host::outdated_defaults_copies` lists the plugins and series kinds whose workspace copy differs
from the preferences file at the loaded settings version. It compares all values and variants,
including those only one side holds. It skips kinds with no node, series or copy, and sections
saved for a newer settings version. `Host::update_defaults_copy` replaces the copy with the
file's values, dropping variants the file doesn't hold, in one undo group with the node
replacements and series updates it causes.

(Amended by #633 and #807.) The desktop host owns the preferences file. The app opens it at
startup and hands it over with `Host::set_preferences`, then reads and changes it through
`Host::preferences` and `preferences_mut`. When the app passes `YourDefaults`, it can read the
values from `Host::preferences`. Shell panel opens, palette adds and providers, and series adds
without explicit defaults read the host's file directly. A panel a shell opens takes a workspace
copy of those defaults, as other adds do.

The host's edits of your defaults (`Host::set_your_defaults`, `undo_with_preferences`,
`redo_with_preferences`, `reset_chart`) and `Host::outdated_defaults_copies` use that file.
Edits fail with `PreferencesError::NotHeld` before the app hands it over. A shared
`Rc<RefCell<Preferences>>` would also leave one file, but the borrow checker couldn't check its
borrows, and the host already holds the graph every edit of your defaults goes with.

An edit of your defaults changes a file outside the workspace, which the graph's history can't
take back, so the step carries the file's change as an app edit of the desktop host's own. Its
bytes start with the tag `achart-desktop.preferences.2`, as the windows'
layout edits start with theirs ([ADR 0066](0066-windows-in-workspace-json.md)), and hold each
field the edit changed in the file, with its variant and its value before and after. The
variant is written as in a layer's key, its kind and then its symbol, timeframe or both. A saved
history may hold edits tagged `achart-desktop.preferences.1`, from before the file had variants,
whose fields are all of your defaults for every symbol and timeframe, and a walk reads them that
way. The host writes the file
after the graph's edits of the copy and the replaces they cause, in the same group, and abandons
the group if the write fails, so either both change or neither does. A workspace that hasn't
taken a copy of the plugin's defaults gets a step holding only the app edit, so Ctrl+Z takes back
the edit wherever it was made. `Host::undo_with_preferences` and `redo_with_preferences` walk the
graph, make the step's file changes and hand the app the other app edits; if the file can't be
written they walk the graph back and report it, so the copy and the file stay together. A plain
`Host::undo` hands the bytes to the app, which skips them as it skips any it doesn't know.

The file may have changed since the step, by another window, another workspace or a hand edit,
so a walk sets a field only while the file still holds the field's value from before the walk,
and leaves any other value alone. The saved history
([ADR 0045](0045-undo-history-across-reload-and-replay.md)) keeps the app edit like any other, so
an undo after reopening the workspace restores the file too. A workspace someone sent carries the
sender's history, so an undo in it can set the receiver's defaults: a field the receiver's file
doesn't hold matches a step that added it. A walk therefore writes only what an edit of your
defaults could: a plugin that is loaded, a variant that names a symbol and a timeframe that aren't
empty, and a value that fits its field. An edit of your defaults is for every symbol and
timeframe or for one of the variants (#329), so the app's settings screen can set "for BTC/USD"
or "on 1h charts" there.

**Resetting a chart** (#617) removes every value that applies to it: the chart's layers, the own
layers of each node and series it owns, all with every variant, and the variants for the chart's
symbol, its timeframe or both of your defaults' copy, the workspace and the chart's window. A
node's own layer that only its description gives is removed too, so the node takes what the rest
of its stack gives. The variants also reach every other chart with that symbol or timeframe.

The reset is one undo group, labelled "Reset chart", that replaces each node and sets each series
whose settings change, on this chart or another. `Host::chart_reset` lists the layers it removes
and the other charts it reaches before the edit, for the app's preview and its toast.

Your defaults' variants live in the preferences file too. The reset takes them out of it as an
edit of your defaults does: an app edit in the group, the file written last and the group
abandoned if the write fails, so `undo_with_preferences` puts back the file, the layers and the
nodes together. It removes the variants for the chart's symbol, its timeframe or both, whole,
of every plugin that is loaded and whose section isn't for a newer settings version, since an
undo can put back only those, and leaves your defaults for every symbol and timeframe, which
reach every chart (#329).

A chart that closes takes its layers and the nodes and series it owns with it, and leaves the
placements of every other series, in the same group as the edit that removes it; so does a
window, and a node that is removed takes its own layers. `workspace.json` version 6 saves the
windows, the charts, the owners and the settings layers, in one bump with the series (#315) and
the app edits (#317), each layer as its key, settings version and values, the values
written as JSON as node settings are (ADR 0035). A layer's key is a run of netstrings
(`<length>:<bytes>,`, the length in decimal bytes), so no symbol or timeframe can make two
layers share one: the plugin id; the scope's kind, `defaults`, `workspace`, `window`, `chart`,
`node` or `series`; for the last four the scope's number in decimal; the variant's kind, `all`,
`timeframe`, `symbol` or `both`; then its symbol, its timeframe, or the symbol and then the
timeframe. A chart's 1h layer for `achart.sma` is `10:achart.sma,5:chart,1:3,9:timeframe,2:1h,`. Each node's description is saved with the
settings version it was resolved for, and so is each description in the undo history. Version 5
(#243) saves each window's panels as an optional list, which reading converts to owners.

(Amended by #958.) A node of a closed chart or window that a series on another chart still draws,
directly or through other nodes, passes to that chart with its own layers. If several charts draw
it, the one whose window has the lowest id gets it, then the one with the lowest id of its own. A
node that passes runs on with the settings it has: the host changes the own layer it holds, so that
the node resolves to the same values on its new chart. Four things stay as they were:

- A node's own values for a symbol or timeframe go with it, and apply when its new chart shows that
  symbol or timeframe.
- A series that a closed chart owns goes with it, even if it is placed on another chart too.
- A chart that moves to another window keeps the nodes it owns, and they follow that window's
  layers, whoever draws them.
- The host keeps the wires of a node whose plugin is missing, so the graph doesn't see what such a
  node reads. A source that another chart draws only through one goes with its chart.

### Presets

A **preset** is a named set of values for one plugin. A node follows at most one preset, which
sits just under the node's own values. Picking a preset removes from the node's own layer the
values the preset sets, as one edit, so the preset shows; the node's variants stay.

A plugin's built-in presets are part of its settings schema, each a name, a label and values.
They hold values of input fields only (below), which the SDK checks at compile time, so a
built-in preset never fixes a colour the theme should decide. The user's presets are files in
the share format (below), in a `presets/<plugin id>/` folder beside the preferences file, named
by their file name, and may hold any field. Saving a preset writes the values the app picks,
such as a node's resolved inputs, to a new file.

### Schema versions and migrations

A plugin's settings schema has a **settings version**, a whole number from 1 that the plugin
raises with each step below, separate from the plugin's own version. Every layer, preset file,
set of your defaults and saved description records the settings version it was written for.

The schema lists a **step** for each version after the first it still migrates from. A step
leads to one version and lists, in the order they apply:

1. **renames** of settings;
2. **transforms**, each on one setting, applied in the order listed, after the renames:
   - a **value map**, pairs of an old value and a new one, which also changes a type, such as a
     bool to a choice with `true` to `"bands"` and `false` to `"none"`; a value the map doesn't
     list goes through unchanged;
   - a **linear map** of a number, multiplied and then offset, either clamped to the field's new
     limits or reset when it falls outside them; an integer field rounds the result to the
     nearest whole number, halves up, as 0060 rounds;
   - a **copy** from another setting, as when one period becomes a fast and a slow one;
3. **resets**: settings whose meaning changed, dropped even when they still fit.

A step with no resets is a **carry-over**: the plugin promises that every value means what it
meant. A step with resets is a **break**.

Reading a layer written for an older version, the host applies each step from that version on,
then drops whatever no longer fits the current schema. What still resets is every value a step
resets, every value a transform doesn't cover that no longer fits its field's type, limits or
options, every value a linear map without clamping takes outside the limits, and every setting
the schema dropped. The host reports each value it dropped, with the field, the old value and
why. A layer older than the oldest step the schema keeps resets entirely, and the report says
so.

A layer written for a newer settings version than the installed plugin's is kept whole and isn't
applied: the stack resolves as if it weren't there, the form warns that it is waiting for a
newer version of the plugin and doesn't let the user edit it, and a save writes it back
unchanged.

Migration happens on reading, without running the plugin, so a preview of a shared file can show
it. When a migration dropped any value and the host first saves over the file it read, such as
`workspace.json`, the preferences file or a preset, it keeps the original beside it, named with
the plugin and the version it held, such as `workspace.achart.rsi-v2.json`, and tells the app the
name. A carry-over that dropped nothing saves over the file as usual.

### Opening a workspace and upgrading a plugin

The descriptions in `workspace.json` are a cache of what the layers resolve to, kept so that a
program without the plugins' schemas, such as a headless replay, can build the graph. The layers
are the source of truth. On open, before `Graph::load`, the desktop host rewrites the saved graph:
it migrates every layer of a plugin whose settings version changed, resolves each node's stack
again, and puts the result in its description. A file from an older format, which has no layers,
gets a node layer for each node holding the values of its description that differ from its
plugin's defaults, at settings version 1. This rewrite is no edit: it stays out of the history
and the journal, which starts from the graph the load builds. If it changed anything, the host
reports what and marks the workspace unsaved.

The undo history names descriptions too. If a plugin it names changed its settings version since
the save, the load drops the history and says why, as ADR 0045 drops one that no longer matches
the graph. Migrating each past step's description and layers would rebuild states the user never
saw, which an undo can't promise to match.

A loader that builds from the descriptions alone, without the desktop host, gets a check from
`achart-host`: given the plugins' schemas, it resolves the saved layers and warns about each
node whose description doesn't match, such as one edited by hand.

An upgrade of a plugin while the app runs, by an install or a hot reload
([ADR 0034](0034-node-usage-and-hot-reload.md)), that changes the settings version migrates the
open workspace's layers the same way, and rebuilds the plugin's nodes from the new resolution
outside the undo history. For a standalone series plugin, `PreparedSeries::bind` checks each
replacement against the proposed settings and current outputs before the graph commits.
Only then does `PreparedSeries::install` put the bound instances into service. A cache newer
than the incoming schema keeps its bytes and version. The host drops its old instance on
success and tries the saved settings at the next frame ([ADR 0074](0074-developer-control-channel.md)).

A failed reload keeps the running graph, history, module and instances. On success the host
sets the history as a load does, so a history that names the plugin's old settings version is
dropped, with the report. At the same settings version, restarting nodes stays one undo step
as 0034 has it, and restarting series adds none.

A newer version can also load after the workspace opened without the plugin, or after the user
removed the old one and kept its nodes ([ADR 0059](0059-plugin-installs-and-grants.md)). The load
then migrates the layers, nodes and series the workspace kept and checks the history, as a reload
does. There is no old module to go back to, so if the migration fails the new one stays loaded
and the workspace keeps its saved settings. `Host::take_load_upgrades` gives the app the report or
the error.

### What the schema tells a form

The schema gains what a generated form needs to follow the app's settings rules:

- Each group is **inputs** or **style**. Inputs change what the node computes; style changes only
  how it looks. Order is the schema's order, of groups and of fields in them, as now.
- Each field has an **importance**: primary, the few settings the primary view shows; secondary,
  the full view; or advanced, behind a switch in the full view.
- Each field may have **help**, a short text the app shows on demand, and may depend on an
  earlier bool or choice field with **`when`**: it applies only while that field holds one of the
  values listed, as "band width" applies while "bands" is on. A form hides or dims it; its value
  still resolves and reaches the plugin.
- A number may have a **unit**, a short label such as `bars` or `%`, and a **slider range**
  inside its limits, so a period from 1 to `u32::MAX` gets a slider from 2 to 200 and still takes
  any value typed in.
- A field may be **local**: its value stays on this machine. Share files never hold it, and a
  value for it in a file being read is ignored. A webhook URL with a token in it is local, so a
  shared preset of the alert sink can't send the user's alerts to someone else's server. For a
  plugin that asks for `net` or `user-hosts`, the SDK refuses to compile a str field that doesn't
  say whether it is local, so the author decides for each one.
- A colour setting may hold a theme token, written `{color.series-2}`, or a token the plugin
  declares, written `{plugin/<id>/<token>}` with the plugin's own id, as well as a colour in hex
  or OKLCH (ADR 0060). Its default may be a token, so the plugin's colours follow the theme until
  the user picks one, and a reset brings that back.
- A line-style setting may hold a dash token the same way, such as `{dash.series-2}`, as well as
  `solid`, `dashed` or `dotted` ([ADR 0061](0061-theme-roles-surfaces-fonts-dashes.md)).
- A token that doesn't exist, another plugin's token or a host-only one (ADR 0061) doesn't fit
  either kind. The SDK hands the plugin a colour setting as a `Paint` and a line style as a dash.

How many primary fields a plugin may have, how long a label should be and whether help is
required are the app's rules, which its own lint checks. The decoder keeps a hard limit on
labels, below.

The section's layout changes, which takes `ABI_VERSION` from 10 to 11 in the one bump of #314, with
0060's plugin tokens and the roles of [ADR 0063](0063-panel-role-and-achart-ui.md),
[ADR 0064](0064-shell-role.md) and [ADR 0065](0065-series-plugins.md). A plugin built for 10 is
refused, as ADR 0040 says for any other version. The new layout:

| Value | Encoding |
|-------|----------|
| Schema | `[version: int, groups: [group, ...], presets: [preset, ...], steps: [step, ...]]` |
| Group | `[label: str, role: int, fields: [field, ...]]`, role 0 for inputs and 1 for style |
| Field | `[name: str, label: str, kind, importance: int, help: str, when, local: bool]` |
| When | `nil`, or `[field: str, values: [value, ...]]` |
| Integer | `[0, default: int, min: int, max: int, step: int, slider, unit: str]` |
| `f64` | `[1, default: f64, min: f64, max: f64, step: f64, slider, unit: str]` |
| Slider | `nil`, or `[min, max]` of the number's type |
| Preset | `[name: str, label: str, values: map]` |
| Step | `[to: int, renames: [[old, new], ...], transforms: [transform, ...], resets: [name, ...]]` |
| Value map | `[0, field: str, pairs: [[old, new], ...]]` |
| Linear map | `[1, field: str, multiply: f64, offset: f64, clamp: bool]` |
| Copy | `[2, field: str, from: str]` |

Importance is 0 for primary, 1 for secondary and 2 for advanced. The other kinds keep ADR 0040's
encoding, and a colour's or line style's default may be a token. The rules the decoder and the
SDK check grow with it: steps lead to consecutive versions ending at the schema's; a `when` names
a bool or choice field earlier in the schema and values it can hold; a slider range lies inside
the limits with its minimum below its maximum; a preset's name follows the id rule, its values
fit, and it sets only fields of input groups. A panel's schema has no style groups, and the
decoder refuses one that does: a panel's looks come from its plugin tokens (ADR 0060). The
decoder (#294) also refuses an `f64` slider that isn't finite, a `when` with no values or one
value twice, a value map that lists an old value twice, a linear map that isn't finite, a name
in a step that breaks the id rule and two renames in one step with the same old name or the same
new one (#295), and limits each list: 256 fields, presets' values and step changes, 256
options, `when` values and value-map pairs, 64 presets and 256 steps. A group's, field's,
option's or preset's label is at most 256 bytes, and one that is longer is malformed (#305).
The settings form wraps each label on every frame, so a module, which may be 64 MiB, mustn't be
able to make one of millions of characters; 256 bytes is 128 Cyrillic or 85 CJK characters,
more than a label needs.

### Sharing

Themes, overlays, presets, your defaults, study sets, layouts and whole setups share one format.
Every item but a setup is one file in the TOML dialect of theme files and the preferences file;
a setup is a folder of such files. Each file starts with a header of 0061's `about.` names, plus
`about.format`, `about.kind` and the plugins it needs:

```text
about.format = 1
about.kind = "preset"
about.name = "Fast"
about.author = "Ann"
about.version = "1.0.0"

[needs."achart.rsi"]
version = "^1.4"
settings = 3

[settings."achart.rsi"]
period = 7
```

`about.format` is the share format's version, 1 here; a reader refuses a file of a format it
doesn't know, and a file without one is format 1. `about.kind` is `theme`, `overlay`, `preset`,
`defaults`, `study-set`, `layout` or `setup`, and a file without one is a theme, so every theme
file is already a share file. Each `needs` entry names a plugin by id, the range of its versions
the file was written for, in the rules of [ADR 0046](0046-service-contracts.md), and the settings
version its values were written for.

The body depends on the kind:

- A theme or overlay is a theme file (ADR 0060, ADR 0061).
- A preset holds one plugin's values in `[settings."<id>"]`.
- Your defaults hold several plugins' values the same way, with their variants in
  `[settings."<id>".symbol."<symbol>"]`, `[settings."<id>".timeframe."<timeframe>"]` and both
  nested in that order.
- A study set holds nodes to add to a chart, each under `[node."<name>"]` with its plugin, the
  preset it follows if any, its own values, and for each input the node of the set it reads or
  the chart's data. The app wires and places them as it does a plugin the user adds from a menu
  (DESIGN §12, question 2), and each becomes a node owned by that chart.
- A layout holds the windows and the chart layout of each with every chart's symbol and
  timeframe, as readable tables. The shell's own state stays the shell's (ADR 0064, #269); #299
  decides how it goes into a layout file, and must keep it readable, so a preview can show what
  the file changes.
- A setup is a folder with an `about.toml` header that names the theme, overlays, layout and
  defaults it uses from its own files.

A reader skips a name it doesn't know and lists it as a warning, as 0060 does for theme files, so
a file from a newer app of the same format still loads, and refuses a kind it doesn't know. A
file over 1 MiB is refused. In a setup folder, paths are relative and stay inside it, links aren't
followed, and the folder holds at most 1,000 files and 16 MiB; a file that isn't a share file is
skipped with a warning.

`achart-workspace` reads and writes share files, as it does `workspace.json`, and reads the
preferences file's dialect with the same reader, so the desktop host has one. It may depend on
`achart-draw` for theme bodies.

### What shared files can't do

Shared files are data. The reader and the host keep them so:

- A file never installs or loads a plugin. `needs` holds ids and version ranges, with no URL or
  module, and a `.wasm` in a setup folder is skipped. The import preview lists the plugins that
  are missing, or installed at a version outside the range, and the values for them wait until
  they are installed.
- A file runs no code. A theme's derived values are 0060's grammar of references, `below`, `mix`,
  `alpha` and `*`, and migrations are the declared steps above.
- A file never touches the trust screens. It holds no grants, permissions, secrets, secret names
  or hosts for `user-hosts`, and nothing that arms a broker. Local fields are ignored, and a
  shared theme is no trusted layer for the host-only tokens (ADR 0061).
- A file holds no keybindings. A chord bound to a plugin's command runs it, and a file someone
  sent shouldn't decide that Space closes every position.

An import shows a preview before anything changes: what it would set, at which layer, what it
would add, the plugins it needs, and what migration would reset. The preview marks three kinds
of change apart from the rest, since data alone can still steer them:

- a change to a node upstream of a live broker's gated orders input
  ([ADR 0031](0031-order-ports-and-arming.md)), since it can change the orders the broker gets
  once armed;
- a change to a str field of a plugin granted `net` or `user-hosts`, since such a field may say
  where data goes;
- each node a study set adds whose plugin holds any permission, with the permissions.

Each line of the preview can be unticked. A line is one plugin's values on one layer, one theme
token, one node a study set adds or one chart a layout adds; a layer's values go together, so
leaving a line out never leaves a layer half-applied. The import takes the lines the user kept
and applies a copy of the file without the others. A whole-file import goes through the same
code and keeps every line. A file left with none of its lines is neither applied nor copied,
since an empty copy would replace the user's file of that name.

Only study nodes depend on each other in format 1: a node that reads another node's output
needs it. Themes, overlays, presets, defaults and layouts don't refer to each other. The preview
lists each such need, and an import that keeps a node without the node it reads is refused
before anything changes. Dropping the dependent node on its own would apply less than the user
ticked without saying so; refusing lets the app untick dependents with the line they need, so
what the user sees ticked is what the import applies.

Importing into a workspace is one undo group of host edits. Importing a theme, preset or defaults
file copies it into the user's folders, leaving the file it came from as it was. Exporting
writes the values the user picks, without local fields.

## Consequences

- Settings now behave like the theme: one model of layers, with the layer that set each value
  and a reset for each. The app's settings screens (achart-app #15, #16) and its import and
  export (achart-app #17) build on it.
- A layer edit can replace many nodes, each of which starts over (ADR 0008). An edit to every
  RSI in a workspace recomputes every RSI, and a style change recomputes the node too, since
  style settings still reach the plugin as settings.
- The graph gains windows, charts, owners and settings layers, each with host edits that have
  inverses, in the journal, the undo history and `Graph::save`. ADR 0045's saved history gains the
  window, chart, owner and layer edits and a settings version with each description. A chart's
  symbol and timeframe leave `achart-view`'s `Chart`, which breaks code that builds one, and link
  groups set symbols through the graph. [ADR 0064](0064-shell-role.md) and
  [ADR 0065](0065-series-plugins.md) build their chart moves and symbol switches on these edits.
- `workspace.json` goes to version 6 and the preferences file to version 2, and each reads its
  older versions. ADR 0058's window that closes with its last chart now stays open while it
  holds panels. `achart-workspace` may depend on `achart-draw`, a line in the layering script.
- ADR 0040's section layout changes, in ABI version 11 (#314). The first-party plugins declare
  the new information: the SMA and EMA mark their period primary with the unit `bars`, and the
  alert sink marks its webhook local.
- ADR 0056's preferences of a plugin become your defaults, a layer, and a value that no longer
  fits is reported in place of silently giving the default.
- ADR 0034's reload stays one undo step unless it changes the settings version.
- Every value a workspace builds its nodes from is in the workspace, so a reopened or shared
  workspace builds the same nodes. The price is that a change to your defaults or a preset made
  outside an open workspace reaches it only when the user updates it.
- Built-in presets can't set colours, and a plugin that wants a coloured look declares tokens
  for themes to set (ADR 0060).
- The work is filed as follows:
  - the schema: #294 (the section layout and its decoder), #323 (the SDK and the first-party
    plugins) and #324 (colour and line-style settings that name tokens, which takes in #289);
  - the engine: #295 (the resolver, migration and the form in `achart-host`), #325 (charts in
    the graph), #326 (each node's owner), #296 (settings layers in the graph and
    `workspace.json`), #327 (ADR 0045's saved edits) and #328 (the check of a history against
    settings versions on load);
  - the desktop host: #297 (the stack and the replaces), #329 (preferences version 2 and the
    workspace's copies), #330 (presets) and #331 (migration on open, backups and upgrades);
  - sharing: #298 (the share format and imports) and #299 (the layout kind, after #243 and
    #269).
