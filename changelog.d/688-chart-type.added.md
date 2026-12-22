- **desktop:** `Host::set_chart_type` switches the series that draws a chart's prices to another
  chart type, such as candles to a line, as one undo step that keeps its wiring and moves the
  settings both kinds have. `Host::chart_type_commands` lists a toggle app command per chart
  type, and the host marks the type of the chart the app picks with `Host::set_command_chart` (#688)
- **abi:** the shell's Set chart type call, host call 36 (#688)
