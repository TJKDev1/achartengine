- **ui:** `TextField` has two more fields: `placeholder`, which the empty field shows muted, and
  `look`, a `FieldLook` of `Box` (the outlined field, as before) or `Search` (a magnifier and no
  outline or focus ring). A `Scroll` area's `height` is now its greatest height: shorter content
  gets a shorter area. `Frame::height` says how tall the tree laid out (#676).
