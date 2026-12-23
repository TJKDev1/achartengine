- **view, chart:** a chart can follow its newest rows at a fixed bar width, with room to the right
  of the newest one: `ChartRange::Latest`. New bars, older history and a resize leave it as it is,
  so they cause no autosave (#851, ADR 0066)
- **chart:** `ChartView::viewport` gives the range of times a chart shows (#851)
