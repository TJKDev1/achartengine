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
ADR 0017). Nothing lets a source describe the settings that load each thing it offers.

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

1. **The settings that load it**, which the app lays over the user's settings for a new node
   of the plugin, plus what it is: a symbol, a file or a metric, and the timeframes it comes
   in, each with settings of its own. The app builds the node from the plugin's id and those
   settings, so the description holds nothing of the catalog.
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

**The contract.** A source with a catalog lists `source.catalog` as provided, at the version in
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
| `settings` | The settings that load it, as Init's settings map |
| `timeframes` | Up to 16 `[count, unit, settings]`, the first the default, each once; empty if it comes in one form. The unit is `0` ticks to `6` months |

The source decides what a query matches and in what order, and keeps that order across the
pages of one query. An empty query asks for what it shows first. A cursor is at most 1 KiB and
holds only for the query it came with. A page holds at most 50 entries of at most 1 KiB each,
so with its cursor it is at most 52 KiB, which leaves room in a 64 KiB respond call. An exchange
with 10,000 symbols answers an empty query in 200 pages, which the app asks for as the user
scrolls. `CatalogRequest` and `CatalogAnswer` in `achart-abi`'s `catalog` module encode and
check both, and the SDK re-exports the module as `achart_sdk::catalog`.

A unit counts calendar months apart from days, since a month has no fixed length, and the app
writes the label, such as `5m`, in its own words.

**The catalog instance.** `InitCatalog` is `[6, abi_version, settings: bin]`. The host sends it
in place of Init, with the settings the user gives a new node of the plugin, such as a region
or a folder (`Preferences`, ADR 0056). The plugin builds its catalog, a node with no ports, and
answers with empty ports. From then on it gets Updates as a node does, with the same fuel and
memory limits, and serves `source.catalog` in them. In the SDK, `compute_plugin!` takes
`catalog = make_catalog`, a function from the settings to that node, and `ComputePlugin`
answers `InitCatalog` with it, or with an error for a plugin without one. A catalog is a separate
instance of the plugin, so it holds none of a node's state, and it shares the plugin's store
with the plugin's nodes, where it can keep a list of symbols it fetched under keys of its own.

`ABI_VERSION` stays 10. A plugin built before `InitCatalog` doesn't provide `source.catalog`,
so the host never sends it one, and one that got it would answer with an error (ADR 0043).

**Finding the sources.** The app reads each installed plugin's services, as it does when it
loads them, and lists those that provide `source.catalog` in a version it takes, such as `^0.1`.
The app calls each catalog by its plugin's id, since it lists every source, while ADR 0046's
calls resolve to one provider. The bus and the desktop host gain that call and a list of a
service's providers in #321.

**Opening an entry.** The app builds the node's settings with `Entry::node_settings`: the
user's settings for a new node of the plugin, the entry's over them, and the chosen timeframe's
over both. It checks them against the plugin's settings schema (ADR 0040), adds a node with the
plugin's id as its kind and those settings, or replaces the chart's source node with it, and
sets the chart's symbol from a symbol entry. The node's description is all the journal, the
workspace and undo hold, so a workspace opens the same chart without asking the catalog again,
and a source whose catalog is gone still loads.

**Network, keys and slow answers.** The catalog runs with the plugin's grants, as its nodes
do. A host call it needs and isn't granted, such as a `net` host or a secret the user hasn't
entered, is refused as Denied (ADR 0020), and the catalog answers the problem `Denied`, for
which the app offers to review the plugin's grants (ADR 0059). `Unavailable` says the server
can't be reached or turned the request away for now, and the app offers to try again; `Failed`
is anything else. A message of at most 1 KiB goes with each for the user. The engine sets no
timeout, since it reads no wall clock (DESIGN §7) and ADR 0046 has none: the app shows the page
as loading, and when the user types again it sends a new request and ignores the answer to the
old one when it arrives.

**Determinism and the journal.** Listing is UI-side, like the trust screens and the viewport.
The catalog is no node of the graph, it makes no host edit, and the journal records nothing of
it; a replay never builds or calls it. Only the edit that opens an entry, an add or a replace,
reaches the journal, with the settings it was made with. The catalog reads no rows of the
graph, so its answers carry a licence that allows everything; entries name data and hold none
of it.

**Versions.** The contract's layout has a fixed number of fields everywhere, so a change that a
decoder of `0.1` can't read, such as a new field of an entry or a new kind, is a new version
that a `^0.1` range doesn't take: `0.2.0` while the contract is below 1.0, and `2.0.0` after it.
A source may provide one version, and the app may take a range that spans the versions it can
decode. The contract stays below 1.0 until a first-party source and the app's picker have used
it.

## Consequences

- The ABI has the contract and `InitCatalog`, and the SDK builds a catalog. Their tests check
  each rule in both directions, the layout byte for byte, and that a page at every limit fits in
  a host call. Nothing runs a catalog yet: #321 adds the host's side, the app's call to one
  plugin's service and the list of providers, with a test plugin whose catalog pages through a
  few hundred symbols over wasmtime.
- A plugin can't search every source's catalog, since a call resolves to one provider. The app's
  picker calls each catalog itself. A plugin that searches across sources, such as the app's
  `svc.symbol-search`, waits on #322.
- A source that offers something new to load, such as a kind other than a symbol, file or
  metric, raises the contract's version, and the app learns the new kind before it can show it.
- A catalog built with the user's settings for a new node lists what those settings reach. A
  user who changes them, such as the region, gets a new catalog when the app opens one again.
