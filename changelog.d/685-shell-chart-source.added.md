- **sdk:** `host::source::set_connection_state` tells the host whether a source is connected,
  connecting, reconnecting, offline or in error, with the new Connection state host call (tag
  38), and `NodeLink::connection` reads the latest report (#685, ADR 0064).
