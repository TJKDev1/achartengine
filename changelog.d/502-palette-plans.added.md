- **desktop:** `PaletteLayer::apply_plan` runs an Ask plan's steps as one undo group labelled
  from their titles, after checking them again against the host, and abandons the group with
  its app edits and the windows' layout if a step fails, saying which step failed.
  `PlanSources` gathers the app's commands, the loaded compute plugins and the chart's nodes for
  the palette's plan checks. (#502)
