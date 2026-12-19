- **plugins:** `achart-test-plugin-dock`, the minimal shell of T10 (DESIGN §10). It puts a
  toolbar above each window's chart layout and docks the watchlist on the right, behind a
  divider the user drags to resize the dock. The toolbar's button opens and closes the
  watchlist through the Open panel and Close panel calls, and the shell's `toggle-dock` command,
  bound to Primary+Shift+D, hides the dock and shows it again. The dock's width and whether it
  shows are saved as the shell's state in `workspace.json` (#21, ADR 0064).
