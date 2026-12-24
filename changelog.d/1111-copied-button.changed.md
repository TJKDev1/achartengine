- **desktop:** the Copy button of a plugin's page says "Copied" only once the app has called
  `PluginManager::log_copied`, which it does after a copy that worked. An app that doesn't call it
  keeps seeing "Copy" (#1111).
