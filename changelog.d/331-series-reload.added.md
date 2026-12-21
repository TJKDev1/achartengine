- **Chart, desktop:** Reload a standalone series plugin at a higher settings version without
  restarting. The host uses `achart_chart::PreparedSeries::bind` to check replacements before
  committing settings and layers outside undo history, then calls `PreparedSeries::install`.
  A failed replacement leaves the old module and series running. Newer saved settings stay
  intact and bind at the next frame. The host reports lost settings and discarded history
  (#331, ADR 0062, ADR 0074).
