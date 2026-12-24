- **trading:** a broker's fills say why an order was refused, cut down or ended, in the new column
  `reason`. The words are constants in `achart_trading::reason`. The fills also have the size the
  order asked for, its limit, its stop and whether it only closes, and columns for the fee and the
  exchange's own message (#1116, ADR 0105).
- **trading:** `positions_schema` has four more columns: the average price paid, the part of the
  position that no resting order claims, the cash and the free part of it. `open_orders_schema` has
  what has filled of each order. `terms_schema` describes a new output for a market's fees, smallest
  order and steps, which `BacktestBroker` doesn't have (#1116, ADR 0105).
