# 0016: Column metadata travels with the data

- Status: accepted
- Date: 2026-12-01
- Issue: #124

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
- **Nodes can't lower a rule.** A plugin could drop a column's metadata, so the graph keeps, per
  output, the rules of the datasets that fed it. Each run combines them with the inputs' rules,
  so they only get stricter, and a reset sets them to the inputs' current rules, since it
  rebuilds the output from them. `Graph::licence` combines these with the output's own columns.
  Aligning onto a licensed feed's times forbids what the feed forbids, though no value comes
  from it.

Default metadata costs nothing: in the stable hash, a column with metadata other than the
default sets bit `0x40` of the type tag and writes it after the validity bitmap, so the pinned
hashes of other columns hold. In the ABI a column becomes `[name, type, values, validity, meta]`
with meta `nil` for the default, or `[precision, unit, [export, redistribute]]`. `ABI_VERSION`
goes from 5 to 6.

How the format grows:

- A reader takes a licence rule of 0 as allowed and any other integer as forbidden, so a rule
  value added later fails safe.
- An unknown precision or unit tag, or a licence with more or fewer than two rules, is an error.
  A new kind of precision, unit or rule needs a new `ABI_VERSION`.
- The enums have no `#[non_exhaustive]`. Before v0.1, adding a variant or a rule is a breaking
  API change, the same as the ABI bump it needs.

## Consequences

- Plugins built for ABI version 5 no longer load. They need a rebuild against the new SDK.
- Every node that builds a column chooses its metadata. The built-in indicators take
  `derived()` from their input, and the transforms pass columns through.
- Exports and sinks ask `Graph::licence` for a graph's output. `Dataset::licence` sees only the
  columns, so it misses rules a node dropped.
- The graph keeps two rules per output port; a dataset keeps none beyond its columns.
