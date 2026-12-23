# 0102: One source gives many symbols' prices, outside the graph

- Status: accepted
- Date: 2026-12-23
- Issue: #866
- Amends: [ADR 0063](0063-panel-role-and-achart-ui.md) (a fourth panel message, App data),
  [ADR 0064](0064-shell-role.md) (a quotes instance may report its connection's state),
  [ADR 0067](0067-sources-list-what-they-can-load.md) (an entry's id names it in quotes, and the
  catalog's store is shared)

## Context

A watchlist shows the last price and the daily change of each symbol the user listed. The first
version in the app (achart-app PR #121) ran a source node for each symbol and wired it to the
panel, as [ADR 0063](0063-panel-role-and-achart-ui.md)'s amendment for #18 describes. Two reviews
found one cause behind most of its bugs: the nodes are in the graph, so they're in its undo
history, though the user never made them. Starting, stopping and repairing one is an edit that
adds a step or drops what could be redone. After an undo or a reinstall, a node could run with
nothing showing it. Each node also holds a connection of its own, and exchanges limit how many a
client opens: Kraken's limit left room for 20 symbols.

Exchanges send many symbols over one connection. Kraken's `ticker` channel takes a list of
symbols, answers each symbol by itself, sends a snapshot of each and then a message whenever one
trades, with the last price and the change over 24 hours. A pair's number of decimals isn't in it,
but in the `instrument` channel, so only the source can say how to write its prices.

A source already has one instance outside the graph, its catalog
([ADR 0067](0067-sources-list-what-they-can-load.md)). It runs with the plugin's grants, on the
desktop's network, and no edit, journal or replay knows of it.

## Options

What answers the quotes:

1. **An instance of its own**, built with a new request, `InitQuotes`, as a catalog is built with
   `InitCatalog`.
2. **The source's catalog**, serving a second contract. A catalog lives while the picker is open
   and starts again when it closes and opens, and quotes run while a list is on show. Whichever
   ends first would break the other, and a trap in a search would take the prices down.
3. **A node that quotes many symbols**, with a wire to the panel. It is still in the undo history.

How the set reaches the source and the answers come back:

1. **Two host calls.** With one the instance takes the set, and gets the whole set again each
   time it changes. With the other it reports the latest quote of some entries, and the host keeps
   one answer for each entry of the set.
2. **A service call per change**, over the bus as for a catalog. A service answers a request once,
   and prices keep coming, so the host would have to ask again after every answer, and the plugin
   would run an extra update for each.
3. **A dataset on an output port.** The instance has no graph to put it in, and rows by symbol
   have no order for a dataset to key on.

How the app drives it:

1. **The app sets the entries on show, and `Host::step` runs the quoting.** The event loop steps
   the host on its timer and when the network has something, so a price arrives without a call of
   the app's.
2. **The app opens, steps and closes each source**, as it does for catalogs. Every app would write
   the retries, the restarts and the closing again, which is where PR #121's bugs were.

How rows reach a panel without an edit:

1. **A message, App data**: bytes the app sets for a panel's node, which the host sends when they
   change, before the next View.
2. **A field of the View request.** The host would copy it into every redraw, such as each blink
   of a caret, and an Input that comes before the next View would act on rows the panel hasn't
   seen.
3. **A bus topic.** Every subscriber would hear it, so any plugin with the permission would learn
   what the user watches. The panel would also need that permission.
4. **A message for watchlists**, with symbols and prices as fields. An order ticket or a news
   panel would need another.

## Decision

Option 1 in each case.

### The contract

A source that can quote lists `source.quotes` as provided in its `achart.services` section, at the
version in `achart_abi::quotes::VERSION`, `0.1.0`. The host reads this without running the plugin,
so it can say that a source has no quotes. The names in the set are the ids of the source's
[catalog entries](0067-sources-list-what-they-can-load.md#the-contract), which the source keeps the
same in every session, so a source with quotes must have a catalog. The host sends an id and
nothing else of the entry. The SDK checks the declaration at compile time, as it does a catalog's.

`InitQuotes` is `[19, abi_version, settings: bin]`, with the settings a catalog gets. The plugin
answers with no ports and gets Updates from then on, with no inputs. `ABI_VERSION` stays 11: only
a plugin that lists the service gets the request.

| Host call | Encoding | Answer |
|-----------|----------|--------|
| Quoted entries | `[40]` | Pending; each result is a whole set, `[id: str, ...]` |
| Report quotes | `[41, report: bin]` | Done |

The plugin makes the first call while it is built. A set holds at most 500 entries, each once, so
with ids of up to 128 bytes it takes at most 65 KB. A report is `[licence, [[id, answer], ...]]`
with at most 100 answers, and an answer is one of:

| Answer | Encoding |
|--------|----------|
| Quote | `[0, price: f64, decimals, change: [amount: f64, since] or nil, traded at: int or nil]` |
| Unknown | `[1]`, the source has no entry with this id |
| Refused | `[2, message: str]`, the server refuses it, with up to 256 bytes for the user |

`since` is 0 for the previous session's close or 1 for a day before, as the readout's change says
which it is ([ADR 0064](0064-shell-role.md), #722). A crypto exchange gives the second and a stock
feed the first, and a list may show both. The percent isn't sent: `Quote::change_percent` works it
out from the price and the amount, so the two can't disagree. A price and an amount are finite,
and the decimals at most 18.

**The licence.** A catalog's answers hold no prices and need no licence. Quotes are market data,
and a feed may forbid saving or sending them ([ADR 0016](0016-column-metadata.md)), so each report
says what its licence allows, and `Host::quote` returns it with the quote. An app that exports a
quote, or hands it to a plugin, applies it.

**A report about an entry outside the set is dropped.** The rest of the report counts. A message
for a symbol can arrive in the update that takes the symbol out of the set, so it isn't an error
of the plugin's, and the host keeps nothing of it. The host keeps the latest answer of each entry,
so a feed that reports faster than the app draws costs no memory.

**When an entry leaves the set, its answer goes.** An entry that comes back has no quote until the
source reports one, which a new subscription's snapshot gives it.

**The connection's state** goes through the call a node makes for it, Connection state
([ADR 0064](0064-shell-role.md)). A lost connection leaves the quotes as they were, and the state
tells the app to mark them.

### What the instance may do

It runs with the plugin's grants, as its nodes and its catalog do, so it reaches no host they
couldn't. It shares the catalog's store, which is where a source keeps its list of symbols and
their decimals. It may make no bus call, serve nothing, offer no commands and write no clipboard,
so nothing from the graph or another plugin reaches it, and it hears of an entry only when the app
puts it in the set. No other instance may make the two quote calls.

An update gets the fuel and memory of any request. An update may report 16 times, and a report
past that is refused as Too large before the host decodes it: 16 reports cover the full set three
times over. The network's own limits hold what arrives between updates. As for a node or a
catalog, fuel and not a clock ends an update that runs on.

### Lifetime

`Host::set_quoted_entries` takes every entry on show in every window, as pairs of a plugin and an
entry's id. It replaces the set given before, so an app calls it in each `before_step`, and an
entry listed twice is asked for once. `Host::step` does the rest, after it steps the graph:

- It starts an instance for each source with entries that is loaded and provides the service, and
  stops one whose set is empty, which closes its connections. An empty set is never sent.
- It sends a set that changed and runs the instance in the same step.
- It runs an instance that has results waiting, and any other once a second, so a source can time
  its own reconnect from the step's time. No engine code reads a clock.
- A change of the settings that a catalog would get, such as a region, starts the instance again
  with an empty board. One that waits after a failure starts at once, since the new settings may
  be what fixes it.

Loading, reloading, upgrading and unloading a plugin and changing its grants stop its instance at
once. If the plugin is still there, the next step starts one with the module and grants it has
then, and gives it the set.

An instance that fails, by a trap, a limit, an error or by no longer taking the set, is dropped
with its quotes, since nothing would keep them right. The host starts it again after 1 second, and
doubles the wait at each further failure, up to 60 seconds, with a line in the plugin's log each
time. An instance that ran for 60 seconds starts the count over. The host keeps the first 1 KiB of
the error, which the plugin writes. A lost connection isn't a failure: the source reconnects by
itself, as a node does.

### What the app reads

`Host::quote` gives an entry's state: a quote, unknown or refused, each with its licence, or no
answer yet, no quotes from this source, or past the limit of 500. An id that no catalog entry can
have is unknown without asking. `Host::quotes_status` says whether a source is unsupported, idle,
running with its connection's state, or waiting to start again, with the error and the time.
`Host::take_quotes_changed` says whether any of it changed since the last call. The app calls it
in `MultiWindowApp::delivered`, which runs after every step, and returns it to draw again.

### Determinism

Quotes are display data. They're in no dataset, edit, journal, undo step or workspace, and a
replay never asks for them. The random seed and the time an instance gets come from the host, as
a catalog's do.

### Handing rows to a panel

`Host::set_panel_data(node, data, licence)` keeps an `AppData` for a panel's node: bytes and a
name that says what they are, such as `watchlist.rows.1`, by the rule for topics. The app that
defines a name defines its layout, and a layout an older reader can't decode gets another name.
The host sends them as **App data**, `[20, name: str, data: bin]`, before the next View or Input
if they changed, and again to a new instance of the node, such as after a restart. The panel
answers Done and keeps what it needs, and may make only the calls a Theme allows, a log and a
measure. The data holds at most 256 KiB, and the message gets the fuel of any other.

A panel has one set of data, and another name replaces it: an app with two things to show puts
both in its layout. A hidden panel gets nothing until it shows. The host forgets the data once
the graph no longer holds the node or another workspace opens, and a node replaced with another
plugin's doesn't get it. `ABI_VERSION` stays 11: a panel built before the message
answers it with an error, which fails only that message, and the SDK's default ignores it.

The licence joins the record of what the node has received, as a bus message's does
([ADR 0029](0029-bus-and-sinks.md)), before the message goes out. So a panel with `net` that was
handed rows whose licence forbids redistribution can't send them out, whatever it is handed
later, until its instance is built anew. If the app gives bytes the panel already has a stricter
licence, that one joins at once. As for a bus message, the graph's own record doesn't see the
licence, so a panel that writes such rows to an output has to mark the columns itself (#152).

The message suits whatever an app knows and the graph doesn't: the workspaces for a start page,
headlines the app fetched, the account's name for an order ticket, or the state of a download. It
changes nothing in the graph. What a panel writes to its outputs after reading the data is
journaled, as everything a panel returns is, so a replay doesn't need the data.

## Consequences

- An app quotes hundreds of symbols on one connection for each source, and the watchlist's code
  that starts, stops and repairs nodes goes.
- A source's catalog ids are now what a saved list holds, and the only thing its quotes get. A
  source that needs more than the id to find an entry has to put it in the id.
- The set changes as the app scrolls if the app passes only the visible rows, and each change
  costs the source a subscription. An app may pass every row of an open list instead.
- An app that stops calling `set_quoted_entries` leaves the last set running, so it passes an
  empty one when its last list closes.
- A source past 500 entries on show leaves the later ones without a quote. The limit can rise with
  a set sent in parts.
- An app and the panels it feeds share a layout the engine doesn't check. A panel by someone else
  can show an app's rows only if the app documents its layout.
