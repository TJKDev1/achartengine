- **ui:** `Button` has an `icon: ButtonIcon` field, `ButtonIcon::None` for the label alone,
  `Before(icon)` or `Only(icon)`; struct literals need it. `Widget` has an `Icon` variant and
  `LengthToken` `IconLineWidth`, `IconSize` and `ControlHeight`, so exhaustive matches need
  arms for them (#690, #692).
