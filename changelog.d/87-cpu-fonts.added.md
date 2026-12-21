- **CPU renderer:** `render_with_fonts` and `CpuMeasure::with_fonts` use the same app fonts
  for theme families, weights and missing glyphs. The defaults still use bundled Inter (#87).
