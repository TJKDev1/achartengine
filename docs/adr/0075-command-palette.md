# 0075: The host draws the command palette, and plugins feed it through contracts

- Status: accepted, amended by [ADR 0078](0078-toggle-command-state.md) (a plugin's toggle reports its state, and the palette marks it) and below (a plugin's toggle as a plan step, #512; the app hears of a linked symbol before it applies, #670; an intent opens a symbol or a workspace, adds a plugin or sets a setting, #711; the `@` scope's sources, pins and prices, #708)
- Date: 2026-12-14
- Issue: #492
- Amends: [ADR 0052](0052-commands-and-shared-topics.md) (a command may carry aliases, keywords,
  flags and parameters, and an invocation may carry arguments), [ADR 0064](0064-shell-role.md) (a
  shell opens the palette with a host call; the palette is no longer the shell's),
  [ADR 0045](0045-undo-history-across-reload-and-replay.md) (abandoning a group returns its app
  edits)

## Context

A command palette is one search box for everything an app can do. AChart's prototype searches
commands, symbols across every source's catalog, indicators to add with their inputs typed in
(`rsi 21 new pane`), settings to set to a value (`crosshair off`), workspaces, and installed
plugins. It parses phrases such as `alert btc 100k` into one row, lets the user rebind a
command's keys from its row, and previews an indicator on the chart while its inputs change.
Plugins add rows as the user types, such as a news plugin's headlines, and an AI plugin answers
a question typed after `!`, sometimes with a plan: a list of commands the user can run as one
step and undo as one. A source the user hasn't allowed shows a row that opens the host's review
of that plugin.

achart-app VISION §2 gives the palette to `shell.default`, under the shell role of
[ADR 0064](0064-shell-role.md). A review of the prototype found that a shell can't build it:

- A shell holds no permissions and no services, and only the app calls catalogs
  ([ADR 0067](0067-sources-list-what-they-can-load.md)), so a shell can't search symbols, ask a
  plugin for rows or send a question to an AI plugin.
- A shell's messages can't carry an answer that arrives later, and its Input answer fixes `wake`
  to false, so the host can't wake a shell when an answer arrives.
- It has no call to add a node with inputs in a pane, draw a preview, set a setting, rebind a
  chord, pin a source, open, duplicate or switch a workspace, open one plugin's review (call 31
  opens the whole plugin manager), pass arguments to a command, or group edits for one undo.
- Save and the settings screen are reserved chords, and the app leaves their commands out of
  Installed, so a shell's palette can't list them.
- ADR 0064's threat model has the shell colluding with a plugin that holds `net`. Today that
  channel is a chart's symbol, capped at 64 bytes and set only while the user types. If the
  shell supplied the text sent to a search plugin or an AI plugin, the channel would have no
  cap.
- A plan needs to know which commands it may hold, and an
  [ADR 0052](0052-commands-and-shared-topics.md) command is an id and a title. Invoking one
  carries a point on the chart and no arguments.
- Rows from plugins sit beside rows the host builds, such as the row of a source the user
  hasn't allowed. Nothing stops a plugin's row from looking like one of those.

Four rules decide where the palette goes. The host alone draws trust UI
([ADR 0023](0023-open-app-and-desktop-host.md), ADR 0064). What the user types is private: a
plugin that can reach the network gets the least text it needs, and only with the user's say.
Most of the app is plugins the user can change (VISION §4). And code goes in the engine when a
second app on it would write the same code again (ADR 0023, DESIGN D3). No document stated the
second rule before; this record adds it to DESIGN §8, beside the rule that a plugin reaches only
what the user approved.

## Options

Where the palette lives:

1. **The host draws it.** The box, its rows, the query pipeline, ranking, catalogs, plugin rows,
   Ask, plans and trust rows are engine code, drawn with `achart-ui` on the host's layer where
   the trust screens and the settings form are, and coloured with theme tokens. The shell places
   a trigger and says where the box opens. The app adds the phrases only a market app parses.
2. **The shell gets every missing call and message.** Async answers, a wake, and calls to search
   catalogs, ask plugins, set settings, rebind keys, run plans and group undo.
3. **A split.** The host runs the query pipeline, plugin rows, catalogs, plans and trust, and
   sends the shell rows as data it can't forge; the shell lays them out and draws the box.
4. **A panel.** The palette as a panel plugin, which may hold permissions.

Where the phrases a market app parses (`alert btc 100k`, `eth vs btc`, `what is atr`) live:

1. **App code that the palette calls**, native and trusted, so a phrase it parses may become the
   row Enter runs.
2. **A plugin that provides rows.** A plugin's rows never become that row (below), so a parsed
   phrase would never run on Enter.
3. **The engine.** Alerts at a price and ratios of two symbols assume markets, which DESIGN §2's
   principle 3 keeps out of the engine.

Where plugins that answer the palette run:

1. **An instance outside the graph**, built and limited as a catalog is (ADR 0067), which the
   host calls by plugin id. Nothing a user types reaches the journal, and the host calls every
   provider itself, so it needs no way for a plugin to call every provider of a service (#322).
2. **A node in the graph** serving an ADR 0046 service. The journal would record each query, a
   call resolves to one provider, and a workspace would need a node of every provider.

Which crate holds the palette's model:

1. **A crate of its own, `achart-palette`,** with no windowing, runtime or I/O, which
   `achart-desktop` and `achart-web` both run.
2. **A module of `achart-desktop`.** One crate fewer, but the web host (ADR 0068) would write the
   ranking, the plan checks and the history format again.

### Weighing where it lives

**Trust.** Under option 1 every row is the host's, so a trust row, the button that runs a plan
and the line that says what a question sends are drawn by the host and can't be faked by a
plugin. Option 2 hands a plugin with no grants the power to set settings, rebind keys and run
plans, and the host still has to draw the plan's confirmation, since a shell could show one row
and act on another. Option 3 has the same problem in a smaller form: the shell turns a click into
"activate row 12", and the host can't know which row the user saw, so a plan still needs a
confirmation the host draws, beside a box the shell draws. Option 4's panel could hold `net` and
would draw trust rows itself.

**Privacy.** Under option 1 the text box is the host's while the palette is open. The shell and
panels see no key typed there and no row shown, so they have nothing to leak and nothing to
supply, and the host decides what text goes to which plugin. Under options 2 and 3 the shell
holds or draws the field. Either it supplies the query, which is the uncapped channel above, or
the host owns the field's text and input method while the shell draws its caret, one widget split
across the sandbox on every key. Option 4 sends every keystroke to a plugin that may have `net`.

**Customizability.** Option 1 keeps most of what users change as plugins and settings. Every row
comes from a plugin's commands, settings schema, catalog or provider (level 6, Plugins). The keys
of every scope are keymap entries (level 3, Layout). The look is theme tokens of the palette's
own (level 1, Design tokens), and the shell decides where the box opens (level 7, Shells). A
shell can't draw the box, and a plugin can't add a phrase that becomes the row Enter runs. The
settings form already works this way: a panel draws no settings form, and the host draws every
plugin's alike (ADR 0063). Options 2 and 3 let a shell draw the box, which is what option 1 gives
up.

**A second app.** Searching commands, settings, sources and plugin rows, ranking them, keeping
recent picks, and running a plan as one undo is the same in any app on the engine, which makes it
engine code under ADR 0023. Under option 3 each app's shell would draw the box, its drill-in levels
and its forms again. Option 1 also gives the palette to the plain window of ADR 0064, when the shell
fails or the user picks none, and to an app with no shell, such as the demo. Under options 2 to 4
the palette goes with the shell.

## Decision

Option 1 in each case: the host draws the palette, the app parses market phrases, plugins answer
from an instance outside the graph, and the model is a crate of its own.

### The palette is the host's

`achart-palette` holds the palette's model: scopes, parsing, ranking, rows, the routing of text
to plugins, plan checks and titles, the history file's format, and drawing with `achart-ui`. It
depends on `achart-core`, `achart-abi`, `achart-draw` and `achart-ui`, takes the time from its
caller, and joins the engine crates that may not pull in a windowing, GPU or runtime crate. A
host runs it: `achart-desktop` on its layer above the shell and panels, where the trust screens
and the settings form are, taking the window's keys while the palette is open, as those screens
do; `achart-web` when it runs plugins (ADR 0068). The host keeps what needs I/O or a clock: the
calls to catalogs and plugins with their time budgets, the history file on disk, and the edits.

The palette draws with its own engine tokens, each defaulting to a reference to the role the
trust screens draw with: its surface, selected row, text, radius, width and row height. A theme
can restyle the palette alone, and a theme that sets nothing draws it as the trust screens are.
It emits a semantic tree as every `achart-ui` screen does (#132).

The palette owns:

- the text field, the scopes, the drill-in levels and the form level, which is the settings
  form's fields for an indicator's inputs or a command's parameters;
- ranking, the parsing of what the engine's contracts define, and the row Enter runs;
- trust rows, which come from the host's own grants and catalog answers only;
- plans and how they run;
- Recent and the counts that rank rows the user picks often (frecency).

Scopes have a prefix and a number, which the contracts and call 33 use:

| Scope | Prefix | Number |
|-------|--------|--------|
| Commands | `>` | 0 |
| Symbols | `@` | 1 |
| Add | `+` | 2 |
| Settings | `#` | 3 |
| Workspaces | `~` | 4 |
| Ask | `!` | 5 |

The palette needs no ABI call for what the review found missing. Adding a node with its inputs in
a pane, previewing it, setting a setting, rebinding a chord, pinning a source, opening a workspace
and opening one plugin's review are what the host already does for its own screens, so the
palette calls `Host` and `Preferences` directly. Save and the settings screen are listed like any
other command, since the host lists them.

**Setting a value.** A setting row for a node on the chart writes the node's own layer, layer 7 of
[ADR 0062](0062-layered-settings-presets-and-sharing.md), with `Host::set_layer_value`: a typed
host edit, which undo takes back. A row for an app setting writes the preferences with
`Preferences::set_app_value`; the preferences file is outside the undo history
([ADR 0056](0056-keymap-and-preferences.md)). Enter on a setting row closes the palette, as on any
row, and the host shows a toast whose Undo writes the old value back, until the toast goes. The
undo chord stays the graph's and doesn't take back an app setting. Every other layer is the
settings form's, which the row's "Open in settings" opens.

The palette opens through two kinds of app command in the keymap, open and open on one scope, which
the user can rebind like any other. They aren't reserved. Inside the palette, keys are read from the
same keymap, so undo bound to another chord works in the box. The engine names these commands, so
every app on it declares the same ones: `palette` opens with no scope picked and
`palette.commands`, `palette.symbols`, `palette.add`, `palette.settings`, `palette.workspaces` and
`palette.ask` on one, and the app's undo is `undo`. Pressing an open command's chord in the box
moves it to that command's scope, or closes it when it's on that scope already.

**What the app adds.** The engine's palette parses what its contracts define: a command, or a
plugin to add, followed by values for its parameters or inputs (`rsi 21`, `ema 50 200`), where a
value without a `name=` goes to the first field not yet set that takes it, trying fields that
check its form (numbers, switches, choices, colours, line styles) before text and columns, so
`sma 7` sets the period and `sma close 7` the column too (#641); a symbol
and a timeframe from a catalog's entry, where the timeframes are those the entry lists (ADR 0067);
and a setting followed by a value. The app passes the palette an `Intents` value, its own Rust
code, which parses the rest, such as an alert at a price, a ratio of two symbols or a definition,
into rows that may be the one Enter runs. The demo passes none. An intent's row runs an app
command with arguments, so what it does goes through the same checks as a row the user picked by
hand. English is the only language the first parser reads.

**What the shell does.** A shell opens the palette with a new host call, Open palette (tag 33):
`[33, window, scope: uint or nil, anchor or nil]`, where the scope is a number from the table
above and the anchor is a rectangle in the window's pixels, such as the shell's search field,
that the box opens below. With no anchor it opens at the top of the window, centred. The host
moves the box to keep it whole inside the window, wherever the anchor is. The call carries no
text, so a shell can't put words in the box for a plugin to receive. Like the shell's other calls
it acts only during an Input that acts or a Command (ADR 0064's amendment).

While the box is open, a press outside it closes it and reaches nothing else, and a row runs only
on an Enter or a click that went down after the box opened. So a shell can't open the box where
the user is about to click, or draw rows of its own beside it for the user to pick. The shell
learns nothing of what happens in the palette, and gets the keyboard back when it closes.

### Rows the host builds

Every row has a kind, an icon, an origin and a group, and the host sets all four from where the
row came from. A plugin gives a row's title and hint and what it does, never its kind or group,
so a plugin's row can't pose as a trust row, a host row or a group such as "Best match". A
plugin's rows go in a group headed with the plugin's name, and the plugin's id is shown on
request. A trust row is made only from the host's grants for a plugin or a `Denied` answer, and
its action opens ADR 0059's prompt on that one plugin with its current grants. A bundled plugin
has no review, and its trust row does nothing on Enter.

**The row Enter runs.** With a query, it is the top intent, or the top-ranked row when there is
none. With an empty query there is no such row, and Enter runs nothing until the user moves to a
row, so a shell that opens the box just before a key press can't make that Enter run the user's
last command from Recent. Rows from plugins, Ask's row and trust rows stay in a fixed tail after
the other groups and are never that row; the user moves to them. Rows that arrive later don't
move a selection the user made, which the palette keeps by row id.

While a catalog the query went to is still loading, and the user hasn't moved the selection,
Enter waits for it up to 1.5 seconds. When the catalog answers, or the time runs out, the palette
runs whatever row is then first. A key typed during the wait cancels it. Without the wait, `btc`
typed in `@` while a slow exchange loads would run whatever matched first. Outside `@` the wait
covers only the catalogs with no network, the ones that get the query there (below).

**Ties.** Rows that rank the same are ordered by when their plugin was installed, oldest first,
with the app's rows before any plugin's, and then by the row's id in byte order. The author picks
a plugin's id and title but not when the user installed it, so neither a short title nor an id
such as `aaa.rsi` wins a tie.

**Sensitive commands.** A command the host treats as sensitive (below) is never a fuzzy or
nearest match, never the row Enter runs, and never in Recent. It appears only when its title, an
alias or its id matches the query in full or as a prefix, and the user moves to it. A plugin's
row whose action runs a sensitive command follows the same rule, matched against that command.

### What text goes to which plugin

A plugin has network when its manifest asks for `net` or `user-hosts`, whatever the user has
granted. Grants can change while text a plugin received sits in its store, so the palette decides
from what the plugin could ever be granted. A plugin is **contained** when its manifest asks for
no permission but `storage` and `bus` subscriptions, with no topic to publish on. Plans, previews
and Ask's context use this allow-list, so a permission added to ADR 0012 later is left out until
a record lets it in.

| Receiver | What it gets |
|----------|--------------|
| The shell, panels, the bus | Nothing of the palette's text or rows. A picked row's arguments reach the provider's own node, at most 1 KiB (below) |
| A catalog with network, outside the `@` scope | Nothing |
| A catalog with no network, outside the `@` scope | The one symbol-like word the palette parsed from the query, at most 12 bytes of ASCII letters, digits and `./:-_`, or nothing |
| A catalog, in the `@` scope | The query, at most 256 bytes, as ADR 0067 has it |
| A provider with no network | The query as typed, once it stays unchanged for 150 ms, in every scope but `!` |
| A provider with network | Nothing, until the user turns on its "search as you type" setting (off by default), or picks its "Search <name>" row at the end of the list, which sends the current query once |
| An Ask provider | The question and the context the host builds (below), only when the user presses Enter in the `!` scope or picks the Ask row |

While a provider searches as the user types, the palette shows "Sent to <name>" with a key that
turns it off. The text a provider or an Ask provider receives is the text the host's field holds,
so no other plugin chooses it.

**Symbols outside `@`.** The `@` scope, opened with `@` or its own chord, is where the user
chose to search symbols, so only there do catalogs with network get the query. In `@` the palette
runs catalogs as ADR 0067's picker does: it starts the current chart's source and the pinned
sources when the scope opens, a source tab the user moves to starts its catalog then, and all of
them stop when the scope or the palette closes. Outside `@` it starts only the catalogs with no
network, such as a folder's files, and finds other symbols in a local index the host keeps
(#524): the entries catalogs have already returned in `@` or the picker, and those of open charts
and Recent, in a file beside the palette history that is never part of a workspace and is cleared
with it. ADR 0067 promises nothing about whether an empty query's pages are a source's whole
list, so the index holds only what the user has already seen until #525 decides a listing.

At palette open, the app calls `PaletteHistoryFile::palette_catalog` with the host and its
`PaletteSources`. It rebuilds this snapshot when the index, available plugins, grants or install
metadata change. On each query it passes `PaletteCatalog::entries` the history handle, scope
and live results and lends the slice to `Sources::catalog_entries`. A live entry wins over the
same plugin and entry id in the index. In `@` only the live results appear. The app looks up a
pick in that slice and calls `Host::open_entry`, which checks the current schema (ADR 0067).

### The `palette.search` contract

A plugin that adds rows to the palette provides `palette.search`, version `0.1.0`, in its
`achart.services` section ([ADR 0046](0046-service-contracts.md)). A request is `[query: str,
scope: uint or nil, limit: uint]`: the query, at most 256 bytes; the scope's number, or nil
outside a scope; and 1 to 20 rows. An answer is one page, `[0, rows]`, or a problem,
`[1, problem, message: str]`, with ADR 0067's problems and a message of at most 1 KiB. There is
no paging: a provider sends its best `limit` rows. A row is `[id: str, title: str, hint: str,
action]`: an id of at most 128 bytes, unique in the answer and stable across queries, a title of
1 to 96 bytes, a hint of at most 128, and an action:

| Action | What it does |
|--------|--------------|
| `[0, command: str, arguments: bin or nil]` | Runs one of the provider's own commands, with arguments checked against its parameters: a settings map encoded as Init's settings are, at most 1 KiB, each string in it at most 64 bytes |
| `[1, symbol: str]` | Opens a symbol of 1 to 64 bytes in the current chart, through the sources' catalogs |

A symbol action asks the catalogs only when the user picks the row, never while rows are shown, so a
provider can't use rows to send text to a networked catalog; the 64-byte cap is the cap of the
shell's Set symbol. The arguments' cap holds what a picked row can carry to the provider's node,
which may publish it on a topic it was granted. The palette shows a row in a scope only if its
action fits: a symbol in `@`, a command in `>`, both outside a scope.

`Unavailable` and `Failed` show as one row in the provider's group with Retry. `Denied`, a call the
plugin needs and wasn't granted, shows as a trust row for the provider. A `Denied` answer is only
the plugin's claim. The row opens the review only if the host refused one of the instance's calls
since the request reached it, and then names what it refused, as for a catalog (#481). Otherwise it
says "Not allowed" with the plugin's message. The host's budget for an answer is 1,500 ms, counted
on the step time the app gives the host, and an answer after that is dropped. A new query replaces
the last one, and a provider may answer only the newest request it holds. Answers are cached per
provider and query until the palette closes.

### The `palette.ask` contract

A plugin that answers questions provides `palette.ask`, version `0.2.0` since the plugin command
step (#512). A request is `[question: str, context, thread: uint]`. The question is what the user typed, at most 2 KiB.
The thread numbers a conversation, so a follow-up typed under an answer reaches the provider with
the same number; the provider keeps the conversation in its instance, which loses it when the
palette closes.

The host builds the context. What Ask shares, which the user picks per provider:

| Shares | What the context holds |
|--------|-----------------------|
| Question only | Nothing |
| Chart (the default) | The chart the palette opened over: its symbol, timeframe and visible time range, and each node on it with its plugin and its name, and the input values of nodes of contained plugins |
| Chart and prices | That, plus the rows of the chart's series in the visible range, at most 1,000 |

The input values of a webhook or a broker, such as a URL or an account, never go. Rows whose
licence forbids export or redistribution go to no Ask provider, and the Ask row says so. A
request is at most 56 KiB, which leaves room in a host call; the host drops rows from
the oldest first, then nodes from the last, until it fits, and the Ask row says it trimmed.
Before sending, the Ask row says in a few words what goes where, such as
"Question + chart → Analysis · online", with "online" for a provider with network. The host's
budget for an answer is 20 seconds, after which the palette shows that there's no answer.

An answer is `[0, text: str, plan or nil]` or `[1, problem, message: str]`. The text is at most
8 KiB of plain text, which the palette draws as text in a card headed with the provider's name;
it has no links, markup or buttons. The plan is the provider's proposal, below.

Brokering an AI service through the host, with the user's own AI login and an `ai` permission, is
#99's question. An Ask provider today is a plugin with its own `net` grant and secrets, and #99
may later give it a way to reach a provider without them.

### Versions

The host takes `^0.1` of `palette.search` and `^0.2` of `palette.ask`, which gained the plugin
command step (#512). A plugin that provides another version gets no palette request, and the
plugin manager says it was built for another palette. The contracts stay below 1.0 until a
first-party provider and the palette have used them, and change their version by ADR 0067's rule:
a layout an older decoder can't read is a new minor version below 1.0.

### The palette instance

A plugin that provides `palette.search` or `palette.ask` is built for the palette with a new
request, `InitPalette`, `[18, abi_version, settings: bin]`. Only such a plugin gets it, so
`ABI_VERSION` stays 11, as for `InitCatalog`. Its instance is a catalog's in every other way
(ADR 0067): no ports, no node of the graph, the plugin's grants and network, settings from the
layers a catalog reads, and host services that refuse a publish, a subscribe, a service call and
a handle-commands call whatever its grants. They also refuse `clipboard`, `files` and
`read-graph`, so no text reaches the instance except through the palette's requests. A search
answer carries no licence, and nothing the instance receives is journaled. A plugin that also has
a catalog gets two instances, since a catalog lives as long as the picker.

The instance has a store of its own, apart from its nodes' and its catalog's, which the host clears
when the plugin's module changes. The desktop host keeps it in memory, so it lasts while the app
runs. An upgrade that asks for network finds no query the plugin stored while it had none.

The palette starts the instances it needs when it opens and stops them when it closes, which
fails the requests they hold. If one traps, the host fails its requests, shows its group as
failed with Retry, and starts it again on the next open. The host calls each instance by plugin
id, as it calls catalogs, so a provider gets no request from another plugin, and the palette
needs no fan-out from #322.

### Commands get metadata and arguments (amends ADR 0052)

A command in the `achart.commands` section may carry a third field, `[id, title, meta]`, where
meta is `[aliases, keywords, flags, parameters or nil]`. A command of two fields still decodes,
with no aliases, keywords or flags and no parameters.

| Field | Meaning |
|-------|---------|
| `aliases` | Up to 4 names the palette matches as a title, each 1 to 32 bytes, such as `ma` for a moving average |
| `keywords` | Up to 8 words matched below every title and alias tier, each 1 to 32 bytes |
| `flags` | A sum of `1` undoable, `2` plannable and `4` sensitive |
| `parameters` | A settings schema ([ADR 0040](0040-settings-schemas.md), [ADR 0073](0073-settings-types-in-core.md)) of at most 8 fields and 4 KiB encoded, all inputs and no style groups |

**Undoable** says the command's whole effect is graph host edits and app edits, which undo takes
back. **Plannable** says it may be a step of a plan, and needs undoable. A plugin's command reaches
its node, whose changes undo can't take back, so the decoder refuses either flag in a plugin's
section, except both together on a toggle, which undo takes back by running it again (amendment
below, #512); the app's `Commands` (ADR 0056) may carry them on any command. **Sensitive** marks
a command that sends an order, changes a grant, or enters or uses a key or a secret, and a
command can't be both sensitive and plannable. A plugin declares it. A plugin is sensitive when its manifest asks for
`orders`, paper or live, or `secrets`, whatever the user granted, and every command of a sensitive
plugin is sensitive, whatever it declares. ADR 0074's developer channel uses the same definition.

An alias that equals another entry's title or id ranks as a keyword. So does a third-party alias
that equals a symbol, such as `btc`, so a plugin can't outrank that symbol.

An invocation without arguments stays `[command: str, point]`. One with arguments is
`[command: str, point, arguments: bin]`, the settings map checked against the command's
parameters before the host sends it. Only a command that declares parameters gets the third field,
and a plugin built before this change declares none, so it never sees one. A chord sends no
arguments, and the plugin uses the schema's defaults.

A command's on state, for a toggle such as the crosshair, is
[ADR 0078](0078-toggle-command-state.md)'s: a toggle carries flag `8`, a plugin reports its state
with host call 34, and the palette marks the app's toggles and the plugins' alike.

### Plans

A plan is at most 16 steps, each one of:

| Step | Encoding | What the host checks |
|------|----------|---------------------|
| Command | `[0, command: str, arguments: bin or nil]` | An app command marked plannable, with arguments that fit its parameters and the 1 KiB cap |
| Add | `[1, plugin: str, inputs: bin, place: uint]` | An installed contained plugin, with input values its schema accepts, under the same cap; place `0` the chart's price pane, `1` a new pane |
| Set | `[2, node: uint, field: str, value: bin]` | An input field of a node of a contained plugin on the chart the palette opened over, with a value of at most 64 bytes |
| Plugin command | `[3, plugin: str, command: str, arguments: bin or nil]` | A toggle that a contained plugin marks plannable, with a node on that chart or added by an earlier step, and arguments as a Command step's (amendment below, #512) |

So a plan can't set a strategy's quantity or a webhook's URL, add a plugin that reads the
clipboard or publishes on a topic, run a command of such a plugin or a command that isn't a
plannable toggle, or name an order, a grant or a key, whatever its text says. A step that fails
the checks is shown greyed with a reason of one to three words, such as "No orders", and doesn't
run. The host writes each step's
title from the command's title, the plugin's name or the field's label, and the values the step
gives; no text from the provider names a step. A step whose command, plugin or node the host
doesn't know is titled "Run a command", "Add a plugin" or "Set an input", and a Set whose field
the plugin doesn't have names the node and "an input", since those ids are the provider's text.
Steps have ids the host gives them.

The palette shows a "Run N steps" row when at least one step passes, where N counts the steps
that pass and the user hasn't switched off. It is never the row Enter runs by default; the user
moves to it. Enter on a step opens it, so the user can change an Add's inputs, and a switch on
each step leaves it out. Running opens one undo group, applies each step in order and closes it,
so one undo takes the plan back. If a step fails, the host abandons the group, which takes back
every step before it and puts back the steps to redo there were before the plan ran (#636), and
says which step failed. If the abandon fails too, as when a node can't
be built again, the group ends with the steps that ran still made, and the palette says the plan
stopped partway and lists those steps.

**Running a plan (#502).** The host checks the steps again when the user runs the plan, since a
plugin may have been unloaded or a node removed while the answer showed, and if a step the user
kept no longer passes, nothing runs and the palette says which step and why. The undo group is
labelled from the steps' titles, as `Add RSI (Period 21, new pane) + 1 more`. An Add step goes
through `Windows::add_to_chart`, a Set step sets the field in the node's own layer, and a Command
step is the app's, which the app runs and which makes its changes as host edits and app edits in
the group. A plugin command step goes on the bus as the amendment below says.

**Abandoning returns app edits (amends ADR 0045).** `Graph::abandon_group` takes back a group's
graph edits but returns none of its app edits, so a plan whose Add made a pane would leave the
pane behind. It returns the take-back bytes of the group's app edits, in the order to apply them,
as undo does, and the host applies them (#498).

### Preview

While the user changes an indicator's inputs in the form level, the palette adds the node in an
open undo group and replaces it as the values change. It previews only contained plugins, so a
preview never sends an order, fetches from the network or publishes; any other plugin's form
adds the node on Enter, without a preview. Add closes the group, so the add is one undo step.
Leaving the form, closing the palette or pressing the undo chord abandons it, and the undo chord
then does nothing else. The palette is modal, and the host abandons the preview before it applies
an edit that doesn't come from the palette, such as a symbol arriving over `symbol.1` from
another window.

### Adding a node to a chart (#504)

An Add step, an Add row and the preview all go through one call, `Windows::add_to_chart`. It
sits on `Windows` beside `split` and `close_chart`, since the window's layout holds the chart's
panes (ADR 0066), and it takes the `Host` for the graph. It adds a node of a loaded compute
plugin, owned by the chart, with the step's input values as the node's own settings layer over
what its stack resolves to (ADR 0062). Each value must name a field of an inputs group and fit
it, as a catalog entry's must, or the add is refused before any edit. If the node is the
workspace's first of its plugin, the workspace takes its copy of your defaults first, as opening a
catalog's entry does, in the same group.

Each of the node's inputs is wired to the first output, in the order the graph lists the chart's
series and then each series' inputs, whose schema satisfies the input's. So a moving average that
reads `close` takes the source the candles read, and an input that no output fits refuses the
add. Each `f64` column of the node's outputs gets a series of the kind the caller names, such as
`chart.line`, with the column in its `column` setting and the series settings the caller gives as
its own layer. A manifest has no hint for overlay or
oscillator, so the step's `place` decides: `0` puts the series on the pane and axis of the first
series on the chart that reads what the node's first input reads, `1` on a new pane at the bottom, a quarter of the chart's height.

The copy of your defaults, the node, its own layer, its wires, its series and the new pane's
layout edit are one group, labelled `Add` and the plugin's name, so one undo takes them all back
and a redo puts back the same ids. A refusal after the first edit abandons the group, and the
layout edit comes last, so no pane is left behind.

A series whose colour nobody chose takes the series colour the fewest series on the chart use, the
first of those, with the dash the theme pairs with it, so two averages look apart (#847). A colour
counts as chosen if the caller's settings or any layer sets it. The pick is part of the series the
add makes, so undo, redo and a replay repeat it without picking again, and a preview shows what the
add will use. From then on it is the series' own value: a colour set later for every line on the
chart leaves it alone, and resetting the series gives it the default again.

### Recent and frecency

The host keeps a palette history file in the app's data folder, beside the preferences file,
written as `FileStorage` writes a store, in a format `achart-palette` reads and writes. It is
never part of a workspace, since a workspace may be shared. It holds row ids (a command, a
catalog entry by plugin and entry id, a setting's path, a workspace's folder), each with a use
count and the time of its last use, at most 200 of them, oldest first out. It holds no query
text, no provider row and no sensitive command. The user can turn the history off and clear it
in the app's settings, and safe mode reads none of it.

The same setting controls the local symbol index. Turning history off stops collecting and
searching indexed symbols. The file stays in place so turning history back on restores access.
Clear history removes both files, even when history is off. Safe mode neither reads nor changes
either file. Removing a plugin purges its entries from both files even if it has no Recent rows.

The host stages accepted catalog pages and successful uses in memory and flushes a batch when
the picker or palette closes and before shutdown. `palette-history.symbols` holds at most 20,000
entries with their latest return or use time. It keeps no queries or page cursors. Each file is
replaced separately, so a failed clear or plugin removal reports which files need a retry.

The palette's other state is app settings in a schema no screen shows (DESIGN §4.7): the sources
pinned in `@`, each provider's "search as you type", and what each Ask provider shares. "Search
as you type" is a list of the plugin ids that have it on. What Ask shares is two lists, the
providers that share the question only and those that share the chart and prices. An Ask
provider in neither list shares the chart.

## Consequences

- ADR 0064's shell no longer offers the palette. A shell that wants a launcher of its own still
  has Installed and Run command, which list and run every command it may run, without catalogs,
  plugin rows or plans. achart-app's VISION and palette spec follow this record (achart-app #59).
- The palette works in the plain window and in an app without a shell.
- A shell can't draw the palette box (level 7), and a plugin can't add a phrase that becomes the
  row Enter runs (level 6). A user restyles the box through its tokens and places it through the
  shell.
- The palette's `@` scope searches the sources' catalogs as the picker does, and the local index
  finds symbols outside it, which was the job of achart-app's `svc.symbol-search`. That plugin
  leaves VISION's list, or waits on #322 for a plugin that needs to search across sources.
- No plugin with network gets text from the palette without the user's say: a catalog only in
  `@`, a provider only with its setting on or its row picked, an Ask provider only on Enter. A
  local provider and a local catalog get the query because their manifest asks for no network,
  so they can never be granted any.
- Outside `@`, a symbol the user has never searched for doesn't show until they search it in `@`
  or the picker, or #525 lets the index hold a source's whole list.
- "Chart and prices" can't share a licensed feed's rows with any Ask provider, local ones
  included, until a later record decides how a local instance may hold them.
- A plugin's command can be a plan step only when it is a toggle that a contained plugin marks
  plannable, since undo takes back nothing else a plugin's node does (#512).
- Implementation issues:
  - #493: command metadata, parameters and arguments in `achart.commands` and invocations.
  - #494: the `palette.search` and `palette.ask` contracts and `InitPalette` in `achart-abi`.
  - #495: the palette instance in `achart-host`, with its refusals and store.
  - #496: the SDK's palette builder, a harness and a test plugin.
  - #497: fuzz targets for both contracts' answers.
  - #498: `Graph::abandon_group` returns the group's app edits.
  - #499: the `achart-palette` crate and its layering entry.
  - #500: the palette on `achart-desktop`'s layer, with the box's clamp and its click rules.
  - #501: calls to providers and Ask, with budgets, consent and the "Sent to" marker.
  - #502: checking, titling and running a plan as one undo group.
  - #503: the preview in an open undo group.
  - #504: adding a plugin's node to a chart with its inputs, in a pane, as one group.
  - #505: the palette history file.
  - #506: reviewing one plugin's grants from a trust row.
  - #507: Open palette, call 33.
  - #508: the palette's tokens.
  - #524: the local symbol index.
- Deferred: a catalog's full list for the index (#525), a toggle's on state (#509), aliases and
  keywords for settings (#510, decided in [ADR 0077](0077-search-terms-for-settings.md)), a label for each undo group, for "Undone: RSI period 34" (#511), and
  a plugin's command as a plan step (#512, decided in the amendment below).

## Amendment: a plugin's toggle as a plan step (#512)

A plan held only the app's commands, since a plugin's command reaches its node, whose state the
graph's undo can't restore. #512 asked whether a command could return its effect as host edits,
which undo could take back. It can't under ABI 11: a node handles an invocation in a later update,
not in a call the host brackets (ADR 0052), and it has no host call that makes a graph edit, so
what a command does is state the node holds. A rebuild from the node's description doesn't take
it back either: it drops the state the node built before the plan too, and a redo would rebuild
it without the command.

**Options.** Which plugin commands may be steps:

1. **None,** as before. An Ask provider can't propose "turn on RSI's labels".
2. **Any command a contained plugin marks plannable,** run once, with undo taking back the plan's
   other steps and leaving the command's effect. One undo would no longer take a plan back.
3. **A toggle a contained plugin marks plannable.** A toggle flips what its node holds each time
   it runs (ADR 0078), so running it again takes it back and running it once more makes it
   again. The host records that as an app edit in the plan's group and runs the toggle on undo,
   redo and abandon.
4. **A command that declares its inverse,** a fifth metadata field naming the command that takes
   it back. It covers more than toggles, at the cost of a layout change and a promise from the
   plugin that the host can't check any better than a toggle's.

What a step's invocation is marked as, in `InvokedBy`:

1. **`User`,** as #502 recorded: the user ran the plan.
2. **A new `Plan` value** that shells refuse, as they refuse `DeveloperTool`.

**Decision.** Option 3, and `User`.

**Which commands.** A plugin's section may carry flags `11`, undoable, plannable and toggle, on a
command; undoable or plannable without the other two is still refused, by the decoder and by the
SDK's `const` check. `ABI_VERSION` stays 11: the flags field already holds the bits, and only the
rule for a plugin's section changed. A step may name the command when the plugin is contained,
the allow-list above, which also leaves out every plugin with orders, secrets or network; the
plugin isn't a shell; the command isn't sensitive, which the decoder already refuses on a
plannable command; and the plugin has a node on the chart the palette opened over, or an earlier step of
the plan that passes the checks adds one. Its arguments are checked as a Command step's: against
the command's parameters, with their defaults filled in, under the 1 KiB cap. A step that fails
shows greyed with its reason, as "Not plannable" or "Not on chart". A step that needs an earlier
Add switches with it: switching the Add off switches the step off, and switching the step on
switches the Add on, so a plan the user trims never runs the toggle without its node. A contained plugin's node
can't publish, reach the network or read the clipboard, so what the toggle changes stays in the
node and its outputs, and in its store, which the toggle flips again on undo as it flipped it.

**The step.** `[3, plugin: str, command: str, arguments: bin or nil]`. An older host can't read it,
so `palette.ask` goes to `0.2.0` by ADR 0067's rule, and the host takes `^0.2`. The title is the
plugin's name from its manifest and the command's title from its `achart.commands` section, with
the arguments as a Command step shows them, such as `RSI: Labels`; a plugin or command the host
doesn't know is titled "Run a plugin's command", since those ids are the provider's text.

**Running it.** Inside the plan's group, the host invokes the toggle on each of the plugin's nodes
on the chart, with `Bus::invoke_node`, at that point of the plan, so a node an earlier Add made
takes it. If the plugin has no node there, or the bus refuses the invocation, the step fails and
the host abandons the group; arguments the host can't write into the edit fail it before any
node gets the invocation. Before it returns, it
records an app edit whose `apply` and `take_back` are the same bytes: the plugin, the command, the
arguments and the nodes the invocation was queued for, even when a later node refused it. When
`Host::undo`, `Host::redo` or the plan's abandon walks that edit, the host invokes the toggle again
on those nodes that are still there and leaves the edit out of the app edits it returns, so the app
never sees it. Invocations go out in order, so an abandon before delivery runs the toggle twice and
leaves it as it was. Saved histories keep the edit, and the node ids in it are the ones a load
gives back.

**Who ran it.** `InvokedBy` decides two things: whether a shell may make its calls while it runs
a command, and who hears that a command reached no node. A step's command reaches a node of a
compute plugin, which makes no shell call (ADR 0064), and the user who ran the plan is the one to
tell, so the step's invocation is `User`, and a `Plan` value would add nothing. A developer tool
can't start a plan, since the channel has no operation that runs one. When undo, redo or an
abandon runs the toggle again, the invocation is `App`: the host walks the history then, whoever
pressed the chord, and an invocation that reaches no node because its node went in the same walk
needs no notice. A walk that diverges runs the toggles among the app edits it made, as a whole
walk does.

**Limits.** A toggle undone by running it again is right while nothing else flips it between the
plan and the undo; a user who runs the toggle by its chord in between, outside the history, finds
undo flipping it from where they left it, as for any toggle. A node rebuilt in between, by a
settings change, keeps the toggle only if the plugin keeps it in its store. Option 4 can follow
when a plugin needs a step that isn't a toggle.

## Amendment: the app hears of a linked symbol before it applies (#670)

An edit that doesn't come from the palette abandons the preview first (Preview, above), and the
app does that with `PaletteLayer::before_outside_edit`. A symbol a plugin
publishes on `symbol.1` for a link group is such an edit, but `Windows::receive` applied it with
no way for the app to learn first that one was waiting. achart-app kept a listener of its own on
`symbol.1` to find out, which covered one topic and held a second copy of what the bus delivered.

**Options.**

1. **A peek,** `Windows::pending_links()`, which the app checks before `receive`. It answers
   whether a message waits, not whether it would change a chart, so the app would abandon a
   preview for a symbol the charts already show, and a new topic needs the app to peek at it too.
2. **`receive` takes the palette layer** and calls `before_outside_edit` itself. `Windows` would
   then know the palette, which sits above it.
3. **A hook `receive` calls** once, before the first symbol that changes a chart.

**Decision.** Option 3: `Windows::receive(host, before_edit)`, where `before_edit` is
`&mut dyn FnMut(&mut Windows, &mut Host)`. `receive` calls it at most once per call, when it reaches
the first message that sets a symbol a chart doesn't show yet, and before it sets that one. It doesn't call it for crosshairs, which aren't edits, or when no symbol changes a chart. The
app passes a closure that calls `before_outside_edit`; an app without a palette passes `&mut |_, _|
{}`. It takes `Windows` and `Host` because `before_outside_edit` takes them both.

The hook is a parameter of `receive`, not a second method beside it. If `receive` kept its old
signature, apps would compile unchanged and never learn that they have a preview to abandon. A
parameter makes every caller say what runs before the edit. Any edit `receive` applies
later, from a new topic, goes through the same hook.

## Amendment: an intent does what a picked row does (#711)

An intent's row could only run an app command. The palette mock's phrases need more: `btc 4h` opens a
symbol on a timeframe, `open workspace swing` opens a workspace, `rsi 21` adds a plugin, `make it
dark` sets a setting. The app could wrap each in a command of its own, but then the palette would
check only that command's arguments, and the app would open the symbol or the workspace by a
second path beside the one a picked row takes.

**Decision.** `IntentRow` carries an `IntentAction` in place of its command and arguments. Each
kind becomes the `PaletteAction` the row the user could have picked carries, after the same
checks, and an intent that fails them is dropped:

| `IntentAction` | Checked against | Becomes | Who runs it |
|---|---|---|---|
| `RunAppCommand` | the app's commands and the command's parameters (as before) | `RunAppCommand` | the app |
| `OpenSymbol` | an entry in `Sources::catalog_entries`; a timeframe must be one the entry lists, named as a chart names it (`4h`) | `OpenCatalogEntry` with the timeframe's index | the app, by the path its symbol picker takes |
| `OpenWorkspace` | a folder in `Sources::workspaces` | `OpenWorkspace` | the app, which owns workspaces (#506) |
| `AddPlugin` | a plugin in `Sources::add_plugins`; inputs only its input fields, each passing its check, defaults filled, within 1 KiB | `AddPlugin` | the app, as for a typed Add (#504) |
| `SetSetting` | a setting in `Sources::settings` of that app or node, the value passing its field's check | `SetAppSetting` or `SetNodeSetting` | the app, through `Preferences::set_app_value` or `Host::set_layer_value` |

An intent can name only what the sources already hold, so it can't open a symbol no catalog
listed, reach a plugin the user didn't install, or send anything to a plugin while the user types.
The mock's other phrases are commands the app declares: an alert, a ratio or Compare, a
definition, Save workspace as, removing or hiding a node. Those stay `RunAppCommand`. Only a
command keeps the sensitive check, since the other kinds act on what a picked row could.

`OpenSymbol` names the timeframe by its string, not its index into the entry's list, so the
app's parser doesn't need the entry's list order, and a timeframe the entry doesn't offer drops
the row, as a typed `btc 4h` gives no symbol row for an entry without `4h`.

## Amendment: the `@` scope's sources, pins and prices (#708)

"Symbols outside `@`" above says the `@` scope runs the current chart's source and the pinned
sources, and a tab's source when the user moves to it, but the palette had no sources, pins or
tabs to say which entries those are. Its symbol rows also had no price.

**Sources and pins.** The host passes `Sources::symbol_tabs`, one `SymbolSource` per plugin whose
catalog lists symbols, with whether the user pinned it and whether the current chart's symbol
comes from it. The user pins a source, not an entry, as in ADR 0067's picker, so the pin is on
the source, and the app passes the pins it already keeps for its picker; the palette keeps no
second store. A `SymbolSearch` says which sources a search in `@` reaches: the current one and the
pins (where `@` opens, the Pinned tab), all of them, or one tab's. `SymbolSearch::reached` lists
the catalogs the host runs. In `@` the palette shows only the entries of the sources the search
reaches. An entry from a plugin the host didn't list as a tab shows under every search but another
source's tab, so a host that lists no tabs sees every entry, as before.

**All sources.** While a query is typed, the search reaches the current source and the pins, and
another source exists, `@` puts an "All sources" row after its symbols, above the fixed tail. An
empty query lists what the running catalogs hold, and the user widens it from a tab (#708's
second part). It is never the row Enter runs, since it
starts catalogs that may send the query over the network. Picking it widens the search to every
source, keeps the box open on the same query, and emits `SymbolSearchChanged`, so the host starts
the other catalogs, then `QueryChanged`, so it sends them the query. The search goes back to the
current source and the pins each time the palette opens and when the user leaves `@`, whose
catalogs stop then.

**Prices.** A symbol row shows its last price and change from `Sources::quotes`, each a
`SymbolQuote` for one source's entry that the host formats from what it already holds: an open
chart's last bar or the watchlist's. The palette asks no plugin for a price, and an entry the host
holds no quote for shows none. A catalog with network gets no more text than the table above
gives it, and a quote request would be one more message to it per row shown.

**Providers' symbols.** A `palette.search` row whose action is a symbol opens the entry the host
already holds with exactly that symbol, from the current source first, then a pinned one, then
any, and shows its icon and price. A symbol the host holds no entry for keeps `OpenSymbol`, which
asks the catalogs only when the user picks it. In `@` only an entry from a source the search
reaches counts, so a row on one source's tab doesn't open another source's entry.

**Tabs and pins.** Under the head `@` shows its tabs: Pinned, then each pinned source, then the
others, each in the order the host listed them, by name. Tab and Shift Tab step through them and
round, a click shows one, and each emits `SymbolSearchChanged` and `QueryChanged` as All sources
does. On a source's tab a pin control labelled "Pin <source>", drawn on and read as checked while
the source is pinned, and the app's `palette.pin`
command on the chord the app binds it to, emit `TogglePin` with the source. In `@` Tab steps
through the tabs and doesn't reach the control, so from the keyboard that chord is the way to pin,
and an app offering pins binds it. The mock's Mod P is the app's `palette` chord already. The app
saves the pin where its picker keeps pins and passes the new ones on the next refresh; the tab
stays on the same source. When the host stops listing the source a tab shows, the palette goes
back to the Pinned tab, and the host reads which catalogs to run from `symbol_search`.

**The current source first.** Rows that match equally well rank the symbol from the current
chart's source first, before frecency, install order and row id, so `btc` on a Coinbase chart puts
Coinbase's BTC first, in `@` and as Best match outside it. Within a source the chart's own symbol
comes first, so BTC/USD leads BTC/AUD on a BTC/USD chart (#833). `RankKey` carries this as
`context`, after the match and before frecency, as the mock's rank key has it: 2 points for the
current source and 1 for the current symbol. The mock's point for the same market waits for
catalog entries that name their market.

**A change's colour.** `achart-ui`'s row grid has `RowEnd::Change`, drawn in `color.up-text` or
`color.down-text`, and in `color.selected-row-up` or `color.selected-row-down` on the selected row,
so a quote's change reads as a rise or a fall.

**A symbol's level.** → on a symbol row opens the symbol's level (`PaletteLevel::Symbol`),
using the drill-in from #681. It lists one row per timeframe the catalog entry lists, each
opening the entry on that timeframe. Enter starts on the chart's current timeframe, or on the
first one if the entry doesn't list it, and on a row such as `btc 4h` it starts on the
timeframe the row named. Then come the app's commands that act on a symbol, such as Add alert
and Compare with current. The app names them in `Sources::symbol_commands`, and each row runs
one with the symbol in its `symbol` parameter, and the source's plugin id in `source` if the
command has a `source` parameter. The engine names no alerts or comparisons, so the app
decides what they are, and a row runs only after its arguments pass the command's parameters,
the same check an intent's arguments get. A sensitive command, one the app doesn't declare,
one with no parameters, or one whose parameters refuse the symbol, gets no row. A file or a
metric has no symbol, so its level has its timeframes alone, and an entry with neither opens
no level: → opens the entry itself. Esc, ← and Back go up to the query, whose rows and
selection wait underneath, with the caret back at the query's end; rows from a catalog that
answers later don't replace the level's rows. Picking a timeframe or command counts as a
pick of the catalog entry in Recent and for ranking. Recent keeps no separate timeframe or command.

**A command's keys (#721).** → or the command's chevron opens Keys. Enter on the search
result and Run on the level use the same action, including its arguments form. The app lists
locked commands with `Palette::set_locked_commands`. While `Palette::capturing_keys` is true
the app gives key presses to the palette before dispatch, including chords it keeps for itself.
The desktop layer also gives capture precedence over open, undo and pin.

The app handles each `PaletteEffect::Rebind` before the next input. It calls
`PaletteLayer::apply_rebind` with the current declarations, platform, reserved chords and
preferences. The layer checks who holds the chord again on confirmation, writes the overrides
with `Preferences::set_keys`, and returns the new keymap for dispatch and rebuilding
`PaletteSources`. The Keys row shows the result or refusal. Keep is the default on conflict.
Undo on this level restores the previous overrides in one write if the key changes still match
the edit. Key preferences belong to the user across workspaces, so this undo stays out of
chart history.

## Amendment: repeated symbols and saved times (#833)

A symbol row is left out when an intent already opens the same entry at the same timeframe, so
`btc/usd 4h` shows once, as Best match. The intent's row takes over the entry's price and source,
and picking it counts as a pick of the entry in Recent. An intent for another timeframe leaves
the symbol row in.

`Workspace::saved` is an optional time on the clock of `QueryContext::now`, which the app fills
from `WorkspaceSummary::saved`. The row's hint shows the time since, such as `2 h ago`. The mock
writes `Yesterday` and dates, which need the user's time zone, so the palette shows elapsed time
in every case.

## Amendment: a selected Add row previews, and aliases set inputs (#849)

**The selected row previews.** The palette shows on the chart what the selected Add row would add,
in the open undo group a form's preview uses. It starts once the selection has rested on the row
for `PREVIEW_REST_NANOS`, 0.25 seconds of the time the host passes to `Palette::tick`, so moving
through the rows builds no node for each one passed. Opening the row's form keeps the preview, and
picking the row makes it the add. Anything else that leaves the row abandons it: moving the
selection, typing, Escape, closing the palette, a refresh that drops the row. The undo chord and
an edit from outside abandon it too, and the row then stays without one until the selection moves.

**What may run before a pick.** The user hasn't chosen the plugin yet, so containment isn't enough.
`PaletteEffect::PreviewRow` is separate from `UpdatePreview` so that the host can be stricter. It
previews a row only if the plugin asks for nothing but bus subscriptions, the user granted those,
and it has no services and no commands. A plugin with `storage` could write to its store, which
abandoning doesn't undo. A service could make another plugin act for it, and a node that reports
its commands' state replaces what the plugin's other nodes reported. For a row that can't be
previewed, `apply_add` returns `NotPreviewed`. The app shows nothing, since the user asked for
nothing. A preview whose node fails goes away in `PaletteLayer::after_step`.

**Saves and unloads.** `Host::save_workspace` refuses to write while a preview is open, because the
file would hold the node as if it had been added, and unloading a plugin is refused because it
would join the preview's group. The app calls `before_outside_edit` first. Showing and abandoning
a preview both change `Graph::revision`, so an app that saves on a change compares
`PaletteLayer::content_revision`, which a preview leaves alone. After an abandon it keeps its
earlier number only when the graph saves exactly what it saved before the preview, so an edit the
preview didn't take back still counts as unsaved.

**The journal keeps the group.** The graph steps while a preview is open, and a replay checks that
each added node gets the next id. Leaving an abandoned preview out would make every later add fail
to replay, so the journal records the group and its `AbandonGroup`, as for a form. A preview of the SMA on a
new pane adds 11 entries. A journal cut
off by a crash replays with the group open, and the host takes it back with `abandon_group`.

**Aliases that set inputs.** `AddPlugin::input_aliases` lists aliases that also set inputs, such as
`sma` for the type SMA of a moving average whose type defaults to EMA. The alias's values stand in
for the schema's defaults: in `sma 50` the 50 goes to the first input the alias leaves open, and
`type=ema` still wins over the alias. An input alias matches in full or from its start, never by a
later word or a fragment, so a query can't set a type the user didn't name.

## Amendment: defer a plugin symbol until its sources are known (#809)

An app that looks up linked sources in catalogs needs the symbol and group before it can
decide whether to edit. Holding a graph group open during lookup would put unrelated edits
in the same undo step. Cancelling a preview at delivery would also lose it on a failed lookup.

The app can call `Windows::receive_deferred` in place of `receive`. It keeps applying
crosshairs and returns a `SymbolRequest` for each plugin symbol addressed to a nonempty
group, in bus order. If a group shows X and a plugin requests Y then X, the second request
cancels the first even if the lookup for Y is still running.

The app keeps the newest request per group across deliveries and drops older responses.
It also discards pending requests for a group when the user chooses a symbol there, and
all requests when replacing the workspace. Before accepting a result, the app checks that
the source mapping still fits. `Windows::accept_symbol` checks the window and chart list
before and after the hook. It cannot tell which lookup or user choice came last.

In the hook, call `PaletteLayer::before_outside_edit` to cancel the preview, then start an
outer graph group. The labels' nested group joins that step (ADR 0065).

- `Ok(None)`: membership changed or the charts already show the symbol. The hook did not
  run, so there is no group to close.
- `Ok(Some(changes))`: the hook ran. Apply source edits for the changed labels and end the
  group, even if the list is empty because the hook changed membership or labels.
- `Err`: the hook ran and the host refused a label. Abandon the outer group, just as on a
  source edit failure.

Apps that can apply plugin symbols at once keep using `receive`.
