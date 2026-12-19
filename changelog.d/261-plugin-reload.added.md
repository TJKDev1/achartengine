- **desktop:** `Host::begin_reload` reloads a loaded plugin from a new build of its module.
  The old module runs while the new one compiles on a worker thread; then the plugin's nodes
  start again on it in one undo step labelled `Reload`, and so do its open catalog and the
  app's shell if it is the plugin. A module that can't replace the old one, such as one that
  asks for more than the user's `Approval` covers, is refused (`ReloadRefused`) (#261).
- **desktop:** `Host::watch_plugin_file` reloads a plugin each time a build writes its
  `.wasm` file, once the file has held still for `WATCH_INTERVAL` (200 ms) (#261).
