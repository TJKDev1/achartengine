- **achart-ui:** `Icon::CANDLES` and `Icon::LINE` for chart types, and `Icon::from_name` to look
  an icon up by its name (#738).
- **sdk:** `tool_plugin!` takes an optional `icon`, the name of an `achart-ui` icon. It reaches
  the shell in `ToolPlugin::icon`. A host whose set lacks the icon still loads the plugin. The
  trendline plugin names `trend-line` (#738).
