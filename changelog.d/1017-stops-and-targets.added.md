- **trading:** `BacktestBroker` makes a stop and a target for an order with a `stop_loss` or a
  `take_profit`. The two share what they close, so one ends once the other has sold it. They act
  from the bar after the fill, and the stop fills if a bar reaches both. They are in the open orders
  with the time of their order, and can be moved or cancelled as any order. A stop for one
  bar can be moved on that bar's close (#1017, ADR 0105).
