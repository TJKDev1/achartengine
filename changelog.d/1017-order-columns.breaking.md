- **trading:** `BacktestBroker` has a third input for orders placed by hand, and two more outputs after
  its fills and positions: the fills of those orders, and the open orders. A node outside a graph
  has to be given all three inputs. Both orders inputs are optional, so the broker runs without a
  strategy. An optional input has to name its key, so the orders' key column has to be called `time`
  now, as it is in `orders_schema` (#1017, ADR 0105).
- **trading:** `orders_schema` has four more columns: `closes`, `replaces`, `stop_loss` and
  `take_profit`. An output that declares it has to have them. A broker doesn't ask for them, so a
  strategy that declares the older columns still connects (#1017, ADR 0105).
