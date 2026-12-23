# 0066: Windows in workspace.json, and one viewport for the view and the save

- Status: accepted, amended by [ADR 0098](0098-nodes-own-nodes.md) (version 10, below), #851 (a chart follows its newest rows at a fixed bar width, below), #331 (version 8, below), [ADR 0096](0096-one-rename-per-save.md) (version 9, below), [ADR 0060](0060-theme-layers-and-knobs.md) (a window and a chart may have an optional `theme` member in version 5), #296 (version 6, below), #357 (version 7, below), #421 (drawings on a chart and a pane, below) and #334 (each window's frame, below)
- Date: 2026-12-12
- Issue: #243
- Amends: [ADR 0035](0035-workspace-json.md), [ADR 0051](0051-chart-layouts-and-link-groups.md),
  [ADR 0055](0055-desktop-workspaces-and-node-links.md),
  [ADR 0058](0058-several-windows-on-one-host.md),
  [ADR 0065](0065-series-plugins.md) (a chart-layout app edit carries no viewports, and
  `workspace.json` version 6 is the bump of #296, not of #243)

## Context

[ADR 0058](0058-several-windows-on-one-host.md) lets an app on `achart-desktop` open several
windows on one host, each with a `ChartLayout` ([ADR 0051](0051-chart-layouts-and-link-groups.md)),
and left saving them to #243. `workspace.json` version 4 holds one `layout`
([ADR 0035](0035-workspace-json.md)), and achart-app needs the windows saved to open and save
workspaces (TJKDev1/achart-app#20).

A chart's range lived in two places. `ChartView` kept its own viewport, `None` until the user
panned or zoomed, and drew every row while it was `None`, with each new row coming into view.
The layout's `Chart` had a `Viewport` that nothing drew, so the demo passed a placeholder range,
and a window opened from a saved layout would have ignored the saved one. A `Viewport` is always a
range, so the layout couldn't say "every row" at all. Writing the view's range into the layout
before a save doesn't fix that: after Home the view is back to `None`, and the layout would keep
the stale range.

achart-app autosaves only when the workspace changed (#278). `Graph::revision` tells it about
the graph; the windows need an answer too.

The panel and shell roles ([ADR 0063](0063-panel-role-and-achart-ui.md),
[ADR 0064](0064-shell-role.md)) put state in `workspace.json` too (#309): each window's panels
and each shell's state. [ADR 0062](0062-layered-settings-presets-and-sharing.md) makes windows,
charts and each node's owner graph state, saved in version 6, and keeps a window that holds
panels open when its last chart moves out.

## Options

Where a chart's range lives:

1. **In the layout only.** `Chart::viewport` becomes `Option<Viewport>`, `None` for every row,
   and `ChartView` draws and edits the viewport of the `Chart` it is given. The saved layout is
   what the window draws.
2. **In the view, copied into the layout before a save.** Two copies to keep in step, and the
   app has to remember the copy before every save.
3. **A follow flag beside a `Viewport` in the layout.** The flag and the range can disagree,
   and a chart that follows has a range nothing reads.

How a window is named in the file:

1. **By the key it has,** written as `window`, and opened with the same key, as a load gives
   each node its saved id (ADR 0035). The app can tie state of its own to the key.
2. **By its place in the list,** with new keys on open. Nothing outside the file could refer to
   a window.

How the app tells whether the windows changed since a save:

1. **Compare** what `Windows::saved` gives now with what it gave at the save.
2. **A revision** that every layout edit bumps. Every edit of a layout, a viewport or a symbol,
   in `Windows` and in `ChartView`, would have to bump it, and a missed one would skip a save.

## Decision

Option 1 in each case.

**The range.** `Chart::viewport` is `Option<Viewport>`: `None` shows every row, from the first of
what the chart plots to the last, so rows that come in later come into view. `ChartView` keeps
no viewport. `draw`, `draw_in`, `input`, `input_in` and `crosshair_time` take the layout's
`Chart`; a pan or a zoom sets its viewport and Home sets it back to `None`. `Windows` passes each
chart of a window's layout to its view, so the layout `Windows::saved` gives is the one the
windows draw. A new chart has a `None` viewport, and the demo's placeholder range goes. The view
still plots every line in one pane and doesn't read the chart's panes, which #292 changes; the
panes save as the app set them.

**Viewports stay out of the history.** [ADR 0065](0065-series-plugins.md) records a chart-layout
edit as an app edit, from clones of the `ChartLayout` before and after it, and the viewport now
lives in that layout. A chart-layout app edit carries no viewports: the bytes the app records
leave them out, and applying the edit, or taking it back, keeps the current viewport of each
chart that stays. A chart that comes back through an undo has no viewport, so it shows the
newest rows. Undoing a split leaves the other charts where the user moved them, and the viewport
stays view state outside the history, as ADR 0065 and DESIGN §4.1 keep it. App edits land with
#317.

**The format.** Version 5 replaces version 4's `layout` with `windows`, a list of
`{"window": key, "layout": ..., "panels": [...]}`, each layout as version 4 writes it except that
a chart's `viewport` may be `null`. The writer puts the windows in the order of their keys, and
readers take them in any order. A version 4 file opens as one window with key 0, or none if its
`layout` is `null`, and versions 1 to 3 open the same way with their one chart. Version 4 keeps
refusing a `null` viewport, since it never wrote one. A window and a chart in its layout may also
have an optional `theme` member, their theme layer, which an engine from before it reads past
(ADR 0060).

`check_windows` holds the rules the windows keep, and reading checks them
(`ReadError::Windows`):

- Each key is below 2^53 (`MAX_WINDOW_KEY`) and names one window. JSON readers in other
  languages keep integers up to 2^53 exactly, so a key above it could come back as another key.
- A window has a chart, a panel, or both. One with panels alone has a `null` layout, as ADR 0062
  keeps such a window open.
- No node is a panel twice, in one window or in two.

`Host::save_workspace` runs the same check before it writes anything and refuses with
`WorkspaceError::Windows`, so the host never writes a file the reader refuses.

**Panels and shells.** Version 5 also reserves what #309 fills, as ADR 0064 sets out: a window's
`panels`, the node ids of its panels, and a top-level `shells`, an object of each shell's state in
hex by the shell's id. Both are optional when read and written empty today. The engine keeps
what it reads: a window `Windows::restore` opens keeps its panels for `Windows::saved`, and the
host writes the shells' states the latest open read into each save, so a workspace from a later
engine doesn't lose them.

`panels` stands in until owners are saved (#326). Version 6 saves each node's owner in the graph
and drops `panels`, and reading a version 5 file turns each window's `panels` into owners. The
other changes ADR 0062 and [ADR 0065](0065-series-plugins.md) list (windows and charts in the
graph, settings layers, series and app edits) all go into that one version 6, which treats
version 5's ids this way (superseded by "Version 6" below, which leaves both to version 7, and
by "Version 7", which does both):

- A version 5 window key becomes the graph's id for that window.
- Version 5 chart ids are per window, so two windows can each have chart 0. Version 6 gives
  each chart a fresh id, unique across windows, as #325 hands them out.

**`Windows`.** `saved` gives each window's key, layout and panels; `Host::save_workspace` takes
them and `Host::open_workspace` returns them in `Opened::windows`. `restore` checks them as the
reader does (`WindowError::Saved`), closes every window and opens the saved ones with their
keys, asking the app for a `ChartView` for each chart. Windows opened after get keys above every
saved one. `open` counts up from there and can't reach 2^53 in practice: a window a second takes
285 million years. Only a hand-edited file with a key just below the bound leaves few keys, and
the save refuses a key at the bound.

A window that holds panels stays open when `move_chart` takes its last chart out, with no layout,
and a chart moved into it becomes its only chart. A window left with neither closes.

**Telling a change.** The app compares `Windows::saved` with what it gave at the save. A chart is
a viewport, a few panes and a symbol, so a handful of windows is a few kilobytes to copy and
compare, and that doesn't grow with the graph or its rows. What `saved` gives changes with a
pan, a zoom, Home, a layout edit, or a symbol change, from the user or from a linked chart or
plugin. It never changes with the pointer, the crosshair or new rows: a chart showing every row
keeps its `None` viewport while rows come in, and a press with no move doesn't pan.

**Sizes and positions** of the windows aren't saved: the event loop owns them and `Windows`
doesn't see them. #334 adds them.

**Version 6 (#296).** Version 6 saves what ADR 0062 and ADR 0065 put in the graph: its windows,
charts, owners, series, settings layers and each description's settings version, and the
history's edits of them and app edits. `achart-desktop` still keys its own windows and numbers
each layout's charts until it opens its windows and charts through the graph (#357), so the
graph's windows and the app's can differ for now, and the file keeps them apart: `windows` lists
the graph's window ids and `layouts` holds the app's windows in version 5's shape. Merging the
two would have forced #357 into this bump, or a save that refuses every window the desktop
opens today.

This paragraph and the next are the plan #296 left; "Version 7" below supersedes them where they
differ: theme layers stay `theme` members for now, a layout's charts take the graph's when they
pair up, and the preset a node follows needs no member.

In versions 5 and 6 a layout's chart ids are the layout's own, and its window key names the graph
window whose owners give its panels; nothing else ties a layout to the graph. #357 makes the
layouts' ids the graph's and moves theme layers into the graph's settings layers, and it bumps the
format to version 7 to do it. Without the bump an engine from before #357 would read such a file
and drop its themes without a word, and a reader after it could tell an early version 6 file from a
late one only by guessing from ids that collide. Version 7's reader converts versions 5 and 6 the
same way. A layout whose key matches a graph window becomes that window's layout, and one whose
key matches none adds a graph window under that key. Each of its charts gets a fresh graph chart id
in that window, and its `theme` members become layers.

Two other changes need a format version, and go into version 7 with #357 instead of bumping
again. A drawing is a tool and its state (`Drawing { tool, state }`), with no chart or pane, so a
drawing can't belong to one chart of several; giving it a chart and a pane is #421. Which preset a
node follows (#330, ADR 0062) has no place in version 6 either. Both are graph state that a file
without them would lose.

Until the first release, an optional member that an older engine skips may join the current
version, as `theme` (ADR 0060) and an axis's `scale` (#440) and `margins` (#838) did. From the
first release, a member whose loss changes what the file shows needs a new version.

App edits are bytes the app writes and the engine keeps without reading (ADR 0065), so no
conversion can renumber the ids inside them. An app puts a version of its own in its app edits'
bytes and converts or skips those it can't read.

What version 6 does with version 5's members:

- `panels` go, since owners are the one record of which window a panel is in. A read gives each
  layout the nodes the graph's owners put in its window, in order of id. `Host::save_workspace`
  takes each window's panels from the owners before it writes, since `Windows` keeps the panels
  it was restored with while the graph's edits move and remove them, and it leaves out a window
  with no chart whose panels have all gone, which would show nothing. `check_workspace` refuses
  panels that differ from the owners, for an app that writes a `Workspace` itself.
- Reading version 5 turns its panels into owners: each window that has a panel joins the graph's
  windows under its key, a panel whose node isn't saved is dropped, and so is a window left with
  nothing. The drops are silent on purpose: no engine or app ever wrote a version 5 file with a
  panel. Windows without panels stay out of the graph's windows, so the desktop doesn't get graph
  windows it never removes.
- Chart ids aren't renumbered, and `theme` stays on layouts and charts, until version 7.
- A graph window can own panels and have no layout, as after a save that leaves out a window
  whose layout went or an undo that gives a removed window's panels back. Version 6's desktop
  opened no window for it; "Version 7" below does.

A load drops and reports a placement whose chart is gone (ADR 0065, `Loaded::unplaced`), and
`Host::open_workspace` passes the report on in `Opened::unplaced`. Dropping a placement whose pane
is gone waits for version 7 too: the panes are in the layouts, and until then a layout's chart
ids match the graph's only by chance, so a check could drop a placement against the wrong chart.
`Host::save_workspace` no longer refuses any graph for its format.

**Version 7 (#357).** `achart-desktop` opens its windows and charts through the graph. A
`Windows` key is the graph's window id, and a layout names each chart by the graph's id, so
`ChartLayout::single` and `split` take the id the graph handed out, `Chart` loses its symbol, which
the graph's chart keeps, and `ChartView::new` takes no chart: its drawing and input methods take
the layout's chart with its id. Opening, splitting, moving and closing windows and charts make the
host's graph edits, in one undo group with an app edit of the layouts they change; setting a
symbol sets it on each chart of the link group in every window, through the host so their nodes
resolve again, in one group (#399). The app edit holds, for each window it changes, the layout
before and after, without viewports, as netstrings after the tag `achart-desktop.layouts.1`.
A whole layout rather than a list of edits, since a split and its remove don't always give back
the old shares (ADR 0051), and a window's layout takes a few hundred bytes. After an undo or a
redo, `Windows::walked` gives the named windows those layouts, keeping each staying chart's view
and viewport, closes the windows whose graph window went, opens a window of panels alone for
each graph window that owns a node and has no window, and hands back the app's own app edits.
`Windows::restore` opens those panel-only windows too.

The format goes to version 7, which adds no member: a layout's key and chart ids mean the
graph's, a layout's chart has no `symbol`, and `check_workspace` requires each key to be a graph
window and each layout chart the graph's chart in it (`WindowsError::NoGraphWindow`,
`WindowsError::ChartNotInWindow`). A graph chart may be in no layout, as in a headless run.
Versions 1 to 6 convert this way, the layouts in the order of their keys:

- Each layout's key names the graph's window, which is added if the graph doesn't have it. Every
  version 5 window becomes a graph window, now that the desktop removes the graph windows it
  closes; versions 1 to 4 have one window, key 0.
- A layout whose window the graph already has with exactly as many charts as the layout, which
  only a version 6 file can hold, pairs with them: the graph's charts in order of id are the
  layout's in reading order, and keep their symbols, timeframes and series.
- Every other layout's charts get new ids, counting up from `SavedGraph::next_chart_id` in key
  order and then reading order, and the graph gets each chart in the layout's window with the
  layout chart's symbol and an empty timeframe. A version 4 layout of charts 0, 2 and 4 becomes
  charts 0, 1 and 2, since its graph has no charts.
- A chart's `theme` member follows its chart's new id.

A version 6 graph chart that didn't pair up stays as it was, with its series, and no layout shows
it. `Workspace::unshown_charts` lists the graph's charts no layout has, and `Host::open_workspace`
reports them in `Opened::unshown`, so the app can show or close them.

With layouts naming the graph's charts, the pane check can run: `Workspace::drop_missing_panes`
drops each series' placement on a pane its chart's layout doesn't have, and `Host::open_workspace`
reports it in `Opened::unplaced` with `Missing::Pane`, before the load's own `Missing::Chart`
drops. A chart in no layout keeps its placements.

Every layout change `Windows` makes, and every one added later, such as a pane edit or a
divider drag, is a recorded app edit in the group of its graph edits, or the history and the
layouts drift apart. `Windows::walked` also takes out of a layout each chart the graph no longer
has in that window, so a lost app edit can't leave a layout that every save refuses. The app-edit
tag is a version: `layout_from_json` must read every layout `layout_to_json` wrote under
`achart-desktop.layouts.1`, and a change that breaks that takes a new tag, with the old decoder
kept. `walked` skips a tag of the prefix `achart-desktop.layouts.` it doesn't read.

An app that repairs a workspace at load must tell which saved steps lay out a window the repair
changed, so `Graph::end_repair_with` drops them (ADR 0045, #465). It reads them with
`layout_edit_windows`, which gives the windows one side of such an edit names and `None` for
any other bytes, and reads every tag `walked` reads. The format stays `achart-desktop`'s, so an
app never parses it and a new tag needs no change in the app (#473).

Three items needed changes of their own, which block the first release with #357:

- **Theme layers (#458), done.** A window's and a chart's theme layers are the graph's settings
  layers, as below, so setting one is a host edit the history takes back, closing a window or a
  chart takes its layer with the graph's other layers scoped to it, and undoing the close brings
  it back. The format keeps version 7.
- **Which preset a node follows (#330).** ADR 0062 keeps a copy of each preset a node follows as
  a settings layer, and the graph keeps layers it doesn't read under any key, so #330 records the
  preset a node follows as a node-scoped layer of its own kind, with no new member.
- **Drawings on a chart and a pane (#421), done.** They need a member of their own, which joins
  version 7 before the first release, as the paragraph on optional members allows, and is
  described below.

**Theme layers (#458).** `Windows` reads each window's and chart's theme layer from the graph
and sets it with the graph's layer edits, and `SavedWindow` no longer holds them. Their key is
the one reserved above, which `ThemeScope::key` makes and `achart-desktop`'s `LayerTarget::key`
gives for the plugin `achart.theme`: window 4's is `12:achart.theme,6:window,1:4,3:all,`. The
docs left three points open, and each takes the stricter option:

- **The values.** A settings layer's values are a flat map of names to booleans, integers,
  floats and strings, which `workspace.json` writes as a JSON object people can read, so the
  `values`, `light` and `dark` tables can't nest inside it. Each token's value is a string under
  its name prefixed with its table: `values/color.up` for both modes, `light/color.up` and
  `dark/color.up` for one. The table ends at the first `/`, so a plugin token such as
  `plugin/achart.rsi/overbought` reads back whole.
- **What a reader can't read.** The layer is at settings version 1. A layer of another version
  or of another scope than its key names, values past 64 KiB or that don't decode, a value that
  isn't a string or a name whose table isn't one of the three are from another engine:
  `SavedTheme::from_layer` gives `None`, the windows draw as if the layer set nothing, and the
  graph keeps it as it is. Setting such a layer is refused (`WindowError::Unwritable`) and
  setting one that sets nothing removes it, as ADR 0062's settings stack refuses to write a
  layer it can't read. A name within a table that isn't a token stays readable and is kept for
  the next save, as ADR 0060 keeps it.
- **Empty layers.** A `theme` member that sets nothing adds no layer, and setting a layer that
  sets nothing removes the graph's, so the graph never holds an empty theme layer.

The reader turns a `theme` member into its layer only if the graph has no layer under that key,
after a version 5 or 6 file's charts get their graph ids, and the writer writes no `theme`
member. A member whose layer would take more than 64 KiB, the most a host's settings stack reads
of any layer, is refused as a read error, as the host refuses to set such a layer: keeping it
unconverted would need the `theme` member the windows no longer hold. The saved history was
recorded without the layer, so a later undo or redo of a step that removes its window or chart
would fail, since the graph refuses to remove one that still has a layer. The reader puts the
layer's removal right before that removal, in the first step of each stack that removes it, as a
live graph records a close; that step's inverse then puts the layer back. A history that doesn't
fit even then fails the check a load makes, which drops it and says so.
`fixtures/version-7.json`, written before #458 with `theme` members, stays frozen beside
`fixtures/version-7-theme-layers.json`, written after #458, and both read as the same
workspace.

**Drawings on a chart and a pane (#421).** A `Drawing` has a `DrawingPlacement`: a chart, a
pane of it and an axis of the pane, or `None` for the pane's main axis, its first, so the
drawing follows whichever axis is main. It mirrors a series' `Placement` (ADR 0065) with one
place where a series has a list: a drawing's points are times and values on one plot, and the
same line on two charts is two drawings. The graph checks that it has the chart, as for a series,
and keeps the pane and the axis without reading them, since the app holds the panes (ADR 0018).
The points the issue left open each take the stricter option:

- **Removal.** `Graph::remove_chart` removes the drawings on the chart in its group, first and
  in drawing order, so one undo puts them back with their ids and their place in the drawing
  order; `remove_window` takes them through its charts. The graph refuses to remove a chart
  with a drawing on it outside that group, as it refuses one with a series placed on it, so an
  undo or a replay can't leave a drawing on a chart that is gone. `Graph::remove_pane` removes
  the drawings on the pane before the app's edit, in the same group. `Graph::add_drawing`
  refuses a chart the graph lacks (`DrawingError::NoSuchChart`).
- **Load.** `Graph::load` adds the charts before the drawings, and drops a drawing whose chart
  wasn't saved and reports it (`Loaded::dropped_drawings`). `Workspace::drop_missing_panes`
  drops the drawings on a pane their chart's layout doesn't have as well as the series'
  placements, and returns both (`MissingPanes`); `Host::open_workspace` reports both kinds of
  dropped drawing in `Opened::dropped_drawings`. A drawing's id isn't saved, so dropping one
  would shift the numbers the history names the others by. `SavedGraph::take_drawings` renumbers
  the history with the drawings left and gives each dropped one a number after every other, so
  the history never names another drawing in its place, and a step that names a dropped one as
  there fails the load's check, which cuts it as below.
- **The history check.** A saved `add-drawing` needs its chart there, and a `remove-chart`
  needs every drawing on the chart gone. The load checks both, so a step the graph would refuse
  is cut at the load rather than failing at the undo.
- **Cutting a history.** Before #421 a load that found any step not fitting dropped the whole
  history. Now it walks each stack as an undo or a redo runs it, from the present graph, and
  cuts the first step that doesn't fit with every step past it, keeping the steps before it:
  the latest steps to undo and the next steps to redo, as an undo limit keeps the latest steps.
  That is sound for every shape of history, because the check walks the same order an undo or a
  redo does: each kept step was checked against what the kept steps before it leave, and no
  kept step depends on a cut one. The two stacks start from the present graph each, so a cut in
  one leaves the other alone. `HistoryDropped::Mismatched { undo, redo }` says how many steps
  each stack lost. It covers a step that names what the graph lacks, a drawing put back on a
  chart that is gone, a chart removed with drawings on it, and an id above its bound, now
  checked per step. The other reasons still drop the whole history. An unbuilt node or a
  connection the load didn't make can matter to a step that doesn't name it, such as one that
  rewires the node downstream, so no step is known to be safe. An old settings version is the
  same rule `Graph::check_history` applies after an install, which this change leaves as it
  is.
- **The member.** Version 7 gains `placement` on a drawing, in `drawings` and in `add-drawing`
  edits: `chart`, below 2^53 as every chart id, `pane`, and `axis`, left out for the main axis.
  Pane and axis ids are any unsigned integer, as in a series' placement, since a layout's pane
  and axis ids have no lower bound. An engine from between #357 and #421 that opens such a file
  drops the placements and saves none, and the next read places the drawings as below; that
  loses where they were, which is acceptable only because no engine with version 7 has shipped.
- **Files without placements.** A file has a placement on every drawing, in the history too,
  or on none: no engine writes some of each, so a read refuses such a file. A file with none,
  of versions 1 to 6 or a version 7 file from before #421, puts every drawing on the first chart
  in reading order of the layout with the lowest key, on that chart's top pane and main axis.
  Versions 1 to 4 have one chart, so their drawings go on it. A file with no layout, such as a
  headless run's or a version 1 to 3 file with a `null` viewport, gets a window holding one chart
  with the default panes and every row shown, numbered one above every window the graph has or
  its history names and at `SavedGraph::next_chart_id`, so a read loses no drawing. A graph
  chart that no layout shows was rejected as the place: nothing says which panes it has.
- **The history of such a file.** Before #421 removing a chart left its drawings, so a saved
  `remove-chart` of the chart they now go on would be refused in an undo or a redo. The two
  stacks differ. A step to redo that removes the chart is the user closing it, so the read puts
  a `remove-drawing` of each drawing on that chart right before each such `remove-chart` in the
  steps to redo, as a live graph records a close, walking the stack as a redo runs it and
  keeping track of which drawings are there; a drawing the history puts back goes on the same
  chart. The step's inverse then puts them back. A step to undo that removes the chart takes
  back opening it, which before #421 left the drawings alone. Removing them there would let the
  user undo past it, which moves the drawings into the steps to redo, and lose them for good
  with the next edit, which clears that stack. So the read leaves the steps to undo as they are,
  and the load cuts the latest step that removes the chart while drawings are on it, with every
  older step, and reports it (`HistoryDropped::Mismatched`). The user keeps the newer steps and
  the drawings, and loses only the undos that would have taken the drawings' chart away. A step
  to redo that doesn't fit, such as one that puts a drawing back while that chart is gone, is
  cut the same way.
- **The editor.** `achart-tools`' `Editor` draws and edits one pane: `handle` and `draw` take a
  `Plot`, the chart, the pane, the frame of its main axis and the frames of its other axes by
  id, in place of one frame. It draws the pane's drawings each with its axis's frame, leaves out
  one whose axis has no frame, as it leaves out one whose tool it wasn't given, and puts a new
  drawing on the main axis of the pane the gesture started on. A gesture stays on its pane: it
  remembers the chart and the pane it started on, and `Editor::captured` names them, so a host
  sends every event to that pane's plot until the gesture ends, as a pointer capture would. A
  pointer event with another plot cancels the gesture without an edit, and the draft of a new
  drawing is drawn on its own pane only. A gesture whose axis loses its frame ends without an
  edit too.
- **Bounds.** Nothing grows without a bound already there: a drawing has one placement, its
  chart is a chart of the graph, below 2^53, and the reader adds at most one window and one
  chart.

`fixtures/version-7-theme-layers.json` and `fixtures/version-7.json`, written before #421,
stay frozen beside `fixtures/version-7-drawing-placements.json`, written after #421;
the older two read as it does with every drawing on chart 2's top pane.

**Each window's frame (#334).** A layout may have the window's `size`, `position`,
`maximized` and `full_screen` (`achart_workspace::WindowFrame`), each written only when known or
set. They join version 7 before the first release, as the paragraph on optional members allows:
an engine from before reads past them and opens the window where the system puts it, which
changes nothing the file shows. A member that doesn't fit reads as unknown and is reported as a
`ReadWarning::Frame`, as a bad viewport is (#369): where a window opens is no reason to refuse
a workspace.

The size is the inner size in logical pixels, since drawing and input are logical (#358): a
window saved at 200% opens as large to the eye at 100% or on another monitor. The position is
the outer position in physical pixels of the virtual screen, because that is the space winit
gives each monitor's bounds in, so the host can compare the two. A position with fewer than 32
pixels each way on any attached monitor, as after unplugging one, opens centred on the primary
monitor instead, and a size larger than the monitor the window opens on shrinks to fit it.

Wayland gives no window its position, so the system places the window there and the frame keeps
whatever position it had. While a window is maximized or full screen, its saved size and
position stay those it had before, which it opens at and gets back when the user restores it; a
minimized window keeps its last frame, since Windows parks it off screen with no size. A window
that opens maximized or full screen reports nothing until the system says it is, since X11 and
macOS may first report the screen's size as a plain window's.

`run_windows` asks the app for a window's frame with `MultiWindowApp::frame` when it opens it,
and tells it with `frame_changed` after the window opens, moves, changes size, or is maximized
or made full screen. An app built on `Windows` passes them to `Windows::frame` and
`Windows::set_frame`, and `saved` and `restore` carry them, so moving a window makes `saved`
differ from the last save.

**Version 8 (#331).** Each series in `series` and in an `add-series` or `set-series` history
edit must have a `settings_version`: the unsigned 32-bit version of the schema that resolved
its settings, or `null` if unknown ([ADR 0062](0062-layered-settings-presets-and-sharing.md)).
An older reader would discard that version on save, so the format version goes up.

Versions 6 and 7 give every series an unknown version, even if a file has a member of that
name. Versions 1 to 5 have no series. Saving and reopening keeps the settings bytes and the
unknown version, including in the history. The version of a node or a settings layer says
nothing about which schema resolved those bytes. `fixtures/version-8.json` and the version 7
fixtures stay frozen.

**Version 9 (#246).** A `stores` member names the folder with the plugins' stores
([ADR 0096](0096-one-rename-per-save.md)). An older engine would open the workspace with other
stores or none, so the format version goes up. `fixtures/version-9.json` stays frozen.

**Version 10 (#865).** An owner may be `{"node": id}`
([ADR 0098](0098-nodes-own-nodes.md)). An older engine would call the file damaged, so the format
version goes up. The writer writes `fixtures/version-10.json`.

## Amendment: the newest rows at a fixed bar width (#851)

A chart showed every row or a fixed range of times. An app couldn't open one on its recent bars at
a readable width, and a chart the user zoomed stopped following: the next bars came in past its
right edge.

**The range.** `Chart::range`, a `ChartRange`, replaces `Chart::viewport`. `All` is the old `None`,
`Fixed` is the old `Some(viewport)`, and `Latest` is new. A `Latest` holds the pixels from
one bar to the next and the room to the right of the newest bar, in bars. It says how to find the
range and holds no times. The options above refused a follow flag beside a range because the two
can disagree, and one enum can't.

`ChartView` works the times out from the rows and the plot's width each time it draws or takes
input. So new bars, older history and a resize leave the `Chart` as it was, and with it what
`Windows::saved` gives, and none of them causes an autosave. A forming bar leaves the range of
times as it was too, so only the series that read it draw again. A new bar moves the range, which
draws the chart's series again, as it does on a chart that shows every row.

**The bars.** The rows of the series the crosshair snaps to say which bar is the newest and how
much time one takes, so an indicator drawn ahead of the price doesn't pull the chart along. The
time per bar is worked out from the last 50 gaps between rows. It should stay the same as rows come
in, or the chart would change its scale by itself. With fewer than ten gaps it is the most common
one, so it can change in a chart's first rows. After that, each kind of gap has its rule:

- Gaps of about one length, where the longest is at most half as long again as the shortest, are
  each one bar: months, quarters, or days around a clock change. The most common one is taken.
- Otherwise, a length is common if more than a fifth of the gaps have it. If at least three fifths
  of the gaps have a common length, the bar is the shortest common one. The longer ones are nights
  and weekends, and the rest are odd rows, such as the ones a lunch break or a half day makes.
- Otherwise bars are missing by chance, as in a market that seldom trades. The gaps are multiples of
  the bar, so it is their greatest common divisor.

A chart with sessions counts open time alone, and takes only gaps with no closed time in them if it
has any: the last bar of a day is often short, as the half hour that ends a 6.5-hour day of hourly
bars, and so is the open time to the next day's first bar.

For trades the common divisor is the unit of their times, such as a millisecond, and for bars made
by volume or range it is as small. At a bar width meant for time bars, such a chart would show a few
milliseconds, so an app opens it on every row. Once the user has moved it, it follows at the scale
they chose. Sparse time bars have the same problem if one row is off the grid, and
a smaller one after a clock change or a half day: the divisor stays small until 50 newer gaps have
pushed that row out. With fewer than two rows there is no gap, and the
chart shows every row until there is.

A `Latest` could hold the time per bar, or the app could pass it. The first would go stale when the
chart's timeframe changes, and the second asks every host for what the rows already say.

With too few rows to fill the plot, the bars keep their width and the left side stays empty. On a
plot too narrow for the room, as after a split, the newest bar is at the left edge rather than out
of view.

**Moving it.** After a pan, a zoom or a pinch, the range is `Latest` if the newest bar is still
inside it, with the width and room the gesture left, and `Fixed` otherwise. That holds for a chart
that showed every row too, and panning back to the newest bar follows it again. A drag that moves
nothing leaves the range as it was. The room is never negative, since the newest bar would then be out
of view. Home sets `All`, as before.

A `Viewport` may have a fixed y range, which `Latest` has no place for, so a range with one stays
`Fixed`. Nothing sets one today: the axes have their own.

**Several charts.** Link groups share the crosshair and the symbol, not the range (ADR 0051), so
linked charts each follow their own newest bar at their own width. A chart's panes share its x
scale, so they move as one.

**Starting.** An app sets an open chart's range with `Windows::set_range`, which is no undo step.
`Windows::set_starting_range` says which range a chart gets when nobody gives it one: a chart the
shell opens or splits off, and one an undo brings back, whose range the history doesn't hold. It is
`All` until the app sets it.

A chart whose symbol or timeframe changes goes to the starting range if it was on a `Fixed` one,
since the new rows may not reach those times, or may fill them with thousands of bars. So a new
symbol or timeframe opens on its recent bars, as achart-app asks, and a user who compares symbols at
one date pans back in each. A `Latest` chart keeps its width, which the user may have picked, and
shows the new rows at it. A new timeframe on bars less than a pixel apart is the exception, and that
chart starts over too: bars that close can't be told apart, so nobody picked the width to read them
at.

`Windows` keeps the symbol and timeframe each chart's range belongs to and compares them with the
graph's, in every window, when one draws or takes input or the windows ask for older rows
([ADR 0100](0100-when-the-desktop-asks-for-older-rows.md)). That covers every way they change: its own
calls, `Host::open_entry`, a linked chart, an undo and a redo. An edit that is taken back before the
next of those, as when a source refuses the symbol, moves nothing.

**The label gutters.** How many bars fit depends on the plot's width, which depends on the widest
value label, which depends on the bars in view. A measured draw lays its panes out again when the
gutters change under a `Latest` range. A gutter grows at once, so the second pass settles
most draws. A gutter that shrinks, which takes 30 narrower frames, can bring wider labels into view
and grow back, and the third and last pass settles that.

**The format.** A `Latest` is written in `viewport` as `{"bar_width": 7.5, "room": 4.0}`; `null`
and `{"start", "end", "y"}` keep their meaning, so a saved chart opens as it was. The version stays
9. An engine from before this change finds no `start` in the object, shows every row, and reports
`ReadWarning::Viewport`, and its next save writes `null`. It loses the bar width and nothing else,
which doesn't justify refusing the file. A bar width or room that doesn't fit is reported the same
way.

Ranges stay out of the undo history, as viewports did.

## Consequences

- `Chart::viewport` is an `Option` (a `ChartRange` in `Chart::range` since #851), `Workspace` has `windows` and `shells` in place of `layout`,
  `Host::save_workspace` takes `&[SavedWindow]` and `Opened` has `windows`. `ChartView` loses
  `viewport` and `set_viewport`, and its drawing and input methods take a `Chart`.
  `ChartWindow::layout` and `ChartWindow::focus` return an `Option`.
- `Windows::open` draws the `Chart`'s viewport, so an app that passed a placeholder range now
  sees that range. It passes `None` to show every row.
- The layout nests two levels deeper in version 5, inside `windows` and the window's object. A
  chart inside `ChartLayout::MAX_DEPTH` splits nests 58 levels deep, within the parser's 64, so
  every layout the engine builds still opens.
- The demo saves its windows on Ctrl+S and opens them on start. A range the user moved to comes
  back as saved, and since the walk dates bars by the clock, it shows the earlier run's time
  until Home.
- Since #334, reopening a workspace opens each window where it was and as large, maximized or
  full screen if it was. `SavedWindow` gains `frame`, so code that builds one field by field
  adds it or uses `SavedWindow::new`.
- Version 7: a layout's ids are the graph's. `ChartLayout::single` and `split`, `ChartView`'s
  drawing and input methods, `Windows::open`, `move_chart`, `close`, `set_symbol`, `receive`
  and `restore` change shape, and `Moved` goes. A version 5 or 6 file opens with new chart ids
  for its layouts unless they pair with the graph's, and the graph's charts no layout shows are
  reported in `Opened::unshown` until the app puts them in a window. An app passes the app edits
  of every undo and redo through `Windows::walked` before it applies its own.
- Drawings (#421): `Drawing` gains `placement`, `Graph::add_drawing` returns a `Result`,
  `Loaded` gains `dropped_drawings`, `Workspace::drop_missing_panes` returns `MissingPanes`,
  `Opened` gains `dropped_drawings`, `Editor::handle` and `Editor::draw` take a `Plot`, and
  `Editor::captured` is new. The desktop and the web build don't draw drawings yet, so no app
  changes with them. After a reload, an undo that puts a drawing back draws it on top
  (ADR 0045); closing a chart now removes its drawings, so this happens more often.
- `HistoryDropped::Mismatched` has the counts of the steps cut, and a load keeps the steps
  before the first that doesn't fit where it dropped the whole history. A pre-#421 file whose
  steps to undo take back opening the chart its drawings go on loses those steps and the older
  ones, and the report says how many.
- Theme layers (#458): `SavedWindow` loses `theme` and `chart_themes` and `WindowsError` its
  `NoSuchChart`, and `Windows::set_window_theme` and `set_chart_theme` take the host. An engine
  from before #458 that opens a newer file keeps its theme layers and saves them again, though it
  doesn't draw them.
