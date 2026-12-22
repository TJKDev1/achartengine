- **workspace:** `workspace.json` is at format version 9, which names the folder of the plugins'
  stores, `plugins` or `stores-<number>`. `Workspace` gains `stores`, a `StoresFolder`, and
  `Opened` gains `missing_stores`. Older versions still open, and older engines refuse the new
  one (#246, ADR 0096).
