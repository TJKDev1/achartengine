- **desktop:** `Host::catalog_refused` and `PluginCatalog::refused` list the permissions the host
  refused a catalog's calls for since its latest request, so the app offers to review grants only
  after a real refusal and can name it; a catalog's own `Denied` adds none (#481, ADR 0067).
