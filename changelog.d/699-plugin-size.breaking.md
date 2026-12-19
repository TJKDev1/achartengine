- **ui:** `Icon` is a handle to a static drawing instead of an enum, so a plugin links only the
  icons it names: `Icon::Search` is now `Icon::SEARCH`, and so on for the other nine, and
  `Icon::name` gives each one's name. `RowParts`, `RowEnd` and `Rows::parts`, the command
  palette's row grid, are behind the new `row-parts` feature, off by default; `achart-palette`
  turns it on (#699).
