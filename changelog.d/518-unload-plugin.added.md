- **desktop, core, chart:** `Host::unload_plugin` unloads a plugin from a running host (#518,
  ADR 0059, ADR 0074). It refuses while loaded plugins need a service only it provides
  (`UnloadError::Needed`), while it is the running shell (`UnloadError::RunningShell`), while a
  repair is open (`UnloadError::InRepair`), or when no plugin with that id is loaded
  (`UnloadError::NotLoaded`), leaving the host unchanged. Otherwise it removes all of the
  plugin's nodes and series in one labeled undo step (pushing no step if it has none), closes its
  open catalog, drops its links and series instances immediately, takes its services and commands
  off the bus, drops its compiled module, reports any rerouted dependents (`Unloaded`), and leaves
  its node and catalog stores on disk. `Host::undo` and `Host::redo` (through
  `Graph::undo_keeping_unbuilt` and `Graph::redo_keeping_unbuilt`) put removed nodes of an
  unloaded plugin back into `Host::unbuilt_nodes` and `Host::unconnected` — kept as on
  `Host::open_workspace` across saves — and rebuild them live if the plugin is loaded again;
  `Graph` also adds `in_repair`, and `SeriesInstances` adds `drop_kind`.
