- **desktop:** `Windows::walked` and `Windows::restore` take the `Host` in place of its graph, since
  they end what the user holds down in a panel that leaves its window. Pass `&host` for
  `host.graph()` (#1019).
