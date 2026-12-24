- **trading:** `BacktestBroker` no longer shows what rounding leaves of a position, such as 5e-17
  after buying 0.1 and 0.2 and selling 0.3. `position` and `free` are 0 then, so the host's Close
  says that nothing is held and sends no order. `exit_cases` has a case for it (#1141, ADR 0105).
