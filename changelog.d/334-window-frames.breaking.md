- **workspace, desktop:** save each window's size, position, and maximized and full-screen
  state in `workspace.json` version 7, and open it there again (#334, ADR 0066). The size is in
  logical pixels and the position in physical pixels of the virtual screen; a position on no
  attached monitor opens centred on the primary one, a size larger than the monitor shrinks to
  fit, and Wayland keeps no position. `SavedWindow` gains `frame: WindowFrame`, so a struct
  literal of it needs the field (or `SavedWindow::new`), and `ReadWarning` gains `Frame` for a
  member that doesn't fit, so exhaustive matches need the arm. `MultiWindowApp` gains `frame`
  and `frame_changed`, with defaults, and `Windows` gains `frame` and `set_frame`, which `saved`
  and `restore` carry.
