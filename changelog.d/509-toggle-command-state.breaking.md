- **abi, sdk, host, desktop, palette:** a command can be a toggle, and the app's menus, toolbar
  rail and command palette show whether it is on (#509, ADR 0078). A command's flags gain `8`
  toggle (`CommandFlags::toggle`, `CommandFlags::TOGGLE`), which a plugin's section may carry.
  A plugin reports a toggle's state with the new host call `[34, command, on: bool]`
  (`HostRequest::CommandState`, `achart_sdk::host::command::set_state`); `Bus::command_state`
  reads the latest report while the node or shell that made it runs.
  `Host::set_app_command_state` sets the app's toggles, and `Host::command_state` reads any
  command's state. Installed's command gains a sixth field, `on: bool or nil` (`InstalledCommand::on`), sent again when a
  state changes, so a shell built before it must be rebuilt. `achart_palette::PluginCommand`
  gains `toggled_on`, which its row carries as an app command's does.
