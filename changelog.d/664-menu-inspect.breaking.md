- **draw:** exhaustive matches on `NamedKey` must handle `ContextMenu`. The host sends Menu
  to ABI 11 panels and shells as `Key::Other` and omits Menu shortcuts from shell command lists.
  Older ABI 11 hosts reject plugin commands sections that suggest Menu shortcuts (#664).
