- **desktop:** `Windows::add_to_chart` adds a compute plugin's node to a chart with input values,
  wires its inputs to the chart's series, and shows its columns in the price pane or a new pane,
  as one labelled undo group, taking the workspace's copy of your defaults for the plugin's first
  node (#504, ADR 0075).
- **host:** `check_input_values` checks a node's input values against its plugin's settings
  schema (#504).
