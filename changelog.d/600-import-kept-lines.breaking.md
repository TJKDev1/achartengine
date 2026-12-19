- **desktop:** `Host::import_share` and `Host::import_setup` take the preview lines the user keeps
  and apply only those, in the same single undo group. Pass `&Keep::All` or `&SetupKeep::All` as
  the new `keep` argument, before `target`, to import the whole file as before. Each
  `ImportLine` is a plugin's values on one layer, a theme token, a study node or a layout chart;
  `ImportPreview` lists its `lines` and the `line_needs` between them. An import that keeps a
  study node without the node it reads fails with `ShareImportError::MissingLine` before any
  change. (#600)
