- **desktop:** the developer channel answers `app.info`, `graph.nodes` (text settings shown as
  their length, a sensitive plugin's settings left out), `graph.hash`, `plugins.list`,
  `commands.list`, `logs.read` and `usage.read`, each naming the step it read. While it is open,
  window titles end in ` · Dev`, and `Host::dev_channel_open` tells a shell to show its own mark
  (#516, ADR 0074).
- **host:** `Logs::written_by` and `Logs::name_node` name the plugin and node in each line
  (#516).
- **host:** `Logs::keep_history` keeps a numbered copy of the lines that another reader pages
  through without taking them (#516).
- **host:** `Meter::latest` reads the latest usage without taking it, and `Meter::shares_with`
  tells a rebuilt node's new meter from its old one (#516).
- **desktop:** `MultiWindowApp::chart_windows`, which an app built on `Windows` overrides so the
  developer channel's `app.info` lists its charts (#516).
- **core:** `Graph::outputs` gives a node's output schemas (#516).
- **dev-channel:** the error kind `unsupported`, for an operation a host doesn't offer yet (#516).
