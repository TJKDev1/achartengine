- **desktop:** `module_cache_key` gives an app the key that signs its compiled-module cache. It
  makes the key on first use and keeps it in the keychain on macOS, in a file only the user can
  read on Linux, and in a file as private as its folder on Windows. It never shows a dialog
  (#422, ADR 0071).
