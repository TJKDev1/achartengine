- **desktop:** `Host::import_share` and `Host::import_setup` take the preview lines the user keeps
  (`Keep`, `SetupKeep`) and apply only those, in the same single undo group; `Keep::All` imports
  the whole file. `ImportPreview` lists its `lines` (`ImportLine`: a plugin's values on one
  layer, a theme token, a study node or a layout chart) and the `needs` between them, and an
  import that keeps a study node without the node it reads fails with
  `ShareImportError::NeedsLine` before any change. (#600)
