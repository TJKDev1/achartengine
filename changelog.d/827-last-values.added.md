- **chart:** charts mark their series' last values (#827). A dotted line crosses the pane at the main
  series' value, and each series has a tag on the value axis. The main series' line and tag are in
  `color.last-price-up` or `color.last-price-down` by the last bar's direction, or in
  `color.last-price` if the value isn't a close or its rows have no open. Other tags have their
  series' legend colour. Tags that would overlap move apart, and an axis label under a tag is left
  out. `ChartView::set_last_values` takes a `LastValues` that turns off the line or the tags; both
  are on by default. `ChartView::set_bar_time_left` writes the time left in the forming bar under
  the main series' value.
- **draw:** `Theme::ink_on` gives the paint for text on any fill, at least 4.5:1 against it, and
  `Color::contrast` gives WCAG 2's contrast ratio of two colours (#827).
