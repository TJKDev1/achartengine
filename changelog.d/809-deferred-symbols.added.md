- **desktop:** `Windows::receive_deferred` lets an app look up linked sources while crosshairs
  keep moving. Drop a `SymbolRequest` to cancel or call `Windows::accept_symbol` to apply the
  labels in the same undo step as the source edits (#809).
