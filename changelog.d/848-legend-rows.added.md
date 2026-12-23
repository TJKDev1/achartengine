- **chart, desktop:** a legend row can have a title: a line in the series' colour, a name and a muted
  detail before its values, such as `EMA 20 95,414.3` (#848). `SeriesInstances::set_legend_titles`
  takes a `LegendTitle` for each series. The desktop host titles the series that draw an indicator
  with the plugin's display name and the numbers among its primary inputs, and follows changed
  settings.
