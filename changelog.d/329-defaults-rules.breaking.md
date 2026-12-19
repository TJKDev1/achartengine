- **desktop:** `Host::set_your_defaults` takes a `Variant`, so an edit of your defaults can set
  a rule for one symbol, one timeframe or both. The preferences file keeps the rule, and
  `undo_with_preferences` takes it back. Resetting a chart removes your defaults' rules for its
  symbol or timeframe from the file in the same step. `PreferencesError` gains `EmptyRule`
  (#329).
