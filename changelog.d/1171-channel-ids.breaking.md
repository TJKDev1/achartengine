- **desktop:** `Host::answer_dev_prompt` takes the prompt in place of the plugin's id, so each
  prompt is answered once. Pass the one from `Host::take_dev_prompt`, or the one that
  `developer_tool_prompt` got (#1171, ADR 0074).
- **desktop:** `DesktopError` has `DeveloperTools` and `ReloadRefused` has `OldSettings`, so a
  `match` on one needs an arm for it. `DeveloperTools` comes from the app's calls for an id that a
  developer tool loaded: `begin_reload`, `watch_plugin_file`, `set_approval`, `load_series_plugin`
  and `load_tool_plugin`. Unload that plugin with `Host::unload_plugin` before the app loads its own
  (#1171, ADR 0074).
- **desktop:** `Regranted` has `unbuilt`, the nodes of a developer tool's plugin that didn't start
  again. Name it where you build a `Regranted` or match all of its fields (#1171, ADR 0074).
