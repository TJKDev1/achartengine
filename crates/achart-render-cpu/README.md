# achart-render-cpu

The headless rasterizer of AChartEngine: it draws a draw list into an image on the CPU and
encodes it as a PNG, with no window and no GPU (DESIGN §11).

```rust
use achart_draw::theme::Theme;
use achart_render_cpu::{Size, render};

let image = render(&commands, &Theme::default(), Size::new(800, 450))?;
std::fs::write("chart.png", image.to_png()?)?;
```

It draws through `achart-frontend-canvas`, which maps each command to Canvas2D calls, and
answers those calls with [tiny-skia](https://crates.io/crates/tiny-skia). So an image is snapped
to pixels, dashed and clipped as the browser host draws it. Text is placed and drawn with
`achart-text`, as the wgpu frontend draws it, and `CpuMeasure` measures it the same way for a
host that lays out a chart before rendering it.

On one machine, the same commands, theme and size give the same PNG bytes. Another processor may
round an antialiased edge differently, by up to 2 in a channel. Images stop at 8192 by 8192
pixels (`MAX_PIXELS`).
