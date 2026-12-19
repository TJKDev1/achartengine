- **abi, sdk, host, desktop:** copy and paste in a panel's text fields reach the system clipboard
  (#461, ADR 0009). A panel writes the text a copy or a cut took with the new host call
  `[35, text: str]` (`HostRequest::WriteClipboard`, `achart_sdk::host::write_clipboard`), which
  the host takes only during an Input, with the `clipboard` permission and while what the node
  read allows export. On the paste chord, while the panel's or the shell's last View reported a
  text area, the desktop host reads the clipboard and sends up to 64 KiB of its text as
  `TextEvent::Commit`; a paste needs no permission. The clipboard sits behind `achart_host::Clipboard`, with
  `MemoryClipboard` for tests, `HostServices::with_clipboard`, `Host::set_clipboard` and
  `TestHost::clipboard`. The desktop host uses `arboard` for the system clipboard.
