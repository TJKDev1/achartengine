- **desktop:** `Windows::set_panes` replaces the panes of an open chart in one undo step. Inside a
  group the app opens (`Graph::begin_group`), the step also holds the series it adds to them.
  Removing a pane also removes its drawings and takes it out of its series' placements (#839).
- **desktop:** `Windows::set_new_chart_panes` sets the panes that charts made by the shell start with
  (#839).
