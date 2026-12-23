- **core:** closing a chart no longer removes a source or an indicator that another chart still draws.
  It passes to that chart (#958).
- **desktop:** opening an entry on a chart gives that chart a source of its own if a chart that isn't
  linked to it still draws the old one. The other chart keeps its symbol and its prices (#958).
