# AChartEngine — Design

Status: **draft**. Brainstormed 2026-11-25. Implementation has started; see `crates/` for the engine and `plugins/` for the first-party plugins.

Terms are defined in the [glossary](GLOSSARY.md).

## 1. Vision

AChartEngine is a charting engine for anything that produces data over a dimension: stocks, crypto, server metrics, sensor data, sports odds, and more. It is written in Rust.

The **engine** and the **tool** built on it are strictly separated, and everything above the core can be extended. Indicators, data feeds, trading bots, drawing tools, UI panels and even whole UIs are plugins that anyone can write. Our own app, AChart, is built mostly from the same plugin API that third parties use.

## 2. Principles

1. **The core is headless.** It knows nothing about windows, GPUs or OSes. It outputs data and draw commands.
2. **First-party code has no special access.** If our app needs a hook, the hook goes into the public plugin API.
3. **Nothing assumes markets.** Market concepts (sessions, tick sizes, orders) live in plugins and optional crates, not the core data model.
4. **Deterministic by construction.** The same inputs always produce the same outputs, bit for bit.
5. **Plugins can't harm users.** Plugins are sandboxed and get only the permissions they declare and the user grants.
6. **Clever only where it pays.** Choose the simple solution unless it clearly fails a requirement. Document every non-obvious mechanism and why the simple version wasn't enough.
7. **Don't break published plugins.** The plugin API is versioned, and contracts are designed to grow without breaking (see §6).

## 3. Decisions

| # | Topic | Decision |
|---|-------|----------|
| D1 | Platform | Headless core with frontends as adapters. The desktop host and our app are **native desktop only**. Core and plugin host must **still compile to `wasm32`** (checked in CI) so a web or embedded frontend stays possible. The WASM runtime and the real I/O are per platform ([ADR 0005](adr/0005-split-host-from-runtime.md)). A web build of the same crates draws with Canvas2D in a browser, first without the plugin host and then with it ([ADR 0068](adr/0068-lite-web-build.md)). |
| D2 | Extensions | **Sandboxed WASM plugins.** |
| D3 | Product | The engine plus a public **desktop host** (`achart-desktop`) with a small demo. Our app, AChart, lives in its own repo (`TJKDev1/achart-app`), is licensed GPL-3.0 with an exception for plugins of any licence, goes public before its first release, and uses only the public API ([ADR 0023](adr/0023-open-app-and-desktop-host.md)). Code goes in the engine when a second app on the engine would otherwise write it again, which includes every name a plugin reads or draws with, since a plugin runs in any app. Code that decides how AChart looks or which markets it trades on goes in the app. When neither test settles it, the code starts in the app and moves to the engine once a second app needs it. |
| D4 | Data model | Generic **columns + scales**. Time series is only the most common case. The x-axis is not always time. |
| D5 | Plugin UI | **A canvas of draw primitives is the base layer.** A declarative **widget library** is an optional layer that draws onto that canvas. Frontends only implement primitives. |
| D6 | Composition | A **typed dataflow graph** for data, plus a **service/event bus** for commands, UI events and plugin-provided services. |
| D7 | Updates | A **streaming-first** contract (`append`, `update_last`, `revise`, `reset`). An SDK helper lets simple plugins do a full recompute instead. |
| D8 | Determinism | Backtests and replay are **bit-for-bit reproducible**. |
| D9 | Security | Plugins **declare permissions**, the user approves them, and the host enforces them. |
| D10 | License | Open source, **MIT OR Apache-2.0** (dual). Plugins may use any license. |
| D11 | Bindings | **Python bindings (PyO3) early.** They also test that the core API is clean. |
| D12 | Scope | Every capability in §9 stays possible. Nothing is cut, but only the v0 test versions (§10) get built at first. |

## 4. Architecture

```
┌──────────────────────────────────────────────────────────────────────┐
│ Desktop host + apps (native)  Python (PyO3)        CLI / headless    │
├──────────────────────────────────────────────────────────────────────┤
│ Frontend adapter: wgpu + winit — rasterizes draw lists, sends input  │
├───────────────────────────────────┬──────────────────────────────────┤
│ Plugin host: ABI, permissions,    │ View: scales · viewport ·        │
│ I/O broker, secrets, storage;     │ layout · draw lists ·            │
│ runs WASM through a runtime       │ hit-testing                      │
│ backend (wasmtime on native)      │                                  │
├───────────────────────────────────┴──────────────────────────────────┤
│ Engine core: data model · dataflow graph · scheduler · logical clock │
│ · state/undo                                                         │
└──────────────────────────────────────────────────────────────────────┘
        ▲ plugins (WASM): sources, transforms, indicators, strategies,
          brokers, sinks, series renderers, drawing tools, panels, shells
```

