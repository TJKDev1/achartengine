- **desktop:** The preferences file's version 2 isn't read by an older app, which starts from
  empty preferences. `PreferencesError` gains a `NewerSettings` variant, returned for an edit of
  your defaults for a plugin whose section was written for a newer settings version than the
  installed plugin's (#329).
