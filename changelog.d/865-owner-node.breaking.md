- **workspace:** `workspace.json` is at format version 10, where a node may own a node. Older versions
  still open, and older engines say the file is newer (#865, ADR 0098).
- **core:** `Owner`, `OwnerError`, `LoadError` and `HostEdit` gain variants for nodes that own nodes
  (#865).
