- **desktop:** Removing a plugin can keep the user's work. `Host::unload_plugin_keeping` leaves
  the plugin's nodes in `unbuilt_nodes` and its series in the graph, undrawn, and a save keeps
  both. Loading the plugin again restores them without reopening the workspace. A chart with
  nothing left to draw names the missing plugin over its grid with a Restore button
  (`Host::missing_plugin`, `ShellEffect::RestorePlugin`). The plain window's host bar always has
  a Plugins button (#693)
- **core:** `Graph::unbuild` and `Graph::rebuild_unbuilt` move a node out of the graph into the
  unbuilt list and back, outside the undo history (#693)
