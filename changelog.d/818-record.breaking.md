- **host:** Matches on `RecordError` must cover `TooLarge`. A recording started with
  `RecordConfig::with_byte_limit` returns this error if it exceeds the limit (#818).
