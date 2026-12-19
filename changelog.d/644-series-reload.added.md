- **desktop:** `Host::begin_reload` and `Host::watch_plugin_file` reload a series plugin too.
  The series kind takes the new module and its settings schema, and each series of the kind
  starts again on it at the next frame with its settings. A build without the series role or
  with another settings version is refused as for nodes (#644).
