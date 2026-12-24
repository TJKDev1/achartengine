- **desktop:** a chart that the shell hides no longer keeps the keyboard, so Delete doesn't remove a
  drawing that nobody sees. Keys and commands go to the chart shown alone, and stay with it when the
  layout comes back. `ChartWindow::focus` is `None` while a window shows no chart (#1119).
