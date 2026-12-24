- **desktop:** a chart that the shell hides no longer keeps the keyboard, so Delete doesn't remove a
  drawing that nobody sees. Keys and commands go to the chart shown alone, and stay with it when the
  layout comes back. `ChartWindow::focus` is `None` while a window shows no chart (#1119).
- **desktop:** a shell whose items show no chart now gets the window's keyboard, with a FocusGained,
  unless a panel has it. It loses it once a chart shows again, unless it has asked for it with its
  Keyboard target call meanwhile (#1119).
- **desktop:** a window without the system's keyboard tells neither the shell nor a panel that it got
  or lost the window's. The one that has it gets one FocusGained when the window gets the system's
  (#1119).
