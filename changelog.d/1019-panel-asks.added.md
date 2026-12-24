- **abi, host, sdk:** a panel can request an order in the user's name with
  `achart_sdk::host::order::request_order`: a new one, a change, a cancel or a close. The host takes
  one for each press or key, with the `orders` permission, and only for the broker the user
  connected the panel to, which the call can't name. `can_order` says whether a request can reach
  one (#1019, ADR 0105).
- **host:** an app takes orders from panels with `HostServices::with_orders_from_panels`, connects a
  panel with `PluginPanel::connect_orders` and takes its requests with `PluginPanel::take_orders`
  after each Input (#1019).
