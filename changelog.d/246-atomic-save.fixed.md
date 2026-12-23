- **desktop:** A crash or a refused rename during `Host::save_workspace` now leaves the whole old
  workspace or the whole new one. Before, it could leave new stores beside the old
  `workspace.json`. A save into the folder a workspace is open from no longer copies its stores
  (#246, ADR 0096).
