- **sdk, desktop:** An app hands a panel what it shows, such as a watchlist's rows, with
  `Host::set_panel_data`, without a node or an edit of the graph. The panel gets it in
  `Panel::app_data`, and the data's licence limits what the panel may send or copy (#866,
  ADR 0102).
