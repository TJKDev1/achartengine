- **trading:** `BacktestBroker` no longer shows what rounding leaves of a position, such as 5e-17
  after buying 0.1 and 0.2 and selling 0.3. It holds nothing then, so closing the position says so
  and sends no order. `exit_cases` has a case for it (#1141, ADR 0105).
