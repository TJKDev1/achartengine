- **desktop:** a native series kind gets a settings stack from the schema its `Series::settings`
  declares, as a series plugin does: `Host::add_native_series` keeps the schema,
  `Host::settings_schemas` and the settings pages list it, and its series resolve through layers,
  your defaults, the chart reset and undo instead of failing with `StackError::NoSchema` (#652)
