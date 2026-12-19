# achart-py

Python bindings of AChartEngine (DESIGN D11): load bars from CSV, add simple moving averages and
export the chart as a PNG, with no window.

```python
import achart

chart = achart.load_csv("bars.csv")  # or achart.read_csv(text)
chart.add_sma(20)
chart.save_png("chart.png", 800, 450, scale=2.0, mode="light")
png = chart.png(800, 450)  # the same image as bytes
```

The CSV needs `time` (or `date`), `open`, `high`, `low`, `close` and `volume` columns, with rows
in time order. The chart draws the bars as candles and each SMA as a line over them, in the
`"dark"` or `"light"` base theme, at up to 8192 by 8192 pixels. On one machine, the same bars,
SMAs, size, scale and mode give the same PNG bytes.

The module is built as `achart` with PyO3's stable ABI for Python 3.10 and later. Build it with
[maturin](https://www.maturin.rs/) from this folder: `maturin build --release`.

The Rust side is `achart::Chart`, which builds the chart as the desktop and web hosts do: the
CSV reader of `achart-sources` and the SMA of `achart-indicators` in a graph, the candle and line
series drawn by `achart-chart`, and the image rendered by `achart-render-cpu`.
