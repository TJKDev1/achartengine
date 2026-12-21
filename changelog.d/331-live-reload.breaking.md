- `Host::begin_reload` accepts a higher settings version for node plugins. It migrates layers,
  rebuilds nodes and restores pending connections outside undo history. `Reloaded` gains
  `activated`, `migrated_layers` and `history_dropped` and no longer implements `Eq`.
  Close open catalogs or palettes on `ReloadRefused::OpenInstances`. Graph failures now
  return `DesktopError::Migration` with the cause.
