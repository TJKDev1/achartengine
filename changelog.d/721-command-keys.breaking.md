- **palette:** Match `PaletteLevel::Command` and pass `PaletteEffect::Rebind` to
  `PaletteLayer::apply_rebind` with the app's commands and reserved chords. Use the returned
  keymap for dispatch and rebuild the palette sources (#721)
