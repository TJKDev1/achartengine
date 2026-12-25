- **core:** `Edge` has the variant `View`, `HostEdit` has `ConnectView` and `DisconnectView`, and
  `ConnectError` has `NotForViews` and `ViewIntoRequired`. A `match` on one of them needs arms for
  them (#1147, ADR 0108).
- **desktop:** a panel's connection for orders also ends when other wires feed the panel than before.
  Call `Host::connect_panel_to_broker` after the wires are made, before each step (#1147, ADR 0105).
