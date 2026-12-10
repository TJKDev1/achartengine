//! How the source encodes the bars of each range it keeps in its [`RangeCache`] (ADR 0054,
//! ADR 0057).
//!
//! 16 bytes per bar: its time as an `i64` and its close as the bits of an `f64`, both
//! little-endian. The cache keeps the list of ranges, and a source with more columns picks its
//! own encoding.
//!
//! [`RangeCache`]: achart_sdk::host::storage::RangeCache

use achart_sdk::core::{Column, ColumnValues, Dataset, Timestamp};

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

/// The bytes the bars of a range are stored as.
pub(crate) fn encode_bars(bars: &Dataset) -> Result<Vec<u8>, String> {
    let (times, closes) = columns(bars)?;
    Ok(times
        .iter()
        .zip(closes)
        .flat_map(|(time, close)| [time.0.to_le_bytes(), close.to_bits().to_le_bytes()])
        .flatten()
        .collect())
}

/// The bars of a range stored as `bytes`.
pub(crate) fn decode_bars(bytes: &[u8]) -> Result<Dataset, String> {
    let (words, odd_bytes) = bytes.as_chunks::<8>();
    let (pairs, odd_word) = words.as_chunks::<2>();
    if !odd_bytes.is_empty() || !odd_word.is_empty() {
        return Err(format!(
            "the stored bars take {} bytes, not a multiple of 16",
            bytes.len()
        ));
    }
    let (times, closes) = pairs
        .iter()
        .map(|[time, close]| {
            let time = Timestamp(i64::from_le_bytes(*time));
            (time, f64::from_bits(u64::from_le_bytes(*close)))
        })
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

#[cfg(test)]
mod tests;
