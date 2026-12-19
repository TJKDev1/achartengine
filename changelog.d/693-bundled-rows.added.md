- **desktop:** The plugin manager removes and restores bundled plugins. `BundledRow` gains a
  name, kind, state, usage line, effect lines and a `ConfirmLevel` (`None` with an Undo toast,
  `Ask` inline, or `TypeName`, where the user types the plugin's name); the manager asks with
  `ManagerRequest::RemoveBundled`, `RestoreBundled`, `RestoreDefaults` and `Install`, and
  `PluginManager::set_bundled`, `set_installed` and `text` refresh it and feed the field. Rows
  tag required and networked plugins, and a click on a name lists its grants (#693)
