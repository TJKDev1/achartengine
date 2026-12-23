- **desktop:** `module_cache_key` gives an app the key that signs its compiled-module cache. It
  makes the key on first use and keeps it in the keychain on macOS and in a private file on
  Windows and Linux, and it never shows a dialog (#422, ADR 0071).
