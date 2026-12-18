- **abi, sdk, host, desktop:** add the shell's Open palette host call on tag `33` (`[33, window,
  scope: uint or nil, anchor or nil]`, carrying no text) (#507, ADR 0064, ADR 0075).
  `achart_abi::shell::ShellCall` gains `OpenPalette { window, scope, anchor }` and drops `Eq`
  (keeping `PartialEq` because `anchor` holds `f32` coordinates), and `achart_desktop::ShellEffect`
  gains `OpenPalette { window, scope, anchor }`; exhaustive matches on `ShellCall` or `ShellEffect`
  need the new arm. `achart_sdk::host::shell::open_palette` calls tag `33`; `achart-host` allows it
  only during an acting shell `Input` or `Command` and denies it during hover, `View` or from
  non-shell plugins; `achart-desktop` validates the window and anchor, emits
  `ShellEffect::OpenPalette`, and exports `place_palette` and `Scope` so palette boxes open below
  an anchor or at the top centre of the window, clamped whole inside it.
