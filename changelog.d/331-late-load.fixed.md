- **desktop:** Loading a newer version of a plugin that was removed, or missing when the workspace
  opened, now migrates the settings saved for the old version. Before, its nodes stayed unbuilt
  and its series ran with the old settings. `Host::take_load_upgrades` reports the dropped values
  and why undo history was discarded, or why the upgrade failed (#331).
