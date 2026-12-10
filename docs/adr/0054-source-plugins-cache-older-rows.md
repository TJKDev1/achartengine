# 0054: Source plugins load older rows and cache them in their store

- Status: accepted, amended by [ADR 0057](0057-a-range-cache-in-the-sdk.md)
- Date: 2026-12-10
- Issue: #191
- Amends: [ADR 0036](0036-load-older-rows.md)

## Context

[ADR 0036](0036-load-older-rows.md) lets the host ask a source for the rows before its first
one: `Graph::load_older` journals the request, and the source reads the time from
`Context::load_older` in its next update and answers with a revise of rows `0..0`. It left three
things to #191. A plugin source can't see the request, since the Update request doesn't carry
it. Nothing says how a source keeps a fetch that overlaps the rows it has sent from sending
them twice. And a source that loaded older rows fetches them again after every restart, though
its private store ([ADR 0021](0021-storage-host-calls.md), DESIGN §8) could keep them.

ADR 0036 expected the field to arrive with a source role. There is none: a plugin source is a
compute plugin with no inputs ([ADR 0050](0050-rows-a-source-brings-in-late.md)), and
`Graph::load_older` takes any node.

A store holds values of up to 64 KiB under keys the plugin chooses, and each call's result
arrives in a later update. The store is private, so how a source lays out its cache concerns no
one else.

## Options

How the request reaches a plugin:

1. **A field in every Update request**: nil, or the time. `ABI_VERSION` goes from 9 to 10,
   since plugins already answer Update (DESIGN §6.5).
2. **A source role**, whose Update alone carries the field. The manifest would gain a role, the
   host would have to choose it for a plugin with no inputs, and the role's Update would differ
   from compute's by one field.

Where the merge rule lives, the rule that drops the rows of a loaded batch at or after the
source's first key:

1. **`Dataset::rows_before` in `achart-core`.** A native source and a plugin both have a
   dataset and the key of their first row, and the SDK re-exports the core.
2. **A function in the SDK.** Only plugins could use it, and it would reach into the dataset's
   key the same way.

What the cache is:

1. **A layout each source follows, shown by a test plugin.** The source stores the rows of each
   range it fetched under a key naming the range, and the list of those ranges under one key.
2. **An SDK type that caches any dataset.** It needs a public encoding for datasets. The ABI's
   is private to `achart-abi`, and making it public makes its layout something plugins store
   on disk, which the ABI version doesn't cover.
3. **An SDK type that keeps the list of ranges and stores opaque bytes per range.** The plugin
   encodes its rows, and the SDK detects holes, writes a range's rows before the list and joins
   overlapping ranges with `rows_before`. No dataset encoding becomes public, but the list
   becomes an on-disk format the SDK has to keep reading across its releases.

## Decision

Option 1 in each case: a field in every Update, `Dataset::rows_before` in the core, and a cache
layout that the test plugin `achart-test-plugin-history` shows. Option 3 for the cache waits for
#240: its list format needs a version that DESIGN doesn't settle, and its API should be fitted
to a first-party source that fetches history, which doesn't exist yet.

**The field.** The Update request is `[1, now, starting_over, load_older, rng, inputs,
results]`, and `load_older` is nil or the time in nanoseconds. The host's `PluginNode` takes it
from the node's `Context`, and the SDK's `ComputePlugin` builds the node's `Context` with it
through `Context::with_load_older`. A plugin with inputs gets it only if the host asked that
node, and can ignore it like any source that can't load older rows. `encode_update` now takes the
`Context` the graph updates the node with, so a field added to the context can't be left out of
the request.

**The merge rule.** A source asks its feed for the rows from the requested time up to its first
key, and sends `loaded.rows_before(first)` as a revise of rows `0..0`. A feed that sends the row
at the first key too, or a fetch that finishes after the first row has moved, adds no row twice,
and no row between the two is skipped. Rows sharing the first key, such as ticks of the same
nanosecond, stay with the rows already sent. `rows_before` gives `None` for rows not keyed by
time, since the request is a time.

**The cache.** A source stores two things:

- under a key naming the range, such as `rows/<from>/<to>`, the rows of each range `from..to`
  it fetched, which hold every row the feed has in it;
- under one key, such as `ranges`, the list of those ranges.

A range joins the list only once the write of its rows has finished, so the list never names
rows the store lacks; a failed write leaves the range out, and it is fetched again next time.
When asked for the rows from `from`, the source reads the store if the listed ranges together
cover `from` up to its first key with no hole, and otherwise fetches that whole span and stores
it as a new range. The ranges can overlap, so the source joins the ones it reads by their ends,
latest first, and keeps from each only its rows before the earliest start so far, with
`rows_before`.

The source caches the rows it loaded as older rows, not its live rows. Live rows change until
their bar closes, so a cached live bar could be stale; after a restart the source gets its live
rows from the feed, and the cache serves what a scroll back asks for.

The test plugin's encoding is 16 bytes per range and per row. A source with more columns picks
its own.

## Consequences

A plugin source loads older rows when the user scrolls back, and loads them from its store after
a restart with no fetch. `achart-test-plugin-history`'s tests show this end to end through
wasmtime: a first run fetches and stores a range, a restart reads it back with no request, a
later start whose live bar leaves a hole in the cache fetches the whole span, and the next start
joins the two overlapping ranges, each row once.

Every plugin has to be rebuilt for ABI version 10. A plugin that called `encode_update` in its
tests builds a `Context` for it.

A host call is at most 64 KiB, so the host refuses to store a range of more rows than fit; the
source still sends the rows, and fetches the range again each time. A source that fetches large
spans splits each range's rows across keys, or fetches in smaller ranges. The list of ranges grows
by one entry per fetch and nothing removes old ranges, so the store grows until the quota the app
sets refuses a write; a source that needs to stay small merges or drops ranges itself. If the source
stops after a range's rows are stored but before the list is, no list names those rows: the range is
fetched again, and the rows count against the quota until the source deletes them.

The request still reaches a plugin once, in its next update. A source that loads asynchronously
remembers it and answers in a later update, when the rows arrive, as the test plugin does.

## Open questions

- **A cache in the SDK.** Options 1 and 3 above. Settled by
  [ADR 0057](0057-a-range-cache-in-the-sdk.md): option 3, as `RangeCache`.
