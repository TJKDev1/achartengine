- **ui:** With the `decorations` feature, `Ui::set_compact` draws lower buttons with small
  labels, `Ui::set_hover` draws a button hovered, `TextStyle` has `Small`, `SmallStrong` and
  `StrongTag`, and `ButtonKind` has `Name` and `DimName` (#891).
- **desktop:** An app that gives the plugin manager the time, with `PluginManager::set_now`, gets a
  manager that ignores the second click of a double click, which could remove another plugin
  or answer a question unread (#891).