### 4.1 Engine core (`achart-core`) and view (`achart-view`)
- The core holds the column store, the dataflow graph, the scheduler, the logical clock and the calendar arithmetic that timestamps use.
- The view holds scales and axes, the viewport and layout, draw-list generation and hit-testing. It is a separate crate so that `achart-abi`, `achart-host`, `achart-sdk` and compute plugins don't link it ([ADR 0013](adr/0013-view-crate.md)). Today it has the scales, the viewport, the panes, the chart layout, level of detail (§5), hit-testing and the crosshair, which finds the visible row nearest the cursor (given as a pixel or a time) and reads a dataset's values there, so legends, tooltips and data windows show the same numbers. Another dataset on the same chart is read at its last row at or before that row's time, the as-of rule of `Align`, so it never shows a later value. Like the viewport, the crosshair is app state the journal doesn't record.
- **Hit-testing** (`hit_test`) finds what is under a point: a series row, a drawing, one of its handles, or a control such as a trust screen's button ([ADR 0033](adr/0033-input-events-and-hit-testing.md), [ADR 0059](adr/0059-plugin-installs-and-grants.md)). Series and drawings emit shapes (discs, segments and rectangles, in the pixels of their draw commands) tagged with what they stand for, and the hit-test returns one within a tolerance in pixels, counting a shape exactly at the tolerance as hit. Controls win over handles, handles over drawings and drawings over series rows, whatever their distances, since a control is drawn over the chart and a trendline's line runs through its handles; among one kind the nearest wins, and on a tie the later shape, which is drawn on top. The search is linear over what is on screen.
- **Locale formatting** writes the numbers and times that axis labels, the crosshair and tooltips show ([ADR 0019](adr/0019-locale.md), which lists the fields). The host fills a `Locale` of plain values from the OS, the engine bundles no locale data, and `Locale::default()` is US English. `Locale::number` writes a value with its column's precision and unit (§5), in standard or compact (`1.2M`) notation, and `Locale::time` writes a time as local time in the display zone. When clocks go back, one local hour happens twice. For the crosshair's time and tooltips the app calls `Locale::unambiguous_time`, which adds the UTC offset to a time of day the zone shows twice: `02:30 +02:00`, then `02:30 +01:00` (#160). The offset is the only mark it can add, since the engine bundles no zone names such as `CEST`. Axis ticks keep the shorter labels: two ticks in a repeated hour share a label, and their positions on the axis tell them apart. The scales' `ticks` take the locale, since a tick's label depends on its step.
- The **viewport** is a visible range of keys plus a y range that is either fixed or fitted to the visible rows. It is plain state the app owns and saves with its workspace, and the journal doesn't record it: it changes no graph output, so replays still match. Whatever it makes the app do to the graph is a host edit and is journaled like any other. When the range starts before a dataset's first row, `Viewport::older_rows_wanted` gives the time to ask its source for older rows from with `Graph::load_older`, once per first row (§6.3, [ADR 0036](adr/0036-load-older-rows.md)).
- A chart is a stack of **panes** (`PaneLayout`, [ADR 0018](adr/0018-panes-are-app-state.md)) that share the x-axis and the viewport's keys. Each pane has a height, its share of the chart's pixels, so the panes keep their proportions when the window resizes, and at least one y-axis. An axis has its own y range, fixed or fitted to the series on it: the columns each declared at Bind, over its rows in view, and the values it must include, such as a histogram's base (`AxisFit`). It puts its labels on the left, the right or nowhere, so volume can share the price's pane on a scale of its own. The viewport's own y range serves a chart with one plot. Panes and axes have ids that stay the same when others move or go, and a series carries its placements, each a chart, a pane and an axis: the layout gives the pixels of the axis's pane, and the axis gives the range to map onto them ([ADR 0065](adr/0065-series-plugins.md)). The crosshair's vertical line crosses every pane, and its value comes from the pane under the cursor (`pane_at`). Like the viewport, the layout is app state the journal doesn't record. The app saves its panes with the workspace and builds the layout again from them. An edit returns what it replaced or removed, so it can be taken back; a dragged divider is set back with the two old heights.
- A window holds several charts in a **chart layout** (`ChartLayout`, [ADR 0051](adr/0051-chart-layouts-and-link-groups.md)): a tree of splits, each laying out two or more children left to right or top to bottom with a share of its area, whose leaves are charts. Each chart has its own viewport and panes and a link group. Its id, its symbol, a string the app turns into sources and the engine doesn't read, its timeframe, another such string, and the window it is in are graph state, set by host edits the journal records and an undo takes back, as is which windows exist; the split tree, the divider shares and link-group membership are app edits in the same undo groups, and the viewport stays outside the history ([ADR 0062](adr/0062-layered-settings-presets-and-sharing.md), [ADR 0065](adr/0065-series-plugins.md)). A chart without a viewport shows every row, so rows that come in later come into view, and the view sets one when the user pans or zooms ([ADR 0066](adr/0066-windows-in-workspace-json.md)). Shares work as pane heights do, so charts keep their proportions when the window resizes, and a dragged divider changes only the two children beside it. The layout gives each chart its area in pixels, finds the chart and the divider under a point, and splits and removes charts; the app records a clone from before and after an edit as an app edit. The clone leaves out the charts' viewports: applying the edit keeps each remaining chart's viewport, and a chart an undo brings back shows the newest rows ([ADR 0066](adr/0066-windows-in-workspace-json.md)). Charts in one link group follow each other's symbol (`set_symbol`) and crosshair: a linked chart marks the last of its visible rows at or before the other chart's crosshair time, the as-of rule, so a daily chart stays on the day that holds an hourly chart's hour (`Crosshair::linked`). These are plain functions, and the bus's crosshair topic carries the group and the time to other windows (§6.4). Like the viewport, the layout is app state the journal doesn't record.
- **Undo and redo** live on the graph, so plugins and apps don't each build their own (#119). Every host edit is recorded with its inverse, the edits that take it back: a connect with a disconnect and the other way round, an add with a remove, a remove with putting the node back and connecting its wires again, a replace with replacing it by the old description and connecting the wires the replace dropped, and a restart with restarting the same nodes again (see `graph/history.rs`). An undo makes the inverse edits like the host does, and the journal records them wrapped in an undo or redo mark, so a replay makes the same edits and moves the same step between the stacks. The host groups edits with `begin_group` and `end_group`, so dragging a handle is one step; groups nest, and the graph can step while one is open. An undo or a redo in an open group takes back the group's edits so far as one step, and the group stays open, so the edits after it are one step when the outermost group ends. A replay keeps the groups open too. Wakes aren't in the history, since they leave nothing to take back. Every edit can be taken back, because every node has a description to build it again from ([ADR 0017](adr/0017-every-node-has-a-description.md)). The history keeps the ports of each node an undo puts back, and the undo builds every node before it makes any edit, so one whose factory fails or builds a node with other ports changes nothing. A node it puts back or rewires starts over from a reset, as after a replace. The history survives a replay, which follows the journal's marks, and a reload, since `Graph::save` keeps it ([ADR 0045](adr/0045-undo-history-across-reload-and-replay.md)). The history keeps the latest 1000 steps to undo and to redo unless the host sets another limit, and with 0 it keeps none. Pane edits return their inverses, and the app records them in the history as app edits (`Graph::app_edit`), bytes the graph doesn't read: `apply` makes the edit and `take_back` takes it back. The graph makes a step's host edits first, and the `Walked` an undo or a redo returns holds the bytes for the app to apply after them, the `take_back`s latest first for an undo and the `apply`s in order for a redo. The app can't refuse one, so it versions its bytes and skips those it can't read. The journal records app edits only as marks for the history, and a replay applies none. Typed host edits hold what the graph checks, cascades or resolves settings from, app edits the arrangement the engine doesn't read, and view state such as the viewport stays outside the history ([ADR 0065](adr/0065-series-plugins.md)).
- **Drawings**, such as trendlines, live in the graph ([ADR 0038](adr/0038-drawings-and-tools.md)). A drawing is the kind of the tool that made it and the tool's state as MessagePack bytes, which the graph keeps without reading, as it does a node's settings. Adding one, setting its state and removing it are host edits with inverses, so the journal records them and one undo walks back through drawing and node edits in the order they were made. The graph gives each drawing a `DrawingId`, counting up and never reused, and draws them in id order, so a drawing an undo puts back returns to its place. A drawing is placed by time and value, so it stays on its bars when the view moves.
- **Drawing tools** are in `achart-tools` (ADR 0038). A `Tool` keeps no state: it creates a drawing's state at a point, drags a part of it (its body or a numbered handle), and draws it as commands plus hit shapes tagged with the part. The `Editor` turns input events into those calls, selecting with `hit_test`, and makes one graph edit per gesture, so each gesture is one undo step. The trendline is the first tool. It is native, and the same tool built as a plugin draws the same commands to the bit ([ADR 0048](adr/0048-tool-plugins.md)). Tools draw with the theme's drawing tokens, and a trendline's state may hold a colour the user picked that overrides them ([ADR 0039](adr/0039-theme-tokens.md)).
- **Series**, such as candles or a line, live in the graph as host edits, as drawings do: a kind, settings as bytes, the outputs each input reads, an owner and the placements, each a chart, a pane and an axis. `Graph::add_series`, `set_series`, `remove_series` and `move_series` change them, and a pane draws the series placed in it in the graph's order (`Graph::series_in_pane`). The app removes a pane with `Graph::remove_pane`, which takes the pane out of every series' placements and records the app's edit in one undo step. Removing a chart removes the series it owns and takes it out of the other series' placements in the same undo step. The graph queues the changes of those outputs, and the host takes them with `Graph::take_series_changes`, one list per input. A series starts from a reset when it is new or rebound, when its queue holds more rows than its output, or when the host calls `Graph::reset_series` after a failed Feed. A plugin series keeps a copy of its rows fed by these changes, so each frame sends it only the settings and a `Frame`, the scales tools take too. It declares the columns its axis fits and the legend reads, and returns commands and hit shapes that name rows of its main input ([ADR 0065](adr/0065-series-plugins.md)).
- Neither crate does I/O, needs threads or calls OS APIs, which keeps D1's `wasm32` guarantee. Both are `#![no_std]` + `alloc` ([ADR 0002](adr/0002-no-std-core.md)), so breaking that rule is a compile error. CI checks it on `wasm32v1-none`, which has no `std`.

### 4.2 Draw commands (`achart-draw`)
A small, stable set of retained primitives:
- path / polyline / rect / circle / triangles. Filled areas, such as the space under a line, are triangles the series build, which a frontend draws as they are. A general path that the frontend triangulates can come later, when something needs curves or shapes a series can't split up itself.
- **text**: the host does shaping and font handling, so plugins never ship fonts. Code that lays text out measures it through the `text::Measure` trait, which gives a run's advance, ascent, descent and grapheme boundaries; a plugin's SDK answers it with the host's text-measure call, and a native host with the frontend's `TextMeasurer`, so both measure alike ([ADR 0063](adr/0063-panel-role-and-achart-ui.md)).
- image
- clip / transform / layer groups
- batched instanced marks for drawing 1M+ candles or points efficiently

Charts, plugin canvases and the widget library all emit these. Every frontend implements exactly this set.

A colour in a command is a `Paint`: a colour, a theme token such as `color.up`, a token raised some steps up the ladder of surfaces, or a step of that ladder, and a line width or font size is a `Length`, pixels or a token such as `width.line`. Text names a `Font`, always a token such as `font.ui`, and a `Weight`, and a line a `Dash`, a pattern or a token such as `dash.series-2` ([ADR 0061](adr/0061-theme-roles-surfaces-fonts-dashes.md)). The host resolves tokens against the theme when it draws, so a plugin's draw list doesn't depend on the theme and a theme change redraws without running a node ([ADR 0039](adr/0039-theme-tokens.md)). The built-in series default to tokens. The host puts a clip around each series' commands, to its pane, and a plugin's own clips intersect it ([ADR 0065](adr/0065-series-plugins.md)).

The crate's `input` module holds the events going the other way, from a frontend to the host, in the same pixels (§4.5, [ADR 0033](adr/0033-input-events-and-hit-testing.md)).

### 4.3 Widget library (`achart-ui`)
- A `no_std` Rust crate on `achart-draw` alone (and later bindings for other plugin languages) that panels, shells and native hosts link in ([ADR 0063](adr/0063-panel-role-and-achart-ui.md)).
- Declarative: the panel builds a widget tree from its state each time, and `achart-ui` lays it out with the theme's lengths, measures text through `achart_draw::text::Measure`, and returns the draw list, the focused text field's area and the panel's own messages from each input event. It keeps focus, hover, scroll and carets by widget key, and Tab moves focus in tree order. The first widgets are text, buttons, text fields, checkboxes, segmented controls, lists, tables, menus, scroll areas, and rows, columns and stacks, drawn with ADR 0061's selected, hover and focus roles.
- **Theme tokens** live in `achart-draw`'s `theme` module, since draw commands carry them, and the widget library will use them from there ([ADR 0039](adr/0039-theme-tokens.md)). They are named colours, type sizes, spacing, radii, line widths and durations. A `Theme` has a built-in base with a light and a dark mode, the current mode, and a stack of layers on top of the base, such as a theme file, the user's changes and one chart's overrides. A token's value is a literal, a reference to another token, or an expression that combines these with `mix`, `alpha` and `*`, so a knob such as `knob.roundness` or `knob.canvas` moves every token written in terms of it. The topmost layer that sets a token wins, and the theme records which layer that was. A plugin may declare tokens of its own ([ADR 0060](adr/0060-theme-layers-and-knobs.md)). The engine names every token that a second app would draw too, and a token only one app draws belongs to the plugin that draws it. Surfaces form a ladder from `color.background` up, and a control's colours may refer to the surface it sits on, so a selected row stands out on any panel. Text has font and weight tokens, and lines have dash tokens ([ADR 0061](adr/0061-theme-roles-surfaces-fonts-dashes.md)). Each mode of the base, and the built-in colour-blind layer, meets WCAG AA: text has a contrast ratio of at least 4.5 on every step of the ladder it's drawn on, and the colours of data, drawings and controls at least 3. The engine names the roles of the app's design system too, such as the divider, the selected row, eight series colours and the status colours. Two of them are host-only: `color.live` and `color.paper` mark real-money and paper trading, only the host draws them, only trusted layers set them, and they must stand apart from every other colour. Layout reads lengths from the theme, and a panel or shell in WASM gets the resolved lengths and durations from the host in a Theme message (ADR 0063, #200).
- Optional. A plugin can skip it and draw directly.
- Accessibility: each widget emits a node of a semantic tree (role, name, value, states, rectangle) beside the draw list, so frontends can expose it to screen readers (#132).

### 4.4 Plugin host (`achart-host`)
- Implements the plugin ABI ([ADR 0001](adr/0001-plugin-abi.md)), validates modules and enforces permissions.
- Reads a plugin's manifest, its id, version, roles and permissions, from the module's `achart.manifest` section without running it ([ADR 0012](adr/0012-plugin-manifest.md)).
- Reads a plugin's settings schema, if it declares one, from the module's `achart.settings` section: the settings its node takes, in groups, each with a label, a default and limits ([ADR 0040](adr/0040-settings-schemas.md)). An app's factory checks a node's settings against it with `check_settings` before it starts the plugin, and the error names each setting that doesn't fit. `SettingsForm` describes a form for the settings, a section for each group and an entry for each field with its value and any problem, which an app draws with its own widgets until `achart-ui` exists. The schema also carries a settings version with declared migration steps, built-in presets and what a generated form needs, and a node's settings resolve from the schema's defaults and a stack of layers ([ADR 0062](adr/0062-layered-settings-presets-and-sharing.md)). `resolve` gives every field the value of the topmost layer that holds one that fits, `migrate` brings a layer from an older settings version up to the schema's, and `SettingsForm::for_layer` describes the form for the layer the user edits; their rustdoc has the rules and bounds. `achart-abi` decodes that layout with `SettingsSchema::decode_abi_11`, which becomes the section's decoder when ABI version 11 ships (#314); until then a schema in ADR 0040's layout reads with the new fields at their defaults.
- Reads the services a plugin provides to other plugins and needs from them, each a name and a semver version or range, from the module's `achart.services` section, which a plugin may leave out ([ADR 0046](adr/0046-service-contracts.md)). The app installs them on the bus, which reports each need no installed plugin meets, missing or in no version the range takes, and lists the plugins whose needs a plugin meets before the app removes it.
- Reads the commands a plugin offers the app, with the keybindings it suggests and the context menus they go in, from the module's `achart.commands` section, which a plugin may leave out ([ADR 0052](adr/0052-commands-and-shared-topics.md)). The app installs them on the bus, lists them, and runs one on the plugin's nodes.
- The ABI's messages live in `achart-abi`, so the host and a plugin SDK share the encoding without depending on each other. It depends on `achart-core`, and on `achart-draw`, `achart-view`, `achart-tools` and `achart-series` for the tool and series roles' frames, draw commands and hit shapes ([ADR 0048](adr/0048-tool-plugins.md), [ADR 0065](adr/0065-series-plugins.md)).
- `PluginTool` runs a tool plugin as a `Tool` that the `Editor` calls like a native one, with the plugin's id as its kind. Each call gets the same fuel, and a call that traps or runs out of fuel fails every later one, while the plugin's own error or an answer that doesn't decode fails only that call ([ADR 0048](adr/0048-tool-plugins.md)).
- `PluginSeries` runs a series plugin as a series of the graph, one instance per series, with the same fuel for each call and the same rules for failures as `PluginTool`, and refuses every host call it makes. It binds the plugin when its settings change, checks each bound output's schema against the input it declared, feeds it the changes the graph queued, and draws it with a frame ([ADR 0065](adr/0065-series-plugins.md)).
- `PluginNode` runs a compute plugin as a graph node. Only changes cross the boundary: the plugin keeps its own copy of each input by applying them. Each request gets the same fuel, so a plugin stops at the same point on every run. The node's generator travels with each update (§7).
- Answers a plugin's host calls with `HostServices`, one per node: `log`, the storage calls and HTTP requests ([ADR 0014](adr/0014-host-calls.md)). A call the host refuses gets an error with a kind the plugin can act on, such as denied ([ADR 0020](adr/0020-grants-and-typed-refusals.md)).
- Brokers I/O (network, storage, secrets) for plugins. The app or frontend implements the actual I/O, such as a `StorageBackend` that keeps each plugin's store and a `NetBackend` that sends its HTTP requests. The host checks a request's URL and headers against the `net` grant before the backend sees it ([ADR 0022](adr/0022-http-host-calls.md)), and puts the user's tokens and HMAC signatures from the app's `SecretBackend` into it, so the plugin never sees them ([ADR 0026](adr/0026-secrets.md)).
- An I/O call answers with a request id at once, and its result reaches the node through the `NodeLink` it shares with its services, in a later Update. The app wakes a node whose link has results, and the plugin takes each one from the `Token` the call returned. Dropping the token tells the host to throw the result away ([ADR 0021](adr/0021-storage-host-calls.md)).
- Records what each node used in its latest update, for a profiler or graph inspector: the fuel a plugin spent and the wall time the update took, in the `Meter` of the node's link. The app takes the usage after each step and gives the meter a clock, since the host reads none, and the time stays out of the journal (§7). `Metered` wraps a native node to record its time ([ADR 0034](adr/0034-node-usage-and-hot-reload.md)).
- Reloads a plugin: `reload` builds every node of a plugin's old kind again as its new kind, with the same settings, and puts each in its node's place as a settings change does, as one undo step. The kind names the module, so a replay or an undo builds the module each step ran, and the app's factory must keep every module its journal and history name (ADR 0034).
- Runs plugins through a runtime trait, so `achart-host` has no wasmtime dependency and builds for `wasm32` ([ADR 0005](adr/0005-split-host-from-runtime.md)).
- A runtime backend implements the trait and applies fuel and memory limits, plus a wall-clock deadline in live use (epochs on wasmtime). `achart-host-wasmtime` is the native one; a browser backend would use the browser's `WebAssembly` API.

### 4.5 Frontend (`achart-frontend-wgpu`)
- Renders draw lists and the widget semantic tree, forwards input, and manages windows.
- Today it renders draw lists into a window the app opens and passes in, resolving their theme tokens with the `Theme` the app passes with each frame. Every window of an app draws with one GPU device: the first renderer opens it, and `WindowRenderer::with_gpu` draws a further window with its `Gpu` ([ADR 0058](adr/0058-several-windows-on-one-host.md)). It depends on `achart-draw` alone, so a frontend can't reach into the engine. Its `TextMeasurer` implements `achart_draw::text::Measure` with the same shaper and font as the renderer. The semantic tree's types are `achart_draw::semantic`'s; exposing it to the OS comes later (#132).
- Input: an `InputTranslator` turns winit's window events into `achart_draw::input` events (pointer, wheel, key and touch), in the pixels draw commands use and with the modifier keys held, and the app passes them to whatever handles them, such as `hit_test` ([ADR 0033](adr/0033-input-events-and-hit-testing.md)). Text typing goes through the input-method events of ADR 0009. A tool doesn't receive raw events: the host's `Editor` runs the gestures and calls the tool's `create`, `drag` and `draw` (§4.1, [ADR 0038](adr/0038-drawings-and-tools.md)), which a tool plugin answers as ABI messages ([ADR 0048](adr/0048-tool-plugins.md)).
- Text is shaped with `harfrust` and drawn from a glyph atlas in the same draw call as shapes, in Inter, which is built in ([ADR 0007](adr/0007-text-stack.md)). The atlas starts at 1024 by 1024 texels. When a frame's glyphs don't fit, it doubles, up to 4096 or the device's largest texture if that's smaller, or, once it can't grow, it's emptied, which drops the glyphs only earlier frames used. Either way the frame is then laid out again.

- In a browser, `achart-frontend-canvas` draws the same commands with Canvas2D, through a `Canvas2d` trait that tests implement without a browser. Commands are in CSS pixels, the logical pixels every host will draw in once #358 lands, and the frontend scales them by the device pixel ratio and snaps axis-aligned edges to device pixels. The browser shapes and measures text with the page's fonts ([ADR 0068](adr/0068-lite-web-build.md)).

### 4.6 Plugin SDK (`achart-sdk`)
- The crate a Rust plugin links instead of speaking the ABI by hand. It depends on `achart-core` and `achart-abi`, and on `achart-draw`, `achart-view`, `achart-tools` and `achart-series` for tool and series plugins, not on the host.
- A compute plugin is a `Node` and a function that builds it from its settings. `compute_plugin!` exports the plugin, and the SDK answers Init, Update and OutputsFor (from the node's `outputs_for`, [ADR 0043](adr/0043-plugins-derive-output-schemas.md)), keeps the copy of each input, and passes the host's generator to the node. `Recomputed` from `achart-core` makes a one-function indicator into a node.
- Settings are a MessagePack map from names to bools, integers, `f64`s and strs (ADR 0008). `achart-abi`'s `Settings` encodes it, and the SDK decodes it before the plugin sees it.
- `ComputePlugin` answers requests the way the exports do, so a plugin's tests run natively.
- A tool plugin is an `achart_tools::Tool`, which `tool_plugin!` exports with its id. It takes no settings, services or permissions, and `answer_tool` answers each request the way the export does ([ADR 0048](adr/0048-tool-plugins.md)).
- A series plugin is an `achart_series::Series`, which `series_plugin!` exports with its id and settings schema. The SDK keeps a copy of each input and applies the host's feeds to it, so the author writes `bind` and `draw` alone, and `answer_series` answers each request the way the export does ([ADR 0065](adr/0065-series-plugins.md)).
- [Your first plugin](guide/first-plugin.md) walks through writing a `Recompute` indicator with a settings schema, building it for wasm32 and running it in a graph with the wasmtime host. Its code is `examples/first-plugin`, which CI builds and tests.
- `achart-host-wasmtime`'s `testing` feature is the harness for a plugin's own tests: it builds the plugin for wasm32, runs it as a graph node, and checks that it gives its native node's outputs to the bit. `plugin_tool` runs a tool plugin as a `PluginTool`, to compare with its native tool.
- `compute_plugin!` also takes the plugin's id and permissions, and writes them with the crate's version into the module's manifest at compile time. A manifest that breaks ADR 0012's rules doesn't compile.
- It also takes the plugin's settings schema, built in `const` with `achart_sdk::settings_schema` (`Field::int`, `Field::column` and the other kinds), and writes it into the module's `achart.settings` section. A schema that breaks ADR 0040's rules, such as a default outside its range, doesn't compile.
- It also takes the services the plugin provides and needs, as `services = SERVICES`, and writes them into the module's `achart.services` section. `achart_sdk::host::service` calls a service, serves one and answers its requests (ADR 0046).
- It also takes the commands the plugin offers, as `commands = COMMANDS`, and writes them into the module's `achart.commands` section. `achart_sdk::host::command::handle` takes the commands the app runs, and `achart_sdk::host::bus` publishes and reads the engine's topics as typed messages, such as the crosshair (ADR 0052).
- It also takes a source's catalog, as `catalog = make_catalog`, a function from the settings to a node with no ports that serves the `source.catalog` contract, whose requests and answers `achart_sdk::catalog` encodes. A plugin with a catalog must provide that service and have a settings schema, one that provides the service must have a catalog in a version the SDK speaks, and a sink can't have one, or it doesn't compile (§6.4, [ADR 0067](adr/0067-sources-list-what-they-can-load.md)).
- `panel_plugin!` will export a panel, a node that also answers the Theme, View and Input messages, and `shell_plugin!` a shell. The SDK keeps the theme's lengths for them in `achart_draw::theme::Lengths` and measures text with the host's text-measure call, which answers only outside a step ([ADR 0063](adr/0063-panel-role-and-achart-ui.md), [ADR 0064](adr/0064-shell-role.md)).
- `achart_sdk::host::storage::RangeCache` keeps the older rows a source loaded in its store: the plugin's bytes for each range of times it fetched, and a versioned list of those ranges, which a range joins only once its bytes are stored. It finds the ranges that cover a span with no hole, `join_ranges` joins them, each row once, and a source drops ranges with `forget` to stay under its quota ([ADR 0057](adr/0057-a-range-cache-in-the-sdk.md)).
- Host calls are ordinary functions in `achart_sdk::host`, so a plugin never touches `host_call`, pointers or MessagePack. Today that's `log(level, message)`, which does nothing natively. An I/O function will return a typed token at once, and the SDK will pass the result with its token to the plugin's node before its next update, without async (ADR 0014, #127).

### 4.7 Desktop host (`achart-desktop`)
- The native host that every desktop app on the engine shares ([ADR 0023](adr/0023-open-app-and-desktop-host.md)). It may depend on the engine's runtime crates and the frontend, and not on market crates or plugins ([ADR 0053](adr/0053-desktop-host-layering.md)). Like the frontend, it is native only.
- `Host` holds the graph, the plugins it loaded on wasmtime, the bus they share and the I/O behind their host calls. The app loads each plugin's module once with the permissions the user approved, and adds nodes that run it; a node's description names the plugin and holds its settings, which `check_settings` checks first. `Host::step` wakes each node whose `NodeLink` has results, steps the graph and then calls `Bus::deliver` (§6.4). The host's factory builds plugin nodes for the edits that build nodes from descriptions, such as `Host::undo`, and keeps each node's link while the graph holds the node ([ADR 0055](adr/0055-desktop-workspaces-and-node-links.md)).
- `FileStorage` is its `StorageBackend`: each plugin's store is one file, `<folder>/<plugin id>/store`, under a folder the app passes in, such as a workspace's `plugins/` (ADR 0010). It reads a store on first use, keeps it in memory, and writes the whole store to a file beside it that it renames over the old one on each set or delete, so a crash leaves the old store or the new one. A quota bounds each store. The HTTP, WebSocket, server-sent event and keychain backends come later.
- `Host::open_workspace` and `Host::save_workspace` open and save a workspace folder: `workspace.json` with the graph, its drawings and undo history and the windows' chart layouts, and each plugin's store in `plugins/`. A save writes every file beside the one it replaces before renaming any over it, `workspace.json` last, and only then deletes the stores of plugins with none in the session, so a failed save leaves the folder as it was. Saving to another folder moves the stores there. Opening rebuilds the graph through the host's factory, so stepping it at the same times gives the same outputs, and the host keeps the nodes of a plugin that isn't loaded, and the shells' states, in each save (ADR 0055, ADR 0066).
- `run` opens a window and drives an `App` from winit's event loop. At a fixed interval the app wakes its sources, the host steps at the wall clock's time, which `step_time` keeps from going back, and the window draws again. The frontend's `InputTranslator` turns window events into input events for the app.
- `run_windows` drives a `MultiWindowApp` the same way in every window it lists, all on one host, and `run` runs an `App` in one window through it. `Windows` keeps an app's windows apart from winit: each lays out its charts in a `ChartLayout` (ADR 0051), keys go to the chart last clicked in it, and a chart moves between windows with its view and link group, closing a window it leaves with no chart or panel (ADR 0062). Linked charts in other windows follow the crosshair and symbol through `crosshair.1` and `symbol.1` (ADR 0052), which the loop delivers after each input. `Windows::saved` gives each window's key, layout and panels for a save, and `Windows::restore` opens the windows of a workspace with their keys; the app compares what `saved` gives to tell whether the windows changed since a save ([ADR 0058](adr/0058-several-windows-on-one-host.md), [ADR 0066](adr/0066-windows-in-workspace-json.md)). Window sizes and positions aren't saved yet (#334).
- `ChartView` is a plain chart of lines from the graph's outputs, drawing the range of the layout's `Chart` it is given, so what saves is what the window shows (ADR 0066). The series placed in its panes, native or plugin, will replace its plots (#292, [ADR 0065](adr/0065-series-plugins.md)). Dragging pans the chart's viewport, the wheel zooms around the pointer, Home shows every row again, and a crosshair follows the pointer with each line's value in a legend. Like the viewport (§4.1), it is app state the journal doesn't record. It lives in `achart-chart` so the web host can share it ([ADR 0068](adr/0068-lite-web-build.md)).
- A `Keymap` says which command a key press runs, from the app's commands, which the app declares as a `Commands` as a plugin does, the plugins' from `Bus::commands`, and the user's changes to chords. The user's change wins a contested chord, then the app's binding, then the plugin whose id comes first in byte order; `Keymap::press` sends a plugin's command to `Bus::invoke` and hands the app's back. `Preferences` keeps the app's settings, the user's defaults for each plugin's settings, and the user's key changes in one TOML file, written as `FileStorage` writes a store, and lists the app's settings form next to each plugin's for a settings screen. The theme, its overlays and the mode are app settings, and `App::theme`, or `MultiWindowApp::theme` for every window of an app, switches it on the next frame ([ADR 0056](adr/0056-keymap-and-preferences.md)). A `ThemeStack` builds the theme from them: the themes the chosen one builds on, the theme, the overlays, the user's `theme.toml` and the workspace's, each a theme file the host reads and leaves out with a reason if it can't. The run loop tells the app the system's mode through `system_mode_changed`, which the `system` mode follows. An app that asks for reduced motion gets every duration at 0, though nothing reads the system's setting yet (#373), and safe mode reads no file. `Windows` puts a window's layer and each chart's on the stack and saves them in `workspace.json`, and a window draws with `MultiWindowApp::window_theme` ([ADR 0060](adr/0060-theme-layers-and-knobs.md)).
- A node's settings resolve from the plugin's defaults, the user's defaults, the workspace, the window, the chart, a preset and the node, with variants for a symbol or timeframe, and an edit to a layer replaces the nodes whose settings changed in one undo step. Themes, presets, defaults, study sets, layouts and setups share one data-only file format ([ADR 0062](adr/0062-layered-settings-presets-and-sharing.md)).
- `PluginFolder` installs plugins from `.wasm` files into a folder the app passes in, one folder per plugin id with its module and a `grants` file of what the user approved, each written through a file renamed over it. The grants name the module they were written for, and grants for another module grant nothing. `PluginFile` reads a module of at most 64 MiB and its sections without running it. An upgrade that asks for more keeps the old grants until the user reviews it, and removing a plugin that loaded plugins need asks first (`Bus::dependents`) ([ADR 0059](adr/0059-plugin-installs-and-grants.md)).
- Panels and the shell ([ADR 0063](adr/0063-panel-role-and-achart-ui.md), [ADR 0064](adr/0064-shell-role.md)). A window holds panels as well as charts, and the shell plugin the app names in its preferences arranges them: it answers each window's View with items in drawing order (its own drawing with the regions where it takes input, a region showing the window's chart layout or one chart of it alone, and panels with their areas and surface steps), and edits the content through host calls it may make only while handling a press, a key or one of its commands, such as opening a panel or splitting a chart. The pointer goes to the topmost region, panel or chart under it, a press captures it, and keys go to the window's keyboard target after the host's reserved chords (save, the settings screen, the panic key and the shell chord) and before the `Keymap`. The host keeps the title bar's buttons, the `color.live` and `color.paper` marks, the trust screens and dialogs on a layer above, the charts and their input, a mark for each hidden panel whose plugin holds a permission, and a notice in the place of a failed panel. When the shell fails, every window becomes the plain window: its chart layout and a host bar with a tab for each panel, Restart, Reset layout and a Shells menu. The shell chord and the title bar's Shells entry open that menu whatever the shell answers. A shell's state saves under its id in `workspace.json` version 5 (#243, #309).
- The trust screens: `PermissionPrompt` lists what a plugin asks for in words, with each `net` host and what it means, takes the user's answer, and asks again before it allows live orders. `PluginManager` lists the installed plugins with their grants and asks the app to review or remove one. Each is a plain model and a `draw` that uses theme tokens and returns its controls' hit shapes, so an app restyles them but can't change what they show (ADR 0023, ADR 0059).
- Layouts (#60) and the settings screens of #61 build on it. `demo/` runs it with the random-walk test plugin and the SMA plugin, saves its workspace with its windows on Ctrl+S and opens it on start, unpolished on purpose.

### 4.8 Web host (`achart-web`)
- The browser's counterpart of the desktop host ([ADR 0068](adr/0068-lite-web-build.md)). `achart-web-package` in `web/` builds it into a `.wasm` with the series and indicators compiled in, and a hand-written TypeScript wrapper (`createChart`) is its public API. The **lite build** has no plugin host; the **full build** is the same crate with the plugin host on `achart-host-browser`, which runs plugins on the browser's `WebAssembly` API.
- Rows come from the page through **feeds**, native source nodes: the host queues the page's rows and wakes the node to emit them. Themes are theme files, the desktop's format. The chart's input handling and drawing are `achart-chart`'s, shared with the desktop host.
- The **way up**: when a page on the lite build adds a plugin, the wrapper loads the full build, moves the chart's state across as `workspace.json` plus each feed's rows, and drops the lite build, so the page keeps its code and its chart. The npm release waits until this works.

## 5. Data model

- A **dataset** is a set of named, typed **columns** of equal length: `f64`, `i64`, timestamp, string-dictionary, bool. One column may be the **key** (often time). It must be an `f64`, `i64` or timestamp column in ascending order. Equal neighbours are allowed because ticks can share a timestamp, but NaN is not. A dataset checks this when it is built, so the rest of the engine can rely on it.
  - A timestamp is an `i64` of nanoseconds since the Unix epoch, UTC, which covers 1677–2262. Time zones are a display concern.
  - The display zone reaches the view as a `ZoneOffsets` (`achart-view`): the UTC offset in seconds before the first change, and the changes in time order, each a UTC `Timestamp` and the offset from then on. The app builds it from the OS or a time zone library, and a calendar plugin (#121) may build one too. The engine bundles no zone rules. `TimeScale::ticks` takes the zone, so day and longer ticks fall on the first instant of a local day, shorter ticks on round local clock times, and labels show local time in the user's `Locale` (§4.1).
  - String columns store each distinct string once, plus a `u32` code per row.
  - A column can have missing values: an optional validity bitmap in Arrow's layout, one bit per row, set where the row has a value ([ADR 0015](adr/0015-missing-values.md)). A column without one has a value in every row, and a dataset drops a bitmap that has no missing row. The key can't have missing values. The value under a missing row is a placeholder; series draw it as a gap, as they do NaN.
  - Each column has **metadata** (`ColumnMeta`, [ADR 0016](adr/0016-column-metadata.md)) that says how to show its values and what may be done with them: a precision, a unit, and a licence. The default shows values as they come and allows every use, so a column built without metadata has it. Locale formatting (§4.1) reads the precision and unit, and adds the locale's separators.
  - The precision is as many decimals as needed, a fixed number, or a step such as a price's tick size of 0.25. Only `f64` and `i64` columns take one other than the first. A step must be finite and above 0, and whole on an `i64` column.
  - The unit is none, percent, or a label such as `USD`. A percent column holds percentages, so 50.0 shows as 50% and nothing multiplies the values.
  - The licence has a rule for each use, `Allowed` or `Forbidden`: **export** (saving the values on the user's machine, to a file or the clipboard) and **redistribute** (sending them outside the app: a webhook, a network sink or a share). Market data licences often allow showing a feed and forbid one or both of these. `Dataset::licence` forbids a use if any column forbids it. `Graph::licence` combines an output's columns with the record of what its node has read (§8, ADR 0016). An export will check `Graph::licence` for its use (#152). The host checks `redistribute` against the record before each call a plugin makes that sends data outside the app (§8).
  - Metadata lives on the column, and schemas have none, because a port's schema depends only on the node and its wiring (§6.2) and a tick size comes with the data. It counts for a dataset's equality and its hash, and crosses the ABI with the column. Only a reset can change it: an append or revise whose columns have other metadata is an error.
  - A column worked out from another keeps its unit and licence, and its precision unless that is a step, which a sum or average would leave (`ColumnMeta::derived`). The built-in transforms do this: a resample keeps each column's metadata, an alignment keeps the taken columns' metadata, and an SMA, an EMA or a volume profile keeps what `derived` keeps. A source sets the metadata from what it knows of the feed; the bundled CSV and random-walk sources leave the default.
- A **scale** maps a column's domain to screen space. Types: linear, log, time, **session-time** (hides non-trading gaps; supplied by a calendar plugin), band/category, percent, indexed-to-100.
  - The session-time scale (`SessionScale`) takes `Sessions`, a list of open periods in time order, and maps a time in proportion to the open time before it, so closed periods take no room. A time in a closed period gets the pixel of the next open. Before the first session and after the last, time counts in full. The view knows nothing about markets: a calendar `service` plugin, or the app, supplies the periods for the range shown. Its ticks use the time scale's steps, chosen by open time, and a step's round time in a closed period moves to the next open. The `Viewport` stays a range of keys; `pan_sessions` and `zoom_sessions` move it by open time.
- **Bars** are just a dataset with `t, open, high, low, close, volume` columns. Ticks, order book snapshots and events are other datasets. Charts like point & figure, depth and volume profile use non-time key columns.
- Downsampling and level of detail for huge datasets is an **engine** responsibility: `achart-view` provides it, and every series draws through it, a plugin series through the SDK's copy of its rows ([ADR 0065](adr/0065-series-plugins.md)). `pixel_columns` groups the visible rows by pixel column, counted from the Unix epoch so the groups hold still while the view pans, and the series draw a bounded number of marks per column: a line keeps each column's first, last, lowest and highest rows, so spikes stay visible, and bars merge as resampling would merge them. The marks depend only on the data and the scale.

## 6. Plugin model

### 6.1 Roles
A plugin exports one or more **roles**. Each role is a versioned message interface (see [ADR 0001](adr/0001-plugin-abi.md) for the ABI):

| Role | Purpose | Example |
|------|---------|---------|
| `source` | Produces datasets from the outside world | Exchange WebSocket, CSV file |
| `transform` | Datasets in → datasets out | Resample, Heikin-Ashi, spread |
| `compute` | Indicators and analytics | SMA, RSI, pattern detector |
| `strategy` | Signals/orders from data | Bot logic |
| `broker` | Orders → fills/positions | Backtest, paper, live exchange |
| `sink` | Side effects out | Alert to Discord, CSV export |
| `series` | Renders a dataset as marks | Candles, footprint, volume profile |
| `tool` | Interactive drawing with handles and hit-testing | Trendline, Fibonacci |
| `panel` | A UI surface (canvas, optionally `achart-ui`) | Watchlist, DOM ladder |
| `shell` | Arranges panels and charts into a whole UI | "Scalper layout" |
| `service` | An API other plugins call over the bus | Symbol search, calendar |

A strategy passes its orders to a broker as a dataset on a wire, and the broker writes fills and positions. Each fill says whether it was a real trade. The schemas live in `achart-trading` ([ADR 0027](adr/0027-orders-as-datasets.md)). An order is named by its time and an id, and may carry a limit, a stop and a time it lives until: one bar, a time, or until cancelled. A cancel is a row of the orders that names the order, and passes a live broker's gate as any order does. The broker writes a row for each order in the first bar after it, and one for each later fill, cancel or expiry, each with the quantity still open, so a strategy knows which of its orders rest ([ADR 0049](adr/0049-resting-orders-stops-and-cancels.md)). A strategy reads the fills over a feedback edge (§6.2), one step after the broker made them ([ADR 0042](adr/0042-feedback-edges.md)). The orders port is tagged `orders`, and a live broker's input also needs `orders-live` ([ADR 0031](adr/0031-order-ports-and-arming.md)).

So far plugins export `compute`, `sink` and `tool`, and `series`, `panel` and `shell` are decided. A `series` lives in the graph as host edits, answers Bind, Feed and Draw, gets no Init or Update, and keeps a copy of its inputs, so a frame sends it only the settings and the scales ([ADR 0065](adr/0065-series-plugins.md)). A `panel` is a graph node, with any ports and always journaled, that between steps also answers Theme, View and Input: it draws its area on a surface step, and at most one popover above other content while it has focus, and handles the events the host routes to it ([ADR 0063](adr/0063-panel-role-and-achart-ui.md)). Its settings are its node's, layered as [ADR 0062](adr/0062-layered-settings-presets-and-sharing.md) decides, so its look comes from theme tokens and the UI state it keeps from its store. The three roles ship in ABI version 11 with the others (#314). A `shell` is one plugin instance per app, outside the graph and with no permissions, that arranges every window ([ADR 0064](adr/0064-shell-role.md)). A `tool` is the three stateless calls of ADR 0038, which `achart-tools` defines as a trait and a tool plugin answers as the Create, Drag and Draw messages, which carry draw commands with their theme tokens by name ([ADR 0048](adr/0048-tool-plugins.md)). A sink speaks the compute messages, and the host refuses one that declares outputs ([ADR 0029](adr/0029-bus-and-sinks.md)). A `service` is a plugin that declares a service it provides, rather than a role of its own: it runs as a compute or sink node, without ports if it is only a service, so that it is woken when a request arrives ([ADR 0046](adr/0046-service-contracts.md)). A source lists what it can load through a catalog, an instance of the plugin outside the graph (§6.4, [ADR 0067](adr/0067-sources-list-what-they-can-load.md)).

### 6.2 Graph
Nodes have typed **ports** described by a dataset schema (column names and types, key type). The engine:
- checks connections,
- orders execution topologically,
- caches outputs,
- sends only the changes downstream.

An input port lists only the columns it reads and the type of key it needs. Any output that has those columns can feed it, so an SMA that reads `close` accepts full OHLCV bars. A port may also have tags, strings the core gives no meaning: an input that lists a tag takes only an output that has it, so a broker's orders input refuses an output that merely has a `quantity` column ([ADR 0031](adr/0031-order-ports-and-arming.md)). The column is a setting of the node: an SMA of `high` is created with `high`, and its input port asks for `high`.

A node declares the least each output promises when it is added (`Node::outputs`), and once every input is connected it derives its output schemas from the schemas feeding them (`Node::outputs_for`), so a transform that passes extra columns through, such as Heikin-Ashi keeping the volume, lists them ([ADR 0032](adr/0032-output-schemas-derived-from-inputs.md)). A derived schema must satisfy the declared one and keeps the declared tags. Output schemas depend only on the current wiring: every edit that changes what feeds a node derives its schemas again, then those downstream of a change, in topological order. A connection that no longer fits is dropped, `Graph::take_dropped` reports it, and an undo of the edit connects it again. A plugin node gets its schemas by sending the plugin an OutputsFor request. Each schema it answers with takes its declared port's tags, so a plugin can't gain a tag it wasn't granted. A plugin built before the request answers with an error and keeps its declared schemas ([ADR 0043](adr/0043-plugins-derive-output-schemas.md)).

A **feedback edge** (`Graph::connect_feedback`) hands the changes its source makes in one step to its target at the start of the next, which is how a strategy reads its broker's fills. The wires then form a loop, but the order the nodes run in never does. Its target runs before its source in every step, so the dataset the target reads is the source's as the last step left it, and matches the changes it gets. Until the source's first reset the target reads an empty dataset with the source's columns, so neither waits for the other. The edge hands on the source's declared schema, never a derived one, so deriving schemas never goes round the loop, and a save records each connection's kind of edge. The graph refuses a connection of either kind that would make that order a loop. It also refuses a feedback edge from an output whose declared schema can't describe an empty dataset ([ADR 0042](adr/0042-feedback-edges.md)), and one from an output not keyed by time, since it dates the rows fed back to tell history from new ones ([ADR 0047](adr/0047-history-a-source-fetches-and-untimed-feedback.md)).

Settings are fixed when a node is created. Changing them replaces the node: the new node keeps the old id and the wires that still fit, and starts from a reset ([ADR 0008](adr/0008-settings-replace-the-node.md)). A plugin declares the settings its node takes in a schema, with their types, limits and defaults, and the host checks a node's settings against it before it builds the node. Every setting is still a bool, integer, `f64` or str: a choice, a colour, a line style and a column are strs ([ADR 0040](adr/0040-settings-schemas.md)). A node's settings are resolved from layers before it is built, and its description holds the result, every field of the schema encoded in byte order, so the same layers always give the same bytes, with the schema's settings version they were resolved for. The graph keeps the layers too, as settings layers, with the charts they depend on and each node's owner chart or window, all changed by host edits the journal records and an undo takes back ([ADR 0062](adr/0062-layered-settings-presets-and-sharing.md)). A node's owner is a chart, a window or none: the host gives it with the add (`Graph::add_owned`) and changes it when a panel moves (`Graph::set_owner`). Each settings layer has a key the host chooses, a scope (the workspace, or a chart, window, node or series by its graph id), the settings version it was written for, and values the graph doesn't read (`Graph::set_layer`, `Graph::remove_layer`). Removing a chart removes the nodes it owns in the same undo step, removing a window removes its charts and the nodes they and it own, and each takes the layers scoped to what it removes, so one undo puts all of it back. A series resolves from its own layers first, then its owner's chain: a chart and its window, or a window, then the workspace (`Graph::series_layer_scopes`, ADR 0065), and removing a series takes its layers in the same undo step. Removing a node leaves its id unused, so the other ids stay as they are.

A node is described by its kind (a plugin's id and role, or a built-in name) and its settings as MessagePack bytes, and the host turns a description into a node through a factory, so journals and workspaces can rebuild graphs. The factory is told the id the node gets, so the host can tie what it keeps for a node to it ([ADR 0055](adr/0055-desktop-workspaces-and-node-links.md)). A plugin's kind also names the module version, so a hot reload is a replace with a new kind ([ADR 0034](adr/0034-node-usage-and-hot-reload.md)). `Graph::descriptions` lists the nodes with their descriptions.

Users or shells wire graphs, and graphs save into workspaces, which are folders ([ADR 0010](adr/0010-workspace-folder.md)). `Graph::save` gives the seed, each node's id and description, the connections, the drawings, the series with their ids, the charts, the windows, each node's owner, the settings layers and the undo history, and `achart-workspace` writes them with each window's chart layout as `workspace.json`, whose format has a version; it reads every older version ([ADR 0035](adr/0035-workspace-json.md), [ADR 0051](adr/0051-chart-layouts-and-link-groups.md), [ADR 0066](adr/0066-windows-in-workspace-json.md)).

`Graph::load` builds the graph through the host's factory and gives each node its saved id, so its random numbers are the ones it drew before. A node the factory can't build, such as one whose plugin isn't installed, is reported and leaves its id empty, and the rest of the graph loads. It makes the connections into a node before those out of it, so a connection relying on a derived schema fits, and reports one the graph refuses, such as one the rebuilt nodes' derived schemas no longer fit. `SavedGraph::keep_unbuilt` puts the unbuilt nodes and their connections into the next save, and their owners and their layers, when the owner is still there, so they aren't lost; one whose owner was removed went with it. The drawings are added back in their order and numbered from 0, and one whose tool the app doesn't have stays in the graph and is saved again ([ADR 0038](adr/0038-drawings-and-tools.md)). The windows come back, then the charts with their saved ids, then the nodes' owners, then the series in their order with their saved ids, then the settings layers, and a new chart or series gets an id above every one saved or named by the history ([ADR 0062](adr/0062-layered-settings-presets-and-sharing.md)). A load refuses a settings layer with an empty key or whose chart, window or node wasn't saved. A load puts the saved undo history back, so the user can undo what they did before the save; it drops it, and says why (`HistoryDropped`), when a node wasn't built, a connection wasn't made, an edit in the history names a node, drawing, chart, window, series or settings layer the graph doesn't have ([ADR 0045](adr/0045-undo-history-across-reload-and-replay.md)), or a description in it names another settings version than the one the factory builds its kind at now (`NodeFactory::settings_version`). The load checks the whole saved history before trimming it to the undo limit. After any install or hot reload, and after rebuilding the plugin's nodes at the new version, the host drops a history that names an old version with `Graph::check_history` ([ADR 0062](adr/0062-layered-settings-presets-and-sharing.md)). The history names drawings by the numbers a load gives them, so a save numbers the drawings only the history names after the graph's, and an undo after a reload puts such a drawing back on top.

### 6.3 Update protocol (D7)
A plugin node's Update also carries the results of its I/O host calls that finished since its last update ([ADR 0014](adr/0014-host-calls.md)), and the host wakes the node when one arrives. A WebSocket connection's call gets a result for each event until the connection ends ([ADR 0024](adr/0024-websocket-connections.md)), and so does a stream of server-sent events ([ADR 0025](adr/0025-server-sent-events.md)).

Messages a node receives on each input port, as `Change` values:

```
reset(snapshot)          // full replace
append(rows)             // new rows at the end
update_last(row)         // last row changed (forming bar)
revise(rows, with)       // rows start..end replaced; `with` may be longer or shorter
```

The `Recompute` adapter turns all four messages into "here is the full input, give me the full output", so a beginner's indicator is one function. It lives in `achart-core`, as `Recompute` and the `Recomputed` node, so native nodes can use it before the SDK exists. It compares each new output with the last one it sent and sends only the rows from the first that differs, so the nodes after it still get appends and updates of the last row.

An append means new rows at the live end: the alert sink fires for an append's rows, and a live broker's order gate passes only those. A node whose output is empty when older rows arrive would send them on as an append, since an empty output is a prefix of anything, so the graph guards against it. When a change on any input of a node carries history, each append the node returns goes on as a revise of no rows at the end of the output, which applies the same ([ADR 0037](adr/0037-history-never-arrives-as-an-append.md)). Bar replay sends the bars the clock reaches as a revise at the end too, since they are history.

The graph records, for each output, its first live row: the first of the rows at its end that came as appends that carried no history. A change carries history if it's a reset, if it comes from a node whose inputs carried history or after one of the node's own changes that did, if it's a revise that rewrites a row before the first live row or puts an older row in its place, or if it's an append dated at or before the last row that came as history on one of the node's inputs ([ADR 0044](adr/0044-live-rows-after-a-revise.md)). A source has no inputs, so its appends are dated by the time of the step in which it last started over: rows dated then or before were history when it started, even when it fetches them over a host call and appends them later ([ADR 0047](adr/0047-history-a-source-fetches-and-untimed-feedback.md)). A source's rows are also dated by when they arrive. A change whose first new row is dated more than the source's live window before the step's time carries history, and so does every change the source returns in that update. So the bars a source appends after a reconnect without starting over can't reach a live broker as new. The source declares the window when it is added (`Node::live_window`, 0 unless it says otherwise). It covers how long a row stays open and how late the feed delivers it, such as a bar's length plus the feed's delay. The step's time is the host's clock in a live session and is journaled, so a replay holds back the same rows ([ADR 0050](adr/0050-rows-a-source-brings-in-late.md)). So `Align::new` revising the rows of input 1's forming bar keeps appends after it live, except in the bar that was forming when the session started.

Over a feedback edge, history a node only took from its inputs doesn't count, or it would go round the loop: a strategy's order would make its broker's fill carry history, and the fill the strategy's next order. A change fed back carries history if it carries history of the node's own making (a reset, a revise that doesn't keep the live rows such as older fills loaded into none, a backdated append) or does more than add rows at the end or update the last row. The append check's bound takes in inputs fed back too ([ADR 0042](adr/0042-feedback-edges.md), [ADR 0044](adr/0044-live-rows-after-a-revise.md)).

`revise` counts rows from 0 in the dataset before the change. The new rows are a dataset with the same columns and column metadata, and the result must keep the key sorted. A change that breaks either is an error, and the rows stay as they were.

The graph runs in steps. `wake(node)` asks a node to update in the next `step(now)`; that is how sources pull in new data. A step updates every node that was woken or has changes waiting, in topological order. Changes over a feedback edge wait for the next step and make the node they feed due then; `Graph::feedback_waiting` tells the host to step again. With one bar a step, a strategy sees the answer to an order decided at bar t when it decides at bar t+2 ([ADR 0042](adr/0042-feedback-edges.md)). Each input gives the node the changes since its last update and the full cached dataset, so it can recompute whatever a change touches.

`load_older(node, from)` wakes a source and asks it for its rows from `from` up to its first one, as when the user scrolls to the start of a chart. The source reads the time from `Context::load_older` and sends the older rows as a revise of rows `0..0`, which every node passes on as it does any revise (an append a node answers it with goes on as a revise, [ADR 0037](adr/0037-history-never-arrives-as-an-append.md)), or at the start of its reset if it is starting over; a source that can't load them ignores the request. Requests before the source updates merge into the earliest time, and like a wake a request is journaled and leaves nothing to undo ([ADR 0036](adr/0036-load-older-rows.md)). A source drops the loaded rows at or after its first key with `Dataset::rows_before`, so a fetch that overlaps the rows it sent adds none twice. A plugin source reads the request from its Update, and can keep the rows it loaded in its store with the list of ranges they cover, so a restart reads them back instead of fetching them ([ADR 0054](adr/0054-source-plugins-cache-older-rows.md)).

The graph applies the changes a node returns to its cached outputs and queues them for the nodes downstream. A node that returns no changes wakes nobody, and changes that alter nothing (an append of no rows, a revise of no rows with no rows) are checked, then dropped.

A node waits until all its inputs are connected and have data. It gets a reset of every input, in place of the changes, when it is new, when one of its inputs was rewired, when it had to wait, and after it failed. It also gets `Context::starting_over`, because a source has no inputs to show it the resets, and it must start each output it changes with a reset. If it doesn't, none of its outputs change.

A step reports every error it meets and keeps updating the nodes that don't depend on the one that failed. When a node's changes fail partway, the ones before the failure stay in its cache and reach its consumers, so the cache always matches what they were sent. A node that changed an output before failing updates again in the next step, with resets, so the ports it didn't change are brought up to date. It gets one such retry: a node that fails while starting over waits for new input or a wake.

### 6.4 Bus
- Request/response and pub/sub between plugins and the app.
- Covers commands, keybindings, context-menu entries, selection, crosshair sync and services.
- Uses the same versioned message format as roles.

The app makes one `Bus` and gives it to every plugin's host services. A plugin publishes and subscribes through host calls, behind the `bus` permission (§8), and gets each message as a result of its subscribe call ([ADR 0029](adr/0029-bus-and-sinks.md)). Messages, service requests and answers, and the commands the app runs wait in one queue, and when the app calls `Bus::deliver` after a step it hands them over in the order they were sent, each to its recipients in the order they subscribed, so what a node sees doesn't depend on where the graph put it. Each message carries the licence of what its publisher had read (§8).

The engine's topics have message types in `achart-abi`, and each name ends in the major version of its layout. `crosshair.1` carries where the pointer is over a chart, `symbol.1` the symbol a chart or watchlist shows, and `selection.1` a range of rows the user selected, so charts and panels follow each other (#60). Every message names its source, and the first two carry a link group or none. A window that gets a crosshair or a symbol skips its own and runs the chart layout's linking functions for its charts in that group (§4.1, [ADR 0051](adr/0051-chart-layouts-and-link-groups.md)). A layout that old decoders can't read goes on a new topic, such as `crosshair.2`. The first topic, `alert`, came before the rule ([ADR 0052](adr/0052-commands-and-shared-topics.md)).

A plugin offers commands to the app in its `achart.commands` section: each an id and a title, with the chords it suggests for them and the context menus they go in, a chart's plot or its own node. The app installs them on the bus when it loads the plugin, lists them with `Bus::commands` for a settings screen (#61), and decides which chord runs which command with the desktop host's `Keymap` (§4.7). When the user runs one, `Bus::invoke` sends it to every node of the plugin that handles commands, or `Bus::invoke_node` to one, as an invocation with the chart's time and price for a menu on a chart. `Bus::deliver` returns the invocations that reached no node, and the desktop host keeps them until the app takes them with `Host::take_unreached`, so the app can tell the user a command did nothing. Commands need no permission: the install screen shows them, and a plugin that offers any is journaled (ADR 0052).

Request and response go to services ([ADR 0046](adr/0046-service-contracts.md)). A service contract is a name and a version, and a plugin's `achart.services` section lists the services it provides, each with the version it implements, and those it needs, each with a range of versions. The app installs each plugin's services on the bus when it loads it, and the bus reports the needs no installed plugin meets. A plugin calls a service it needs through a host call, and the bus resolves the call to the installed plugin with the highest version the range takes, the first by id if two tie, and hands the request at the next delivery to the first node of that plugin that serves the service. The provider answers in a later update, and the answer reaches the caller at the delivery after it. Before the app removes a plugin, `Bus::dependents` lists the plugins whose needs it meets.

A source lists and searches what it can load, such as an exchange's symbols or a folder's files, through a catalog: an instance of the plugin outside the graph, built with the `InitCatalog` request, which serves the `source.catalog` contract with the plugin's grants and a store of its own. The app starts a source's catalog when its picker opens and stops it when the picker closes. A catalog resolves its settings from the plugin's defaults, the user's defaults and the workspace's values (ADR 0062). Listing makes no host edit, and the journal records only the edits that open an entry, as one undo group. [ADR 0067](adr/0067-sources-list-what-they-can-load.md) has the contract, its limits and what opening an entry changes.

The journal records no bus message. Every node that receives one, or a request, an answer or a command, is journaled, so the journal already holds the changes it returned, and the app's reactions, such as waking that node or adding one, are host edits it records too (§7). A replay gives the same outputs without a bus, and a crosshair moving costs the journal nothing (ADR 0052).

### 6.5 API evolution
- Role interfaces are semver'd.
- New optional functions and roles are minor versions. A role's messages, which no plugin of another role gets, leave `ABI_VERSION` as it is ([ADR 0043](adr/0043-plugins-derive-output-schemas.md), [ADR 0048](adr/0048-tool-plugins.md)).
- The host supports at least one previous major version at a time.
- Service contracts between plugins are semver'd too: a provider names the version it implements, such as `1.2.0`, and a plugin that needs it a range with Cargo's rules, such as `^1.2`. Below 1.0 the minor version counts as the major, so `^0.2` takes `0.2.x` and not `0.3.0`. Versions have no pre-release part ([ADR 0046](adr/0046-service-contracts.md)).

## 7. Determinism (D8)

- The engine owns a **logical clock**. Plugins never read wall-clock time; they get the time from the engine. The host passes each step its time, `step(now)`, and nodes read it from the `Context` they update with.
- Randomness only comes from a **seeded host RNG** (xoshiro256\*\*). Each node has its own generator, seeded from the graph's seed and the node's id, so adding a node doesn't change the numbers the others draw. A plugin node's generator crosses the ABI with each update and comes back, so a plugin draws the same numbers as the native node would.
- Node execution order is deterministic (stable topological order), and there is no plugin-visible concurrency.
- Non-determinism only enters at **`source` and `broker` boundaries**, and at **panels**, which the user reaches between steps ([ADR 0063](adr/0063-panel-role-and-achart-ui.md)). Their outputs are **journaled** (recorded), so any live session can be replayed exactly. Replays and backtests limit plugins by fuel only, and the journal records the runtime backend ([ADR 0005](adr/0005-split-host-from-runtime.md)). Bar replay and backtests use the same mechanism.

A node says it is a source or broker with `Node::journaled`. For every step the journal records the host's edits since the step before (adds, replaces, removes, restores by an undo, restarts, connects of either kind, disconnects, wakes, requests for older rows, the ids a workspace load leaves empty, the drawing, series, chart, window, owner and settings layer edits), the time, and what each journaled node returned: its changes per port, or its error. It also records the marks the undo history is rebuilt from: where groups start and end, the app edits, the edits each undo and redo made, and the history a load or a history check set ([ADR 0045](adr/0045-undo-history-across-reload-and-replay.md)). A replay starts from an empty graph with the same seed. It applies the edits, building nodes from their descriptions through the host's factory ([ADR 0008](adr/0008-settings-replace-the-node.md)), feeds the recorded results back without calling the journaled nodes, and runs every other node again. The changes a feedback edge holds between steps follow from the steps before, so a replay rebuilds them without the journal recording them ([ADR 0042](adr/0042-feedback-edges.md)). Every node has a description ([ADR 0017](adr/0017-every-node-has-a-description.md)), so every run can be replayed. A replay builds each node from the resolved settings the journal recorded and never resolves layers again, so it depends on no preferences, preset file or chart symbol ([ADR 0062](adr/0062-layered-settings-presets-and-sharing.md)). A stable hash of the outputs (FNV-1a, NaN canonicalized) checks that two runs agree.
- **Bar replay** is the node `BarReplay` between a source and the rest of the graph, which passes on the rows the clock has reached and is woken each time the host moves the clock ([ADR 0028](adr/0028-bar-replay-is-a-node.md)). It sends them as a revise at the end, never an append, so a replay fires no alert and sends no order to a live broker ([ADR 0037](adr/0037-history-never-arrives-as-an-append.md)).
- The host may measure the wall time of each node's update for a profiler, with a clock the app gives it, and keeps it apart from everything a replay compares (§4.4).
- Floating point: avoid fast-math. WASM float semantics are deterministic apart from NaN bit patterns, which we canonicalize.

## 8. Permissions (D9)

Plugins declare these in their manifest ([ADR 0012](adr/0012-plugin-manifest.md)), which the host reads before running them. The user approves them at install time, and may approve only some; the desktop host keeps each plugin's approval and asks again when an upgrade asks for more ([ADR 0059](adr/0059-plugin-installs-and-grants.md)). The plugin still runs, with `Grants` holding what both the manifest and the user allow, and the host refuses a call that needs anything else with a denied error ([ADR 0020](adr/0020-grants-and-typed-refusals.md)).

- `net: [hosts]`: outbound network to the listed hosts only: HTTP requests and server-sent events over HTTPS and WebSocket connections over WSS, or plain HTTP and WS to localhost. A host on a port other than the scheme's default is listed as `host:port` ([ADR 0022](adr/0022-http-host-calls.md), [ADR 0024](adr/0024-websocket-connections.md), [ADR 0025](adr/0025-server-sent-events.md)).
- `storage`: a private key-value store and file area.
- `secrets: [names]`: the host **signs or authenticates requests on the plugin's behalf**. Plugins never see raw keys. A call names a secret and where its value or an HMAC signature goes: a header, a query parameter, or a marker in the body or a WebSocket message. The user enters each secret once, as a token or a signing key, for the hosts it may go to, and any plugin granted its name may use it ([ADR 0026](adr/0026-secrets.md)).
- `orders: paper | live`: can send orders to a broker node, over a wire ([ADR 0027](adr/0027-orders-as-datasets.md)). The host gives a plugin's output the `orders` tag only with this grant, and `orders-live` only with `live`, so a paper strategy can't be wired into a live broker. A broker granted `net` is treated as live, whatever it declares. Init tells the plugin its grant. A live broker's orders pass through a gate that drops them until the user arms it, and a new node or a reset of its orders input disarms it ([ADR 0031](adr/0031-order-ports-and-arming.md)). A user may grant paper to a plugin that asks for live, and then the app labels the plugin "paper only" ([ADR 0020](adr/0020-grants-and-typed-refusals.md)).
- `read-graph`: can observe other nodes' outputs beyond its wired inputs.
- `bus: {publish: [topics], subscribe: [topics]}`: can publish on and subscribe to these topics of the bus, such as `crosshair.1` (§6.4, [ADR 0029](adr/0029-bus-and-sinks.md)). The two lists keep a panel that follows the crosshair from moving it, so the shared topics need no grant of their own ([ADR 0052](adr/0052-commands-and-shared-topics.md)).
- `user-hosts`: outbound network, as `net`, to the hosts the user names when they approve the plugin, such as a webhook sink's server ([ADR 0029](adr/0029-bus-and-sinks.md)).
- `notify`: OS notifications and sounds.
- `clipboard`, `files: pick` (a file chosen by the user through a dialog).

The graph records the licence rules of everything a node has read, and `Graph::licence` counts them, so an output built without its input's metadata is still forbidden where the input is (§5). The record only gets stricter: the graph can't see which rows a node keeps, so only replacing, restarting or removing the node clears it (ADR 0016). `Graph::restart` builds a node and every node downstream of it again from their descriptions, so a chain switched from a licensed feed to a free one relaxes in one edit: each restarted node drops its state and its record, and the nodes outside the set keep theirs. A node's `Context::read_licence` carries the record during its update, and a `PluginNode` hands it to the host calls made then through its `NodeLink`, so the host can check a sink's writes while the graph is busy. The record doesn't see rows a plugin brings in through `storage` or `read-graph`, and approving those permissions covers that data. A bus message carries the licence of what its publisher held, which joins the record the host checks for each plugin it reaches, so it can't carry licensed rows past these checks ([ADR 0029](adr/0029-bus-and-sinks.md)), and so do a service's requests and answers ([ADR 0046](adr/0046-service-contracts.md)); the graph's own record doesn't see it yet (#152). While the record forbids redistribution, the host refuses the node's network requests, connects and sends, since any part of a request or message can carry the rows out ([ADR 0022](adr/0022-http-host-calls.md)).

A plugin with any permission, that provides or needs a service, or that offers a command, is journaled (§7), since each one reaches outside the graph: a replay feeds back what it returned instead of running it, so it doesn't store, send or trade twice ([ADR 0021](adr/0021-storage-host-calls.md)).

Every plugin also gets fuel/time limits per call and memory caps, so a broken plugin can't freeze the app. The runtime backend enforces them. Fuel counts, and so the point where a plugin is stopped, differ between backends ([ADR 0005](adr/0005-split-host-from-runtime.md)).

## 9. Capability catalogue

Everything the architecture must make possible. → names the role or core feature it relies on.

**Data in**
- Exchange/broker feeds, REST/WebSocket, CSV/Parquet, databases → `source`
- Non-market data: metrics, sensors, odds, weather, on-chain, game economies → `source`, generic model
- Ticks, order books, trades → non-bar datasets
- News, earnings, economic calendar → event datasets
- Symbol search and instrument metadata (tick/lot size, multipliers, options chains, futures rollover) → `service`, and a source's catalog ([ADR 0067](adr/0067-sources-list-what-they-can-load.md))
- Market calendars: sessions, holidays, half-days, timezones → `service` + session-time scale
- Local cache, history backfill, gap fill, live/history merge → core + `source`
- Data licensing flags (no redistribution or export) → column metadata, a rule for each, which the graph records for every node that reads them (§5, §8)

**Transforms**
- Resampling, tick→bar, Heikin-Ashi, Renko, range, Kagi
- Aligning a dataset onto another's times (an as-of join), for multi-timeframe and multi-symbol inputs
- Split/dividend adjustment, FX conversion, normalization/indexing
- Synthetic instruments: ratios, spreads, baskets; comparing and overlaying symbols

**Compute**
- Single- and multi-output indicators, indicators built on other indicators, multi-timeframe, multi-symbol
- Pattern detection that outputs annotations
- Screeners and scanners over many symbols (headless batch)
- Alerts (condition → sink)
- Strategies → orders → fills → positions; backtest, paper and live brokers
- Portfolio and risk analytics, correlation
- ML inference inside plugins (e.g. ONNX in WASM)

**Rendering**
- Candles, OHLC, line, area, histogram, baseline, heatmap
- Charts without a time axis: volume/market profile, depth, footprint, point & figure, volatility surface
- Custom marks from plugins; log, percent and custom scales; multiple y-axes; themes → theme tokens in draw commands ([ADR 0039](adr/0039-theme-tokens.md))
- Millions of points with smooth zoom (level of detail)

**Interaction**
- Drawing tools with handles, snapping and saved state
- Crosshair, tooltips, legends, cross-chart sync
- Commands, keybindings, context menus, command palette
- Bar replay; undo/redo; snapshots
- Touch gestures (future frontends)

**UI**
- Panels: watchlist, order book, DOM ladder, positions, trade journal
- Toolbars, auto-generated settings forms from a plugin's config schema → host (§4.4: the settings schema and `SettingsForm`), widgets in `achart-ui` (ADR 0063)
- Settings per workspace, window, chart, symbol or timeframe, presets, and shared themes, presets, study sets and setups → settings layers and share files (§4.4, §4.7)
- Layouts, workspaces, whole UIs (`shell`, ADR 0064); multiple windows, chart grids

**Output and platform**
- Export to PNG, SVG or CSV; headless server rendering (chat bots posting charts)
- Sinks: Discord, Telegram, email, webhooks, sounds
- Python bindings and notebooks; a CLI for CI backtests and scanners
- Collaboration (CRDT-shared drawings and layouts)
- AI assistant plugins that read chart state and add drawings
- Plugin dev tools: SDK, test harness, graph inspector/profiler, per-plugin logs, hot reload → host (§4.4: logs, the meter of each node's fuel and time, `reload`)
- Distribution: plugin signing, versioning and dependencies, a registry later
- Localization, number and date formatting, colorblind-safe themes, screen-reader data tables

## 10. v0 test capabilities (proposal)

Each one is the **smallest version** that proves its extension point works end to end. These are not finished features.

| # | Capability | Proves |
|---|------------|--------|
| T1 | CSV bar `source` + a seeded random-walk `source` | Sources, datasets, the journal |
| T2 | `resample` transform (1m → 5m) | Transforms, the update protocol |
| T3 | SMA (with `Recompute`) and incremental EMA | Both plugin styles; compute chaining (EMA of SMA) |
| T4 | Candle + line `series` | Draw lists, scales, the wgpu frontend |
| T5 | Non-time chart: volume profile | The generic data model (D4) |
| T6 | Trendline `tool` | Hit-testing, handles, saved state, undo |
| T7 | Watchlist `panel` built with `achart-ui` + a raw-canvas panel | Both UI layers (D5) |
| T8 | MA-cross `strategy` + backtest `broker` | Strategy→broker flow, determinism (same run twice gives the same hash) |
| T9 | Alert → log/webhook `sink` with `net` permission | Permissions, the bus |
| T10 | Minimal `shell` that lays out a chart + watchlist | Whole UIs as plugins |
| T11 | Python: load CSV, run SMA, export PNG headlessly | Bindings, headless rendering |
| T12 | Bar replay of T1–T8 | Logical clock, journaling |

## 11. Proposed workspace layout

```
crates/
  achart-core/            data model, graph, scheduler, clock, calendar
  achart-view/            scales, the viewport, panes, the chart layout, the crosshair and
                          hit-testing (ADR 0013, ADR 0051)
  achart-draw/            draw-command types and theme tokens (shared by everyone)
  achart-ui/              optional widget library → draw commands, on achart-draw alone (ADR 0063)
  achart-abi/             plugin ABI messages: MessagePack for schemas, datasets, changes
  achart-host/            plugin host: runs plugins, permissions, I/O broker (no_std, wasm32)
  achart-host-wasmtime/   native WASM runtime backend for achart-host
    test-plugins/         test fixtures built for wasm32 with achart-sdk: achart-sources' random walk
  achart-frontend-wgpu/   native renderer + input
  achart-frontend-canvas/ Canvas2D renderer for browsers, on achart-draw alone (ADR 0068)
  achart-chart/           the chart a user pans, zooms and reads, shared by the desktop and web
                          hosts (ADR 0068)
  achart-web/             browser host: feeds, the chart, themes and the JS exports; the plugin
                          host behind a feature (ADR 0068)
  achart-host-browser/    browser WASM runtime backend for achart-host (#227)
  achart-tools/           drawing tools: the trendline, and the editor that creates, drags and
                          deletes drawings from input events (T6, ADR 0038)
  achart-series/          the Series trait, generic series (lines, area, baseline, histogram) and
                          the helpers other series use to read datasets (T4, ADR 0030, ADR 0065)
  achart-desktop/         native host for desktop apps: the window and event loop, plugins on
                          wasmtime, a file store per plugin and windows of charts; later workspaces,
                          plugin installs and the trust screens (ADR 0023, ADR 0053)
  achart-workspace/       workspace.json: a saved graph with its drawings, settings layers and each
                          window's chart layout, as JSON text with a format version (ADR 0035,
                          ADR 0051, ADR 0066), and share files (ADR 0062)
  achart-render-cpu/      headless rasterizer for PNG export (tiny-skia)
  achart-py/              PyO3 bindings
  achart-sdk/             Rust plugin SDK: exports a node as a plugin
abi/                      plugin message schemas (versioned)
plugins/                  first-party plugins, and the native crates they're built from, which assume
                          a kind of data such as bars or orders. Published, but outside the engine:
                          engine crates use them only in tests and test plugins (ADR 0030)
  indicators/             achart-indicators: SMA and EMA as native nodes (T3)
  sma/, ema/              those indicators built as plugins with achart-sdk
  alert/                  the alert sink, built as a plugin with achart-sdk (T9)
  trendline/              achart-tools' trendline built as a tool plugin with achart-sdk (ADR 0048)
  sources/                achart-sources: CSV bars and a random walk, native until the SDK can
                          build sources (T1)
  transforms/             achart-transforms: resample, volume profile, align and bar replay,
                          native for now (T2, T5, T12)
  trading/                achart-trading: orders, fills and positions, an MA-cross strategy and a
                          backtest broker (T8, ADR 0027, ADR 0049)
  market-series/          achart-market-series: candles, OHLC bars, markers and volume profiles,
                          native for now (T4, T5)
  candles/, line/         the candle and line series built as series plugins (ADR 0065)
examples/
  first-plugin/           the code of the "your first plugin" guide: a plugin, and a program
                          that runs it in a graph with the wasmtime host
web/                      the web package: achart-web-package, the cdylib with the series and
                          indicators compiled in, and the TypeScript wrapper (ADR 0068)
demo/                     demo app: achart-desktop with the random-walk and SMA plugins on a plain chart
```

Our app lives in `TJKDev1/achart-app` and ChartScript in a repo of its own; both depend on
these crates ([ADR 0023](adr/0023-open-app-and-desktop-host.md)).

## 12. Open questions

1. ~~Plugin ABI~~ **Resolved** ([ADR 0001](adr/0001-plugin-abi.md)): a home-made ABI directly on `wasmtime`, with I/O host calls as request and later result.
2. ~~Graph ownership~~ **Resolved:** the engine only needs to support graphs. How they get built is a UI concern. By default, "Add RSI" wires the nodes automatically. A visual node editor for power users can come later as a plugin.
3. ~~Text input and IME~~ **Resolved** ([ADR 0009](adr/0009-text-input.md)): the plugin keeps and draws the text, and the host runs the platform input method and sends the plugin focus, preedit, commit and edit-key events.
4. ~~Workspace/storage format~~ **Resolved** ([ADR 0010](adr/0010-workspace-folder.md)): a folder with `workspace.json`, MessagePack journals and a storage area per plugin.
5. ~~Plugin languages beyond Rust~~ **Resolved:** v0 ships a Rust SDK only. ADR 0001 gave up Extism's SDKs for other languages, so the ABI gets documented well enough for others to write SDKs later. Python bindings for the host are separate (D11).
6. ~~Project name~~ **Resolved** ([ADR 0011](adr/0011-crate-names.md)): keep AChartEngine, and rename the crates to `achart-*` before the first release.

## 13. Engine work after v0

The v0 tests (§10) prove each extension point once. A usable chart also needs the pieces below,
which belong in the engine because every app and plugin on top would otherwise rebuild them. What
an app builds from them (legends, brokers, order lines, a scripting language, a plugin registry)
stays out of the engine. The viewing, crosshair, hit-testing and formatting work goes in
`achart-view` ([ADR 0013](adr/0013-view-crate.md)).

| Area | Work | Issue |
|------|------|-------|
| Viewing | Viewport with pan, zoom and an auto-scaled y range | #112 |
| | Panes in a chart that share the x-axis, and several y-axes | #116 |
| | Level of detail for large datasets (§5) | #118 |
| | Session-time scale that hides closed periods (§5) | #121 |
| Interaction | Input events from the frontend, and hit-testing in the core | #113 |
| | Crosshair and the series values under the cursor | #114 |
| | The bus (§6.4) | #117 |
| | Undo and redo of host edits | #119 |
| Data | Align a dataset onto another's key, for multi-timeframe and multi-symbol inputs | #122 |
| | Load older rows when the view reaches the start | #123 |
| | Column metadata for display format and export rules | #124 |
| Display | OHLC bars, area, histogram, baseline and marker series | #125 |
| | Number and date formatting per locale | #126 |
| Host | Enforce permissions (§8), and the storage and secrets host calls | #127 |
| | Save a graph into a workspace and rebuild it (ADR 0010) | #128 |
| | Plugin logs, per-node timing and hot reload | #129 |
| | Plugin signatures, versions and dependencies | #130 |
| Frontend | Several windows on one engine | #131 |
| | Accessibility: the semantic tree (§4.3) and screen-reader tables | #132 |
