- **desktop:** `Host::save_workspace` asks the running shell for Save before it writes, and keeps
  the previous state if Save fails. `Host::open_workspace` starts an active shell again with its
  state from the opened workspace, or none. (#309)
