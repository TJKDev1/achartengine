- **desktop:** `PaletteLayer::apply_plan` runs an Ask plan as one undo group, after checking the
  steps again against the host. If a step fails, the group is abandoned with its app edits and
  the windows' layout, and the error names the failed step. `PlanSources` gathers the app's
  commands, the loaded compute plugins and the chart's nodes for the palette's plan checks.
  (#502)
