- **desktop:** `Windows::receive` takes a `before_edit` hook, which it runs once before the
  first linked symbol that changes a chart, so an app can call
  `PaletteLayer::before_outside_edit` and abandon an open Add preview first. Pass
  `&mut |_, _| {}` to run nothing (#670, ADR 0075).
