- **text:** Inter SemiBold is built in beside Inter Regular, and `FontRegistry::new` registers it
  as `Inter` at weight 600. `Inter::semibold()` gives the face on its own. Native binaries and the
  Python wheel grow by 420 KB, and the lite web build stays the same size (#956, ADR 0007).
