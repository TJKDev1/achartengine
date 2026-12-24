- **desktop:** a shell's `SetTimeframe` loads the chart's source in the timeframe, instead of only
  naming the chart by it, and refuses one the source doesn't come in. The source marks the setting
  that picks it with the alias `timeframe`. For a chart with no such source the app gets
  `ShellEffect::SetTimeframe` and nothing changes. `ShellEffect::TimeframeChanged` has `opened`,
  `Windows::set_timeframe` returns a `TimeframeSet`, and `WindowError` has `Source`. An app that
  loaded the source itself on `TimeframeChanged` must stop (#1050, ADR 0064).
- **abi:** `ChartSource` has `timeframes`, the ones the chart's source comes in, and its encoding
  has a third value, so a shell plugin has to be built again (#1050).
