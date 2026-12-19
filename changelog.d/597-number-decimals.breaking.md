- **view:** `NumberFormat` has a `min_decimals` field, so struct literals need it or
  `..NumberFormat::default()` (#597, ADR 0076).
- **view:** `Precision::Auto` shows at most 7 significant digits, so a computed `119.591203469`
  reads `119.5912`. `Locale::plain_number` keeps the old nine decimals for messages (#597,
  ADR 0076).
- **core:** `ColumnMeta::derived` turns a step into `Decimals` with the step's decimals instead
  of `Auto`, so an average of prices shows like the prices (#597, ADR 0076).
