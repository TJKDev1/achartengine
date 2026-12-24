- **desktop:** `Host::switch_strategy_off`, `switch_strategy_on` and `strategy_is_on` switch the
  strategy that feeds a broker, so that the user can trade by hand alone, and
  `switch_all_strategies_off` switches off every one. A paper broker gets none of the orders that
  came while its strategy was off, also later. A live broker is disarmed. The host doesn't save the
  switch. An app that remembers which were off switches them off again after it opens a workspace,
  and before the first step. Any other strategy counts as never switched off then (#1018, ADR 0105).
- **host:** `NodeLink::strategy_switch`, `switch_strategy_off` and `switch_strategy_on` for a plugin
  that takes a strategy's orders on paper, and `HostServices::with_strategy_switch` for one that is
  built again (#1018, ADR 0105).
- **core:** `Graph::next_node_id`, the id that the next node added gets (#1018).
