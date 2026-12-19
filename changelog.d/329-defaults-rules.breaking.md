- **desktop:** `Host::set_your_defaults` takes a `Variant`, so an edit of your defaults can set
  a rule for one symbol, one timeframe or both, which the preferences file keeps and an undo
  through `undo_with_preferences` takes back. Resetting a chart removes your defaults' rules for
  its symbol or timeframe from the file in the same step (#329).
