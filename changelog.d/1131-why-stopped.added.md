- **desktop:** The notice of a failed panel and the plain window's bar say why the plugin stopped, such
  as "shell.default ran too long". `Host::take_stops_changed` says when an app should draw again what
  it shows of stopped plugins (#1131, ADR 0014).
- **host:** `Logs::stops` lists every plugin instance that is stopped now, with its plugin, its place,
  the reason and the time (#1131, ADR 0014).
