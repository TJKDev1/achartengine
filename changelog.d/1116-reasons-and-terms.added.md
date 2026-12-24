- **trading:** a broker's fills say why an order was refused, cut down or ended, in the new column
  `reason`. The words are constants in `achart_trading::reason`. The fills also have the size the
  order `asked` for, its `limit`, its `stop`, whether it only `closes` and the time of the order it
  came with (`of`), and columns for the `fee` and the exchange's own `message` (#1116, ADR 0105).
- **trading:** `positions_schema` has four more columns: `average`, the average cost of what is
  held, `free`, the part of the position that no open order is there to close, `cash` and
  `free_cash`. `open_orders_schema` has what has `filled` of each order. `terms_schema` describes a
  new output for a market's fees, slippage, smallest order and steps, which `BacktestBroker` doesn't
  have (#1116, ADR 0105).
