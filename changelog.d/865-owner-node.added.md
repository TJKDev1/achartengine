- **core:** A node can own nodes with `Owner::Node`, as a panel owns its sources. Removing the owner
  removes them in the same undo step, except one that something else still reads.
  `Graph::reopen_step` lets a host add edits to the step that opened or closed a panel (#865,
  ADR 0098).
- **desktop:** `ShellEffect::PanelOpened` and `PanelClosed` tell the app when the shell or the user
  opens or closes a panel (#865).
