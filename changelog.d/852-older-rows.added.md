- **desktop:** a chart that shows times before its first bar asks its sources for older rows.
  `Windows::receive` does this. An app that calls `receive_deferred` must also call
  `Windows::load_older_rows` on each delivery. A source holds about `MAX_LOADED_ROWS` rows,
  20,000, at most (#852, ADR 0100).
- **host:** `NodeLink::awaits_results` says whether a node still has a host call's result to come
  (#852).
- **chart:** `ChartView::last_area` says where the chart was last drawn (#852).
