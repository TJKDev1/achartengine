- **desktop:** an app connects a panel to a broker on paper with `Host::connect_panel_to_broker`,
  carries out what its panels request with `Host::take_panel_orders`, and shows each `PanelOrder`.
  For a request that would take a stop away it asks the user, and answers with `Host::settle_stop`.
  `Windows::panel_anchor` says where to draw that question, and `Host::take_refused_panel_orders`
  counts what the host refused (#1019, ADR 0105).
- **abi, sdk:** a panel hears the word `withdrawn` of an order that was taken back while it waited
  (#1019).
