- **desktop:** The host owns the preferences file: the app hands it over with
  `Host::set_preferences(Preferences)` and reads and changes it through `Host::preferences` and
  `Host::preferences_mut`. `Host::set_your_defaults`, `undo_with_preferences`,
  `redo_with_preferences`, `reset_chart` and `outdated_defaults_copies` no longer take the
  preferences, and refuse an edit with the new `PreferencesError::NotHeld` before the app hands
  them over. `PaletteAdd` and `ProvidersContext` lose their `preferences` field,
  `PaletteProviders::open` its parameter, and `PaletteProviders::set_search_as_you_type` and
  `set_ask_sharing` take the `Host` in place of the preferences and read or write its preferences
  (#633).
