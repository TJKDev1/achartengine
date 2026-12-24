# 0067: Sources list and search what they can load

- Status: accepted, amended by [ADR 0104](0104-where-a-plugins-keys-go.md) (a key that isn't saved
  is Failed, and the app then offers the key entry screen), by #481 (the app offers to review a plugin's grants only after the
  host refused a call, not after any `Denied`), by #958 (an entry opened on a chart that shares its
  source gets a copy) and by [ADR 0102](0102-quotes-from-a-source.md)
  (a source's quotes name entries by their ids and share the catalog's store)
- Date: 2026-12-12
- Issue: #273

## Context

The app's symbol picker (achart-app #1) lists every installed source and what each can load:
the symbols of an exchange, the files of a folder, the metrics of a server. Choosing one opens a
chart on it. The app's principle 2, like DESIGN §2's, says an outside source shows up the same
way as a first-party one, so the list has to come from the source through the plugin API, and
the app can't know any source's settings or symbols in advance.

A source is a compute plugin with no inputs (ADR 0050, ADR 0054). Its node is built from its
settings, such as a symbol and an interval, and the description that names the plugin and
holds the settings is what the journal, the workspace and undo rebuild it from (ADR 0008,
ADR 0017). ADR 0062 (#267) resolves those settings from a stack of layers: the plugin's
defaults, the user's defaults, the workspace's values and narrower scopes above them, up to the
node's own values, and keeps each chart's symbol and timeframe in the graph. Nothing lets a
source describe the settings that load each thing it offers.

An exchange lists thousands of symbols and searches them on its server. Fetching that list
needs the `net` permission and often a key (ADR 0022, ADR 0026), and it arrives in a later
update, as every I/O result does (ADR 0014). A host call carries at most 64 KiB.

[ADR 0046](0046-service-contracts.md) gives plugins versioned service contracts, declared in the
`achart.services` section and served through the serve and respond calls. A provider is a node
of the graph, and a call resolves to one provider, the highest version its range takes. A
plugin with a service is journaled.

## Options

What a source implements:

1. **A service contract, `source.catalog`, served by a catalog instance outside the graph.**
   The plugin lists the service as provided, so an app finds every source that has a catalog
   from the sections it already reads. The host builds the plugin with a new request,
   `InitCatalog`, and the plugin answers with no ports and serves the contract in its updates,
   with the host calls a node has. The instance isn't a node of the graph, which keeps listing
   out of the history (see [the journal](#determinism-the-journal-and-licences)).
2. **A node of the source in the graph that serves the contract**, as ADR 0046 runs a plugin
   that is only a service. Adding the node is a host edit, so the journal and the undo history
   would record the user browsing a list, a replay would build it, and the node would be
   journaled. The app would also need a node of every source before any chart exists.
3. **A static list in a custom section, `achart.catalog`**, read without running the plugin.
   It covers a fixed set of samples, but an exchange's symbols change, a folder's files are the
   user's, and neither fits in a section written at compile time.
4. **A catalog role with its own request and response, answered in one call.** A call can't
   wait for an HTTP result, which arrives in a later update, so the role would need its own
   way to carry results back, which is what Update already does. It would also have no
   contract version apart from `ABI_VERSION`.
5. **A search plugin per app that knows each source**, such as one that reads exchanges'
   APIs itself. A source it doesn't know wouldn't show up, which breaks principle 2.

What an entry gives the app:

1. **The values that load it**, which go into the node's own settings layer
   ([opening an entry](#opening-an-entry)), plus what it is: a symbol, a file or a metric, and
   the timeframes it comes in, each with values of its own.
2. **A symbol string only**, which the app passes in a setting every source names `symbol`.
   A file or a metric has no symbol, and a source can need more than one setting to load
   something, such as a market and a contract type.

How a page is asked for:

1. **A query, a limit, and an opaque cursor** that the source returns with each page and the
   app sends back for the next. A source that pages on its server passes the server's token
   through, and one that holds the list pages by offset.
2. **An offset and a limit.** A server that pages by token can't answer an offset without
   fetching every page before it.

## Decision

Option 1 in each case.

### The contract

A source with a catalog lists `source.catalog` as provided, at the version in
`achart_abi::catalog::VERSION`, `0.1.0`. A request is `[query: str, after: bin or nil, limit:
uint]`: what the user typed, at most 256 bytes, the cursor of the page before or nil for the
first, and how many entries the page may hold, 1 to 50. An answer is a page, `[0, entries, next:
bin or nil]`, or a problem, `[1, problem, message: str]`. An entry is `[id, title, detail, kind,
settings, timeframes]`:

| Field | Meaning |
|-------|---------|
| `id` | What the source calls it, 1 to 128 bytes, unique in the source and the same in every session, so the app can keep a list of recent entries |
| `title`, `detail` | What the app shows: `BTC/USDT` and `Binance spot`. The title isn't empty, and the detail may be |
| `kind` | `[0, symbol: str]` a market symbol, not empty, as the chart's symbol and `symbol.1` name it (ADR 0051, ADR 0052); `[1]` the rows of a file; `[2]` a measurement over time, such as a server's load |
| `settings` | The values that load it, as Init's settings map |
| `timeframes` | Up to 16 `[count, unit, settings]`, the first the default, each once; empty if it comes in one form. The count is at least 1, and the unit is `0` ticks to `6` months |

The source decides what a query matches and in what order, and keeps that order across the pages
of one query; the contract makes no promise about where an exact match lands. An empty query
asks for what the source shows first. A cursor is at most 1 KiB and holds only for the query it
came with. A page holds at most 50 entries of at most 1 KiB each, so with its cursor it is at
most 52,224 bytes (51 KiB) plus 8 bytes of framing, which leaves room in a respond call of
`MAX_HOST_CALL_BYTES` (64 KiB). Every limit counts bytes as encoded: a str's UTF-8 bytes, and an
entry's whole MessagePack value. An exchange with 10,000 symbols answers an empty query in 200
pages, which the app asks for as the user scrolls. `CatalogRequest` and `CatalogAnswer` in
`achart-abi`'s `catalog` module encode and check all of this, and the SDK re-exports the module
as `achart_sdk::catalog`. The decoder can't know which request a page answers, so the app checks
that a page holds no more entries than it asked for with `Page::check_limit`, and treats one
that holds more as `Failed`.

A timeframe becomes the chart's timeframe string (ADR 0062) as its count and a letter: `t`
ticks, `s`, `m`, `h`, `d`, `w`, and `M` months, so `[5, minutes]` is `5m` and `[1, months]` is
`1M` (`Timeframe::chart_timeframe`). Months are their own unit, since a month has no fixed
number of days.

### The catalog instance

`InitCatalog` is `[17, abi_version, settings: bin]`. Its tag follows the tags ABI version 11
gives the series, panel and shell roles (#314), and it keeps tag 17 in version 11. The host
sends it in place of Init, and the plugin builds its catalog, a node with no ports, and answers
with empty ports. From then on it gets Updates as a node does, with the same fuel and memory
limits, and serves `source.catalog` in them. Each update's `now` is the time the host steps the
catalog at, from the wall clock as in a live session, and its generator is one the host seeds
when it opens the catalog; nothing replays a catalog, so neither has to repeat. `InitCatalog`
carries no orders grant, so `host::orders` is `None` in a catalog.

In the SDK, `compute_plugin!` takes `catalog = make_catalog`, a function from the settings to
that node, and `ComputePlugin` answers `InitCatalog` with it, or with an error for a plugin
without one. The macro refuses at compile time a catalog without `source.catalog` in the
plugin's services, the service without a catalog, the service in a version the SDK's `catalog`
module doesn't speak, and a catalog without a settings schema, which the entries' values are
checked against; `sink_plugin!` refuses `source.catalog`. A catalog is for sources only: a
plugin whose nodes have inputs reads rows of the graph, and a catalog's answers carry no
[licence](#determinism-the-journal-and-licences). The SDK can't check that at compile time,
since a node's ports come from its settings at run time, so the host checks it before it opens
a catalog, from the ports the plugin's Init answers with the same settings (#321).

`ABI_VERSION` stays 10. A plugin without a catalog doesn't list `source.catalog`, so the host
has no reason to send it `InitCatalog`; a hand-written plugin that lists the service and gets
the request without handling it answers with an error, which does no harm (ADR 0043).

**Settings.** A catalog has no owner in ADR 0062's sense, so it resolves its settings from
layers 1 to 3 of the workspace the picker opens a chart in: the plugin's defaults, the user's
defaults and the workspace's values, without variants. A user who sets a region for every node
of an exchange gets a catalog of that region. Layer 2 is the workspace's copy of your defaults,
and a workspace with no node of the plugin has no copy yet, so the catalog then reads your
defaults from the preferences file. The copy is made when an entry is opened and its node
added, as ADR 0062 makes it for a workspace's first node of a plugin.

**Lifetime.** When the picker opens, the app starts the catalog of the source it opens on and
those of the sources the user pinned, and a source the user moves to in the picker starts its
catalog then. All of them stop when the picker closes. The app sends queries only to those
catalogs, debounced as the user types. A catalog may drop every request it holds but the newest
and answer only that one. If a catalog traps or runs out of fuel, the host fails its pending
requests, and the app starts it again the next time the picker opens.

**Store.** Catalogs get a store of their own, one per plugin, apart from the store its nodes
share and outside every workspace, with a quota of its own (#321). A catalog keeps a fetched
symbol list there, a workspace save never deletes it, and browsing never spends a node's quota.

**Routing.** The bus doesn't hand ordinary service calls to a catalog: a plugin that needs
`source.catalog` gets no provider from it until #322 decides how a plugin calls every provider
of a service. Only the app calls catalogs, each by its plugin's id, since it lists every source
while ADR 0046's calls resolve to one provider.

### Opening an entry

Opening an entry is one undo group, made of the edits ADR 0062 and ADR 0065 give these changes:

- the source node's own settings layer;
- the chart's symbol, from a symbol entry, and its timeframe, from the chosen timeframe's
  `chart_timeframe` or the first's;
- re-resolving the chart's other nodes and series against them, with the replaces and the
  `set_series` rebinds that makes;
- the symbol edits that linked charts get over `symbol.1` (ADR 0052);
- the app's pane edit when a source is added.

The chart's viewport is view state and stays out of the group, as ADR 0066 keeps it out of
chart-layout edits.

The picker opens on one of the chart's sources, and the entry replaces that source; the chart's
other sources stay. A chart with no source gets one added. An entry of the same plugin as the
source it replaces sets that node's own layer. An entry of another plugin removes that source's
node and adds a node of the entry's plugin, and each wire from the old node moves to the new
node's output port of the same kind; a wire with no port to match is dropped.

(Amended by #958.) Two charts can draw one source, as after a split. An entry changes the chart it
opens on and the charts linked to it, and nobody asked the others to change. So if another chart
owns or still draws the source, the entry opens on a copy of it. The source stays with that chart,
or passes to it. What only the opened and linked charts draw reads the copy. An indicator that the
others draw as well gets a copy too, with its own layers, and a series placed on both sides becomes
two. It is all in the entry's undo group. A source that nothing owns, and that only the opened and
linked charts draw, passes to the opened chart, since a copy would leave it running for nobody
(#1050).

`Entry::node_settings` gives the values for the node's own layer: the entry's settings, with
the chosen timeframe's over them, or the first timeframe's if the user chose none. The resolver
lays that layer over the others and makes the description from the result (ADR 0062), so the
description holds what the stack resolves to and nothing of the catalog, and a workspace opens
the same chart without asking the catalog again.

An entry's values follow ADR 0062's rule for built-in presets: they may set input fields only,
so a catalog never fixes a colour the theme decides. The app checks them against the plugin's
schema, and the input rule once the schema says which fields are inputs (#294), before it shows
the entry; an entry whose values fail is shown as one that can't be opened, with the error.

A symbol entry's symbol becomes the chart's symbol, which linked charts and `symbol.1` follow,
and its values load the node. The source keeps the two in step: the SDK can't check that they
agree, since only the source knows which of its settings names the symbol.

### Network, keys and slow answers

The catalog runs with the plugin's grants, as its nodes do, and the desktop host gives it the
network its nodes reach (ADR 0072) under the plugin's id: their requests share the plugin's
place in the queue, a response wakes the event loop as a node's does, and closing the catalog
closes the connections and event streams it opened (#430). As for nodes, the desktop host gives
it no secrets. A host call it needs and isn't granted, such as a `net` host or a secret the
user hasn't entered, is refused as Denied (ADR 0020), and the catalog answers the problem
`Denied`; **Refusals**, below, says when the app offers to review the plugin's
grants. `Unavailable` says the server can't be reached or turned the request away for now, and
the app offers to try again; `Failed` is anything else. A message of at most 1 KiB goes with
each for the user. The engine sets no timeout, since it reads no wall clock
(DESIGN §7) and ADR 0046 has none. The app does: a page not answered in 10 seconds shows as
`Unavailable`, and an answer that arrives later is ignored.

**Refusals.** `Denied` is the plugin's own claim: a catalog can answer it without having made a
call, and so send the user to the permission prompt to ask for more than it needs. So the host
records each call from a catalog that it refuses for a missing grant, with the permission the
call lacked, as narrow as the call needed: `net` with the one host, `secrets` with the one name,
`storage`, or `bus` with the one topic. `PluginCatalog::refused_permissions` and the desktop
host's `Host::catalog_refused_permissions` give the app that record. It holds each permission
once, at most 16 of them, and covers the calls since the latest request reached the catalog. A
new request, such as the next query or page, clears it. New grants restart the catalog
(`Host::set_approval`, [ADR 0079](0079-changing-a-loaded-plugins-grants.md)), and the restarted
catalog starts with none. Refusals during `InitCatalog` stay in the
record until the first request clears it. Calls refused for other reasons, such as a bus call
no catalog may make, aren't recorded, since no grant would allow them.

The app offers to review the plugin's grants (ADR 0059) only when a `Denied` answer comes with a
refusal on record, and names the permissions refused. A `Denied` without a refusal on record
shows as not allowed, with the plugin's message and no offer to review. A catalog that answers
`Denied` because a call was refused should make that call while it answers the request, since a
refusal from an earlier request is cleared.

### Determinism, the journal and licences

Listing is UI-side, like the trust screens and the viewport. The catalog is no node of the
graph, it makes no host edit, and the journal records nothing of it; a replay never builds or
calls it. Only the edits that open an entry reach the journal, as one group.

A catalog's answers hold names and settings, never rows: the catalog has no inputs, reads
nothing of the graph, and has a store of its own. So no licence check applies to them, and the
app may show, keep and export them as it likes. This is a rule of the contract the app relies
on, and the host keeps it by opening catalogs only for sources and keeping their store apart.

### Versions

The contract's layout has a fixed number of fields everywhere, so a change that a decoder of
`0.1` can't read, such as a new field of an entry or a new kind, is a new version that a `^0.1`
range doesn't take: `0.2.0` while the contract is below 1.0, and `2.0.0` after it. A source may
provide one version, and the app may take a range that spans the versions it can decode. The
contract stays below 1.0 until a first-party source and the app's picker have used it.

## Consequences

- The ABI has the contract and `InitCatalog`, and the SDK builds a catalog and checks its
  declaration at compile time. Their tests check each rule in both directions, the layout byte
  for byte, and that a page at every limit fits in a respond call. The `catalog_answer` fuzz
  target decodes answers from any bytes, as the app will.
- #321 added the host's side: `Bus::providers`, the app's call to one plugin's catalog
  (`Bus::call_catalog`), the check that the plugin is a source, the catalogs' own store, failing
  pending requests after a trap, and no routing of plugins' calls to catalogs, with a test
  plugin whose catalog pages through 300 symbols over wasmtime. The host checks the source by
  sending Init to the catalog's instance before `InitCatalog`, while its services refuse every
  call except a log or a forget, so the check sends nothing out of the app. A plugin can tell
  that Init from a node's and answer it with other ports, so the check doesn't hold against a
  plugin that means to get around it. What keeps rows out of a catalog's answers is that the
  instance has no ports and that a catalog's services refuse a publish, a subscribe, a
  service call and a handle-commands call whatever its grants, so no message, request or
  answer from a plugin reaches it. An output port's kind, when an entry of another plugin
  takes a source's place, is its key and its tags, whatever its columns: a wire moves to the
  first such output, the same port first, that feeds its input. The entry's values replace
  the source's own layer rather than merge with it, so values of the entry the source showed
  before don't linger. If the graph refuses an edit partway, the host abandons the group
  (`Graph::abandon_group`, ADR 0045). The 10-second timeout and starting a catalog again are
  the app's. #430 gave the desktop host's catalogs its network, which #321 had left out since
  the host's nodes had none yet, with a test catalog that answers a page from a server on
  `127.0.0.1` its grant names and is refused one it doesn't.
- #481 added the record of refusals. Its test catalog answers `Denied` without making a call,
  and the tests check that a refused fetch reports its `net` host, that a `Denied` without a
  refused call reports none, and that the next request clears the record.
- A plugin can't search every source's catalog. The app's picker calls each catalog itself. A
  plugin that searches across sources, such as the app's `svc.symbol-search`, waits on #322.
- A source that offers something new to load, such as a kind other than a symbol, file or
  metric, raises the contract's version, and the app learns the new kind before it can show it.
- Linked charts follow a symbol entry's symbol, and turning it into settings for their own
  sources, which may be of other plugins, stays with the app (ADR 0051, achart-app #27).
- A user who changes a source's settings in the workspace, such as its region, gets a catalog
  of the new settings the next time the picker opens on it.
