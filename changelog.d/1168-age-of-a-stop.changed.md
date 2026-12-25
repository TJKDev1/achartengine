- **trading:** when a sale leaves less than the closing orders claim, `BacktestBroker` cuts the stop
  or target that was made last. One that came with an order is as old as the fill that made it, and
  no longer as that order. So a backtest can end differently if an entry that rested filled after
  another one. `exit_cases` has cases for it and for whose turn it is within a bar, and ADR 0105 says
  both (#1167, #1168).
