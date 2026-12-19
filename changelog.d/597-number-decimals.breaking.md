- **view:** `NumberFormat` has a `min_decimals` field, so struct literals need it or
  `..NumberFormat::default()`. `Precision::Auto` shows at most 7 significant digits, so a
  computed `119.591203469` reads `119.5912`, and `ColumnMeta::derived` turns a step into
  `Decimals` with the step's decimals instead of `Auto` (#597, ADR 0076).
