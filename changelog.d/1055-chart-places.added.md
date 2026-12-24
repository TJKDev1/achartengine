- **abi, desktop:** a shell's View gives each chart's part of the window's layout as `LayoutPart`,
  and names the active chart in `WindowView::active`, also while a panel or the shell has the
  keyboard. `LayoutPart::area_in` gives the pixels, so a shell can write a name over each chart of
  a split (#1055, ADR 0064).
