# 0029: The market crates live in `plugins/`

- Status: accepted
- Date: 2026-12-05
- Issue: #180

## Context

`crates/` held the engine and the first-party crates that assume market data side by side:
`achart-sources` (CSV bars and a random walk), `achart-indicators` (SMA and EMA),
`achart-transforms` (resampling, volume profile, align, bar replay) and `achart-trading` (orders,
an MA-cross strategy and a backtest broker). `achart-series` mixed lines, areas, baselines and
histograms with candles, OHLC bars, markers on bars and the volume profile.

No engine crate depends on them. Tests and the wgpu examples use them as dev-dependencies, and
two test plugins of `achart-host-wasmtime` build `achart-sources`' random walk as a plugin.
They exist to prove the extension points of DESIGN §10 (T1 to T5, T8, T12), and DESIGN already
calls them "native for now", until the SDK can build them as plugins, as it builds `sma` and `ema`
in `plugins/`. Sitting in `crates/`, they read as part of the engine, and a reader looking for the
engine finds a trading strategy next to the dataflow graph. Principle 3 says market concepts live
in plugins and optional crates.

ADR 0023's test still applies to them: a second app on the engine that charts markets would have
to write candles, resampling and CSV bars again, so they stay reusable.

## Options

Where the market crates go:

1. **Leave them in `crates/`**, with a note in DESIGN that they are optional. Nothing moves, but
   the folder keeps saying otherwise.
2. **`plugins/`, unpublished.** They become examples that only test the plugin API. The engine is
   smallest, but a second app writes its own candles, which ADR 0023's test rules out.
3. **`plugins/`, still published** as optional `achart-*` crates. `crates/` holds the engine, and
   any app can still depend on the market crates.

What happens to `achart-series`:

1. **Keep it whole.** Candles stay in the engine.
2. **Split it.** The generic series stay in `achart-series`, and the series that draw bars, or
   datasets keyed by price, move to a new crate in `plugins/`. Candles and OHLC bars share their
   row reading and pixel columns with the histogram, so `achart-series` has to make those public.

## Decision

Option 3, and split `achart-series`.

`crates/` holds what every app on the engine needs whatever data it charts: the core, the view,
draw commands, the ABI, the host and its runtime, the SDK, the wgpu frontend and the generic
series. `plugins/` holds the first-party plugins and the native crates they are built from, which
assume a kind of data such as bars or orders. A crate in `crates/` may use one in `plugins/` only
as a dev-dependency, and a test plugin in `crates/` may build one as a plugin.
`scripts/check-layering.sh` holds each crate to its list.

The four crates move to `plugins/sources`, `plugins/indicators`, `plugins/transforms` and
`plugins/trading`, under the same names. Candles, OHLC bars, markers and the volume profile move
to a new crate, `achart-market-series`, in `plugins/market-series`. Markers go with the candles
because they place themselves on the merged bar the candles draw in each pixel column.

`achart-series` makes its helpers public as `achart_series::rows`: the time key, `f64` and string
columns, the rows in view, the rows grouped by pixel column and the bar width. An `f64` column
reads a missing value as NaN, and a string column as no string. A third-party series needs the
same helpers, and sharing them makes every series read missing values and place bars the same
way.
Reading a dataset as bars, and merging the bars in a pixel column, stay in the market crate.

`Align` is generic, but it stays in `achart-transforms` with the other transforms. It moves to the
engine when an engine crate needs it, as ADR 0023 moves code once a second user needs it.

## Consequences

The engine's v0.1 API (M5) covers `crates/`. The crates in `plugins/` are published too, but they
change with the plugin API they prove, and are expected to turn into plugins built with the SDK.

Without the market crates, the `src` folders of `crates/` have about 26,000 lines outside their
test files, and those of `plugins/` about 4,400. The core and the view have about 6,300 each, and
the plugin host with its ABI, runtime and SDK about 9,500.

`achart_series::rows` is public API now, so changing how a series reads a dataset is an API change.

The determinism tests split with the series. `achart-market-series` keeps the earlier tests and
their hashes unchanged, which shows the move changed no output. `achart-series` has its own test
of the lines, area, baseline and histogram, with hashes of those series alone. Each crate has a
copy of the function that hashes a draw list, since one crate's tests can't use another's test
code unless it is public API.
