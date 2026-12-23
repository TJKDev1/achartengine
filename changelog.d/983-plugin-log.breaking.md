- **host:** `LogLine` has the new fields `author` and `written_at`, and `PluginError` the new
  variant `OutOfMemory`, for a plugin whose `alloc` has no room or that traps because it was
  refused more memory. Both were `Abi` or `Trap` before (#983).
