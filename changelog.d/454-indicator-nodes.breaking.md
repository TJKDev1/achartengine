- **indicators:** the SMA and EMA take a `period` of at most 10,000. For a longer one, `Sma::new` and
  `Ema::new` return `None`, and `add_sma` of the Python bindings raises `ValueError`. Settings
  version 2 lowers a longer saved period to 10,000 (#454, ADR 0094).
