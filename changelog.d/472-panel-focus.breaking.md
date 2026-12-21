- **desktop:** Set `focus_next` and `focus_previous` in `ReservedChords` literals or use
  `..ReservedChords::default()`. Exhaustive matches on `ReservedAction` need `FocusNext` and
  `FocusPrevious`. The host handles both actions in the window (#472).
