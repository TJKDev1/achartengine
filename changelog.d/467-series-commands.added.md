- **desktop:** `Host::series_commands` lists an undoable app command for each bool, choice and
  line style in a loaded series kind's settings, such as "Candles: Hollow up candles", and
  `Host::run_series_command` runs one on the series the app names with `Host::set_command_series`
  or the first of its kind on the chart. The host keeps each toggle's state and disables a command
  with no series to act on. `Host::set_series_value` sets one setting of a series, for the
  palette's series rows (#467, ADR 0095)
- **market-series:** the candles have a `hollow` setting, which leaves the bodies of up candles
  unfilled (#467)
- **plugins:** `chart.candles` and `chart.line` have the display names Candles and Line, which
  their settings and chart-type commands show (#467)
