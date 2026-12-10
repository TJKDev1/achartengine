//! What the source keeps in its store: the bars of each range it fetched, and the list of those
//! ranges (ADR 0054).
//!
//! The list is under [`RANGES_KEY`], 16 bytes per range: `from` and `to` in nanoseconds, as
//! little-endian `i64`s. The bars of a range are under [`rows_key`], 16 bytes per bar: its time
//! as an `i64` and its close as the bits of an `f64`, both little-endian. A range joins the list
//! only once its bars are stored, so every range in the list can be read back whole, and the
//! source reads from the store only when the ranges cover what it was asked for.

use achart_sdk::core::{Column, ColumnValues, Dataset, Timestamp};

/// The key the list of loaded ranges is stored under.
pub(crate) const RANGES_KEY: &str = "ranges";

/// A range of times the source fetched, from `from` up to but not including `to`. The feed sent
/// every bar it has in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Loaded {
    pub(crate) from: Timestamp,
    pub(crate) to: Timestamp,
}

/// The key the bars of `range` are stored under.
pub(crate) fn rows_key(range: Loaded) -> String {
    format!("rows/{}/{}", range.from.0, range.to.0)
}

/// Whether `ranges` together hold every time from `from` up to `to`, with no hole.
pub(crate) fn covers(ranges: &[Loaded], from: Timestamp, to: Timestamp) -> bool {
    let mut sorted = ranges.to_vec();
    sorted.sort_by_key(|range| range.from);
    let mut reached = from;
    for range in sorted {
        if range.from <= reached {
            reached = reached.max(range.to);
        }
    }
    reached >= to
}

/// The ranges that hold some time from `from` up to `to`.
pub(crate) fn overlapping(ranges: &[Loaded], from: Timestamp, to: Timestamp) -> Vec<Loaded> {
    ranges
        .iter()
        .copied()
        .filter(|range| range.from < to && range.to > from)
        .collect()
}

/// Joins the bars of ranges that together leave no hole into one dataset, each bar once.
///
/// The ranges can overlap, since a source fetches whatever its cache lacks up to its first bar.
/// Taken by their ends, latest first, each range meets the ones before it, so only its bars
/// before the earliest start so far are new ([`Dataset::rows_before`]).
pub(crate) fn join(mut parts: Vec<(Loaded, Dataset)>) -> Result<Dataset, String> {
    parts.sort_by_key(|(range, _)| core::cmp::Reverse(range.to));
    let mut parts = parts.into_iter();
    let (latest, mut joined) = parts.next().ok_or("no ranges to join")?;
    let mut start = latest.from;
    for (range, bars) in parts {
        let mut older = bars
            .rows_before(start)
            .ok_or("the cached bars aren't keyed by time")?;
        older.append(&joined).map_err(|error| error.to_string())?;
        joined = older;
        start = start.min(range.from);
    }
    Ok(joined)
}

/// Bars with these times and closes, keyed by time.
pub(crate) fn bars(times: Vec<Timestamp>, closes: Vec<f64>) -> Result<Dataset, String> {
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("close", ColumnValues::F64(closes)),
        ],
        Some("time"),
    )
    .map_err(|error| error.to_string())
}

/// The bytes the list of ranges is stored as.
pub(crate) fn encode_ranges(ranges: &[Loaded]) -> Vec<u8> {
    pair_bytes(ranges.iter().map(|range| (range.from.0, range.to.0)))
}

/// The list of ranges stored as `bytes`.
pub(crate) fn decode_ranges(bytes: &[u8]) -> Result<Vec<Loaded>, String> {
    pairs(bytes, "the list of ranges")?
        .map(|(from, to)| {
            if from < to {
                Ok(Loaded {
                    from: Timestamp(from),
                    to: Timestamp(to),
                })
            } else {
                Err(format!(
                    "a stored range ends at {to}, before it starts at {from}"
                ))
            }
        })
        .collect()
}

/// The bytes the bars of a range are stored as.
pub(crate) fn encode_bars(bars: &Dataset) -> Result<Vec<u8>, String> {
    let (times, closes) = columns(bars)?;
    let pairs = times
        .iter()
        .zip(closes)
        .map(|(time, close)| (time.0, close.to_bits().cast_signed()));
    Ok(pair_bytes(pairs))
}

/// The bars of a range stored as `bytes`.
pub(crate) fn decode_bars(bytes: &[u8]) -> Result<Dataset, String> {
    let (times, closes) = pairs(bytes, "the stored bars")?
        .map(|(time, close)| (Timestamp(time), f64::from_bits(close.cast_unsigned())))
        .unzip();
    bars(times, closes)
}

/// The time and close columns of `bars`.
pub(crate) fn columns(bars: &Dataset) -> Result<(&[Timestamp], &[f64]), String> {
    let wrong = || String::from("bars need a time and an f64 close column");
    let Some(ColumnValues::Timestamp(times)) = bars.column("time").map(|column| &column.values)
    else {
        return Err(wrong());
    };
    let Some(ColumnValues::F64(closes)) = bars.column("close").map(|column| &column.values) else {
        return Err(wrong());
    };
    Ok((times, closes))
}

/// Pairs of `i64`s as 16 little-endian bytes each.
fn pair_bytes(pairs: impl Iterator<Item = (i64, i64)>) -> Vec<u8> {
    pairs
        .flat_map(|(first, second)| [first, second])
        .flat_map(i64::to_le_bytes)
        .collect()
}

/// `bytes` read as pairs of little-endian `i64`s, or an error naming `what` if they don't divide
/// into 16-byte pairs.
fn pairs<'a>(bytes: &'a [u8], what: &str) -> Result<impl Iterator<Item = (i64, i64)> + 'a, String> {
    let (words, odd_bytes) = bytes.as_chunks::<8>();
    let (pairs, odd_word) = words.as_chunks::<2>();
    if !odd_bytes.is_empty() || !odd_word.is_empty() {
        return Err(format!(
            "{what} take {} bytes, not a multiple of 16",
            bytes.len()
        ));
    }
    Ok(pairs
        .iter()
        .map(|[first, second]| (i64::from_le_bytes(*first), i64::from_le_bytes(*second))))
}

#[cfg(test)]
mod tests;
