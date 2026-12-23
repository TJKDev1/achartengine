- **chart, palette, ui:** the names in a legend, the palette's rows and group labels, a form's primary
  fields (`TextStyle::Lead`), main buttons and `ButtonKind::Name` are in `weight.label` (#984).
  `ButtonKind::Danger` is in `weight.strong`. A selected row of the palette keeps its weight, so its
  hint no longer moves. "All sources", and an Ask row outside the Ask scope, are muted.
- **text:** an app that registered its own `Inter` at 500 now gets the built-in face for text at 500.
  Register it under another family name to keep using it (#984).
