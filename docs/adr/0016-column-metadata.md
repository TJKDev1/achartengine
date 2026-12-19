# 0016: Column metadata travels with the data

- Status: accepted
- Date: 2026-12-01
- Issue: #124
- Amended by: [ADR 0076](0076-number-decimals.md): `derived` keeps a step's decimals

## Context

A chart needs to know how to show a column's values: a future's prices sit on a tick size of
0.25, a volume has no decimals, an RSI is a percentage. Market data licences also limit what may
be done with a feed, and exports and sinks (#152) must refuse what the licence forbids.

The source learns these facts from the data it reads, after the graph has fixed its schemas: a
node's schemas are set when it's added (DESIGN §8). Datasets cross the plugin ABI (ADR 0001) and
replays compare their hashes (DESIGN §7), so the choice fixes a wire format and a hash.

## Options

1. **Metadata on the schema.** Checked once, when nodes connect, but a source knows its tick size
   only after it reads the feed, and a schema can't change after the node is added.
2. **Metadata on the column.** It arrives with the rows, and each reset can carry new values.
   Every node that builds a column has to choose its metadata.
3. **A side channel from the source to the view.** Nodes stay unchanged, but a transform that
   rescales or joins columns has no say, and the licence wouldn't follow the data.

## Decision

Option 2. `Column` has a `meta: ColumnMeta` of precision, unit and licence.

- **Changes only by reset.** An append or revise keeps the column's metadata, and an edit whose
  rows carry other metadata is refused, so metadata changes only when a dataset is rebuilt.
- **Derived columns.** A node that passes a column through keeps its metadata. A column worked
  out from another in the same unit takes `ColumnMeta::derived()`: unit, decimals and licence
  stay, and a step becomes `Auto`, since an average of prices on a tick falls between ticks.
  (Since ADR 0076 a step becomes `Decimals` with the step's decimals.)
- **Precision fits the column type.** `Decimals` and `Step` apply to `f64` and `i64` columns
  only, a step must be finite and above 0, and on `i64` a whole number. `Dataset::new` refuses
  the rest.
- **One meaning for percent.** `Unit::Percent` means the values are already percentages: 50.0
  shows as `50%`, and nothing multiplies them. A node with fractions multiplies them by 100.
- **A licence rule for each use.** `Licence` has `export` (a file or the clipboard on the user's
  machine) and `redistribute` (a webhook, a network sink or a share), each `Allowed` or
  `Forbidden`. Licences often allow one and not the other. DESIGN doesn't separate showing
  values from other uses, so there's no display rule. `Dataset::licence` forbids a use when any
  column does.

A node can build its output without its input's metadata, by mistake or on purpose, so the
graph keeps one record per node of the licence rules of everything it has read. Before a node
runs, the graph adds the rules of what it is handed to that record: the record of each node
behind its inputs, and the columns of every reset it gets. A reset that a later one on the same
input replaced counts too, since the node gets both and may keep the first one's rows. The same
rules go at once to every node downstream, whether or not they run, since a node that sends
nothing new may still hold the rows.

The record never relaxes while the node lives: the graph can't see which rows a node keeps, so
any rule that relaxed on a reset could be undone by a node that resets to rows it read before.
Only replacing, restarting (#156) or removing the node clears it. `Graph::licence(port)`
combines an output's own columns with its node's record. A sink has no outputs, so
`Graph::read_licence(node)` gives the record, and the host checks a sink's writes against it
rather than trusting the plugin to check.

A sink writes from its host calls (ADR 0014), which come during its update, while the graph is
busy. So the graph hands the record to the node as `Context::read_licence`, with the rules of
that update's rows already added. A `PluginNode` shares a `ReadLicence` with its plugin's
`HostServices`, and fills it with the record only while the plugin handles an Update request, so a host call made
then can read it. Outside an update the `ReadLicence` is empty, and a check
refuses. A context built outside a graph has no record unless its caller gives one, so it
leaves the `ReadLicence` empty too. Since [ADR 0021](0021-storage-host-calls.md) the
`ReadLicence` is part of the `NodeLink` the node and its services share. Since
[ADR 0022](0022-http-host-calls.md) it allows everything while the plugin handles Init, when it
has read no rows, and the host refuses a network request while it forbids redistribution.

The record covers what reaches a node through its inputs. Rows a plugin brings in through
`storage`, `read-graph` or the bus aren't counted; approving those permissions covers them
(DESIGN §8).

Default metadata leaves hashes and messages as they were: in the stable hash, a column with
metadata other than the default sets bit `0x40` of the type tag and writes it after the
validity bitmap, so the pinned hashes of other columns hold. In the ABI a column becomes
`[name, type, values, validity, meta]` with meta `nil` for the default, or
`[precision, unit, [export, redistribute]]`. `ABI_VERSION` goes from 5 to 6.

How the format grows:

- An unknown precision or unit tag, a licence rule other than 0 or 1, or a licence with more or
  fewer than two rules, is an error. A new kind of precision, unit or rule needs a new
  `ABI_VERSION`. A plugin's manifest must name the host's exact `ABI_VERSION`, so a reader never
  sees values from a later one, and decoding them leniently would be dead code. If minor ABI
  versions come later (DESIGN §6.5), how lenient the whole format is gets decided then.
- The enums have no `#[non_exhaustive]`. Before v0.1, adding a variant or a rule is a breaking
  API change, the same as the ABI bump it needs.

## Consequences

- Plugins built for ABI version 5 no longer load. They need a rebuild against the new SDK.
- Every node that builds a column chooses its metadata. The built-in indicators take
  `derived()` from their input, and the transforms pass columns through.
- Exports ask `Graph::licence` for a graph's output. The host checks a sink against its
  `ReadLicence` during the update, and `Graph::read_licence` outside it. `Dataset::licence` sees
  only the columns, so it misses rules a node dropped.
- Aligning onto a licensed feed's times forbids what the feed forbids, though no value comes
  from it.
- Switching a chain from a licensed feed to a free one keeps every node downstream strict, which
  fails safe, until the host replaces them or restarts them. `Graph::restart` (#156) builds the
  feed's consumer and everything downstream of it again in one edit, which clears their records.
- The graph keeps two rules per node. When a node's rules get stricter, it marks the nodes
  downstream.
