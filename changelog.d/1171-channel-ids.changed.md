- **desktop:** a plugin that a developer tool loaded keeps its stores in the dev folder, `stores`
  and `catalogs`. What it stored in workspaces before stays there and isn't read any more (#1171,
  ADR 0074).
- **desktop:** closing the developer channel and `plugins.unload` leave the plugin's nodes in the
  workspace, as nodes of a plugin that isn't loaded. `plugins.unload` answers with `kept_nodes`, and
  `removed_nodes` is always 0 (#1171, ADR 0074).
- **desktop:** a build that a developer tool loads or reloads upgrades nodes that the workspace had
  before to a newer settings version only with `upgrade_nodes: true` (#1171, ADR 0074).
- **desktop:** a node that the new build of a developer tool can't run stays in the workspace,
  unbuilt. Before, the reload removed it. `plugins.list` has the count as `unbuilt_nodes` (#1171,
  ADR 0074).
