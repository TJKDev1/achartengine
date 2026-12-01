# 0015: Missing values are a validity bitmap per column

- Status: accepted
- Date: 2026-12-01
- Issue: #120

## Context

DESIGN §5 gave columns a value in every row. Real data has gaps: an indicator has no value
during its warm-up, a feed misses a bar, and a joined dataset has rows one side lacks (#122).
Until now an `f64` column marked a gap with NaN, which series already skip, and the other column
types had no way to mark one.

Datasets cross the plugin ABI (ADR 0001) as MessagePack, and replays compare their hashes (DESIGN
§7), so the choice fixes a wire format and a hash as well as a type.

## Options

1. **NaN as the only gap.** No new type, but it covers `f64` columns alone, and it can't tell a
   gap from a NaN that a calculation produced.
2. **`Option<T>` per row.** Every column type can be missing, but each row grows by a tag and
   padding, and every reader of a column changes.
3. **A validity bitmap per column in Arrow's layout:** one bit per row, least significant bit
   first, set when the row has a value, and no bitmap when every row has one. Values keep their
   flat vectors, a column without gaps costs nothing, and the layout matches Arrow, so a future
   Arrow import or export can copy the bytes.

## Decision

Option 3. `Column` has `validity: Option<Validity>`. The value stored under a missing row stays
in the column as a placeholder that readers skip. It still counts for equality and the hash, so
a dataset doesn't have to clean placeholders up.

The rules a dataset keeps:

- A bitmap has a bit for each value; `Dataset::new` refuses one of another length.
- The key has a value in every row, since a missing key has no place in the order. A key column
  may carry a bitmap, as long as no row is missing.
- A dataset drops a bitmap without missing rows, so the same rows compare and hash the same
  whether or not a bitmap was given. Edits apply the bitmap of the new rows and drop the result
  when it has no missing rows.

For a column with missing rows, the stable hash sets bit `0x80` of the type tag and writes the
bitmap's bytes before the values. Columns without missing rows hash as before.

In the ABI a column becomes `[name, type, values, validity]`, where validity is `nil` or a `bin`
of `rows.div_ceil(8)` bytes. Bits past the last row are ignored. This changes the layout of
every dataset, so `ABI_VERSION` goes from 4 to 5.

## Consequences

- Plugins built for ABI version 4 no longer load. They need a rebuild against the new SDK; their
  code doesn't change.
- Series read a missing `f64` value as NaN, so a missing value breaks a line or leaves out a bar
  as NaN does. `Crosshair::values` gives `None` for it.
- Code that reads a column's values directly must check `Column::is_valid` or it reads
  placeholders. The native indicators and transforms skip missing rows, each by a rule its docs
  give (#144).
- A column with gaps costs one bit per row: 125 KB for a million rows.
