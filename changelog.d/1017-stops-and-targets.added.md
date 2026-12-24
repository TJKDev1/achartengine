- **trading:** `BacktestBroker` gives what an order opens its stop and its target, from the order's
  `stop_loss` and `take_profit`. The two share what they close, so one ends once the other has sold
  it. They act from the bar after the fill, and the stop fills if a bar reaches both. They are in
  the open orders with the time of their order, and can be moved or cancelled as any order (#1017,
  ADR 0105).
