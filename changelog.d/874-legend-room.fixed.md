- **chart:** bars no longer run through the legend (#874). An axis that fits its series now
  keeps the bars under the legend below its last row, at every zoom, and bars beside the legend still
  use the whole height. Where an axis has a fixed range, or the legend covers more than half of it,
  the legend's rows have a see-through backing in `color.background`.
- **chart, draw:** the line between two panes is in `color.divider` and runs on beside the plot, past
  the value labels, and the base theme's `color.grid` is fainter, so the line no longer looks like a
  grid line (#875). A label the line would strike through is left out.
