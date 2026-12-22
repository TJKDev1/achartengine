- **chart, desktop:** charts draw a grid behind their series, a line at each axis tick,
  `width.thin` wide in `color.grid` with `dash.grid` (#826). `ChartView::set_grid_lines` takes a
  `GridLines` that turns each direction off; both are on by default. A pane with several labelled
  axes draws lines only for the first. `Windows::view_mut` gives a desktop app a chart's view to
  change it.
