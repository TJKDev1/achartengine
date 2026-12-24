- **trading:** an order can close a position without opening another, and can take the place of a
  resting one in one row. `hand_orders_schema`, `open_orders_schema` and `HAND_ORDERS_TAG` describe
  the ports for orders placed by hand and for the list of what rests. `BacktestBroker` refuses an
  order with a `stop_loss` or a `take_profit` for now (#1017, ADR 0105).
