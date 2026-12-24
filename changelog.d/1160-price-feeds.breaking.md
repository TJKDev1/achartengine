- **host:** `LogSource` has a field `feed`, the number of the price feed that wrote the line, and
  `StopSlot` a variant `Feed` for one that stopped. If you build a `LogSource`, set `feed: None`, and
  if you match on `StopSlot`, add an arm for `Feed`. Nothing starts a feed yet (#1160, ADR 0107).
