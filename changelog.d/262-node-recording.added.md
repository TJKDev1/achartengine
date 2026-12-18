- **host:** `NodeLink::start_recording`, `stop_recording` and `is_recording` (with
  `PluginNode::link`) capture one node's setup, generator state, host calls, inputs and DESIGN §7
  output hashes into a versioned `Recording` (`ACHREC\0\0` v1), redacting `storage.get` answers
  into `StoreReadMarker`s and refusing rows whose licence forbids `export` while still allowing
  `redistribute: Forbidden` (#262, ADR 0016, ADR 0074).
- **host, host-wasmtime:** `replay_node` and `achart-host-wasmtime::testing`'s `replay`,
  `replay_with`, `replay_bytes` and `replay_file` replay a saved `Recording` against a compiled
  WASM module under fuel alone, stopping at redacted store reads unless store contents are supplied
  and reporting either the final output hash or the exact step and port that diverged (#262,
  ADR 0074).
