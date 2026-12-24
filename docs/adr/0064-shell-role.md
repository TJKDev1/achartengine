# 0064: A shell arranges each window, and the host keeps the content and the trust marks

- Status: accepted, amended by [ADR 0098](0098-nodes-own-nodes.md) (the app hears of panels that open and close), #306 (the layouts of the messages and calls, which events act, and what the host and app refuse), [ADR 0074](0074-developer-control-channel.md) (the title bar shows a `Dev` mark while the developer control channel is open, and no shell host call acts during a command the channel runs), [ADR 0075](0075-command-palette.md) (the host draws the command palette, and the shell opens it with call 33), #593 (a Charts item says where the charts' legends start), [ADR 0078](0078-toggle-command-state.md) (Installed says whether each toggle is on), [ADR 0065](0065-series-plugins.md)'s amendment for #688 (call 36 sets a chart's type), #684 to #689 (what the shell's chrome needs from the host: chord labels, the tool plugins and the active tool, the time zone, the readout's parts, and each chart's source with its connection state, which a source reports with host call 38) and #722 (the readout's change is since the previous session's close or a day before, and says which), #736 (call 39 selects or clears a drawing tool), [ADR 0102](0102-quotes-from-a-source.md) (a source's quotes instance reports its connection with host call 38 too), #843 (a late View is logged, and only a hung one fails the shell) and #1050 (Set timeframe loads the chart's source, and View lists the timeframes the source offers)
- Date: 2026-12-12
- Issue: #269
- Depends on: #267 ([ADR 0062](0062-layered-settings-presets-and-sharing.md), PR #312)
- Amends: [ADR 0056](0056-keymap-and-preferences.md) (keys reach the shell and panels before the keymap, and the host reserves chords), [ADR 0058](0058-several-windows-on-one-host.md) (a window holds panels as well as charts)

## Context

