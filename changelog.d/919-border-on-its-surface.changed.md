- **draw:** `color.border` depends on the surface under it, as `color.divider` does, with 3:1 on
  each step of the ladder instead of the contrast step 4 needs on all of them. Outlines are
  fainter, most of all on panels. A theme that sets `color.border` keeps its value. A disabled
  control's outline is `color.divider` (#919, ADR 0061).
- **desktop:** trust screens, dialogs, settings forms and their dropdowns take the colours of the
  surface they're on, so a segmented control's track shows there (#919).
