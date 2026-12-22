- **view, chart, workspace:** `AxisMargins` keeps a y-axis to part of its pane (#838). `YAxis::margins`
  sets the shares of the pane's height to leave free at the top and the bottom, both 0 by default, so
  `top: 0.8` puts volume at the foot of the price's pane. Series, labels and the values under the
  pointer follow the margins, and `workspace.json` saves them. `YAxis::pixels` gives the pixels an
  axis covers, given its pane's.
