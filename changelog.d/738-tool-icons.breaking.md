- **abi:** `Manifest`, `StaticManifest` and `ToolPlugin` have an `icon` field, so code that
  builds one sets it. Each tool in the shell's Installed message carries its icon, so rebuild
  shell plugins (#738).
