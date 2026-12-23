- **desktop:** `Host::set_app_state`, `app_state` and `remove_app_state` keep state of the app's own
  in the workspace, such as a watchlist's symbols. It is saved, undone and versioned, and an older
  app can't set or remove a newer one's (#867, ADR 0097).
