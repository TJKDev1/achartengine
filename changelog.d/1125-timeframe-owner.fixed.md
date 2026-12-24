- **desktop:** setting a chart's timeframe no longer makes the chart own a source that nothing
  owned. A source that another chart draws too still gives a copy, which the chart owns (#1125).
- **desktop:** the undo step of a changed timeframe has the label "Timeframe changed", and that of
  a changed symbol "Symbol changed" (#1112).
