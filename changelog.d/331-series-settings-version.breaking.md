- **core, workspace, desktop:** `Series` gains `settings_version: Option<u32>`. Set it to the
  schema version that resolved the settings, or `None` if unknown. `workspace.json` version 8
  saves it on each series in the graph and undo history. Versions 1 to 7 still open, and series
  from older files keep an unknown version across saves (#331, ADR 0066).
