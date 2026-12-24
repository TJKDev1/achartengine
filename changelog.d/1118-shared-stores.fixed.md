- **desktop:** a plugin's `storage::set` or `delete` no longer overwrites what another process wrote
  to the same store. It locks the store and reads its file again first. It fails if other processes
  keep the store locked for longer than the writes of one step may wait, 50 ms together, and the
  plugin has to write again (#1118, ADR 0021).