DESIGN §6.1 lists a `shell` role that "arranges panels and charts into a whole UI", and T10 (#21)
proves it with a minimal shell that lays out a chart and a watchlist. AChart's whole interface is
one shell, `shell.default`, with four layouts (achart-app DESIGN-SYSTEM §2): Workstation, with a
drawing toolbar and a docked watchlist; Focus, where the chart fills the window and controls float
in islands; Native, with chart tabs in the title bar; and Grid, with a table of values above the
chart. Every layout shows the symbol and last price large in each chart's corner, drawn in a token
the shell declares (`"plugin/shell.default/readout-size"`,
[ADR 0061](0061-theme-roles-surfaces-fonts-dashes.md)). The user can replace the shell but not
remove it (achart-app VISION §3).

What exists: `achart-desktop`'s `Windows` keeps each window's `ChartLayout`
([ADR 0051](0051-chart-layouts-and-link-groups.md),
[ADR 0058](0058-several-windows-on-one-host.md)), draws its charts and dividers, routes the pointer
to the chart under it and keys to the chart last clicked, and links charts through the bus. Panels
are graph nodes that draw into an area the host gives them
([ADR 0063](0063-panel-role-and-achart-ui.md)). The trust screens are the host's
([ADR 0059](0059-plugin-installs-and-grants.md)), `color.live` and `color.paper` are host-only and
mark real money on the window frame and the title bar (ADR 0061), and the app's title bar is drawn
by the host where the platform allows it (DESIGN-SYSTEM §7). #243 will save the windows in
`workspace.json` version 5.

[ADR 0062](0062-layered-settings-presets-and-sharing.md) (#267) makes windows, a chart's identity,
symbol and timeframe, and each node's owner (the chart or window it belongs to) a part of the graph,
changed by typed host edits that the journal records and undo takes back. This record depends on it
for every call below that changes a window or a chart. [ADR 0065](0065-series-plugins.md) (#270)
adds app edits to the undo history, two byte strings in the open group that apply an edit and take
it back, which an undo hands back for the app to apply (#317), and states the rule this record
follows for which UI state is undoable.

A shell sees each window's charts with their symbols and readouts, the panels and their titles,
the keys typed into its own controls and its own commands. Anyone can write one, so it can't be
trusted the way the host is. The threat this record guards against includes a shell working with
another installed plugin that has permissions, such as `net`, to carry what the shell sees out of
the app or to act for the user without the user's say. One such path stays open by design: while
the user types in the shell, it may set a chart's symbol to any string, which a networked source
then fetches, so a shell can pack what it sees into symbols. The amendment caps a symbol at 64
bytes and a timeframe at 16 (#306).

## Options

What the shell owns:

1. **The arrangement; the host keeps the content.** The host keeps the windows, each window's
   chart layout and its panels, and draws the charts. The shell decides where each goes, draws
   everything between and over them (toolbars, docks, tabs, menus, islands, the corner readout),
   and edits the content through host calls. A second shell reads the same content.
2. **Everything in the window,** charts included, as one canvas. The shell would need every
   series' data, and swapping shells would lose the charts' state.
3. **Only toolbars,** around a layout the host fixes. Focus's floating islands and Native's
   title-bar tabs couldn't be built.

How the shell places charts:

1. **A region that shows the window's whole chart layout, or one chart of it alone.** The host
   lays the tree out in the region and handles its dividers, as it does today. One chart alone
   is how a shell maximizes a chart or shows tabs.
2. **Each chart in an area the shell computes.** The shell would mirror the layout tree and
   redo the divider maths of ADR 0051 in every shell.

Whether a shell is a graph node:

1. **No: one plugin instance per app,** outside the graph, like a tool but keeping its state.
   It reads no data, and what it changes in the graph (opening a panel adds a node) is a host
   edit the journal records anyway.
2. **A node, like a panel.** The user's choice of shell would sit in each workspace's graph and
   in its undo history.

What a shell may reach:

1. **No permissions.** A shell declares no `net`, `storage`, `bus`, `clipboard` or any other
   permission, and no services; the host refuses a shell that does. What it sees of the user's
   work it can't send anywhere itself, and its layout state is saved by the host in the
   workspace, which is all it would have used storage for.
2. **Permissions as any plugin has them.** A shell granted `net` could send out every symbol the
   user looks at, and the install screen would have to explain why a layout needs that.

How a shell's layout is saved:

1. **Opaque state bytes per shell in the workspace,** as a drawing's state is
   ([ADR 0038](0038-drawings-and-tools.md)), beside the windows and their chart layouts in the
   engine's format. Each shell keeps its own state, so switching back restores it, and a shell
   that isn't installed keeps its state in every save.
2. **A layout format in the engine** that every shell reads. It would have to name docks,
   islands and tabs, which differ from shell to shell.

How the user swaps shells:

1. **An app setting** naming the shell, in the preferences of ADR 0056. Every workspace opens in
   it.
2. **A setting per workspace.** A workspace sent by someone else would change the user's whole
   interface.

What happens when a shell fails:

1. **The host draws a plain window,** the chart layout filling it as today, with a bar that says
   the shell stopped, lists the window's panels, and offers to restart the shell, reset its
   layout or pick another shell.
2. **The app closes,** losing whatever wasn't saved, which nothing in a layout justifies.
3. **The host falls back to a built-in shell** with docks and toolbars. That is a second shell
   to design and keep, in the engine, for a state the user leaves in one click.

## Decision

Option 1 in each case.

### What the host keeps

The host draws and owns:

- the windows, their sizes and positions, and the operating system's window title;
- the title bar where the host draws it, with the window buttons, the app's icon and an entry
  that opens the plain window's Shells menu, and the `color.live` and `color.paper` marks on it
  and on the window frame;
- the trust screens, the message dialogs of #277 and the settings form of
  [ADR 0062](0062-layered-settings-presets-and-sharing.md), on a layer above everything the shell
  and panels draw, with the input they take while open;
- each window's chart layout, the charts in it and their input (pan, zoom, the crosshair,
  drawing tools), and the dividers between charts;
- the panels open in each window, as graph nodes (ADR 0063), and a mark for each hidden panel
  whose plugin holds a permission;
- the keymap and the chords the host reserves: save, the settings screen, the panic key
  (achart-app VISION §3), the shell chord, Inspect and panel focus. A shell never receives
  these chords and has no call that triggers them;
- the notice in the place of a failed panel, and the plain window.

The shell gets the rest of the window: the content area inside the host's title-bar controls and
frame, and, when the host draws the title bar, an area of it for the shell's content, such as
Native's tabs or Focus's symbol (DESIGN-SYSTEM §7). It draws there on surface step 1 over
`color.chrome`. Any part of that area the shell doesn't claim as a region (below) drags the
window, and a double-click on it maximizes, as on a system title bar. With the system title bar,
the entry to the Shells menu goes in the window's system menu where the platform has one.

### The role and its messages

`Role::Shell` is tag 5 in the manifest. The app names the shell in its preferences, and the host
runs one instance of it, which arranges every window. A shell keeps its state between messages. It
may declare commands ([ADR 0052](0052-commands-and-shared-topics.md)) and theme tokens
([ADR 0060](0060-theme-layers-and-knobs.md)), and may link `achart-ui`. Its messages ship in ABI
version 11 with the others (#314).

| Request | Tag | Fields | Response | Tag |
|---------|-----|--------|----------|-----|
| Theme | 9 | as a panel's (ADR 0063) | done | 10 |
| Input | 11 | `[11, window, event]`, as a panel's with the window set | `[12, handled, redraw, wake, cursor]`, wake always false | 12 |
| Start | 12 | its saved state or nil | done | 10 |
| Installed | 13 | the installed panel and tool plugins with their names, each tool's icon, the active tool, and every command with its title, chords and their labels | done | 10 |
| View | 14 | a window: its size, the content area, the title-bar area or nil, its charts, its panels and the keyboard target | the window's items, a text area or nil | 13 |
| Command | 15 | one of the shell's own commands, with its window | done | 10 |
| Save | 16 | nothing | its state as bytes | 14 |

Theme's layout is the panel's four lists, engine and plugin tokens apart, as ADR 0063's
amendment records (#300).

**Installed** is sent after Start and again when a plugin is installed or removed, or the keymap
changes, so a shell can offer "add panel" and a list of commands. The command palette is the
host's, which a shell opens with call 33 ([ADR 0075](0075-command-palette.md)).

**View** lists the window's charts in the layout's order, each with its id, symbol, timeframe,
link group and the readout: the first series' main value, such as a candle's close
([ADR 0065](0065-series-plugins.md#amendment-a-series-main-value-831)). It is read at the crosshair
or at the last row, and written with the locale and the column's precision (DESIGN §4.1). That is the number the corner readout
shows, and the host computes it the way the legend does, so the shell needs no data. It lists the
window's panels, each with its node, plugin and the title from the panel's last View. The answer
is the window's items in the order they're drawn, later on top:

| Item | What it is |
|------|------------|
| Shell drawing | draw commands on a surface step, and the regions where the shell takes input |
| Charts | an area showing the whole chart layout, or one chart of it alone, and where their legends start (#593) |
| Panel | a panel's node, its area and its surface step |

The host draws the items in order, each inside a clip to its area (#290), and a panel's popover
(ADR 0063) above them all. A panel or chart the answer leaves out is hidden, and keeps running. A
layout may be shown once in a window, and with it no chart alone. As with a panel, the host asks
for a View only when something it lists changed or an Input asked for a redraw, and draws the
items it has otherwise; a View gets the same fuel and deadline as a panel's, and may make
only the log and measure host calls.

**Input routing.** For a pointer event the host walks the items from the top: a shell region, a
panel or a chart whose area holds the point takes it, and a point no item holds goes to the
shell. A press captures the pointer for whatever it landed on until the release, as for panels.
A secondary-button press on a chart goes to the shell with the chart, so the shell draws the
context menu from the chart-plot entries of ADR 0052; the host keeps the time and price under the
press for the command the user picks. Keys go to the host's reserved chords first, then to the
window's keyboard target, which the shell may be, and then to the keymap. The shell receives text
and input-method events when it is the target, and answers View with a text area, as a panel does.
It gets no clipboard of its own: on the platform's paste chord in a shell text field, the host
reads the clipboard and sends its text as committed text, and the shell can't copy out.

The host reserves F6 and Shift+F6 in every window so a user can reach panels even when a
shell holds the keyboard or the app runs without one (#472). The app can remap either chord
in `ReservedChords`; a shell can't override them. On a conflict, save, settings, panic, Shells
and Inspect keep priority, followed by forward and then backward focus. The host consumes
repeats and releases but moves focus only on a press.

F6 visits each shown panel once in placement order, starting at the first when the charts or
shell have the keyboard. After the last panel it returns to the focused chart if visible,
otherwise to the first visible chart. With no chart showing it wraps to the first panel.
Shift+F6 walks the same stops backward. A failed panel's notice
takes its place. Only the active tab counts in the plain window. With no panels showing,
F6 and Shift+F6 move the keyboard from the shell to the visible chart.

### Host calls

A shell's calls act for the user, so it may make them only while it handles a press, a key or
one of its own commands: during an Input whose event is a pointer press or release, a key, a text
event or an accessibility action, or during a Command. Moving the pointer or turning the wheel
lets it change nothing. Each call is answered at once with the value form of ADR 0063.

| Call | Tag | What it does |
|------|-----|--------------|
| Open window | 17 | opens a window and answers its key |
| Close window | 18 | closes a window |
| Keyboard target | 19 | sets a window's keyboard target: a chart, a panel or the shell |
| Open panel | 20 | opens a panel of an installed plugin in a window, adding its node, and answers its node id |
| Close panel | 21 | closes a panel, removing its node |
| Move panel | 22 | moves a panel to another window |
| Split chart | 23 | splits a chart in a direction and answers the new chart's id |
| Remove chart | 24 | removes a chart from its layout |
| Move chart | 25 | moves a chart to another window (ADR 0058's `move_chart`) |
| Set symbol | 26 | sets a chart's symbol, and its link group's |
| Set timeframe | 27 | loads a chart's source in another timeframe and names the chart by it (#1050) |
| Set link group | 28 | puts a chart in a link group, or none |
| Run command | 29 | runs a command by its id, on a node for a node's menu entry, as if the user had pressed its chord |
| Open settings | 30 | opens the host's settings form for a target layer and a view |
| Plugin manager | 31 | opens the plugin manager |
| Install | 32 | opens the install flow, and takes no arguments |
| Open palette | 33 | opens the host's command palette ([ADR 0075](0075-command-palette.md)) |
| Set chart type | 36 | draws a chart's prices with another kind of series ([ADR 0065](0065-series-plugins.md)'s amendment for #688) |
| Set active tool | 39 | selects a drawing tool for the next press on a chart, or clears the selection |

What a call changes goes in the undo history by
[ADR 0065's rule](0065-series-plugins.md#what-the-history-holds): typed graph host edits for what
the graph must check, cascade on removal or resolve settings from, app edits for the user's edits
to an arrangement the engine doesn't read, and view state outside the history:

- Opening and closing a window, opening, closing and moving a panel, and setting a chart's symbol
  and timeframe are [ADR 0062](0062-layered-settings-presets-and-sharing.md)'s typed host edits,
  which the journal records and undo takes back. Closing a window is one group: the window, its
  charts and the panels it owns go together.
- Splitting, removing and moving a chart are
  [ADR 0062](0062-layered-settings-presets-and-sharing.md)'s host edits for the chart together with
  an app edit for the window's split tree, in one group, so an undo puts the chart back in its place
  in the layout.
- Putting a chart in a link group, and the shares of a layout's dividers, are app edits (#317) in
  the history. The host draws the dividers and records a drag as one app edit on release.
- The viewport, the crosshair, focus and the keyboard's target, scroll positions, window geometry,
  whether a panel is shown, and a shell's private state are view state, outside the history.

A window holding only panels, with no chart, stays open.

Run command sends the app's commands to the app and a plugin's through `Bus::invoke`. For a
chart-plot entry the time and price come from the host's last secondary-button press on a chart,
never from the shell, so a shell can't make up the point a command acts at. Open settings takes
[ADR 0062](0062-layered-settings-presets-and-sharing.md)'s target layer (a node, a chart, a window,
the workspace, your defaults or a preset) and its view (primary or full).

Nothing a shell calls skips a trust screen: arming a live broker and approving a plugin stay the
host's, and a command that sends an order passes the gate of ADR 0031 as one from a key press
does. A hidden panel whose plugin holds any permission shows its mark in the host's title bar,
which lists such panels, so a shell can't run a panel with network access out of sight.

### Saving

`workspace.json` version 5 belongs to #243, which saves several windows. It gives each window an
optional `panels: []` of the node ids of its panels and the top level an optional `shells: {}`, a
map from shell id to that shell's state as MessagePack in hex, which #243 writes empty until a
shell runs (#308). `panels` is filled from each node's owner and is there only until the owners
are saved: version 6 saves the owners in the graph and drops `panels`, and reading a version 5
file turns its `panels` into owners. Before a save the host sends the running shell Save and
writes its answer under its id; the other shells' states are kept as they were read. Opening a
workspace starts the shell with its state from the map, or nil.

How a shell's state goes into a shared layout file, kept readable so the import preview can show
what it changes, is #299's to decide ([ADR 0062](0062-layered-settings-presets-and-sharing.md)'s
share format).

### Swapping shells

Changing the shell setting saves the running shell's state into the session's map, stops it, and
starts the new one with its own state from the map, or nil, then sends it Theme and Installed. The
windows, charts and panels stay as they are, so the new shell places the same content its own way,
and switching back restores the old arrangement.

The user may pick "None" as the shell, which shows the plain window with its bar and no notice. An
app may also run with no shell in its code, as the demo does: then the host shows the plain window
without the bar, and the app places panels itself through the desktop's placement model.

### A failed shell, and the plain window

A shell fails when it traps, runs out of fuel or past a View's deadline, answers Start, Theme,
Installed or View with an error, or gives an answer that doesn't decode. Its error answer to Input
or Command fails only that message, as a tool's does. Each message gets the same fuel, as every
plugin call does. Calls a shell made before it trapped in an Input have already taken effect and
stay; those that were host edits are in the undo history, so the user takes them back with undo. A
trap or an error during Save keeps the shell's previous state in the map, and the save goes on.

When the shell fails, every window becomes the plain window: the chart layout fills the content
area, with its dividers and chart input as today, and a bar at the top, drawn by the host with
`achart-ui` on surface step 1. The bar has a tab for the charts and one for each of the window's
panels, which shows that panel in the content area, and names the shell and offers:

- **Restart**, which starts it again with its last saved state;
- **Reset layout**, which starts it with no state, for a shell whose saved state makes it fail;
  the old state stays in the workspace file until the next save;
- **Shells**, a menu of the installed shells and "None", which changes the setting.

The user can also reach the plain window whatever the shell answers. A chord the host reserves,
Ctrl+Shift+F12 unless the app picks another, and the Shells entry of the host's title bar or the
window's system menu show the plain window with its Shells menu open. The host handles both before
any shell sees the input, so they work while a shell ignores its input or covers the whole content
area.

## Consequences

- Replacing the shell replaces the whole look of the app without touching the charts, panels or
  graph, which is customization level 7 of achart-app VISION §4.
- A shell can't keep a library of layouts in a store or fetch one from a gallery. A gallery is a
  panel, which may have permissions, and a shared layout arrives as a share file of
  [ADR 0062](0062-layered-settings-presets-and-sharing.md), whose shell part #299 settles.
- `Windows` gains panels per window and the items the shell placed, and its divider drawing and
  chart routing move inside a charts region. `MultiWindowApp` keeps `before_step` and the app's
  commands; most of `input` and `draw` moves to the shell.
- A shell shows a window's charts as its layout arranges them, or one at a time, which gives tabs
  and a maximized chart. Tabs that each hold a split of several charts need a window per tab, or
  a later change that lets a window hold several layouts.
- Implementation issues:
  - #306: the shell role in `achart-abi` and `achart-host`: `Role::Shell`, its messages and host
    calls, the refusal of a shell that declares permissions or services, and calls only on
    presses, keys and commands. Blocked on #314.
  - #307: `shell_plugin!` in the SDK, `answer_shell` for native tests, and the harness.
  - #308: a shell's items and input routing in `achart-desktop` windows, the title-bar area and
    its drag regions, context menus and the host-mediated paste.
  - #332: the shell's host calls in `achart-desktop`, with the marks for hidden panels.
  - #333: swapping shells, the plain window with its bar, the reserved chord and the title
    bar's Shells entry.
  - #309: saving the running shell's state into version 5's `shells` and opening it again, and
    filling `panels` from each node's owner (#326).
  - #21, T10, builds a minimal shell laying out a chart and the watchlist of #18 on these.

## Amendment: what the shell's messages carry, and which calls it makes when (#306)

Implementing the role in `achart-abi` and `achart-host` settled the layouts the tables above
leave open, and these rules. Where the decision allowed a looser and a stricter reading, the
role takes the stricter, and a later change may relax it.

**Ids.** A window is named by the graph's `WindowId` and a chart by its `ChartId`
([ADR 0062](0062-layered-settings-presets-and-sharing.md)), each below 2^53 or it doesn't decode,
and a panel by its node's number. The messages and calls are `achart_abi::shell`'s, which the
crate docs lay out byte by byte.

**Input names the chart under a secondary-button press.** The decision sends that press to the
shell "with the chart", which the table's `[11, window, event]` has no room for, so the shell's
Input is `[11, window, event, chart or nil]`. Only a secondary-button press may name a chart;
any other event with one doesn't decode. A panel's Input stays `[11, nil, event]`.

**Which events act.** The shell's calls are allowed during an Input whose event is a button
press or release, a key press, which counts the platform's repeats of a held key, or typed text,
the input method's preedit or committed text, and during a Command. A key coming up, a pointer
move, the pointer leaving, a wheel, focus gained or lost, which the host sends without the user
doing anything in the shell, and every touch event act for no one.
Touch is left out until the host turns a tap into a press for the shell or a change lists which
touch phases act; accessibility actions join when #132 defines them.

**What the shell may call at all.** During any shell message the host answers a log and a
measure, refuses every other call but the shell's own as Denied, and refuses those as Denied
outside an Input that acts or a Command. A plugin that isn't answering a shell message gets
Denied for every shell call, so a panel or a node can't make one. The calls go to the app's
`ShellActions`, which answers each with `()` or the id the call adds (Open window a window,
Open panel a node, Split chart a chart); an answer of the wrong kind reaches the shell as
Failed.

**What the host and the app refuse.** The host refuses as Denied an Open panel for a plugin
that the app's last Installed doesn't list as a panel, and a Run command for a command it
doesn't list, or with a node for a command that isn't in a node's menu; before the first
Installed it refuses both. The app leaves the actions of the reserved chords (save, the settings
screen, the panic key) out of Installed, so a shell can't reach them. The app refuses the rest,
which only it knows: a node in Close panel, Move panel, a panel keyboard target or Run command
that isn't a panel in one of its windows, Open settings for a node the user can't reach, and a
window or chart that doesn't exist. `ShellActions`' docs list these, and #332 tests them.

**The calls' arguments.** Split chart takes a direction, side by side or one above the other,
and a place, before the chart or after it, as `ChartLayout::split` does. Set symbol takes a
string of 1 to 64 bytes and Set timeframe one of 1 to 16, so neither carries much out of the
app (see the threat above); a longer one doesn't decode. Run command names its window, since a
command runs as if its chord were pressed there, and its command by the plugin that offers it,
or nil for the app's, and its id. Open settings names the node whose form opens, the target layer (node,
chart, window, workspace, your defaults or preset), its variant (every symbol and timeframe,
the chart's symbol, its timeframe, or both) and the view, primary or full, the targets
[ADR 0062](0062-layered-settings-presets-and-sharing.md) offers for a node's form.

**Installed carries what a command list and a context menu need.** Each command has the
plugin that offers it or nil for the app, its id, its title, every chord the keymap binds to it
now, and the context menus it is in, so the shell can draw the chart-plot menu from them.

**View's answer is checked.** An answer that shows the layout twice, a chart alone with the
layout or twice, or a panel twice doesn't decode. An item that names a chart or panel the View
didn't list fails the shell, as an answer that doesn't decode does. Areas, regions, draw
commands and the text area are in the window's pixels. A shell drawing has no area of its own,
so the host clips it and its regions to the content area plus the title-bar area, the parts of
the window it gives the shell, and draws its own marks and controls after every item, where no
drawing covers them.

**Failures.** An error answer to Start, Theme, Installed or View fails the shell. An error
answer to Input, Command or Save fails that message only. So does an answer to Save whose state
is over `MAX_SHELL_STATE_BYTES`, 64 KiB, and the app keeps the state it had: the workspace file
holds the state as hex on every save, so the cap keeps a shell from growing it by more than 128
KiB, and a few hundred bytes a window hold any layout a shell keeps. An answer that doesn't
decode, such as a Handled with wake set, or that answers another request fails the shell,
whatever the message.

**No permissions and no services, whatever its other roles.** Permissions are a plugin's, so a
manifest that lists the shell role with any permission doesn't decode, even beside a panel
role, and the SDK's `const` check refuses it when the plugin builds. Services sit in a section
of their own, so the host refuses a shell that provides or needs one when it reads them.
Commands and theme tokens stay allowed.

## Amendment: the shell in the desktop host's windows (#308)

`achart-desktop` lays windows out from the shell's items. These choices fill what the
decision left open:

- **A press on a shell region leaves the keyboard where it is.** A press on a panel or a chart
  moves the keyboard there, as before; the shell takes the keyboard with its Keyboard target
  call, so a click on a toolbar button doesn't take the arrow keys from the chart.
- **The host keeps the point of a context press.** A secondary-button press on a chart keeps
  the chart, the point in the window's pixels and the crosshair's time there. Run command
  (#332) turns the point into the price on the chart's scale when it runs the command.
- **The title bar is a seam until the host draws one.** The app gives each window the part of
  the title bar the shell may draw in; the content area is the rest of the window below it. A
  primary press there that no region holds moves the window, and a second within the
  platform's double-click time, with no press elsewhere between, maximizes it or puts it back.
  The app gives that time, and without it the host takes 500 ms. With the system's title bar,
  as now on every platform, the area is `None`.
- **A panel and the charts stay in the shell's part of the window.** The host cuts each one's
  area to the content area, or to the title-bar area if it has no part in the content area, so
  no item covers the host's own title-bar controls. An area outside both shows nothing.
- **The shell's drawings resolve with the app's theme.** One instance arranges every window
  and gets one Theme, the app's, and lays out its drawings with those lengths. A window whose
  own layer changed a length would misalign them, so the host resolves the shell's drawings
  with the app's theme and gives the window's layer to its charts and panels only. Sending a
  Theme for each window instead would change the Theme on nearly every draw and throw away
  every View each frame.
- **The shell's own commands run in the shell.** Installed lists them with the shell's id as
  their plugin, beside every other command, so its menus and palette can offer them. The shell
  has no node on the bus, so a chord the keymap binds to one, or a Run command for one, goes to
  the shell as a Command.
- **Paste reaches the host, which reads the clipboard.** On the paste chord, the primary
  modifier and V alone, while the shell has the keyboard and a focused text field, the host
  reads the clipboard and sends the shell its text as committed text in place of the key, as it
  does for a panel (ADR 0009, #461). The shell gets the key when the clipboard holds no text.
- **A View is asked again** when the View the window would send differs from the last one,
  which covers a resize, a symbol, a readout, a panel's title and the keyboard target; after a
  Theme, an Installed, a command or an Input answered with redraw, which may change any window;
  and never otherwise. A failed shell leaves each window to its `Placement` until #333 draws the
  plain window. A shell that fails, or that another replaces, takes its items, its part of the
  pointer and the keyboard, its captures and the last context press with it in every window,
  and the windows draw again.

## Amendment: the shell moves the legend out from under its corner (#593)

A shell may draw over a chart, as the app's shell draws the symbol and a large price in the
chart's top-left corner. The chart draws each pane's legend there too, so the two overlapped:
neither knew the other was there.

A Charts item now says where the legends start, as `[1, area, chart or nil, legend or nil]`,
with the legend as `[x, y]` from the top-left of each chart's area, which is what the shell lays
out against: the plot sits inside it, behind margins the shell doesn't know. `x` is the left
edge of the legend in every pane, so the legend lines up under what the shell draws, and `y` is
the top of the first line in the top pane. Lower panes keep their legend at the top of their
plot, since the corner a shell draws over is in the top pane. Nil leaves each chart's legend
where the chart puts it, 4 pixels into the plot at its top. The host refuses a coordinate that
is negative or not finite, and the plain window ignores the field, since it draws nothing over
the corner.

- **The shell says where, not how much it covers.** Saying only how tall its drawing is would
  leave the legend at the chart's own left margin, out of line with the shell's drawing, and
  the shell can't line them up without knowing that margin.
- **The chart can't find the drawing itself.** It sees only its own area, and the host doesn't
  read the shell's draw commands, so the shell, which knows what it drew, has to say.
- **One origin for every chart the item shows.** A shell that draws over one chart of a layout
  shows that chart alone; across a layout of several it sends nil.
- **It stays in ABI 11.** The shell role's messages may change until the ABI is published (DESIGN
  §6.5), and only shells send Charts items.

## Amendment: what the shell's chrome needs from the host (#684 to #689)

AChart's shell (achart-app PR #92) draws a top bar, a rail of drawing tools, a price header and
a status bar. It needs a label for each chord, the list of tool plugins, the time zone, the
readout's change apart from its value, and each chart's source with its connection state. The
messages carried none of them. The host now
sends each, formatted, so no shell formats a chord, a number or an offset, or guesses a tool
from its id.

**Chord labels (#684).** Installed's command gains `chord labels: [str]` after its chords, one
for each chord in the same order, written as the host's platform writes them: `⌘K` on macOS
and `Ctrl+K` elsewhere, as the palette's rows show them. A command whose labels don't match its
chords one for one doesn't decode. The other option was to send the platform in View and have
the SDK format chords. That would put a copy of the desktop's `chord_label` into every shell,
and a shell built against an older SDK would label new keys wrongly. A label from the host
always matches the palette's. The SDK's `InstalledCommand::shortcut` gives the first label, which a button shows.

**Tool plugins and the active tool (#689).** Installed gains `tools: [[plugin: str, name: str,
icon: str or nil]]` and `active tool: str or nil`, so a rail lists the drawing tools without
guessing them from a `tool.` id prefix and marks the one that is active. The name is the
manifest's display name or the id. An active tool that `tools` doesn't list doesn't decode. The
desktop host lists the tool plugins the app loads with `Host::load_tool_plugin`, and the app
sets the active tool with `Host::set_active_tool`, which refuses a tool it didn't load; a
change sends Installed again, as a toggle's state does (ADR 0078), so a rail that is open marks
it on its next View. The icon is the one the manifest names (ADR 0012, #738), which the shell
looks up with `Icon::from_name`. It shows the name for a tool without an icon, or with one its
set doesn't have. The desktop doesn't draw with tool plugins yet (#696).

**The time zone (#686).** View gains `zone: [name: str, offset: str]` as its last field: the
IANA name, such as `Europe/Berlin`, and the UTC offset at the host's last step, written
`UTC+01:00`, with the locale's minus sign west of UTC and `UTC` alone for an offset of 0. The
host writes the offset so a status bar needs no zone rules and no clock, and sends the name too
because an offset alone can't tell two zones apart. A change of offset reaches the shell on the
first View after the step it falls in. The desktop host shows UTC until the app calls
`Windows::set_time_zone` with a name and the zone's `ZoneOffsets` (its UTC offsets over time),
which every chart's time axis then uses too, so the status bar can't name a zone the charts
don't show.

**The readout's parts (#687).** A chart's readout becomes `[value: str, change or nil]`, and a
change `[amount: str, percent: str or nil, direction]` (#722 adds a fourth field, `since`), so
a price header can style the change apart from the price. #722 measures the change from the
previous session's close or a day before; see the amendment below. The amount uses the value's
format: the column's decimals (ADR 0076), raised to the decimals the axis shows. The
percent has two decimals. Each has a `+` when the value rose and the locale's minus when it
fell. The percent is nil when the
reference is 0, and the change nil when either value is missing. The direction, 0 up, 1 down
or 2 flat, compares the values themselves, so a rise too small for the decimals still colours
the change up. `achart-view`'s `Readout` writes them. The shell no longer gets the readout as
one string; nothing outside the shell role read it.

**The source and its connection (#685).** A chart in View gains `source: [name: str, connection
state or nil] or nil`, for the `BTC-PERP Kraken` header and the `Kraken · Connected` status bar.
#1050 adds a third value, `timeframes: [str, ...]`; see its amendment below. The source is the node
that the series the readout reads takes its main input from, followed up to a node with no forward
input, so a chart that shows an SMA of Kraken's bars names Kraken. At a node with several inputs the
walk takes the lowest-numbered port that has a forward connection: port 0 when it is connected, so
an indicator that reads Kraken's bars on its first input and another symbol's on its second names
Kraken, and otherwise the next connected port. A source that mixes several feeds has no single name,
and the lowest port is a rule a plugin author can see and order inputs by. The walk skips feedback
edges (ADR 0042), which lead back down the graph, so a node that reads only its own later output is
its own source; forward edges have no cycle, and the walk takes at most one step a node in any case.
Its name is its plugin's display name from the manifest, or the node's kind without one. The source
is nil when the first pane shows no series.

Only the source knows how its connection stands: the host sees its sockets open and close, but
not that a closed one waits out a backoff before it reconnects, or that a refused key ends it.
So a node reports it with a new host call, Connection state, `[38, state]`, where the state is
0 connected, 1 connecting, 2 reconnecting, 3 offline or 4 error, and the SDK's
`host::source::set_connection_state` makes it. It needs no permission, since it says nothing
about the data, and the host answers Done. It refuses it as Denied from a catalog, a palette
instance and the shell, which feed no chart. The host keeps the latest report on the node's
link until the next. Unlike a toggle's state (ADR 0078), a failed update doesn't clear it: a
source reports only when its connection changes, and an update that runs out of fuel leaves
the socket as it was. A node rebuilt by a restart, a replace or a reload starts with none. A source that never reports, such as one that reads a file, shows no state, nil in View.
The journal holds no reports, and a developer recording notes the call by its kind,
`connection_state`, tag 21. A change of state changes the View the window would send, so the
shell gets a View again on the next frame, as for a new readout.

**It stays in ABI 11.** The shell role's messages may change until the ABI is published
(DESIGN §6.5), and a shell built before this change no longer decodes Installed or View, so
shells rebuild.

## Amendment: the readout's change is since the previous session's close or a day before (#722)

A price header shows the change since the previous session's close, or over 24 hours for a
market that never closes, and the readout's change was a one-bar change, so on a 1-hour chart
it said almost nothing. The host now picks the reference from what the chart knows, and the
change says which it picked.

**The reference.** The readout's row is the crosshair's or the last, as before. On a chart
with a calendar's sessions, the change is against the last row before the open of the session
that row is in. A row in the gap after a session's close belongs to that session. That row is
labelled the previous session's close only when it lies in the session before or in the gap
after it, so it may be an after-hours row. When it is older, as on weekly bars, after a session
with no rows or in the first session of the data, the change is against the row before the
shown one instead, labelled a bar. A row at or after the last session's close falls back the
same way, so a calendar that lags the feed doesn't label yesterday's session as today's.

Without sessions, as for a market that is always open, the change is against the last row at
or before 24 hours before the shown row's time, labelled a day only when that row is under two
days older than the shown row. Across a longer gap in the data, on weekly bars, or before the
data reaches back a day, the change is against the row before, labelled a bar. The label always
says what the change was measured from; it never names a session or a day the reference isn't
in.

**What the change says.** The change in View gains a fourth field, `since`: 0 the bar before, 1
the previous session's close, or 2 a day before (`achart-view`'s `ChangeSince`). The shell
labels it in its own words, such as "since prev. close" (an after-hours reference isn't the
day's close, so "since close" would mislead) and "24h", and nothing for a bar, so no wording
sits in the engine. On a 24-hour calendar, which still has sessions, the session-close label
marks the calendar's session boundary, such as the start of its trading day. The host computes
the change from the series as it builds the readout, finding the session with a binary search
over the calendar; no host call is added, and ABI stays 11.

**No setting yet.** A chart can't yet choose its reference. A per-chart setting (ADR 0062) can
come later without changing the message, because `since` already says which reference was
used.

## Amendment: the shell selects a drawing tool (#736)

The rail can select a tool from Installed without asking the app to declare a command for
each tool. Set active tool, `[39, plugin: str or nil]`, selects that tool across windows or
clears the selection with nil. The SDK's `host::shell::set_active_tool` makes the call. It
stays in ABI 11 (DESIGN §6.5).

The usual rules for an acting Input or a user command apply to both forms. An invalid plugin
id is Malformed. The host denies a selection unless the last Installed lists the tool and
the app's matching `tool.use.<plugin>` command, if present, is enabled. A shell can check
the same rule with `Installed::tool_availability`. Clearing needs no listed tool.

The desktop calls `Host::set_active_tool`, which refuses an unloaded tool without changing the
selection. Success returns Done as a unit value. The selection is transient and has no undo
entry. When it changes, the shell gets Installed after its current message returns, before
the next View, so the rail can mark the active tool.

## Amendment: a late View doesn't stop the shell (#843)

A shell's View follows the same limits as a panel's, which [ADR
0063](0063-panel-role-and-achart-ui.md)'s amendment for #843 sets and explains. One that takes
longer than 16 ms runs to its end, and the host logs a warning under the shell's id. One whose
call is still running after 2 s fails the shell, so its windows become the plain window, and
the log says that the deadline was the cause.

A shell whose every View is late, but whose calls each end within 2 s, stays the app's shell.
The user can leave it with the chord the host reserves for the plain window, which the host
handles between Views.

## Amendment: Set timeframe loads the bars (#1050)

Set timeframe only named the chart. Its source went on loading the bars it had, so every app
showed a 1h chart called 4h until it loaded the source itself, and a redo could put the wrong
name back.

**The host loads the source.** On Set timeframe the host sets the timeframe in the own settings
layer of the chart's source, beside the values that layer has, and names the chart, in one undo
step. It changes no other setting of the source. The source is the one View names: the source of the
series the readout reads. A chart that shares its source with another gets a copy, as when it opens
an entry of a catalog ([ADR 0067](0067-sources-list-what-they-can-load.md)), and the indicators that
only this chart draws read the copy. A source that nothing owns and no other chart draws passes to
the chart instead. Charts of the same link group keep their timeframes, since a group shares the
symbol. A second source on the chart, such as one it is compared with, keeps its own.

**The source marks the setting.** It is the choice among its input settings that has the alias
`timeframe` ([ADR 0077](0077-search-terms-for-settings.md)) and whose every value is a timeframe as
a chart names it, such as `5m`, `4h` or `1M`. That is how achart-app's sources declare theirs
already, so none has to change. A source with two such settings marks none. A field of its own in
the schema would let the SDK refuse a value like `60` at compile time, and every source would have
to be built again to get what the alias gives it now.

**A timeframe the source lacks is refused** as Malformed, before anything changes. View lists the
ones it has, as `timeframes`, in the order of the setting's options, so a shell can offer only
those. If a value for the chart's symbol or timeframe overrides the setting, the host refuses the
call too, as it does for an entry. Such a value for another setting refuses nothing, and applies.

**Anything else goes to the app.** A chart with no source, or whose source marks no such setting,
has an empty list. So does one whose source has the setting for one mode only (a `when` that its
other settings don't meet), since it then loads its bars by another setting. The host then answers
Done, changes nothing, and tells the app with `ShellEffect::SetTimeframe`, since only the app knows
what the chart should load. The chart keeps the name that its bars have.