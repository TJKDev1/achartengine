- **desktop:** The preferences file goes to version 2: each plugin's section holds the values the
  user set, its values for one symbol, timeframe or both, and the settings version they were
  written for. `Preferences::your_defaults` gives them as `SavedDefaults` for a workspace's copy.
  A version 1 file still reads, and the first save over it keeps it as `preferences.v1.toml`
  (#329).
