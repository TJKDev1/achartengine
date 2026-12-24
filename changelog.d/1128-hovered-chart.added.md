- **abi, desktop:** a shell's View names the chart under the pointer in `WindowView::hovered`, so a
  shell can mark a chart before the user presses it (#1128, ADR 0064).
- **abi, desktop:** `by_chart` in a shell's `Item::Charts` gives single charts their own legend
  origin and header width, as a `ChartHeader` each. The other charts keep the item's values (#1128,
  ADR 0064).
- **desktop:** `Windows::leave_pointer` takes the pointer off a window, so that no chart stays
  marked and no crosshair stays behind. An app with a command palette should call it when the
  palette opens, and when a dialog, a menu or a screen of its own starts to take the pointer
  (#1128, ADR 0064).
