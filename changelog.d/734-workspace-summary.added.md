- **desktop:** `Host::workspace_summary` reads a saved workspace's folder name, chart count,
  window count and last-saved time without opening it, loading plugins or writing anything,
  and returns a `WorkspaceError` for a missing, damaged or newer `workspace.json` (#734).
