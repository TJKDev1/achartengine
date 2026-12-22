- **series, web:** `Bound::main_value` gives the one legend value to show for a series: the `close`
  if its legend has one, or else the first (#831, ADR 0065). The web build's crosshair event reads
  it, where it took the legend's last value.
