- **draw:** `Command::Shadow` draws the soft shadow a raised surface casts, with the theme's
  `color.shadow`, `shadow.offset` and `shadow.blur`. The wgpu, canvas and CPU renderers draw it
  as the same bands from `achart_draw::shadow::bands`. The command palette's box casts one.
  (#677)
