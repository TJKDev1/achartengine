- **desktop:** a panel can order at a broker on paper. When the user picks one, the app calls
  `Host::choose_broker`, and connects the panel with `Host::connect_panel_to_broker` before each
  step. After each input `Host::carry_out_panel_orders` carries out what the panels requested, and
  its docs show a whole app. For a request that would take a stop away the app asks the user, and
  answers with `Host::remove_asked_stop` or `Host::keep_asked_stop`. `Windows::panel_anchor` says
  where to draw that question. `Host::disconnect_panel` ends a connection, and
  `Host::take_refused_panel_orders` counts what the host refused (#1019, ADR 0105).
- **host:** `OrderRefusal::TooManyWaiting` says that too many requests wait for the app (#1019).
- **abi, sdk:** a panel hears the word `withdrawn` of an order that was taken back while it waited
  (#1019).
