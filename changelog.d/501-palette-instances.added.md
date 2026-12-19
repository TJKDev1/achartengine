- **desktop:** `Host` runs the palette's providers outside the graph (ADR 0075):
  `palette_providers` lists the plugins that serve `palette.search` at `^0.1` or `palette.ask`
  at `^0.2`,
  `open_palette_provider`, `close_palette_providers` and `step_palette_providers` start, stop
  and run their instances, each with a store of its own in memory that is cleared when the
  plugin's module changes, and `palette_refused_permissions` says what the host refused one.
  `set_approval` starts a running instance again with the new grants, and `unload_plugin`
  stops it. (#501)
- **host:** `PluginPalette::refused_permissions` lists what the host refused a palette
  instance since the app's latest request, leaving out what no grant lets a palette instance
  use. (#501)
- **palette:** a provider's `Denied` answer offers the host's review only when
  `SearchProvider::refused` says the host refused a call; otherwise its trust row says "Not
  allowed" with the plugin's message. (#501)
