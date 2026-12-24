- **sdk, abi, host, desktop:** a node can claim a name in its plugin's store with
  `storage::claim`, and learns whether it holds it. A paper broker claims its account, so two
  nodes, or two processes with one workspace open, never write the same one. The nodes of one plugin
  hold at most 16 names, and those of all plugins 64 (#1118, ADR 0021).
