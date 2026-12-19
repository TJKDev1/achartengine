- **desktop:** `ShellEffect` has a `RestorePlugin` variant, and loading a plugin now also builds
  back that plugin's nodes in `Host::unbuilt_nodes`, including ones an open or an undo left
  there (#693)
