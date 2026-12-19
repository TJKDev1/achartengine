- **py:** Python bindings, `achart`: `load_csv(path)` reads bars, `Chart.add_sma(period)` adds a
  simple moving average, and `Chart.png(width, height)` or `Chart.save_png(path, width, height)`
  exports the chart as a PNG with no window. On one machine, the same bars, SMAs and size give
  the same bytes (#22, DESIGN D11).
- **render-cpu:** `achart_render_cpu::render` draws a draw list into an image on the CPU with
  tiny-skia and `Image::to_png` encodes it. It answers the canvas frontend's `Canvas2d` calls, so
  shapes, dashes and clips look as they do in the browser host, and draws text with `achart-text`,
  as the wgpu frontend does; `CpuMeasure` measures text to match (#22).
- **text:** `achart-text` holds the Inter font, shaping, measuring and glyph masks that
  `achart-frontend-wgpu` had, so both native frontends place text on the same pixels (#22).
