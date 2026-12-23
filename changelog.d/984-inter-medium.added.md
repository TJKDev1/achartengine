- **text:** Inter Medium is built in beside Inter Regular and SemiBold, and `FontRegistry::new`
  registers it as `Inter` at weight 500. `Inter::medium()` gives the face on its own. Native binaries
  and the Python wheel grow by 417 KB, and the lite web build doesn't include it (#984, ADR 0007).
- **draw:** the theme token `weight.label`, 500 by default, is the weight of names and labels (#984,
  ADR 0061). A host built before it refuses a plugin's draw list that names it.
- **ui:** `TextStyle::Label` is body text in `weight.label`, and `TextStyle::GroupLabel` the muted
  label over a group of rows (#984).
