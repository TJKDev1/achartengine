# 0067: Sources list and search what they can load

- Status: accepted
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
   `InitCatalog`, rather than Init, and the plugin answers with no ports and serves the
   contract in its updates, with the host calls a node has. The instance isn't a node of the
   graph, so listing makes no host edit and nothing reaches the journal.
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

1. **The values that load it**, which go into the node's own settings layer, plus what it is:
   a symbol, a file or a metric, and the timeframes it comes in, each with values of its own.
   The resolver makes the node's description from the layers, so the description holds
   nothing of the catalog.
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
`achart_abi::catalog::VERSION`, now `0.1.0`. A request is `[query: str, after: bin or nil,
limit: uint]`: what the user typed, the cursor of the page before or nil for the first, and how
many entries the page may hold, 1 to 50. An answer is a page, `[0, entries, next: bin or nil]`,
or a problem, `[1, problem, message: str]`. An entry is `[id, title, detail, kind, settings,
timeframes]`:

| Field | Meaning |
|-------|---------|
| `id` | What the source calls it, 1 to 128 bytes, unique in the source and the same in every session, so the app can keep a list of recent entries |
| `title`, `detail` | What the app shows: `BTC/USDT` and `Binance spot`. The title isn't empty, and the detail may be |
| `kind` | `[0, symbol: str]` a market symbol, as the chart's symbol and `symbol.1` name it (ADR 0051, ADR 0052); `[1]` the rows of a file; `[2]` a measurement over time, such as a server's load |
| `settings` | The values that load it, as Init's settings map |
| `timeframes` | Up to 16 `[count, unit, settings]`, the first the default, each once; empty if it comes in one form. The unit is `0` ticks to `6` months |

The source decides what a query matches and in what order, and keeps that order across the
pages of one query; the contract makes no promise about where an exact match lands. An empty
query asks for what the source shows first. A cursor is at most 1 KiB and holds only for the
query it came with. A page holds at most 50 entries of at most 1 KiB each, so with its cursor
it is at most 52 KiB, which leaves room in a respond call of `MAX_HOST_CALL_BYTES`, now in
`achart-abi`. Every limit counts bytes as encoded: a str's UTF-8 bytes, and an entry's whole
MessagePack value. An exchange with 10,000 symbols answers an empty query in 200 pages, which
the app asks for as the user scrolls. `CatalogRequest` and `CatalogAnswer` in `achart-abi`'s
`catalog` module encode and check all of this, and the SDK re-exports the module as
`achart_sdk::catalog`. The decoder can't know which request a page answers, so the app checks
that a page holds no more entries than it asked for with `Page::check_limit`, and treats one
that holds more as `Failed`.

A timeframe becomes the chart's timeframe string (ADR 0062) as its count and a letter: `t`
ticks, `s`, `m`, `h`, `d`, `w`, and `M` months, so `[5, minutes]` is `5m` and `[1, months]` is
`1M` (`Timeframe::chart_timeframe`). A unit counts calendar months apart from days, since a
month has no fixed length.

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
plugin's services, the service without a catalog, and a catalog without a settings schema,
which the entries' values are checked against. A catalog is for sources only: a plugin whose
nodes have inputs reads rows of the graph, and a catalog's answers carry no licence (below). The
SDK can't check that at compile time, since a node's ports come from its settings at run time,
so the host checks it before it opens a catalog, from the ports the plugin's Init answers with
the same settings (#321).

`ABI_VERSION` stays 10. A plugin without a catalog doesn't list `source.catalog`, so the host
has no reason to send it `InitCatalog`; a hand-written plugin that lists the service and gets
the request without handling it answers with an error, which does no harm (ADR 0043).

**Settings.** A catalog has no owner in ADR 0062's sense, so it resolves its settings from
layers 1 to 3 of the workspace the picker opens a chart in: the plugin's defaults, the user's
defaults and the workspace's values, without variants. A user who sets a region for every node
of an exchange gets a catalog of that region.

**Lifetime.** The app starts a source's catalog when the picker opens on that source and tears
it down when the picker closes or moves to another source. The user picks a source first, or
the app searches the sources the user pinned, and the app sends queries only to those
catalogs, debounced as the user types. A catalog may drop every request it holds but the
newest and answer only that one. If the catalog traps or
runs out of fuel, the host fails its pending requests, and the app builds it again the next time
the picker opens on the source.

**Store.** Catalogs get a store of their own, one per plugin, apart from the store its nodes
share and outside every workspace, with a quota of its own (#321). A catalog keeps a fetched
symbol list there, a workspace save never deletes it, and browsing never spends a node's quota.

**Routing.** The bus doesn't hand ordinary service calls to a catalog: a plugin that needs
`source.catalog` gets no provider from it until #322 decides how a plugin calls every provider
of a service. Only the app calls catalogs, each by its plugin's id, since it lists every source
while ADR 0046's calls resolve to one provider.

### Opening an entry

Opening an entry is one undo group of host edits: replacing the chart's source node, or adding
one if the chart has none, setting the chart's symbol from a symbol entry, and setting its
timeframe from the chosen timeframe's `chart_timeframe`, or the first's. `Entry::node_settings`
gives the values for the node's own layer: the entry's settings, with the chosen timeframe's
over them, or the first timeframe's if the user chose none. The resolver lays that layer over
the others and makes the description from the result (ADR 0062), so the description holds what
the stack resolves to and nothing of the catalog, and a workspace opens the same chart without
asking the catalog again.

An entry's values follow ADR 0062's rule for built-in presets: they may set input fields only,
so a catalog never fixes a colour the theme decides. The app checks them against the plugin's
schema, and the input rule once the schema says which fields are inputs (#294), before it shows
the entry; an entry whose values fail is shown as one that can't be opened, with the error.

A symbol entry's symbol becomes the chart's symbol, which linked charts and `symbol.1` follow,
and its values load the node. The source keeps the two in step: the SDK can't check that they
agree, since only the source knows which of its settings names the symbol.

### Network, keys and slow answers

The catalog runs with the plugin's grants, as its nodes do. A host call it needs and isn't
granted, such as a `net` host or a secret the user hasn't entered, is refused as Denied
(ADR 0020), and the catalog answers the problem `Denied`, for which the app offers to review the
plugin's grants (ADR 0059). `Unavailable` says the server can't be reached or turned the request
away for now, and the app offers to try again; `Failed` is anything else. A message of at most
1 KiB goes with each for the user. The engine sets no timeout, since it reads no wall clock
(DESIGN §7) and ADR 0046 has none. The app does: a page not answered in 10 seconds shows as
`Unavailable`, and an answer that arrives later is ignored.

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
  for byte, and that a page at every limit fits in a respond call.
- Nothing runs a catalog yet. #321 adds the host's side: the app's call to one plugin's service,
  the list of a service's providers, the check that the plugin is a source, the catalogs' own
  store, the timeout and the rebuild after a trap, and no routing of plugins' calls to
  catalogs, with a test plugin whose catalog pages through a few hundred symbols over wasmtime.
- A plugin can't search every source's catalog. The app's picker calls each catalog itself. A
  plugin that searches across sources, such as the app's `svc.symbol-search`, waits on #322.
- A source that offers something new to load, such as a kind other than a symbol, file or
  metric, raises the contract's version, and the app learns the new kind before it can show it.
- A user who changes a source's settings in the workspace, such as its region, gets a catalog
  of the new settings the next time the picker opens on it.
