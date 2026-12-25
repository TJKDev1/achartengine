- **trading:** a backtest can end differently when an entry that rested fills after a later one: a
  sale of a part now cuts the stop of the entry that filled last, and no longer that of the entry
  ordered last. It can also differ when a stop gets its target later and is then cancelled, since
  the target is then only as old as the row that made it. ADR 0105 has the rule, and says whose turn
  it is within a bar. `exit_cases` has cases for both (#1167, #1168).
