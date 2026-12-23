- **draw:** `color.border` depends on the surface under it, as `color.divider` does. It has at least
  3:1 on every step of the ladder. It used to be one colour, strong enough for step 4 and stronger
  than needed below it, so outlines are fainter, most of all on panels. A theme that sets
  `color.border` keeps its value. A disabled control's outline is `color.divider` (#919, ADR 0061).
- **desktop:** trust screens, dialogs, settings forms and their dropdowns take the colours of the
  surface they're on, so a segmented control's track shows there (#919).
