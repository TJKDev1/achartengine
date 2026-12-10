# 0057: A range cache in the SDK

- Status: accepted
- Date: 2026-12-10
- Issue: #240
- Amends: [ADR 0054](0054-source-plugins-cache-older-rows.md)

## Context

[ADR 0054](0054-source-plugins-cache-older-rows.md) has a source plugin cache the older rows it
loads in its private store ([ADR 0021](0021-storage-host-calls.md), DESIGN §8): the rows of each
fetched range under a key naming the range, and the list of those ranges under one key, which a
range joins only after its rows are stored. Only the test plugin `achart-test-plugin-history`
follows the layout, so each real source would write the same bookkeeping again: the list, hole
detection, the order of the two writes, joining overlapping ranges, and what to do when a write
is refused. ADR 0054 chose its option 3 as the way forward, an SDK type that keeps the list and
stores the plugin's bytes per range, and left two things for this record: the version of the
list's format, and how ranges leave the store.

Nothing removes a range today. The list grows by one entry per fetch until the app's quota
refuses a write, and rows written before a stop that the list never names stay in the store,
counted against the quota, with no way to find them.

A host call carries at most 64 KiB, so the list has to fit in one value. The store runs one
plugin's calls in order, so a delete issued before a write happens before it.

## Options

The list's version:

1. **A version byte, and an SDK release may stop reading an old version.** A list it can't read
   is ignored, and its ranges are fetched again.
2. **A version byte, and every release reads every version.** The SDK carries each old decoder
   for good.
3. **No version.** A new layout can't be told from a damaged list.

How ranges leave the store:

1. **`forget(span)`, a cap on the list, and keys named by a generation.** Each range's rows go
   under `<prefix>/rows/<generation>`, a number the list records beside the range. When the
   cache opens, it lists the store's keys and deletes those under `rows/` the list doesn't name,
   before it writes any. A plugin drops ranges with `forget`, and the list keeps at most a fixed
   number, dropping the oldest when a range joins a full one.
2. **`forget(span)` alone, with keys named by the range.** Finding a stop's leftover rows means
   parsing two times from each key, and a key the list names can be written again by a later
   fetch of the same range.
3. **A cap alone.** The plugin can't free space when it wants to, such as when the quota
   refuses a write.

## Decision

Option 1 in both cases.

**The type.** `achart_sdk::host::storage::RangeCache` opens with a prefix and reads the list
under `<prefix>/ranges` and the store's keys. Its `poll`, called at the start of each update,
takes them once they arrive, adds each range whose bytes were stored to the list and stores the
list. `read(span)` starts reading the ranges that cover the span with no hole, or gives `None`,
and its `CachedRead::take` gives each range's bytes once all arrive. `store(range, bytes)`
writes a range's bytes, which join the list in the first poll after the write finishes. A write
the host refuses or fails leaves the range out. `join_ranges` joins decoded ranges with
`Dataset::rows_before`, each row once. The plugin encodes its rows, so no dataset encoding
becomes public. A read that finds a range's key empty, or holding another range's bytes, fails
with `CacheError::Lost`, and the source calls `forget` with the range and fetches the span.

**The format.** The list is a version byte, 1, then 24 bytes per range: `from` and `to` in
nanoseconds as little-endian `i64`s, then the generation as a little-endian `u64`. A range's
key holds its `from` and `to` the same way, then the plugin's bytes. The cache refuses a list
of another version, one whose length isn't a whole number of ranges, one of more than 2048
ranges, one with a range that ends where or before it starts, one that lists a generation
twice, and one that lists the generation `u64::MAX`, which the cache never gives. It treats a
refused list as empty, deletes the rows that list named with the other unlisted keys, and
fetches its ranges again. An SDK release may stop reading an old version: the store is a cache,
so the cost is fetching the ranges once more, and a decoder for each old version kept for good
buys less than it costs. A release that does so says it in the CHANGELOG.

**Generations.** The cache gives each range the generation one past the highest listed, so
one cache writes a key once while its list names it. When the cache opens, it deletes every
key under `<prefix>/rows/` whose name is a generation the list lacks; the host runs those
deletes before any write the cache makes, so a stop's leftover rows go without risk to new
ones. A key under the prefix that isn't
`rows/<generation>` as the cache writes it isn't the cache's, and stays.

If the list can't be read and the keys can't be listed either, the cache closes: it reads and
stores nothing, since a range it stored could take the name of a key the unread list names. If
the host fails to read the list, the cache closes too, so nothing is written over a list it
couldn't read, and `poll` returns the error once. A closed cache counts as ready, so the source
fetches every span.

**Eviction.** `forget(span)` drops every range that holds a time in the span, listed or still
being written, and stores the list. A range that joins the list replaces the listed ranges
inside it. The list keeps at most 2048 ranges, 49 153 bytes, which leaves room in a 64 KiB call
for the key and the call's framing; when a range joins a full list, the one with the lowest
generation, stored longest ago, leaves it. A range still being written has its key deleted at
once, since no list names it. A listed range's key is deleted only once a list without it is
stored, so a list write the host fails leaves the old list naming keys that still hold their
bytes.

Every node running a plugin shares its store, so two caches can share a prefix, as two nodes of
the test plugin do. Each one's list replaces the other's, both can give a range the same
generation, and one's open deletes the rows the other hasn't listed yet. A read checks the times
at the start of the key, so a range whose key another cache wrote over or deleted reads as lost
and is fetched again; no cache gives back rows stored for another range. Caches of the same
rows, such as two nodes of a source with the same settings, may share a prefix. Caches of
different rows need different prefixes, since two of them can store the same range under one
key.

## Consequences

`achart-test-plugin-history` keeps its rows through `RangeCache` and keeps only its encoding of
bars, and its tests check the same things through the new list format. New tests show a stop's
leftover rows deleted at the next start, and a range another node wrote over fetched again.

The list is an on-disk format the SDK keeps reading until a release drops version 1. A change
to it bumps the version byte.

Opening the cache takes the list and the store's keys, two calls that arrive in the same later
update with the hosts we have. Listing the keys reads every key the plugin stores, including
those outside the cache.

A source stays under its quota by calling `forget`. The cache doesn't forget anything when the
quota refuses a write, since which ranges matter less is the source's call.
