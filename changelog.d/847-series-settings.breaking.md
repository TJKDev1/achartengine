- **desktop:** `AddToChart` and `PaletteAdd` have a new field, `series_settings`; pass
  `&Settings::new()` for none. `AddToChartError::InvalidSeries` reports values the series kind
  refuses (#847).
