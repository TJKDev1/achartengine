- **palette:** a row an alias found shows the alias in a small badge before its end, such as
  `split` on "Layout: two charts", unless its title or hint already says why it's listed.
  `PaletteRow::why` carries it, `matched_alias` finds it, and `achart_ui::RowParts::why` draws
  it. (#682)
