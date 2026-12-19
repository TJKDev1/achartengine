- **draw:** `Command` has a `Shadow` variant, `ColorToken` a `Shadow` token and `LengthToken`
  `ShadowOffset` and `ShadowBlur`, so exhaustive matches on them need new arms. The palette's
  `PaletteFrame::commands` start with the shadow. (#677)
