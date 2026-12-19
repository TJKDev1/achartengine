- **desktop:** `Host::reset_chart` removes every settings value that applies to one chart, its
  own layers, its nodes' and series' own layers and the rules for its symbol and timeframe, as
  one undo step that `undo_with_preferences` takes back with the preferences file, and
  `Host::chart_reset` previews the layers it removes and the other charts those rules reach
  (#617, ADR 0062).
