- **workspace:** `workspace.json` is at format version 10, where a node may own a node. Older versions
  still open, and older engines say the file is newer (#865, ADR 0098).
- **core:** `Owner` gains `Node`, `OwnerError` gains `Nested`, `LoadError` gains `NestedOwner` and
  `HostEdit` gains `ReopenStep` (#865).
- **desktop:** `ShellEffect` gains `PanelOpened` and `PanelClosed` (#865).
