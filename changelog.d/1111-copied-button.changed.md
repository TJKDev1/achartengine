- **desktop:** the Copy button of a plugin's page says "Copied" only after the app calls
  `PluginManager::log_copied`, so a failed copy no longer looks like one that worked. Call it when
  the copy for `ManagerRequest::Copy` succeeds; until then the button says "Copy" (#1111).
