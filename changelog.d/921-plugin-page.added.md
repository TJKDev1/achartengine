- **desktop:** a click on a plugin's name in the plugin manager opens a page with its version, its
  permissions, its log, why it stopped, and what it says about itself, marked as its own words. The
  arrow in the header, Escape and the left arrow key go back to the list. An app gives the page its
  log with `PluginManager::read_log`, and opens a page with `PluginManager::show_plugin` (#921, ADR
  0059).
- **desktop:** the plugin manager's list tags a plugin that the host stopped and says why (#921).
- **desktop:** a server's name that is too long for a line breaks before a dot in the permission
  prompt, so that no line reads as another server (#921).
- **host:** `Logs::numbered_plugin_lines` gives a plugin's lines with their numbers, and
  `Logs::newest_plugin_line` the number of the newest, which tells a reader whether there are new
  ones (#921).
