- **desktop:** `Host::reset_chart` removes a chart's settings layers, the own layers of its
  nodes and series, and the symbol and timeframe rules that apply to it, as one undo step that
  `undo_with_preferences` takes back together with the preferences file. `Host::chart_reset`
  previews the layers it removes and the other charts those rules reach (#617, ADR 0062).
