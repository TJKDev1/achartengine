- **core:** `Graph::migrate_nodes` replaces and activates nodes with their settings layers and
  wiring in one edit outside undo history. A failed build or connection leaves the original
  nodes running (#331).
