- **palette:** `Workspace::charts` is `Option<usize>`, and a row that isn't current, with
  `None` charts, shows no chart count, so the app can list a workspace whose summary failed or
  hasn't loaded (#734).
