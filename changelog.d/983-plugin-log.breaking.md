- **host:** `LogLine` has the new fields `author`, `written_at` and `trial` (#983).
- **host:** `PluginError` has the new variant `OutOfMemory`. A plugin that was refused memory
  used to end in `Abi` if its `alloc` returned 0, and in `Trap` if it trapped (#983).
