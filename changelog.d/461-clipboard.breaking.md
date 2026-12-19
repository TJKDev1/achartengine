- **desktop:** `Routed::paste` and `Windows::paste` are gone: the host now reads the clipboard
  itself on the paste chord, for the shell's text field as for a panel's (#461, ADR 0064).
- **host:** `HostCallKind` gains `WriteClipboard`, recorded as kind `19`.
