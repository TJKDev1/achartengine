- **trading:** `fills_schema`, `positions_schema` and `open_orders_schema` have more columns. An
  output that declares one of them has to have all of its columns, with missing values where it
  doesn't know them. Readers of the older columns connect as before (#1116, ADR 0105).
