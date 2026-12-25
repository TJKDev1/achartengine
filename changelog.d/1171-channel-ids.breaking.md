- **desktop:** `Host::answer_dev_prompt` takes the prompt in place of the plugin's id, so each prompt
  is answered once. Pass the one from `Host::take_dev_prompt`, or the one that
  `developer_tool_prompt` got (#1171, ADR 0074).
- **desktop:** `DesktopError` has `DeveloperTools`. `Host::begin_reload`, `watch_plugin_file` and
  `set_approval` give it for a plugin that a developer tool loaded, and `load_series_plugin` and
  `load_tool_plugin` for its id. The app can unload that plugin and then load its own (#1171).
