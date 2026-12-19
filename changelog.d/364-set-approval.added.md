- **desktop:** `Host::set_approval` applies a review of a loaded plugin's permissions at once.
  If its grants change, the host builds the plugin's nodes again in one undo step, removing any
  that don't start, and restarts its open catalog, so a revoked permission is refused from the
  next host call and a response to a call the old instances sent reaches no plugin.
  `Host::restart_catalog` restarts an open catalog with the settings it opened with; the app
  then asks it for the query's first page again (ADR 0079, #364)
