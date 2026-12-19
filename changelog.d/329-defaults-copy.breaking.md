- **desktop:** `Host::add_node` and `Host::add_resolved` take a `YourDefaults`, which the app
  reads with `Preferences::your_defaults`. The workspace copies it in the same undo step as its
  first node of a plugin, as opening a catalog's entry does. `Host::outdated_defaults_copies`
  lists the plugins whose copy differs from the preferences file, for the app to offer an update
  when a workspace opens, and `Host::update_defaults_copy` makes the update (#329).
