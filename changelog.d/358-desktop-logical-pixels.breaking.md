- **wgpu, desktop:** draw and take input in logical pixels (#358). `achart-frontend-wgpu` adds
  `scale_factor` and `set_scale_factor` to `Tessellator`, `WindowRenderer` and `TextureRenderer`,
  `with_scale_factor`, `scale_factor`, `set_scale_factor` and `use_scale_factor` to `TextMeasurer`,
  and `with_scale_factor`, `scale_factor` and `set_scale_factor` to `InputTranslator`: draw
  commands scale into physical device pixels with ADR 0068 axis-aligned edge snapping, text shapes
  at scaled device pixel sizes with metrics returned in logical pixels (advancing
  `Measure::generation` on scale changes while letting multi-window hosts switch the active scale
  without invalidating caches), and pointer, touch and pixel-scroll inputs divide by the scale
  factor while line-scroll deltas stay in lines. `achart-desktop` re-exports `LogicalSize` instead
  of `PhysicalSize`, changes `App`, `MultiWindowApp`, `Windows`, `Dialogs`, `PermissionPrompt`,
  `PluginManager` and `SettingsScreen` to take `LogicalSize<u32>`, adds `Host::set_scale_factor`
  and `Host::use_scale_factor`, passes logical IME cursor areas to winit (re-sending on scale
  changes), and handles `WindowEvent::ScaleFactorChanged`.
