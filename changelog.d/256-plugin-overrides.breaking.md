- **draw:** `Layer` gains `plugin_values: PluginValues` and `Warning` gains `Unused`. Theme files keep quoted
  plugin overrides such as `"plugin/achart.rsi/overbought"` across edits and saves. They have
  no effect on drawing until plugins can declare tokens (#256, ADR 0060).
