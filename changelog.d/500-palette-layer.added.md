- **desktop:** `PaletteLayer` runs the command palette over a window's shell and panels and
  takes the window's input while open. `PALETTE_COMMANDS` are the app's commands that open it,
  `PaletteSources` builds command rows, with each toggle's state, and setting rows from the
  host and settings forms, and `run_palette_command` runs a picked command row (#500,
  ADR 0075).
