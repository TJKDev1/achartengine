- **desktop:** `Host::load_tool_plugin` loads a tool plugin for the shell's rail to list, and
  `Host::set_active_tool` makes one active, which sends the shell Installed again (#689).
- **sdk:** `InstalledCommand::shortcut` gives a command's first chord label and
  `Installed::is_active_tool` says whether a tool is the active one (#684, #689).
