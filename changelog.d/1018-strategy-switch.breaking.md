- **host:** Every plugin with an input for a strategy's orders on paper (the tag `orders`) now has a
  gate there, which the user can switch off. So that input needs a time key, or the plugin doesn't
  start. The plugin is journaled, so a replay takes its recorded outputs and doesn't run it, and a
  recording of it has only the orders that reached it (#1018, ADR 0105).
- **host:** If the `orders` input of a paper broker gets a reset while the broker isn't starting over
  itself (`Context::starting_over`), the broker ends the strategy's opening orders with the reason
  `reset` and keeps the closing ones. The reset is empty if the strategy is off or was (#1018,
  ADR 0105).
