# 0065: Series live in the graph, and series plugins keep a copy of their rows

- Status: accepted, amended by [ADR 0066](0066-windows-in-workspace-json.md) (a chart-layout app
  edit carries no viewports), by [ADR 0070](0070-performance-budgets.md) (the frame budget), by
  [ADR 0073](0073-settings-types-in-core.md) (series take `achart-core`'s `Settings`), by #688
  (a chart's type: switching the series that draws its prices to another kind), by
  [ADR 0095](0095-series-commands.md) (the host derives commands from a series' settings) and by
  its own amendments for [#693](#amendment-a-removed-series-plugin-keeps-its-series-693) (a removed
  series plugin keeps its series) and [#831](#amendment-a-series-main-value-831) (a series' main
  value)
- Date: 2026-12-12
- Issue: #270

## Context

DESIGN §6.1 lists a `series` role, "renders a dataset as marks", but `Role` in
`crates/achart-abi/src/manifest.rs` has only `Compute`, `Sink` and `Tool`. Every series is native:
the line, area, baseline and histogram in `achart-series`, and the candles, OHLC bars, markers
and volume profile in `plugins/market-series` (ADR 0030). Each is a plain function from a
dataset and two scales to draw commands, and the desktop host's `ChartView` calls `line` for
each `Plot` the app gives it. The app's first-party series must be WASM plugins that a user can
replace (the app's VISION §3), starting with `chart.candles` and `chart.line` (achart-app #19).
First-party series plugins take these role-prefixed ids, as the app names its plugins, rather
than the `achart.*` ids of the engine's compute and tool plugins: a series' kind is its plugin's
id, and a saved workspace stores the kind (#291, #437).

A series differs from the roles that exist in three ways. It reads datasets, as a compute node
does, but its output is a draw list that depends on the viewport, which DESIGN §4.1 keeps out of
the graph and the journal. It runs on every frame while the user pans or zooms, where a node runs
once per step. And its rows can be many: a chart holds 100,000 bars or more, and while level of
detail (DESIGN §5) bounds what a series draws, the series still reads every row in view.

Tool plugins (ADR 0048) already draw from WASM. A tool is stateless: each call gets the
drawing's state and a `Frame`, the plot's scales, and returns commands and hit shapes. Drawings
live in the graph as host edits, the tool's kind and its state as bytes the core doesn't read, so
one undo walks back through drawing and node edits alike (ADR 0038). Themes reach a plugin's
commands as token names the host resolves (ADR 0039), including tokens the plugin declares
(ADR 0060) and the surface-relative paints of ADR 0061.

Six things aren't settled: where a series lives and how it is bound to the datasets it reads,
how its rows reach it, how it draws, what runs per frame and what per data change and what that
may cost, how hit-testing and the crosshair reach it, and its settings.

## Options

Where a series lives:

1. **A graph node that also draws.** It would have input ports like a sink, and answer a draw
   request outside the step. The graph already delivers changes to nodes, checks connections,
   saves nodes and takes edits back. But settings are fixed when a node is created (ADR 0008),
   so a colour change replaces the node and resends every row: a reset of 100,000 bars is about
   5 MB of MessagePack. Backtests and replays would run every renderer too.
2. **App state in the chart**, as the panes are (ADR 0018). Looks stay out of the journal, but
   the app has two histories. Adding RSI adds a node and a line in a new pane, and an undo would
   take back the node and leave the line bound to nothing, which ADR 0038 avoided for drawings
   by putting them in the graph.
3. **In the graph as host edits, as drawings are.** A series is a kind, its settings as bytes
   and the outputs it is bound to. The graph keeps it without reading the settings, records its
   edits in the journal and the history, and queues the changes of the outputs it is bound to.
   A settings change is an edit that keeps the rows where they are.

How the rows reach a WASM series:

1. **Each draw carries the rows in view.** The plugin keeps nothing. Zoomed out on 100,000 bars
   that is about 4.5 MB per frame per series, 270 MB a second at 60 frames.
2. **The plugin keeps a copy of each input, fed by changes**, as a compute plugin's SDK keeps
   its inputs (DESIGN §4.4). A frame then sends the scales and the settings, and a new bar sends
   one row.

How an axis fits the series on it:

1. **The series declares the columns it spans**, such as a candle's high and low, and the host
   reads them from the graph's datasets, as `SeriesValues` does today.
2. **An extent request each frame.** The plugin could fit values it computes itself, at the
   cost of a second call per series per frame, and every series on an axis must answer before
   any of them can draw.

Which edits to the user's arrangement reach the undo history:

1. **They stay outside it**, as ADR 0018 left them. Undoing "add RSI" takes back the node and
   its series and leaves an empty pane, or a pane that names a series the graph no longer holds.
2. **The history keeps app edits as bytes it doesn't read.** The app records a pane edit, or a
   chart-layout edit, in the same group as the graph edits it goes with, and an undo hands the
   app's part back for the app to apply. Where a series is shown is part of the series, so its
   add and remove carry it.

## Decision

A series lives in the graph as host edits and carries where it is shown; its plugin keeps a copy of
its rows, fed by changes; it declares the columns its axis fits; and one rule says which UI state
the history keeps.

### Series in the graph

A `Series` is a kind, settings as bytes, the outputs it reads, one `OutputPort` per input, its
owner and its placements, where it is shown. `Graph::add_series`, `set_series`, `remove_series` and
`move_series` are host edits that the journal records and the history takes back with their
inverses, as drawings' edits are. `set_series` replaces any of the settings, the bound outputs and
the placements. The graph gives each series a `SeriesId`, counting up and never reused, which moves
from `achart-view` to `achart-core` as `DrawingId` did, and the view re-exports it. A save keeps
the series with their ids, since hit targets and the app name them by id, and a load gives each its
saved id; `workspace.json` saves them in format version 6, which gathers the format changes of
[ADR 0062](0062-layered-settings-presets-and-sharing.md) to this one in one bump (#296, with #315,
#317, #325, #326 and #327). A series
whose kind the app doesn't have stays in the graph and is saved, as a drawing does. A series has an
owner under [ADR 0062](0062-layered-settings-presets-and-sharing.md)'s rules, a chart, a window or
none, which the host sets when it adds the series. Its settings resolve from
[ADR 0062](0062-layered-settings-presets-and-sharing.md)'s layer stack by its owner alone, however
many placements it has, and the series holds the result; an edit to a layer makes a `set_series`
for each series whose result changed, in the same undo step.

(Amended by #652.) A native series kind has a settings stack too. The desktop host takes its
schema from `Series::settings` when `Host::add_native_series` adds the kind, so its series get the
layers, your defaults, forms and resets a series plugin's do, and `Host::settings_schemas` lists
it. A series plugin that declares no schema still has no stack.

The graph doesn't run series, so a replay or a backtest ends with the same series and draws
nothing. It queues for each series the changes of the outputs it is bound to, and
`Graph::take_series_changes` hands them to the host, one list per input. A new series starts
from a reset of each input, and so does one whose bound outputs changed. Once a queue holds more
rows than its output, it turns into a reset, so a series on a hidden chart costs at most a copy
of its rows. `Graph::reset_series` asks for the same: the next take is a reset of every input.
An input bound to an output with no dataset, such as one of a removed node, has no rows, and the
series isn't drawn until every input has some. The host drains the queues of native series too
and drops what it takes, since a native series reads the graph's datasets.

A settings drag, such as a colour picker held down, makes one edit. While the drag lasts the host
draws the series with the draft settings, which every Draw carries anyway, and on release it makes
one `set_series`, as the editor makes one edit per drawing gesture (ADR 0038).

### Placements

A placement is a chart, a pane and an axis, by their ids, and a series may have several, such as
one in each of two charts. The graph checks a placement's chart, which it holds under
[ADR 0062](0062-layered-settings-presets-and-sharing.md), and keeps the pane and axis without
reading them, since panes are app state (ADR 0018). A pane draws the series placed in it in the
order the graph lists them, which is id order unless `Graph::move_series`, a host edit, moved one,
so volume on a hidden axis can sit under the candles. Since the placement is part of the series,
the undo of an add or a remove takes the pane's entry with it, and no pane names a series the graph
doesn't hold. Removing a chart clears that chart from every series' placements with `set_series`,
and removes the series the chart owns, in the same group. A load drops and reports a placement
whose chart or pane doesn't exist.

### What the history holds

This is the one rule for which UI state is undoable, which
[ADR 0062](0062-layered-settings-presets-and-sharing.md) and [ADR 0064](0064-shell-role.md) follow.

- **Typed graph host edits** hold what the graph must check, cascade on removal or resolve
  settings from: nodes, wires, drawings, series, charts, which windows exist, owners and settings
  layers.
- **App edits** hold the user's edits to an arrangement the engine doesn't read: the pane layout,
  the chart layout's split tree and its divider shares, and link-group membership. The app
  records each in the same group as the graph edits it goes with. A drag, of a divider or a pane's
  height, is one edit on release.
- **Outside the history** is view state alone: the viewport, the crosshair, focus and the
  keyboard's target, scroll positions, window geometry, whether a panel is shown, and a shell's
  private state.

`Graph::app_edit` records two byte strings in the open group, one that applies the edit and one
that takes it back, which the graph doesn't read. The journal records them only as marks for the
history, and a replay applies none, since app state changes no output. `undo` and `redo` return
the app edits of the step they walked, in the order to apply them, and the app applies them. Pane
edits return what they replaced (ADR 0018), and chart-layout edits use a clone from before and
after (ADR 0051), without the charts' viewports
([ADR 0066](0066-windows-in-workspace-json.md)); either gives the bytes the app records. Adding RSI is one group: a new pane, the
node, its connection and its line series placed in the pane, and one undo takes all four back.

A chart's symbol and timeframe are graph host edits under
[ADR 0062](0062-layered-settings-presets-and-sharing.md). A symbol change puts the source replaces
and the `set_series` rebinds it makes in the same group as the symbol edit, so an undo puts the
chart's label and its series' data back together. A symbol change that reaches charts in other
windows over `symbol.1` (ADR 0052) joins the group of the edit that caused it.

### Binding

A series' plugin answers three calls. **Bind** takes the settings and returns what the series
reads: a schema for each input, with the columns, key type and tags it needs (DESIGN §6.2); the
columns its axis fits, each an input and a column, and values the axis must include, such as a
histogram's base of 0; and the values a legend shows at the crosshair, each an input, a column,
a label and a paint. The host checks each bound output's schema against the input's with the rule
a connection follows, after each Bind and after each edit that changes the schemas, and reports a
series whose inputs don't fit and doesn't draw it. **Feed** takes the changes on each input
since the last Feed, which the SDK applies to its copies; the host sends only the key and the
columns Bind declared. **Draw** takes the settings and a frame and returns commands and hit
shapes. The series' first input is its main one, and its hit shapes name rows of it.

Settings ride on every Draw, so the plugin is a function of its settings, its rows and the frame,
as a tool is a function of a drawing's state and the frame. A settings change costs a Bind and a
Draw. The host sends rows again only when Bind returns other input schemas.

A series has no permissions, no services and no commands, and gets no Init or Update, so its ABI
version is checked from its manifest, as a tool's is. The host refuses every host call a series
instance makes, so its rows can't leave the app, and the licence record of DESIGN §8 doesn't
apply.

Native series implement the same calls. `achart-series` gets a `Series` trait with `bind` and
`draw`, which the line, area, baseline and histogram implement, and `achart-market-series`' four
series implement it too.

The role covers charts whose x-axis is time. A series' main input is keyed by time, and its other
inputs may be keyed by anything, as a volume profile keyed by price is. Charts keyed by something
else, such as depth, point and figure or a footprint's price ladder on its own axis, need a frame
with another x scale and a viewport that isn't a range of times, and are filed below.

### The frame

Tools and series take the same `Frame`, which moves from `achart-tools` to `achart-view`: the x
scale, a time scale or a session-time scale (DESIGN §5), and the y scale of the series' axis,
linear or log. A series needs the session-time scale on a chart that hides closed periods, and a
drawing on such a chart does too, which ADR 0038 left for later. The frame gives the plot's pixels
through its scales' spans, which a series drawn at the plot's edge, such as a volume profile of
the visible range, needs.

A session-time frame carries the sessions from the earliest time the call may map to the latest,
and the session time of the first one's open, so every time it maps lands where the host's own
scale puts it. For a series that range runs from its main input's last row before the visible
range to its first row after it, the rows a line draws to past each edge. For a tool it is the
range of rows the chart has loaded, since the host can't read a drawing's state to find its
points. Native series and tools draw from the same frame, so a plugin build matches its native
one to the bit. A session costs 18 bytes, so ten years of trading days is about 45 KB per call.

### What crosses the ABI

`Role::Series` is tag 3 in the manifest. The role adds three requests and three responses, numbered
after the tool role's, and reserves those tags; the panel and shell roles of
[ADR 0063](0063-panel-role-and-achart-ui.md) and [ADR 0064](0064-shell-role.md) take the tags after
them:

| Message | Encoding |
|---------|----------|
| Bind request | `[6, settings: bin]` |
| Feed request | `[7, inputs: [[change, ...], ...]]` |
| Draw series request | `[8, settings: bin, frame]` |
| Bound response | `[7, inputs: [schema, ...], fit: [[input, column], ...], include: [f64, ...], legend: [[input, column, label, paint], ...]]` |
| Fed response | `[8]` |
| Series drawn response | `[9, commands: [command, ...], shapes: [[row, shape], ...]]` |

Schemas and changes are encoded as the compute role's Ports and Update encode them, and commands,
paints, lengths and shapes as ADR 0048 encodes them, with ADR 0060's plugin tokens and ADR 0061's
raised and surface paints. A frame is `[x, y]`. The x scale is `[0, start, end, pixels]` for a
time scale or `[1, start, end, pixels, origin, sessions]` for a session-time scale, whose
sessions are `[open, close]` pairs and whose origin is the session time of the first one's open.
The y scale is as 0048 encodes it. The decoder builds the scales with their constructors, so a
frame that breaks a scale's invariants doesn't decode.

The tool role's frame becomes this one, a change to messages that tool plugins already answer. The
series role's messages go to series plugins alone, so on their own they wouldn't raise
`ABI_VERSION`; the role ships with the frame in ABI version 11, the one after today's 10, which
also carries 0060's plugin tokens, [ADR 0062](0062-layered-settings-presets-and-sharing.md)'s
settings section, the clip command (draw-command tag 5), the rectangle outlines of #389
(`StrokeRects`, tag 6) and the panel and shell roles of
[ADR 0063](0063-panel-role-and-achart-ui.md) and [ADR 0064](0064-shell-role.md) (#314). Tool plugins
need that version anyway for 0061's renamed tokens.

`series_plugin!(SERIES, id = "...", settings = SETTINGS)` exports a series. The SDK answers Feed
by applying the changes to its copies, and Bind and Draw by calling the series with the copies,
so a series' author writes `bind` and `draw` and nothing else. `answer_series` answers each
request the way the export does, so a plugin's tests run natively.

### How it draws

A series draws with the theme's tokens, so a theme change redraws its last commands without
calling it (ADR 0039). The candle series uses the candle tokens of ADR 0061, the line series
`color.series-1` and `dash.series-1` unless its settings name others, and a series may declare
tokens of its own under ADR 0060, such as a volume profile's point of control. A colour
or line-style setting may name a token, such as `{color.series-2}` or `{dash.series-2}`, under
[ADR 0062](0062-layered-settings-presets-and-sharing.md).

The host draws a series' list on the chart's surface step, 0 in ADR 0061's ladder, inside a clip to
its pane, with the clip and translate command of #290, draw-command tag 5. A series may send clips
of its own, which intersect the host's, so it can't draw outside its pane. Within a chart the host
draws each pane's series in the graph's order, then the drawings, then the crosshair.

A series doesn't get the locale or the display zone, and may not format numbers or times: its
text comes from its data and its settings, such as a marker's label. Axes, legends and tooltips
are the host's, and format with the locale (DESIGN §4.1), so a locale or zone change redraws them
and calls no series.

### Per frame and per data change

| When | What the host does | What crosses the boundary |
|------|-------------------|---------------------------|
| A step changed a bound output | Nothing until the series is next drawn | Nothing |
| Before drawing a frame | Takes each on-screen series' changes and Feeds them | The changes: one row for a forming bar, every row for a reset |
| The frame, the series' rows or its settings changed | Draws it | The settings and the frame in, the draw list and shapes out |
| Nothing changed for the series | Draws its last list again | Nothing |
| The crosshair, the theme, the locale or the zone changed | Draws the crosshair and axes, or resolves the tokens again | Nothing |

The host keeps one draw list per placement of a series, since each has its own frame.

Level of detail bounds the draw list. A candle is about 45 bytes of commands and 30 of hit
shape, so a plot 2,000 pixels wide answers with at most about 150 KB. A line keeps up to four
points per pixel column, about 85 KB of commands for the same plot and 240 KB of segments to
hit. A frame on a time scale is a few dozen bytes, and the settings as many as the series has.

A reset of 100,000 bars with six columns is about 5 MB, and crosses when a series is bound,
rebound or reloaded, or after its queue turned into a reset. The host sends a reset in Feeds of
at most 1 MB each, the first a reset and the rest revises of no rows at the end, each with the
fuel of one call, so a large reset never needs more fuel than a small one. Each series instance
gets the memory limit the app sets, 256 MiB unless it sets another: about five million bars of six
columns, with room for the draw list.

### The budget

On the machine this ADR was written on, the native candle series drew 1,000 bars in view out of
100,000 in 0.08 ms, 100,000 in view in 1.0 ms, and 1,000,000 in view in 9.0 ms, all in a plot
2,000 pixels wide. The series of one chart together get 8 ms of a 16.7 ms frame. A chart is
expected to show four series, candles, volume and two indicator lines, so each series' Draw gets
2 ms, with encoding and decoding on both sides. A plugin series is checked against its native
build in the same run: with 100,000 bars in view, its Draw may take at most twice the native
series' time, which on the numbers above is the 2 ms. A million rows in view exceeds the budget
natively already, because `pixel_columns` visits every row in view; a level of detail that merges
blocks of rows ahead of time is filed below.

The host times each Draw with the clock the app gives it, as the meter times a node (DESIGN §4.4),
outside the journal, and reports a series whose Draw goes over its budget in 60 frames running.

### Failures

Each Bind, Feed and Draw gets the same fuel the app sets, so a series that loops stops at the
same point every time. As in ADR 0048, an error the plugin returns or an answer that doesn't
decode fails only that call, while a trap or running out of fuel fails every later call, and the
app loads the plugin again. A failed Draw leaves the series undrawn, and the host doesn't call it
again until something it draws from changes: its frame, its rows or its settings. The host reports
the failure once, and again only when the message changes or after a Draw that worked. A failed Feed of any kind leaves the copies in a state the host doesn't know, so the
host calls `Graph::reset_series` and the next Feed is a reset of every input. A reload Binds the
new instance and Feeds it a reset. After three reloads of one series in a session the host stops,
reports the series as failed and draws nothing for it until the user reloads it.

### Hit-testing and the crosshair

Each shape in a Series drawn response names a row of the main input, and the host tags it with
the series' id as `Target::Series` for `hit_test` (ADR 0033). The host drops a shape whose row is
at or past the main input's length. A mark that merges several rows, such as a candle zoomed out,
names the last of them, the latest value it shows. A bar that shows one row's value, such as
a histogram's tallest bar in a pixel column, names that row. Shapes come with every Draw, so a
pointer move hit-tests against the last list.

The crosshair doesn't reach the series. The host builds it from the main input's key of the
series the chart snaps to, which the app picks, usually the first series of the top pane, and
reads each series' legend values at its row from the graph's datasets, with the as-of rule for
the other series (DESIGN §4.1). The series draws nothing for it.

## Consequences

- `HostEdit` gains four series edits and the history app edits. `SavedGraph` gains the series, and
  `SavedEdit` the series edits and app edits, so the history saves them; `workspace.json` version 6
  holds both. The desktop host's `Plot` is replaced by series in the graph.
- Every series is drawn the same way, native or plugin, and a plugin build of a native series can be
  checked to draw the same commands and shapes to the bit, as the trendline is (ADR 0048).
- A series reads only its bound outputs, and an axis fits only the columns it declares. A series
  whose marks go past its columns, such as bands it computes itself, either has a compute node make
  them as columns or sits on an axis with a fixed range.
- A series doesn't see the crosshair or the pointer, so it can't highlight the bar under it. That
  would be a new field in the frame and a new ABI version.
- A series can't write a price or a date on the chart, such as a volume profile's point of control
  as text. A host label next to the mark, or the locale in the frame, would be a later decision.
- Each series instance holds its own copy of its rows: candles and volume on the same bars hold two.
  A million bars of six columns is about 48 MB.
- The SDK's copies are how a future tool can read bars, for snapping a drawing to a high or low
  (DESIGN §9): a tool would bind inputs as a series does.
- `achart-abi`, `achart-host` and `achart-sdk` may depend on `achart-series`, which depends on
  `achart-core`, `achart-draw` and `achart-view`, all three already under them.
- This amends ADR 0018 (series carry their placements, and pane edits join the history as app
  edits), ADR 0035 and ADR 0045 (the saved graph and the saved history gain series and app edits),
  ADR 0051 (chart-layout edits join the history as app edits), ADR 0033 (a series' shapes name rows
  of its main input) and ADR 0048 (the frame moves to `achart-view` and gains the session-time
  scale), and DESIGN §4.1, §4.2, §4.4, §4.6, §4.7, §5, §6.1, §6.2, §7 and §11 to match.
- The work is filed as issues:
  - #285: series in the graph, their owners, their edits, the changes queued for them and
    `reset_series`;
  - #315: saving series and their edits in `workspace.json` version 6;
  - #316: placements, and panes that draw the series placed in them;
  - #317: app edits in the undo history, for pane, chart-layout and link-group edits;
  - #286: the `Series` trait in `achart-series`, implemented by the eight native series;
  - #287: the frame in `achart-view` with the session-time scale, for tools and series;
  - #288: the series role's messages, `PluginSeries` and `series_plugin!`;
  - #318: chunked resets, the reload limit and the memory limit for series;
  - #290: a clip and translate command, which the host puts around each series;
  - #291: the candle and line series built as plugins, checked against the native ones;
  - #292: `ChartView` drawing the graph's series in panes, with the budget above checked;
  - #293: a level of detail that draws a million rows in view within the budget;
  - #319: level of detail on the session-time scale;
  - #320: series on charts not keyed by time.

## Amendment: a chart's type (#688)

The app's toolbar switches a chart between candles and a line, as other charting apps offer
bars, candles, line and area. No call changed a series' kind: a shell or a command could remove
the candles and add a line, two edits whose undo is two steps and which drop the series' id, its
place in the order and its own settings.

**Which kinds are chart types.** A loaded kind of series is a chart type if, bound with its
schema's defaults, it reads one input keyed by time and only price columns of it: `open`,
`high`, `low` and `close`, at least one. The host binds each kind once when the app adds a
native kind, loads a series plugin or reloads one, and keeps the answer. So `chart.candles`
(the four prices), `chart.line` and the area and baseline (`close`) are chart types, and a
volume histogram (`volume`) or a volume profile (keyed by price) isn't. A plugin declares it by
what its Bind answers, which it already does for the host to check its inputs; a manifest field
would be a second statement of the same thing that could disagree with the first, and would
change the manifest's layout and every native kind's registration.

**Which series a chart's type is.** A chart's price series is its first series, in the graph's
order, whose kind is a chart type, and the chart's type is that series' kind. Volume moved under
the candles doesn't count, since a histogram of volume isn't a chart type. A line of an
indicator moved under the candles would, which the order makes the user's choice.

**The edit.** `Host::set_chart_type(chart, kind)` gives the price series the new kind with
`set_series`, in one undo group with the removal of the series' own settings layers, so one
undo puts back the kind, the settings and the layers exactly. The series keeps its id, its place
in the order, its inputs, its owner and its placements.

Its settings become what the new kind's
stack resolves to for its owner, with the values of its own layer for every symbol and timeframe
on top; of those, the ones the new kind's schema has a field for, and that fit it, move, such as
the colour a line and an area share, and the rest go, with its own layers for a symbol or a
timeframe. Your defaults reach it through the workspace's copy, as for a series the app adds.

The host refuses, making no edit, a kind it hasn't loaded, a kind that isn't a chart type, and a
kind whose Bind with those settings doesn't fit the outputs the series is bound to, such as
candles on a dataset of closes.

**The shell's call (amends [ADR 0064](0064-shell-role.md)).** Set chart type, host call 36,
`[36, chart, kind: str]`, with the kind a plugin id, makes the edit. Calls 34 and 35 are the
command state and the clipboard write that other roles make, so the shell's calls continue
after them. The app answers Malformed when the chart doesn't exist, when it has no price series,
and for each refusal of the host's above. It is in `ABI_VERSION` 11, which still
gathers layout changes before the ABI is published (DESIGN §6.5).

**The command (follows [ADR 0078](0078-toggle-command-state.md)).** `Host::chart_type_commands`
lists an app command for each chart type, `chart.type.` and the kind, titled with its display
name, undoable and a toggle, which the app adds to its own commands and runs on the chart the
user works in with `Host::run_chart_type_command`. The host keeps their states rather than the
app: the app names the chart whose type the menus mark with `Host::set_command_chart`, and the
command of that chart's type is on and the others off. The host works the state out from the
graph each time it lists commands, so the mark follows an undo as well as the switch.

- A chart has one type, the kind of its price series. A chart whose prices two series draw, such
  as candles over an area, switches the first.
- The toggles mark one chart, as ADR 0078's states are one per command, so the app moves the
  mark when the user moves to another chart.
- Implementation: #688, in `achart-abi` and `achart-desktop`.

## Amendment: a removed series plugin keeps its series (#693)

`Host::unload_plugin_keeping` unloads a series plugin while its series stay in the graph with
their kind, settings and placements, undrawn, and a save keeps them. Loading the plugin again
drops the series instances of that kind, so each starts again on the next frame
([ADR 0059's amendment](0059-plugin-installs-and-grants.md#amendment-removing-a-bundled-plugin-keeps-the-users-work-693)).

## Amendment: a series' main value (#831)

The corner readout showed the first value of a series' legend. For candles and OHLC bars that is the
open, so the readout gave the last bar's open as the price and the change from one open to the next.
The last-price line (#827) also needs one value per series, and it should match the readout.

`Bound::main_value` picks it from the legend: the value of a column named `close`, or else the first
value. Candles and OHLC bars give their close, and a line or a histogram its one value. The web
build's crosshair event, which sends one value per series, reads it too. A series plugin follows the
same rule: it shows a `close`, or lists its main value first. A field in Bind's answer would let a
plugin name any value, but it changes the ABI's layout, and no series needs one yet.
