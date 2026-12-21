- **palette:** `Sources` and desktop's `PaletteSources` gain a `series_plugins` field.
  `PaletteSources::commands` fills it from loaded manifests. Apps can set each plugin's
  install time and bundled flag before building rows (#735).
