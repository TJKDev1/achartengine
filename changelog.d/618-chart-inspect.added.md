- **chart:** `ChartView::inspect` names the part of a chart that drew a point (a series' list or
  legend line, the background, labels or pane dividers) with the command and its tokens, from a
  second draw that records parts and leaves out the crosshair; a normal draw records nothing.
  `naming_settings` finds the settings whose value reads as a command's colour or dashes (#618,
  ADR 0093).
