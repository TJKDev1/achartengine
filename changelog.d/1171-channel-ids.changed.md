- **desktop:** a plugin that a developer tool loaded keeps its stores in the dev folder, `stores` and
  `catalogs`. What it stored in workspaces before stays there and isn't read any more (#1171,
  ADR 0074).
- **desktop:** closing the developer channel and `plugins.unload` leave the plugin's nodes in the
  workspace, as nodes of a plugin that isn't loaded. `plugins.unload` answers with `kept_nodes`, and
  `removed_nodes` is always 0 (#1171, ADR 0074).
