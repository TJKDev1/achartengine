# Glossary

Plain-language definitions of the terms in [DESIGN.md](DESIGN.md), each with the section that
defines it. Where this page and DESIGN or its ADRs disagree, they win.

**Arming**: the user's switch on a live broker. Its orders input passes through a gate that drops
orders until the user arms it, and a new node or a reset of that input disarms it
([§8](DESIGN.md#8-permissions-d9), [ADR 0031](adr/0031-order-ports-and-arming.md)).

**Broker**: the plugin role that turns orders into fills and positions: a backtest, paper or live
exchange ([§6.1](DESIGN.md#61-roles)). When §4.4 says the plugin host "brokers" I/O, it means
the host makes network, storage and secret calls on a plugin's behalf, which is unrelated to this
role ([§4.4](DESIGN.md#44-plugin-host-achart-host)).

**Bus**: the channel between plugins and the app for commands, UI events and services, outside
the graph's wires. Messages published during a step reach subscribers after it, in publish
order ([§6.4](DESIGN.md#64-bus)).

**Change**: one of the four messages a node receives on an input: `reset`, `append`,
`update_last` or `revise` ([§6.3](DESIGN.md#63-update-protocol-d7)).

**Column**: a named, typed array of values in a dataset: `f64`, `i64`, timestamp,
string-dictionary or bool. It may have missing values and carries metadata
([§5](DESIGN.md#5-data-model)).

**Column metadata**: a column's precision, unit and licence (`ColumnMeta`). It tells the view how
to show the values and the host what may be done with them ([§5](DESIGN.md#5-data-model)).

**Dataset**: a set of columns of equal length, optionally with a key column. Bars, ticks, orders
and events are all datasets ([§5](DESIGN.md#5-data-model)).

**Drawing**: something the user draws on a chart, such as a trendline: the kind of the tool that
made it and the tool's state as MessagePack bytes. The graph keeps drawings, so their edits are
host edits that undo takes back
([§4.1](DESIGN.md#41-engine-core-achart-core-and-view-achart-view), [ADR 0038](adr/0038-drawings-and-tools.md)).

**Feed**: a native source node of the web host that emits the rows a page gives it, as `reset`,
`append`, `update_last` or older rows ([§4.8](DESIGN.md#48-web-host-achart-web), [ADR 0068](adr/0068-lite-web-build.md)). Not the price feed
of a paper account ([ADR 0107](adr/0107-one-account-for-all-markets.md)).

**Feedback edge**: a connection that hands the changes its source makes in one step to its
target at the start of the next, so a strategy can read its broker's fills. The wires then form
a loop, but the order the nodes run in doesn't: the target runs before the source in every step
([§6.2](DESIGN.md#62-graph), [ADR 0042](adr/0042-feedback-edges.md)).

**Fuel**: the instruction budget the runtime backend gives a plugin for each call. Every request
gets the same fuel, so a plugin stops at the same point on every run of the same backend
([§4.4](DESIGN.md#44-plugin-host-achart-host)).

**Grants**: the permissions a plugin runs with: those its manifest declares and the user approved.
The host refuses a call that needs anything else with a denied error
([§8](DESIGN.md#8-permissions-d9)).

**Host edit**: a change the host makes to the graph: add, replace, remove, restore (an undo
putting a node back), restart, connect (over a forward or a feedback edge), disconnect or wake,
or an add, change or remove of a drawing. The journal records them, and undo takes them back. A
wake and a view wire have nothing to take back
([§7](DESIGN.md#7-determinism-d8), [§4.1](DESIGN.md#41-engine-core-achart-core-and-view-achart-view)).

**Journal**: the record of a run. For every step it holds the host edits, the time, and what each
journaled node (a source, a broker, or a plugin with any permission) returned, so a replay feeds
those results back and runs every other node again. It also marks where groups of edits start and
end, the edits each undo and redo made, and the undo history a load set, so a replay rebuilds the
history ([§7](DESIGN.md#7-determinism-d8),
[ADR 0045](adr/0045-undo-history-across-reload-and-replay.md)).

**Kernel**: one indicator's maths, fed one bar at a time. Nodes and ChartScript scripts run the
same ones ([ADR 0094](adr/0094-indicator-maths-crate.md)).

**Key**: the column a dataset is ordered by, often time. It must be an `f64`, `i64` or timestamp
column in ascending order, with no NaN or missing values ([§5](DESIGN.md#5-data-model)).

**Knob**: a theme token such as `knob.roundness` or `knob.canvas` that the base writes other
tokens in terms of, so setting it moves all of them unless a layer sets one of them itself
([ADR 0060](adr/0060-theme-layers-and-knobs.md)).

**Licence**: the part of column metadata that says whether the values may be exported or
redistributed. The graph records the licence of everything a node has read, and the host checks
each call a plugin makes that sends data out of the app against that record
([§5](DESIGN.md#5-data-model), [§8](DESIGN.md#8-permissions-d9)).

**Lite build**: the web build without the plugin host, with its series and indicators compiled
in. The **full build** is the same crate with the plugin host ([§4.8](DESIGN.md#48-web-host-achart-web), [ADR 0068](adr/0068-lite-web-build.md)).

**Logical clock**: the time the engine gives nodes in place of the wall clock. The host passes it
to each `step(now)`, and nodes read it from their `Context` ([§7](DESIGN.md#7-determinism-d8)).

**Manifest**: a plugin's id, version, roles and permissions, and an optional display name, icon,
author and summary, stored in the module's `achart.manifest` section so the host can read it
without running the plugin
([§4.4](DESIGN.md#44-plugin-host-achart-host), [ADR 0012](adr/0012-plugin-manifest.md)).

**Node description**: a node's kind (a plugin's id and role, or a built-in name) and its
settings as MessagePack bytes. The host's factory builds a node from it, so journals, workspaces
and undo can all rebuild nodes
([§6.2](DESIGN.md#62-graph), [ADR 0017](adr/0017-every-node-has-a-description.md)).

**Pane**: one of the stacked plots of a chart. Panes share the x-axis and each has its own height
and y-axes. The layout is app state the journal doesn't record
([§4.1](DESIGN.md#41-engine-core-achart-core-and-view-achart-view), [ADR 0018](adr/0018-panes-are-app-state.md)).

**Panel**: the plugin role for a UI surface such as a watchlist: a graph node that also draws an
area the shell gives it and handles the input routed to it, between steps
([§6.1](DESIGN.md#61-roles), [ADR 0063](adr/0063-panel-role-and-achart-ui.md)).

**Port**: a typed input or output of a graph node, described by a dataset schema. An input lists
only the columns it reads, the key type it needs and any tags it requires (see **Tags**)
([§6.2](DESIGN.md#62-graph)).

**Preset**: a named set of settings values for one plugin. A plugin's built-in presets are in
its settings schema and set inputs only; the user's are share files. A node follows at most one
([§4.7](DESIGN.md#47-desktop-host-achart-desktop), [ADR 0062](adr/0062-layered-settings-presets-and-sharing.md)).

**`Recompute`**: the adapter in `achart-core` that turns every change into "here is the full
input, give me the full output", so an indicator can be one function. The `Recomputed` node
wraps a `Recompute` and sends on only the rows that differ from its last output
([§6.3](DESIGN.md#63-update-protocol-d7)).

**Resting order**: an order a broker keeps open across bars until it fills, is cancelled or passes
its `until`. A cancel is a row of the orders dataset that names the order by its time and id, and
the `remaining` column of the broker's fills says which orders rest
([ADR 0049](adr/0049-resting-orders-stops-and-cancels.md)).

**Revise**: the change that replaces rows `start..end` of a dataset with new rows, which may be
more or fewer. Rows count from 0 in the dataset before the change, and the key must stay sorted
([§6.3](DESIGN.md#63-update-protocol-d7)).

**Role**: a versioned message interface a plugin exports, such as `source`, `compute`, `broker`,
`sink` or `shell`. A plugin may export several ([§6.1](DESIGN.md#61-roles)).

**Schema**: a dataset's column names and types and its key type. A port's schema is fixed when the
node is added ([§6.2](DESIGN.md#62-graph)).

**Seed**: the number a graph's random generators start from. Each node's generator is seeded from
the graph's seed and the node's id, so adding a node doesn't change what the others draw
([§7](DESIGN.md#7-determinism-d8)).

**Service contract**: a name and a semver version for the requests and answers one plugin sends
another over the bus. A plugin's `achart.services` section lists the services it provides, with
their versions, and those it needs, with ranges such as `^1.2`, and the bus sends each request
to the installed plugin with the highest version the range takes
([§6.4](DESIGN.md#64-bus), [ADR 0046](adr/0046-service-contracts.md)).

**Settings layer**: one layer of the stack a node's settings resolve from, such as the user's
defaults, one chart's values or one node's values for a symbol. The topmost layer that holds a
value that fits wins, and the node is built from the result. The graph keeps the layers as bytes
it doesn't read ([§6.2](DESIGN.md#62-graph), [ADR 0062](adr/0062-layered-settings-presets-and-sharing.md)).

**Settings schema**: the settings a plugin's node takes, each with a type, a default, limits and
a label, in groups a form shows as sections. It is stored in the module's `achart.settings`
section, and the host checks a node's settings against it before it builds the node
([§4.4](DESIGN.md#44-plugin-host-achart-host), [ADR 0040](adr/0040-settings-schemas.md)). It is
unrelated to a dataset's **Schema**.

**Share file**: a theme, overlay, preset, set of defaults, study set or layout as one readable
file, or a setup as a folder of them, with a header naming the plugins it needs. It is data: it
never installs a plugin, runs code or touches the trust screens
([§4.7](DESIGN.md#47-desktop-host-achart-desktop), [ADR 0062](adr/0062-layered-settings-presets-and-sharing.md)).

**Shell**: the plugin role that arranges panels and charts into a whole UI, such as a scalper
layout. One shell runs for the whole app, outside the graph and with no permissions, and the host
keeps the windows' charts, panels and trust screens ([§6.1](DESIGN.md#61-roles),
[ADR 0064](adr/0064-shell-role.md)).

**Sink**: the plugin role for side effects out of the app, such as an alert to Discord or a CSV
export. It speaks the compute messages, and the host refuses a sink that declares outputs
([§6.1](DESIGN.md#61-roles), [ADR 0029](adr/0029-bus-and-sinks.md)).

**Source**: the plugin role that brings datasets in from outside, such as an exchange WebSocket or
a CSV file. Sources and brokers are where non-determinism enters, so they are journaled
([§6.1](DESIGN.md#61-roles), [§7](DESIGN.md#7-determinism-d8)).

**Step and wake**: the graph runs in steps. `wake(node)` asks a node to update in the next
`step(now)`, which updates every woken node and every node with changes waiting, in topological
order ([§6.3](DESIGN.md#63-update-protocol-d7)).

**Tags**: strings on a port that the core gives no meaning. An input that lists a tag accepts only
an output that has it, which is how a broker's orders input refuses anything but orders
([§6.2](DESIGN.md#62-graph), [ADR 0031](adr/0031-order-ports-and-arming.md)).

**Theme layer**: values for some theme tokens, such as a theme file, the user's changes or one
chart's. A theme is the engine's base, a stack of layers and a mode, light or dark, and for each
token the topmost layer that sets it wins ([ADR 0060](adr/0060-theme-layers-and-knobs.md)).

**Theme token**: a named colour, length, duration or number of the theme, such as `color.up`,
`width.line` or the knob `knob.weight`. Draw commands name tokens instead of fixed values, and
the host resolves them with the current theme when it draws, so changing the theme restyles
every plugin without running it
([§4.3](DESIGN.md#43-widget-library-achart-ui), [ADR 0039](adr/0039-theme-tokens.md)).

**Tool**: the plugin role for interactive drawings with handles, such as a trendline. A tool keeps
no state: the host's editor runs the gestures and asks the tool to create, drag and draw a
drawing's state. A tool plugin answers those calls as the Create, Drag and Draw messages
([§6.1](DESIGN.md#61-roles), [ADR 0038](adr/0038-drawings-and-tools.md),
[ADR 0048](adr/0048-tool-plugins.md)).

**View wire**: a connection that the app makes for what a panel shows now, such as the account of the
chart in front. It isn't the user's: it makes no undo step and isn't saved
([§6.2](DESIGN.md#62-graph), [ADR 0108](adr/0108-view-wires.md)).

**Viewport**: the visible range of keys plus a y range, fixed or fitted to the visible rows. It is
app state the journal doesn't record
([§4.1](DESIGN.md#41-engine-core-achart-core-and-view-achart-view)).

**Way up**: how a page on the lite build moves to the full build when it adds a plugin, keeping
its code and its chart ([§4.8](DESIGN.md#48-web-host-achart-web), [ADR 0068](adr/0068-lite-web-build.md)).

**Workspace**: a folder that holds a saved graph (`workspace.json`), its journals and a storage
area per plugin ([§6.2](DESIGN.md#62-graph), [ADR 0010](adr/0010-workspace-folder.md)).
