<img src="assets/icon.svg" width="64" height="64" alt="">

# AChartEngine

A charting engine for anything that produces data over a dimension: stocks, crypto, server
metrics, sensors, odds. It is written in Rust.

- **Headless core.** It outputs data and draw commands; frontends are adapters.
- **Everything is a plugin.** Data feeds, indicators, trading bots, drawing tools, panels and even
  whole UIs are sandboxed WASM plugins that anyone can write.
- **Deterministic.** Backtests and replays are reproducible bit for bit.

## Status

There is no release and nothing on crates.io yet, so build from this repository. Working today:

- **Core:** typed columns and datasets with missing values, a dataflow graph of nodes with typed
  ports, and a journal of steps and host edits that replays a run bit for bit and undoes edits.
  `achart-core` is `no_std` and compiles to `wasm32`.
- **Plugins:** WASM plugins on wasmtime, written in Rust with `achart-sdk`. The host meters
  each node's fuel and time.
- **Permissions:** storage, HTTP, WebSocket, server-sent events and secrets go through host
  calls, which the host checks against the permissions the user granted.
- **View:** scales, a viewport with pan and zoom, panes, a crosshair and hit-testing in
  `achart-view`.
- **Drawing:** candle, line, OHLC bar, area and marker series, and a wgpu renderer that draws
  them with text.
- **Market plugins:** CSV and random-walk sources, SMA and EMA, resampling, volume profiles and
  bar replay. An MA-cross strategy runs against a backtest broker; orders reach a live broker
  only after the user arms it.
- **Workspaces:** a graph saves into `workspace.json` and is rebuilt from it.

To open a chart of a random walk with a moving average, run
`cargo run -p achart-frontend-wgpu --example candles`. To write a plugin of your own,
[your first plugin](docs/guide/first-plugin.md) takes you from an empty folder to a moving
average running in a graph.

Not done yet: the desktop host (`achart-desktop`) and its demo, the widget library for plugin
panels, headless PNG export, Python bindings, and plugin signing.

The app built on the engine lives in [achart-app](https://github.com/TJKDev1/achart-app) and has
no release either.

Read the [docs site](https://tjkdev1.github.io/achartengine/) for the
[design](docs/DESIGN.md), the decision records and the API reference.
[CHANGELOG.md](CHANGELOG.md) lists the changes, and the
[milestones](https://github.com/TJKDev1/achartengine/milestones) and [issues](https://github.com/TJKDev1/achartengine/issues) track current goals.

## Contributing

See [CONTRIBUTING.md](docs/CONTRIBUTING.md). Short version: `lefthook install`, keep clippy happy,
and use Conventional Commits.

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your
option.

Created in [T3 Code](https://t3.codes).
