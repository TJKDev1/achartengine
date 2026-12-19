- **host:** `Bus::invoke`, `Bus::invoke_node` and `PluginShell::command` take an `InvokedBy`
  (`User`, `App` or `DeveloperTool`); pass `InvokedBy::User` to keep today's behaviour.
  `Unreached` gains a `by` field. While the shell runs a command a developer tool started, the
  host denies the shell's calls (#520, ADR 0074).
