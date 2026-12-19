- **host, desktop:** `PluginCatalog::refused_permissions` and
  `Host::catalog_refused_permissions` list the permissions whose absence made the host refuse a
  catalog's calls since the app's latest request, so the app can offer to review a plugin's grants
  only after such a refusal, and name the permission. A `Denied` the plugin answers on its own
  adds nothing to the list (#481, ADR 0067).
