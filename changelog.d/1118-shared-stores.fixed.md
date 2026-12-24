- **desktop:** a plugin's `storage::set` or `delete` no longer overwrites what another process with
  the workspace open wrote to the same store. A write reads the store's file again first, and fails
  if other processes write there for more than 50 ms (#1118, ADR 0021).
