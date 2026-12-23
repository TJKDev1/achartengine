- **host:** a log line says whether the plugin or the host wrote it (`LogLine::author`) and when
  (`LogLine::written_at`, from `Logs::set_clock`). `Logs::plugin_lines` gives one plugin's newest
  lines, which no other plugin can push out, and `Logs::stopped` says when and why the host
  stopped a plugin: `StopReason::RanTooLong`, `OutOfMemory` or `Crashed` (#983, ADR 0014).
- **desktop:** the host stamps each log line with the wall clock's time, and `logs.read` of the
  developer channel gives each line's `author` and `written_at` (#983).
