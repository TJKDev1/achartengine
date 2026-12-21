- **desktop:** `Host::open_workspace` upgrades settings layers and resolves node descriptions before loading.
  `Opened` gains `migrated_layers` (including dropped values) and `rewritten_nodes`.
  Use `Opened::settings_changed` to mark the workspace unsaved (#331).
