- **desktop:** `BundledRow` has two new fields the app sets: `icon`, and `summary`, a short line
  under the plugin's name. `RowState::Ready` has the plugin's display `name`, which the plugin
  manager shows first, with its id under it (#891).
- **desktop:** `PluginManager::input` takes the time, `now`, after the input. After a press that
  did something the manager ignores quick presses in the same place, which could remove another
  plugin or answer a question unread. Keep the manager open after a request and refresh its rows,
  because a new one doesn't know of the press (#891).
