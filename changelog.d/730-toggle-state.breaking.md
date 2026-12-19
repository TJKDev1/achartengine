- **draw:** `semantic::States::checked` is an `Option<bool>`: `None` for a node that isn't a
  toggle, and `Some(false)` for a checkbox, toggle button or toggle row that is off. (#730)
- **ui:** `ButtonKind` has an `Off` variant, and `RowEnd::Dot` holds whether the toggle is on,
  so exhaustive matches and `RowEnd::Dot` patterns need updating. (#730)
