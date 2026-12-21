- **palette:** Match `PaletteLevel::Command` and pass `PaletteEffect::Rebind` to
  `PaletteLayer::apply_rebind` with the app's commands and reserved chords. Use the returned
  keymap for dispatch and rebuild the palette sources. Set locked app commands before opening
  the palette and route key capture before global shortcuts (#721).
