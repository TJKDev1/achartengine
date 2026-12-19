- **abi:** the shell's View names the time zone and gives each chart's readout as its value,
  change, change in percent and direction in place of one string. A shell built before this
  change no longer decodes View and must rebuild (#686, #687, ADR 0064).
- **chart:** `ChartView::readout` returns an `achart_view::Readout` in place of a `String`
  (#687).
