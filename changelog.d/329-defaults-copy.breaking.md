- **desktop:** `Host::add_node` and `Host::add_resolved` take your defaults, from the
  preferences file, and the workspace's first node of a plugin copies them in the same undo
  step, as opening a catalog's entry does. `Host::outdated_defaults_copies` lists the plugins
  whose copy differs from the file when a workspace opens, and `Host::update_defaults_copy`
  updates one (#329).
