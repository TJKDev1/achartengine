- **palette:** The selected Add row previews on the chart once the selection rests on it. Only a
  plugin that can do nothing outside the graph previews before it is picked (#849).
- **palette:** `AddPlugin::input_aliases` lists aliases that also set inputs, so `sma 50` adds a
  moving average of type SMA (#849).
- **desktop:** `PaletteLayer::content_revision` tells an app whether there is anything to save, and
  a preview doesn't count. `PaletteLayer::after_step` removes a preview whose
  node failed (#849).
- **core:** `RunError::node` names the node that failed (#849).
