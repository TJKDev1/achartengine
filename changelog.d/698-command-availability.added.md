- **abi:** a plugin says whether one of its commands is enabled, disabled or hidden with the
  Command availability host call (37), `host::command::set_availability` in the SDK, and
  Installed carries it for the shell's menus and rail (#698)
- **desktop:** the command palette leaves out a command its plugin reported disabled or hidden,
  and the host refuses to run one for the user (#698)
