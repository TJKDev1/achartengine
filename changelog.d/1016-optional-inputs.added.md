- **core, abi, sdk, host:** a node can declare an input optional with `Node::input_is_optional`,
  and `Recompute` has the same method. The node runs while the input is unconnected or its source
  has no dataset, and reads an empty dataset there. A plugin declares it over the ABI in its Ports
  response. An older plugin's response stays valid, with every input required. `Dataset::empty` is
  public (#1016, ADR 0105).
