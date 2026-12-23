- **sdk, desktop:** A source plugin can give the last price and the daily change of up to 500
  symbols at once, outside the graph. It provides `source.quotes` and passes `quotes` to
  `compute_plugin!`. An app sets the entries on show with `Host::set_quoted_entries`, reads them
  with `Host::quote` and `Host::quotes_status`, and draws again when `Host::take_quotes_changed`
  says so (#866, ADR 0102).
