- **desktop:** `Host::begin_load` loads a plugin with its module compiled on a worker thread, so
  the windows keep drawing. The event loop finishes the load when the module is ready and passes
  it to the new `App::plugin_loaded` and `MultiWindowApp::plugin_loaded`; `Host::finish_loads`,
  `Host::is_compiling` and `Host::cancel_load` drive it without the loop, and
  `Host::unload_plugin` cancels a load that is compiling. `ModuleCompiler::load` is public. (#519)
