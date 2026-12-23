- **host:** a log line says whether the plugin or the host wrote it (`LogLine::author`) and when
  (`LogLine::written_at`, from `Logs::set_clock`). `Logs::plugin_lines` gives one plugin's newest
  lines, which no other plugin can push out. `Logs::stopped` says when and why the host stopped a
  plugin: `StopReason::RanTooLong`, `OutOfMemory` or `Crashed`. `LogLine::trial` marks the lines
  of an instance that isn't in use, such as a new build before it takes over (#983, ADR 0014).
- **desktop:** the host stamps each log line with the wall clock's time, and `logs.read` of the
  developer channel gives each line's `author`, `written_at` and `trial` (#983).
