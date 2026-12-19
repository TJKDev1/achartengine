- **abi:** a plugin's `achart.commands` section may carry flags `11` (undoable, plannable and
  toggle, `CommandFlags::PLANNABLE_TOGGLE`); undoable or plannable in any other combination is
  still refused. `PlanStep` has a `PluginCommand` variant, `[3, plugin, command, arguments]`, so
  `palette.ask` is at `0.2.0` and a provider built for `0.1` is refused. (#512)
- **palette:** `PlanPlugin` has a `commands` field, `CheckedStep` has `needs`, the Add a plugin
  command step switches with, and `StepRejection` has `PluginNotOnChart`. (#512)
