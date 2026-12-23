- **palette:** `AddPlugin` has a new field, `input_aliases`. `PaletteEffect` has a new variant,
  `PreviewRow`; pass it to `PaletteLayer::apply_add` (#849).
- **desktop:** `PaletteLayer::apply_add` returns `PaletteAdded::NotPreviewed` for a row that isn't
  previewed. While a preview is open, `Host::save_workspace` returns `WorkspaceError::Previewing`
  and unloading a plugin returns `UnloadError::Previewing`. Call
  `PaletteLayer::before_outside_edit` first (#849).
